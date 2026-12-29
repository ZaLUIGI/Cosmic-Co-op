//! ESRGAN (`RRDBNet`) as saved by the original ESRGAN code ("old" key layout):
//! a trunk of residual-in-residual dense blocks, then two nearest-neighbour 2x steps.
//!
//! `model.0` first convolution, `model.1.sub.{n}` the blocks and the trunk convolution,
//! `model.3` and `model.6` the convolutions after each 2x step, `model.8` and `model.10` the
//! last two. LeakyReLU slopes are 0.2 throughout.

use super::layers::{Conv, leaky_relu, upsample_nearest};
use crate::weights::Weights;
use burn::tensor::{Device, Tensor};

struct DenseBlock {
    convs: [Conv; 5],
}

impl DenseBlock {
    fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let mut features = vec![x.clone()];
        for (i, conv) in self.convs.iter().enumerate() {
            let y = conv.forward(Tensor::cat(features.clone(), 1));
            if i == 4 {
                return y * 0.2 + x;
            }
            features.push(leaky_relu(y, 0.2));
        }
        unreachable!()
    }
}

pub struct Esrgan {
    first: Conv,
    blocks: Vec<[DenseBlock; 3]>,
    trunk: Conv,
    up1: Conv,
    up2: Conv,
    hr: Conv,
    last: Conv,
}

impl Esrgan {
    pub fn detect(w: &Weights) -> bool {
        w.has("model.0.weight") && w.has("model.1.sub.0.RDB1.conv1.0.weight")
    }

    pub fn load(w: &Weights, device: &Device) -> Result<Esrgan, String> {
        let mut n = 0;
        while w.has(&format!("model.1.sub.{n}.RDB1.conv1.0.weight")) {
            n += 1;
        }
        let dense = |b: usize, r: usize| -> Result<DenseBlock, String> {
            let conv = |c: usize| Conv::load(w, &format!("model.1.sub.{b}.RDB{r}.conv{c}.0"), device);
            Ok(DenseBlock { convs: [conv(1)?, conv(2)?, conv(3)?, conv(4)?, conv(5)?] })
        };
        let mut blocks = Vec::new();
        for b in 0..n {
            blocks.push([dense(b, 1)?, dense(b, 2)?, dense(b, 3)?]);
        }
        // Only the 4x layout (two 2x steps) is supported.
        if !w.has("model.10.weight") {
            return Err("this ESRGAN model is not a 4x model".into());
        }
        Ok(Esrgan {
            first: Conv::load(w, "model.0", device)?,
            blocks,
            trunk: Conv::load(w, &format!("model.1.sub.{n}"), device)?,
            up1: Conv::load(w, "model.3", device)?,
            up2: Conv::load(w, "model.6", device)?,
            hr: Conv::load(w, "model.8", device)?,
            last: Conv::load(w, "model.10", device)?,
        })
    }

    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        let fea = self.first.forward(x);
        let mut t = fea.clone();
        for [a, b, c] in &self.blocks {
            let y = c.forward(b.forward(a.forward(t.clone())));
            t = y * 0.2 + t;
        }
        let fea = fea + self.trunk.forward(t);
        let x = leaky_relu(self.up1.forward(upsample_nearest(fea, 2)), 0.2);
        let x = leaky_relu(self.up2.forward(upsample_nearest(x, 2)), 0.2);
        self.last.forward(leaky_relu(self.hr.forward(x), 0.2))
    }
}
