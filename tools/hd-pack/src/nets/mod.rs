//! The upscaling networks, recognised from the names of their weights.

mod compact;
mod dat;
mod dispatch;
mod esrgan;
mod layers;

use crate::weights::Weights;
use burn::tensor::{Device, FloatDType, Tensor};

pub use dispatch::DISPATCH_MACS;

enum Kind {
    Compact(compact::Compact),
    Esrgan(esrgan::Esrgan),
    Dat(dat::Dat),
}

/// How a network does its arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    /// 32-bit floats throughout.
    Full,
    /// 16-bit floats in the layers that hold the work (the sums and the stream that grow large
    /// stay in 32 bits, see `dat::Prec`): twice as fast at least, on the cards that can.
    Half,
}

pub struct Net {
    kind: Kind,
    precision: Precision,
    /// The same network in full precision, for a picture the half-precision one draws with values
    /// that are not numbers (see [`Net::draw`]).
    full: Option<Box<Net>>,
}

impl Net {
    /// The network in full precision.
    pub fn load(w: &Weights, device: &Device) -> Result<Net, String> {
        Net::load_with(w, device, Precision::Full)
    }

    pub fn load_with(w: &Weights, device: &Device, precision: Precision) -> Result<Net, String> {
        let w = &w.with_half(precision == Precision::Half);
        let kind = if dat::Dat::detect(w) {
            Kind::Dat(dat::Dat::load(w, device)?)
        } else if esrgan::Esrgan::detect(w) {
            Kind::Esrgan(esrgan::Esrgan::load(w, device)?)
        } else if compact::Compact::detect(w) {
            Kind::Compact(compact::Compact::load(w, device)?)
        } else {
            return Err("not a model this tool knows (DAT, ESRGAN or Real-ESRGAN Compact)".into());
        };
        Ok(Net { kind, precision, full: None })
    }

    /// The network in half precision when the device can do that and the network draws, in
    /// it, what it draws in full precision (see [`Net::agrees_with`]); in full precision
    /// otherwise. With the precision it is in.
    pub fn load_fast(w: &Weights, device: &Device) -> Result<(Net, Precision), String> {
        let full = Net::load(w, device)?;
        if !device.supports_dtype(FloatDType::F16) {
            return Ok((full, Precision::Full));
        }
        let mut half = Net::load_with(w, device, Precision::Half)?;
        Ok(if half.agrees_with(&full, device) {
            half.full = Some(Box::new(full));
            (half, Precision::Half)
        } else {
            (full, Precision::Full)
        })
    }

    /// Whether this network draws, from a test picture of hard edges, gradients and fine grain,
    /// what `full` (the same network in full precision) does, to within what 8-bit pictures
    /// show: a graphics driver that gets half precision wrong gives garbage or nothing.
    fn agrees_with(&self, full: &Net, device: &Device) -> bool {
        const SIDE: usize = 96;
        let mut planes = vec![0f32; 3 * SIDE * SIDE];
        for (c, plane) in planes.chunks_exact_mut(SIDE * SIDE).enumerate() {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let (fx, fy) = (x as f32, y as f32);
                    let gradient = 0.5 + 0.3 * (fx * 0.13 + c as f32).sin() * (fy * 0.09).cos();
                    let blocks = if (x / 24 + y / 24 + c) % 2 == 0 { 0.2 } else { -0.2 };
                    let grain = if x > SIDE * 3 / 5 { 0.3 * (((x + y) % 2) as f32 - 0.5) } else { 0.0 };
                    let noise = ((x * 31 + y * 17 + c * 7) % 13) as f32 / 13.0 * 0.06;
                    plane[y * SIDE + x] = (gradient + blocks * 0.5 + grain + noise).clamp(0.0, 1.0);
                }
            }
        }
        let draw = |net: &Net| -> Vec<f32> { net.forward_values(&planes, SIDE, SIDE, device).into_iter().map(|v| v.clamp(0.0, 1.0)).collect() };
        let (a, b) = (draw(self), draw(full));
        if a.iter().any(|v| !v.is_finite()) {
            return false;
        }
        let off = |limit: f32| a.iter().zip(&b).filter(|(a, b)| (*a - *b).abs() > limit).count() as f32 / a.len() as f32;
        let mean = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).sum::<f32>() / a.len() as f32;
        let agrees = mean <= 0.5 / 255.0 && off(4.0 / 255.0) <= 0.002;
        if !agrees {
            eprintln!("[hd-pack] {} in half precision draws {:.2}/255 off on average here: it runs in full precision", self.kind(), mean * 255.0);
        }
        agrees
    }

    pub fn kind(&self) -> &'static str {
        match self.kind {
            Kind::Compact(_) => "Real-ESRGAN Compact",
            Kind::Esrgan(_) => "ESRGAN",
            Kind::Dat(_) => "DAT",
        }
    }

    pub fn scale(&self) -> usize {
        match &self.kind {
            Kind::Compact(n) => n.scale(),
            Kind::Esrgan(_) => 4,
            Kind::Dat(n) => n.scale(),
        }
    }

    /// What the network draws of `planes` (red, green, blue, each `h` rows of `w` values 0..1):
    /// `[3, h*scale, w*scale]` values, not clamped. In half precision, a picture that comes out
    /// with values that are not numbers (a very contrasty texture can take a layer past what
    /// half precision holds) is drawn again in full precision.
    pub fn draw(&self, planes: &[f32], h: usize, w: usize, device: &Device) -> Vec<f32> {
        let drawn = self.forward_values(planes, h, w, device);
        match &self.full {
            Some(full) if drawn.iter().any(|v| !v.is_finite()) => full.forward_values(planes, h, w, device),
            _ => drawn,
        }
    }

    fn forward_values(&self, planes: &[f32], h: usize, w: usize, device: &Device) -> Vec<f32> {
        let x = Tensor::<4>::from_data(burn::tensor::TensorData::new(planes.to_vec(), [1, 3, h, w]), device);
        self.forward(x).into_data().convert::<f32>().try_into_vec::<f32>().expect("f32 output")
    }

    /// RGB in 0..1, `[1, 3, H, W]`, to `[1, 3, H*scale, W*scale]` (not clamped).
    pub fn forward(&self, x: Tensor<4>) -> Tensor<4> {
        // (A DAT network takes and gives full precision, and changes it inside.)
        let outside = self.precision == Precision::Half && !matches!(self.kind, Kind::Dat(_));
        let x = if outside { x.cast(FloatDType::F16) } else { x };
        let y = match &self.kind {
            Kind::Compact(n) => n.forward(x),
            Kind::Esrgan(n) => n.forward(x),
            Kind::Dat(n) => n.forward(x),
        };
        if outside { y.cast(FloatDType::F32) } else { y }
    }
}
