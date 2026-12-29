//! The building blocks the upscaling networks share, written to match PyTorch's layers.

use crate::weights::Weights;
use burn::tensor::activation;
use burn::tensor::module::conv2d;
use super::dispatch;
use burn::tensor::ops::{ConvOptions, PadMode};
use burn::tensor::{Device, Tensor};

/// `nn.Conv2d` with stride 1 and "same" padding.
pub struct Conv {
    weight: Tensor<4>,
    bias: Option<Tensor<1>>,
    padding: usize,
    groups: usize,
}

impl Conv {
    pub fn load(w: &Weights, prefix: &str, device: &Device) -> Result<Conv, String> {
        Conv::load_grouped(w, prefix, false, device)
    }

    /// A depthwise convolution: one input channel per output channel.
    pub fn load_depthwise(w: &Weights, prefix: &str, device: &Device) -> Result<Conv, String> {
        Conv::load_grouped(w, prefix, true, device)
    }

    fn load_grouped(w: &Weights, prefix: &str, depthwise: bool, device: &Device) -> Result<Conv, String> {
        let weight: Tensor<4> = w.tensor(&format!("{prefix}.weight"), device)?;
        let [out_ch, in_per_group, k, _] = weight.dims();
        if depthwise && in_per_group != 1 {
            return Err(format!("`{prefix}` is not a depthwise convolution"));
        }
        let bias_key = format!("{prefix}.bias");
        let bias = if w.has(&bias_key) { Some(w.tensor(&bias_key, device)?) } else { None };
        Ok(Conv { weight, bias, padding: k / 2, groups: if depthwise { out_ch } else { 1 } })
    }

    pub fn out_channels(&self) -> usize {
        self.weight.dims()[0]
    }

    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let options = ConvOptions::new([1, 1], [self.padding, self.padding], [1, 1], self.groups);
        let [_, _, h, w] = x.dims();
        let [out, per_group, k, _] = self.weight.dims();
        // (A depthwise convolution is small.)
        let pieces = dispatch::rows(if self.groups == 1 { h * w * out * per_group * k * k } else { 0 }, h);
        if pieces.len() == 1 {
            return conv2d(x, self.weight.clone(), self.bias.clone(), options);
        }
        // Some rows of the picture at a time (see `dispatch`): padded once with the zeros the
        // convolution would add, each piece takes the rows its output rows need.
        let p = self.padding;
        let padded = if p == 0 { x } else { x.pad([(p, p), (p, p)], PadMode::Constant(0.0)) };
        let options = ConvOptions::new([1, 1], [0, 0], [1, 1], 1);
        let parts = pieces
            .map(|rows| conv2d(padded.clone().slice_dim(2, rows.start..rows.end + 2 * p), self.weight.clone(), self.bias.clone(), options.clone()))
            .collect();
        Tensor::cat(parts, 2)
    }
}

/// `nn.Linear`: `x @ weight^T + bias` over the last dimension.
pub struct Linear {
    weight_t: Tensor<2>,
    bias: Option<Tensor<1>>,
}

impl Linear {
    pub fn load(w: &Weights, prefix: &str, device: &Device) -> Result<Linear, String> {
        let weight: Tensor<2> = w.tensor(&format!("{prefix}.weight"), device)?;
        let bias_key = format!("{prefix}.bias");
        let bias = if w.has(&bias_key) { Some(w.tensor(&bias_key, device)?) } else { None };
        Ok(Linear { weight_t: weight.transpose(), bias })
    }

    pub fn forward<const D: usize>(&self, x: Tensor<D>) -> Tensor<D> {
        let dims = x.dims();
        let [_, out] = self.weight_t.dims();
        // Some tokens at a time (see `dispatch`).
        let pieces = dispatch::rows(dims.iter().product::<usize>() * out, if D >= 2 { dims[D - 2] } else { 1 });
        if pieces.len() == 1 {
            return burn::tensor::module::linear(x, self.weight_t.clone(), self.bias.clone());
        }
        let parts = pieces
            .map(|rows| burn::tensor::module::linear(x.clone().slice_dim(D - 2, rows), self.weight_t.clone(), self.bias.clone()))
            .collect();
        Tensor::cat(parts, D - 2)
    }
}

/// `nn.LayerNorm` over the last dimension (epsilon 1e-5).
pub struct LayerNorm {
    gamma: Tensor<1>,
    beta: Tensor<1>,
}

impl LayerNorm {
    pub fn load(w: &Weights, prefix: &str, device: &Device) -> Result<LayerNorm, String> {
        Ok(LayerNorm { gamma: w.tensor(&format!("{prefix}.weight"), device)?, beta: w.tensor(&format!("{prefix}.bias"), device)? })
    }

    pub fn forward<const D: usize>(&self, x: Tensor<D>) -> Tensor<D> {
        burn::tensor::module::layer_norm(x, self.gamma.clone(), Some(self.beta.clone()), 1e-5)
    }
}

/// `nn.BatchNorm2d` in evaluation mode, folded into a per-channel scale and shift.
pub struct BatchNorm {
    scale: Tensor<4>,
    shift: Tensor<4>,
}

impl BatchNorm {
    pub fn load(w: &Weights, prefix: &str, device: &Device) -> Result<BatchNorm, String> {
        let gamma = w.values(&format!("{prefix}.weight"))?;
        let beta = w.values(&format!("{prefix}.bias"))?;
        let mean = w.values(&format!("{prefix}.running_mean"))?;
        let var = w.values(&format!("{prefix}.running_var"))?;
        let n = gamma.len();
        let scale: Vec<f32> = (0..n).map(|i| gamma[i] / (var[i] + 1e-5).sqrt()).collect();
        let shift: Vec<f32> = (0..n).map(|i| beta[i] - mean[i] * scale[i]).collect();
        let make = |v: Vec<f32>| Tensor::<4>::from_data(burn::tensor::TensorData::new(v, [1, n, 1, 1]), device).cast(w.float_dtype());
        Ok(BatchNorm { scale: make(scale), shift: make(shift) })
    }

    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        x * self.scale.clone() + self.shift.clone()
    }
}

pub fn leaky_relu<const D: usize>(x: Tensor<D>, slope: f64) -> Tensor<D> {
    activation::leaky_relu(x, slope)
}

/// `nn.PixelShuffle`: `[B, C*r*r, H, W]` to `[B, C, H*r, W*r]`.
pub fn pixel_shuffle(x: Tensor<4>, r: usize) -> Tensor<4> {
    let [b, c, h, w] = x.dims();
    let oc = c / (r * r);
    x.reshape([b, oc, r, r, h, w]).permute([0, 1, 4, 2, 5, 3]).reshape([b, oc, h * r, w * r])
}

/// Nearest-neighbour upscaling by a whole factor.
pub fn upsample_nearest(x: Tensor<4>, r: usize) -> Tensor<4> {
    let [b, c, h, w] = x.dims();
    x.reshape([b, c, h, 1, w, 1]).repeat_dim(3, r).repeat_dim(5, r).reshape([b, c, h * r, w * r])
}
