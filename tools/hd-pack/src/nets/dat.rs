//! DAT, the Dual Aggregation Transformer (Chen et al., ICCV 2023), following the reference
//! implementation as packaged by spandrel (Apache-2.0). Blocks alternate between attention
//! inside rectangular windows (spatial) and attention across channels; both are mixed with a
//! depthwise convolution through the "adaptive interaction" gates.
//!
//! Shapes in comments: `L = H*W` tokens of `C` channels, batch size 1.

use super::layers::{BatchNorm, Conv, LayerNorm, Linear, leaky_relu, pixel_shuffle};
use crate::weights::Weights;
use burn::tensor::activation::{gelu, relu, sigmoid, softmax};
use burn::tensor::{Device, FloatDType, Tensor, TensorData};
use std::sync::Mutex;
use std::collections::HashMap;

/// Where half precision is used: the sums over a whole image (a token's norm, a channel's mean),
/// the residual stream through the blocks and the convolutions that add to it (its values grow
/// past what half precision holds, and a network that does the whole in it draws noise) are
/// kept in full precision, and the layers (matrix products, the gates' convolutions) run in
/// half. With `half` false everything is in full precision and these do nothing.
#[derive(Clone, Copy)]
struct Prec {
    half: bool,
}

impl Prec {
    fn lo<const D: usize>(self, t: Tensor<D>) -> Tensor<D> {
        if self.half { t.cast(FloatDType::F16) } else { t }
    }

    fn hi<const D: usize>(self, t: Tensor<D>) -> Tensor<D> {
        if self.half { t.cast(FloatDType::F32) } else { t }
    }
}

const RGB_MEAN: [f32; 3] = [0.4488, 0.4371, 0.4040];

/// A 3x3 convolution or the "3conv" bottleneck (3x3, 1x1, 3x3 with LeakyReLU 0.2 between).
enum ResiConv {
    One(Conv),
    Three(Conv, Conv, Conv),
}

impl ResiConv {
    fn load(w: &Weights, prefix: &str, device: &Device) -> Result<ResiConv, String> {
        if w.has(&format!("{prefix}.weight")) {
            Ok(ResiConv::One(Conv::load(w, prefix, device)?))
        } else {
            Ok(ResiConv::Three(
                Conv::load(w, &format!("{prefix}.0"), device)?,
                Conv::load(w, &format!("{prefix}.2"), device)?,
                Conv::load(w, &format!("{prefix}.4"), device)?,
            ))
        }
    }

    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        match self {
            ResiConv::One(c) => c.forward(x),
            ResiConv::Three(a, b, c) => {
                c.forward(leaky_relu(b.forward(leaky_relu(a.forward(x), 0.2)), 0.2))
            }
        }
    }
}

/// `[B, L, C]` tokens to a `[B, C, H, W]` image.
fn to_image(x: Tensor<3>, h: usize, w: usize) -> Tensor<4> {
    let [b, _, c] = x.dims();
    x.swap_dims(1, 2).reshape([b, c, h, w])
}

/// `[B, C, H, W]` image to `[B, L, C]` tokens.
fn to_tokens(x: Tensor<4>) -> Tensor<3> {
    let [b, c, h, w] = x.dims();
    x.reshape([b, c, h * w]).swap_dims(1, 2)
}

/// Window attention over one half of the channels (`Spatial_Attention`).
struct WindowAttention {
    /// Window height and width.
    hs: usize,
    ws: usize,
    heads: usize,
    scale: f64,
    /// The dynamic relative position bias, `[1, heads, N, N]` with `N = hs*ws`; it depends only on
    /// the weights, so it is computed once.
    bias: Tensor<4>,
}

impl WindowAttention {
    fn load(w: &Weights, prefix: &str, dim: usize, heads: usize, hs: usize, ws: usize, device: &Device) -> Result<Self, String> {
        // DynamicPosBias (residual = false): pos3(pos2(pos1(pos_proj(biases)))), each step a
        // LayerNorm, ReLU and Linear.
        let full = w.with_half(false);
        let biases: Tensor<2> = full.tensor(&format!("{prefix}.rpe_biases"), device)?;
        let pos = |name: &str| -> Result<(LayerNorm, Linear), String> {
            Ok((LayerNorm::load(&full, &format!("{prefix}.pos.{name}.0"), device)?, Linear::load(&full, &format!("{prefix}.pos.{name}.2"), device)?))
        };
        let proj = Linear::load(&full, &format!("{prefix}.pos.pos_proj"), device)?;
        let mut p = proj.forward(biases);
        for name in ["pos1", "pos2", "pos3"] {
            let (norm, lin) = pos(name)?;
            p = lin.forward(relu(norm.forward(p)));
        }
        // p: [(2hs-1)(2ws-1), heads]; pick the entry for each pair of tokens in a window.
        let n = hs * ws;
        let index = w.int_tensor::<2>(&format!("{prefix}.relative_position_index"), device)?.reshape([n * n]);
        let bias = p.select(0, index).reshape([n, n, heads]).permute([2, 0, 1]).reshape([1, heads, n, n]).cast(w.float_dtype());
        let head_dim = dim / heads;
        Ok(WindowAttention { hs, ws, heads, scale: (head_dim as f64).powf(-0.5), bias })
    }

    /// `[B, L, C']` tokens of an `h` by `w` image to windows `[B*nW, heads, N, C'/heads]`.
    fn to_windows(&self, x: Tensor<3>, h: usize, w: usize) -> Tensor<4> {
        let [b, _, c] = x.dims();
        let (hs, ws) = (self.hs, self.ws);
        to_image(x, h, w)
            .reshape([b, c, h / hs, hs, w / ws, ws])
            .permute([0, 2, 4, 3, 5, 1])
            .reshape([b * (h / hs) * (w / ws), hs * ws, self.heads, c / self.heads])
            .swap_dims(1, 2)
    }

    /// q, k, v: `[B, L, C']`; mask: `[nW, 1, N, N]`. Returns the image `[B, H, W, C']`.
    fn forward(&self, q: Tensor<3>, k: Tensor<3>, v: Tensor<3>, h: usize, w: usize, mask: Option<&Tensor<4>>) -> Tensor<4> {
        let [b, _, c] = q.dims();
        let (hs, ws) = (self.hs, self.ws);
        let q = self.to_windows(q, h, w) * self.scale;
        let k = self.to_windows(k, h, w);
        let v = self.to_windows(v, h, w);
        let mut attn = q.matmul(k.swap_dims(2, 3)) + self.bias.clone();
        if let Some(mask) = mask {
            attn = attn + mask.clone();
        }
        let x = softmax(attn, 3).matmul(v); // [B*nW, heads, N, hd]
        // windows2img
        x.swap_dims(1, 2)
            .reshape([b, h / hs, w / ws, hs, ws, c])
            .permute([0, 1, 3, 2, 4, 5])
            .reshape([b, h, w, c])
    }
}

/// The gates shared by both attention kinds.
struct Interaction {
    prec: Prec,
    dwconv: Conv,
    dw_bn: BatchNorm,
    ci1: Conv,
    ci_bn: BatchNorm,
    ci2: Conv,
    si1: Conv,
    si_bn: BatchNorm,
    si2: Conv,
}

impl Interaction {
    fn load(w: &Weights, p: &str, device: &Device) -> Result<Interaction, String> {
        Ok(Interaction {
            prec: Prec { half: w.float_dtype() == FloatDType::F16 },
            dwconv: Conv::load_depthwise(w, &format!("{p}.dwconv.0"), device)?,
            dw_bn: BatchNorm::load(w, &format!("{p}.dwconv.1"), device)?,
            ci1: Conv::load(w, &format!("{p}.channel_interaction.1"), device)?,
            ci_bn: BatchNorm::load(w, &format!("{p}.channel_interaction.2"), device)?,
            ci2: Conv::load(w, &format!("{p}.channel_interaction.4"), device)?,
            si1: Conv::load(w, &format!("{p}.spatial_interaction.0"), device)?,
            si_bn: BatchNorm::load(w, &format!("{p}.spatial_interaction.1"), device)?,
            si2: Conv::load(w, &format!("{p}.spatial_interaction.3"), device)?,
        })
    }

    fn dwconv(&self, x: Tensor<4>) -> Tensor<4> {
        gelu(self.dw_bn.forward(self.dwconv.forward(x)))
    }

    /// AdaptiveAvgPool2d(1), 1x1 conv, BatchNorm, GELU, 1x1 conv: `[B, C, 1, 1]`.
    fn channel_map(&self, x: Tensor<4>) -> Tensor<4> {
        let [b, c, h, w] = x.dims();
        let pooled = self.prec.lo(self.prec.hi(x).reshape([b, c, h * w]).mean_dim(2).reshape([b, c, 1, 1]));
        self.ci2.forward(gelu(self.ci_bn.forward(self.ci1.forward(pooled))))
    }

    /// 1x1 conv, BatchNorm, GELU, 1x1 conv to one channel: `[B, 1, H, W]`.
    fn spatial_map(&self, x: Tensor<4>) -> Tensor<4> {
        self.si2.forward(gelu(self.si_bn.forward(self.si1.forward(x))))
    }
}

/// `Adaptive_Spatial_Attention`.
struct SpatialAttention {
    qkv: Linear,
    proj: Linear,
    attns: [WindowAttention; 2],
    gates: Interaction,
    split: [usize; 2],
    /// Whether this block shifts its windows by half a window.
    shifted: bool,
    /// Shift masks by padded image size, `[nW, 1, N, N]` for each branch.
    masks: Mutex<HashMap<(usize, usize), [Tensor<4>; 2]>>,
    device: Device,
    dtype: FloatDType,
}

impl SpatialAttention {
    fn load(w: &Weights, p: &str, dim: usize, heads: usize, split: [usize; 2], rg: usize, bi: usize, device: &Device) -> Result<Self, String> {
        let half = dim / 2;
        let hh = heads / 2;
        Ok(SpatialAttention {
            qkv: Linear::load(w, &format!("{p}.qkv"), device)?,
            proj: Linear::load(w, &format!("{p}.proj"), device)?,
            attns: [
                WindowAttention::load(w, &format!("{p}.attns.0"), half, hh, split[0], split[1], device)?,
                WindowAttention::load(w, &format!("{p}.attns.1"), half, hh, split[1], split[0], device)?,
            ],
            gates: Interaction::load(w, p, device)?,
            split,
            shifted: (rg % 2 == 0 && bi > 0 && (bi - 2) % 4 == 0) || (rg % 2 != 0 && bi % 4 == 0),
            masks: Mutex::new(HashMap::new()),
            device: device.clone(),
            dtype: w.float_dtype(),
        })
    }

    fn masks(&self, h: usize, w: usize) -> [Tensor<4>; 2] {
        if let Some(m) = self.masks.lock().unwrap().get(&(h, w)) {
            return m.clone();
        }
        let [s0, s1] = self.split;
        let (h0, h1) = (s0 / 2, s1 / 2);
        let m = [
            shift_mask(h, w, (s0, s1), (h0, h1), &self.device).cast(self.dtype),
            shift_mask(h, w, (s1, s0), (h1, h0), &self.device).cast(self.dtype),
        ];
        self.masks.lock().unwrap().insert((h, w), m.clone());
        m
    }

    fn forward(&self, x: Tensor<3>, h: usize, w: usize) -> Tensor<3> {
        let [b, l, c] = x.dims();
        let qkv = self.qkv.forward(x); // [B, L, 3C]
        let v = qkv.clone().slice_dim(2, 2 * c..3 * c);
        let v_img = to_image(v, h, w);

        // Pad the image to whole windows of the larger side.
        let big = self.split[0].max(self.split[1]);
        let pad_r = (big - w % big) % big;
        let pad_b = (big - h % big) % big;
        let (ph, pw) = (h + pad_b, w + pad_r);
        let padded = if pad_r == 0 && pad_b == 0 {
            qkv
        } else {
            let img = qkv.reshape([b, h, w, 3 * c]).pad([(0, 0), (0, pad_b), (0, pad_r), (0, 0)], burn::tensor::ops::PadMode::Constant(0.0));
            img.reshape([b, ph * pw, 3 * c])
        };
        let half = c / 2;
        // Channel ranges of q, k and v for each branch.
        let part = |t: &Tensor<3>, which: usize, branch: usize| -> Tensor<3> {
            let start = which * c + branch * half;
            t.clone().slice_dim(2, start..start + half)
        };
        let [s0, s1] = self.split;
        let (h0, h1) = ((s0 / 2) as i64, (s1 / 2) as i64);
        let mut outs = Vec::with_capacity(2);
        for branch in 0..2 {
            let attn = &self.attns[branch];
            let out = if self.shifted {
                // Branch 0 shifts by (h0, h1) rows and columns, branch 1 by (h1, h0).
                let (sy, sx) = if branch == 0 { (h0, h1) } else { (h1, h0) };
                let roll = |t: Tensor<3>| -> Tensor<3> {
                    t.reshape([b, ph, pw, half]).roll(&[-sy, -sx], &[1, 2]).reshape([b, ph * pw, half])
                };
                let masks = self.masks(ph, pw);
                let y = attn.forward(roll(part(&padded, 0, branch)), roll(part(&padded, 1, branch)), roll(part(&padded, 2, branch)), ph, pw, Some(&masks[branch]));
                y.roll(&[sy, sx], &[1, 2])
            } else {
                attn.forward(part(&padded, 0, branch), part(&padded, 1, branch), part(&padded, 2, branch), ph, pw, None)
            };
            outs.push(out.slice_dim(1, 0..h).slice_dim(2, 0..w).reshape([b, l, half]));
        }
        let attened = Tensor::cat(outs, 2); // [B, L, C]

        let conv_x = self.gates.dwconv(v_img); // [B, C, H, W]
        let channel_map = self.gates.channel_map(conv_x.clone()).reshape([b, 1, c]);
        let spatial_map = self.gates.spatial_map(to_image(attened.clone(), h, w)); // [B, 1, H, W]
        let attened = attened * sigmoid(channel_map);
        let conv_x = to_tokens(sigmoid(spatial_map) * conv_x);
        self.proj.forward(attened + conv_x)
    }
}

/// The additive mask (0 or -100) that keeps a shifted window from attending across the seams the
/// shift wrapped around, for windows of `size` (rows, columns) shifted by `shift`.
fn shift_mask(h: usize, w: usize, size: (usize, usize), shift: (usize, usize), device: &Device) -> Tensor<4> {
    // Python's slices (0, -size), (-size, -shift), (-shift, None) along each side.
    let regions = |len: usize, size: usize, shift: usize| -> Vec<std::ops::Range<usize>> {
        let at = |neg: usize| len.saturating_sub(neg);
        vec![0..at(size), at(size)..at(shift), at(shift)..len]
    };
    let mut label = vec![0f32; h * w];
    let mut count = 0.0;
    for ry in regions(h, size.0, shift.0) {
        for rx in regions(w, size.1, shift.1) {
            for y in ry.clone() {
                for x in rx.clone() {
                    label[y * w + x] = count;
                }
            }
            count += 1.0;
        }
    }
    let (wy, wx) = (h / size.0, w / size.1);
    let n = size.0 * size.1;
    let mut mask = vec![0f32; wy * wx * n * n];
    for wi in 0..wy * wx {
        let (oy, ox) = ((wi / wx) * size.0, (wi % wx) * size.1);
        let at = |t: usize| label[(oy + t / size.1) * w + ox + t % size.1];
        for i in 0..n {
            for j in 0..n {
                if at(i) != at(j) {
                    mask[(wi * n + i) * n + j] = -100.0;
                }
            }
        }
    }
    Tensor::from_data(TensorData::new(mask, [wy * wx, 1, n, n]), device)
}

/// `Adaptive_Channel_Attention`.
struct ChannelAttention {
    prec: Prec,
    qkv: Linear,
    proj: Linear,
    heads: usize,
    temperature: Tensor<4>,
    gates: Interaction,
}

impl ChannelAttention {
    fn load(w: &Weights, p: &str, heads: usize, device: &Device) -> Result<Self, String> {
        let t: Tensor<3> = w.tensor(&format!("{p}.temperature"), device)?;
        Ok(ChannelAttention {
            prec: Prec { half: w.float_dtype() == FloatDType::F16 },
            qkv: Linear::load(w, &format!("{p}.qkv"), device)?,
            proj: Linear::load(w, &format!("{p}.proj"), device)?,
            heads,
            temperature: t.reshape([1, heads, 1, 1]),
            gates: Interaction::load(w, p, device)?,
        })
    }

    fn forward(&self, x: Tensor<3>, h: usize, w: usize) -> Tensor<3> {
        let [b, n, c] = x.dims();
        let hd = c / self.heads;
        // [B, N, 3, heads, hd] -> q, k, v as [B, heads, hd, N]
        let qkv = self.qkv.forward(x).reshape([b, n, 3, self.heads, hd]);
        let take = |i: usize| -> Tensor<4> {
            qkv.clone().slice_dim(2, i..i + 1).reshape([b, n, self.heads, hd]).permute([0, 2, 3, 1])
        };
        let (q, k, v) = (take(0), take(1), take(2));
        let v_img = v.clone().reshape([b, c, h, w]);
        let normalize = |t: Tensor<4>| -> Tensor<4> {
            // (The sum is over every token of the image.)
            let t = self.prec.hi(t);
            let norm = t.clone().square().sum_dim(3).sqrt().clamp_min(1e-12);
            self.prec.lo(t / norm)
        };
        let attn = normalize(q).matmul(normalize(k).swap_dims(2, 3)) * self.temperature.clone();
        let attened = softmax(attn, 3).matmul(v); // [B, heads, hd, N]
        let attened = attened.permute([0, 3, 1, 2]).reshape([b, n, c]);

        let conv_x = self.gates.dwconv(v_img); // [B, C, H, W]
        let channel_map = self.gates.channel_map(to_image(attened.clone(), h, w)); // [B, C, 1, 1]
        let spatial_map = to_tokens(self.gates.spatial_map(conv_x.clone())); // [B, N, 1]
        let attened = attened * sigmoid(spatial_map);
        let conv_x = to_tokens(conv_x * sigmoid(channel_map));
        self.proj.forward(attened + conv_x)
    }
}

enum Attention {
    Spatial(SpatialAttention),
    Channel(ChannelAttention),
}

/// `DATB` with its `SGFN` feed-forward.
struct Block {
    prec: Prec,
    norm1: LayerNorm,
    attn: Attention,
    norm2: LayerNorm,
    fc1: Linear,
    sg_norm: LayerNorm,
    sg_conv: Conv,
    fc2: Linear,
}

impl Block {
    /// `x` is the residual stream, in full precision; the layers on it run in `prec`'s.
    fn forward(&self, x: Tensor<3>, h: usize, w: usize) -> Tensor<3> {
        let p = self.prec;
        let y = p.lo(self.norm1.forward(x.clone()));
        let y = match &self.attn {
            Attention::Spatial(a) => a.forward(y, h, w),
            Attention::Channel(a) => a.forward(y, h, w),
        };
        let x = x + p.hi(y);
        // SGFN: fc1, GELU, spatial gate (half the channels gate the other half), fc2.
        let n2 = p.lo(self.norm2.forward(x.clone()));
        let y = gelu(self.fc1.forward(n2));
        let hidden = y.dims()[2];
        let x1 = y.clone().slice_dim(2, 0..hidden / 2);
        let x2 = y.slice_dim(2, hidden / 2..hidden);
        let x2 = to_tokens(self.sg_conv.forward(to_image(p.lo(self.sg_norm.forward(p.hi(x2))), h, w)));
        x + p.hi(self.fc2.forward(x1 * x2))
    }
}

struct Group {
    blocks: Vec<Block>,
    conv: ResiConv,
}

enum Tail {
    /// conv + LeakyReLU(0.01), then (conv, PixelShuffle 2) per factor of two, then conv.
    PixelShuffle { before: Conv, ups: Vec<Conv>, last: Conv },
    /// One conv to `3 * scale^2` channels and a PixelShuffle.
    Direct(Conv),
}

pub struct Dat {
    prec: Prec,
    first: Conv,
    before_norm: LayerNorm,
    groups: Vec<Group>,
    norm: LayerNorm,
    after_body: ResiConv,
    tail: Tail,
    scale: usize,
    mean: Tensor<4>,
}

impl Dat {
    pub fn detect(w: &Weights) -> bool {
        w.has("conv_first.weight") && w.has("before_RG.1.weight") && w.has("layers.0.blocks.0.attn.attns.0.rpe_biases")
    }

    pub fn load(w: &Weights, device: &Device) -> Result<Dat, String> {
        // The normalisations are always in full precision (see [`Prec`]).
        let full = w.with_half(false);
        let prec = Prec { half: w.float_dtype() == FloatDType::F16 };
        let dim = w.shape("conv_first.weight").ok_or("no first layer")?[0];
        let in_ch = w.shape("conv_first.weight").ok_or("no first layer")?[1];
        if in_ch != 3 {
            return Err(format!("DAT models with {in_ch} input channels are not supported"));
        }
        // Window size from the bias table: (2*hs - 1) * (2*ws - 1) entries, hs*ws tokens.
        let tokens = w.shape("layers.0.blocks.0.attn.attns.0.relative_position_index").ok_or("no position index")?[0];
        let entries = w.shape("layers.0.blocks.0.attn.attns.0.rpe_biases").ok_or("no position biases")?[0];
        let split = (1..=tokens)
            .filter(|hs| tokens % hs == 0)
            .map(|hs| [hs, tokens / hs])
            .find(|[hs, ws]| (2 * hs - 1) * (2 * ws - 1) == entries && hs <= ws)
            .ok_or("cannot work out the attention window size")?;
        let mut groups = Vec::new();
        let mut rg = 0;
        while w.has(&format!("layers.{rg}.blocks.0.norm1.weight")) {
            // Heads: two branches of heads/2, read from the last position layer.
            let heads = 2 * w.shape(&format!("layers.{rg}.blocks.0.attn.attns.0.pos.pos3.2.weight")).ok_or("no pos3")?[0];
            let mut blocks = Vec::new();
            let mut bi = 0;
            while w.has(&format!("layers.{rg}.blocks.{bi}.norm1.weight")) {
                let p = format!("layers.{rg}.blocks.{bi}");
                let a = format!("{p}.attn");
                let attn = if bi % 2 == 0 {
                    Attention::Spatial(SpatialAttention::load(w, &a, dim, heads, split, rg, bi, device)?)
                } else {
                    Attention::Channel(ChannelAttention::load(w, &a, heads, device)?)
                };
                blocks.push(Block {
                    prec,
                    norm1: LayerNorm::load(&full, &format!("{p}.norm1"), device)?,
                    attn,
                    norm2: LayerNorm::load(&full, &format!("{p}.norm2"), device)?,
                    fc1: Linear::load(w, &format!("{p}.ffn.fc1"), device)?,
                    sg_norm: LayerNorm::load(&full, &format!("{p}.ffn.sg.norm"), device)?,
                    sg_conv: Conv::load_depthwise(w, &format!("{p}.ffn.sg.conv"), device)?,
                    fc2: Linear::load(w, &format!("{p}.ffn.fc2"), device)?,
                });
                bi += 1;
            }
            groups.push(Group { blocks, conv: ResiConv::load(&full, &format!("layers.{rg}.conv"), device)? });
            rg += 1;
        }
        let (tail, scale) = if w.has("conv_before_upsample.0.weight") {
            let mut ups = Vec::new();
            while w.has(&format!("upsample.{}.weight", ups.len() * 2)) {
                ups.push(Conv::load(w, &format!("upsample.{}", ups.len() * 2), device)?);
            }
            let scale = 1 << ups.len();
            (
                Tail::PixelShuffle {
                    before: Conv::load(w, "conv_before_upsample.0", device)?,
                    ups,
                    last: Conv::load(w, "conv_last", device)?,
                },
                scale,
            )
        } else {
            let conv = Conv::load(w, "upsample.0", device)?;
            let scale = ((conv.out_channels() / 3) as f64).sqrt().round() as usize;
            (Tail::Direct(conv), scale)
        };
        if scale == 3 {
            return Err("3x DAT models are not supported".into());
        }
        Ok(Dat {
            prec,
            first: Conv::load(w, "conv_first", device)?,
            before_norm: LayerNorm::load(&full, "before_RG.1", device)?,
            groups,
            norm: LayerNorm::load(&full, "norm", device)?,
            after_body: ResiConv::load(w, "conv_after_body", device)?,
            tail,
            scale,
            mean: Tensor::<4>::from_data(TensorData::new(RGB_MEAN.to_vec(), [1, 3, 1, 1]), device),
        })
    }

    pub fn scale(&self) -> usize {
        self.scale
    }

    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let [_, _, h, w] = x.dims();
        let p = self.prec;
        let x = self.first.forward(p.lo(x - self.mean.clone()));
        let mut t = self.before_norm.forward(to_tokens(p.hi(x.clone())));
        for group in &self.groups {
            let res = t.clone();
            for block in &group.blocks {
                t = block.forward(t, h, w);
            }
            t = res + to_tokens(group.conv.forward(to_image(t, h, w)));
        }
        let features = to_image(p.lo(self.norm.forward(t)), h, w);
        let x = self.after_body.forward(features) + x;
        let y = match &self.tail {
            Tail::PixelShuffle { before, ups, last } => {
                let mut y = leaky_relu(before.forward(x), 0.01);
                for up in ups {
                    y = pixel_shuffle(up.forward(y), 2);
                }
                last.forward(y)
            }
            Tail::Direct(conv) => pixel_shuffle(conv.forward(x), self.scale),
        };
        p.hi(y) + self.mean.clone()
    }
}
