//! Real-ESRGAN Compact (`SRVGGNetCompact`): a plain stack of 3x3 convolutions with PReLU,
//! a pixel shuffle, and the nearest-neighbour upscaled input added back.

use super::layers::{Conv, pixel_shuffle, upsample_nearest};
use crate::weights::Weights;
use burn::tensor::activation::prelu;
use burn::tensor::{Device, Tensor};

pub struct Compact {
    convs: Vec<Conv>,
    /// PReLU slopes after every convolution but the last.
    slopes: Vec<Tensor<1>>,
    scale: usize,
}

impl Compact {
    pub fn detect(w: &Weights) -> bool {
        w.has("body.0.weight") && w.has("body.1.weight") && w.shape("body.1.weight").is_some_and(|s| s.len() == 1)
    }

    pub fn load(w: &Weights, device: &Device) -> Result<Compact, String> {
        let mut convs = Vec::new();
        let mut slopes = Vec::new();
        let mut i = 0;
        loop {
            convs.push(Conv::load(w, &format!("body.{i}"), device)?);
            let act = format!("body.{}.weight", i + 1);
            if !w.has(&act) {
                break;
            }
            slopes.push(w.tensor(&act, device)?);
            i += 2;
        }
        let in_ch = w.shape("body.0.weight").ok_or("no first layer")?[1];
        let out = convs.last().ok_or("no layers")?.out_channels();
        let scale = ((out / in_ch) as f64).sqrt().round() as usize;
        if scale * scale * in_ch != out {
            return Err(format!("the last layer's {out} channels are not a square multiple of {in_ch}"));
        }
        Ok(Compact { convs, slopes, scale })
    }

    pub fn scale(&self) -> usize {
        self.scale
    }

    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let mut out = x.clone();
        for (i, conv) in self.convs.iter().enumerate() {
            out = conv.forward(out);
            if let Some(slope) = self.slopes.get(i) {
                out = prelu(out, slope.clone());
            }
        }
        pixel_shuffle(out, self.scale) + upsample_nearest(x, self.scale)
    }
}
