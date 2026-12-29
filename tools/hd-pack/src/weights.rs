//! Model weights: the named tensors of a PyTorch checkpoint (`.pth`) or a safetensors file.
//!
//! PyTorch checkpoints are pickles; `pytorch-reader` parses them without running any code from
//! the file. Only the tensors are kept, as 32-bit floats on the CPU, until a model takes them.

use burn::tensor::{Device, Int, Tensor, TensorData};
use std::collections::HashMap;
use std::path::Path;

pub struct Weights {
    tensors: std::sync::Arc<HashMap<String, (Vec<usize>, Vec<f32>)>>,
    /// Tensors are made in half precision.
    half: bool,
}

impl Weights {
    pub fn load(path: &Path) -> Result<Weights, String> {
        let name = path.display();
        let tensors = match path.extension().and_then(|e| e.to_str()) {
            Some("safetensors") => read_safetensors(path).map_err(|e| format!("{name}: {e}"))?,
            _ => read_pytorch(path).map_err(|e| format!("{name}: {e}"))?,
        };
        Ok(Weights { tensors: std::sync::Arc::new(tensors), half: false })
    }

    /// The same weights, made into tensors of half the precision or not.
    pub fn with_half(&self, half: bool) -> Weights {
        Weights { tensors: std::sync::Arc::clone(&self.tensors), half }
    }

    /// The type tensors made from these weights, and what is computed with them, have.
    pub fn float_dtype(&self) -> burn::tensor::FloatDType {
        if self.half { burn::tensor::FloatDType::F16 } else { burn::tensor::FloatDType::F32 }
    }

    pub fn has(&self, key: &str) -> bool {
        self.tensors.contains_key(key)
    }

    pub fn shape(&self, key: &str) -> Option<&[usize]> {
        self.tensors.get(key).map(|(s, _)| s.as_slice())
    }

    /// The values of a tensor, row-major.
    pub fn values(&self, key: &str) -> Result<&[f32], String> {
        self.tensors.get(key).map(|(_, v)| v.as_slice()).ok_or_else(|| format!("the model has no `{key}`"))
    }

    pub fn tensor<const D: usize>(&self, key: &str, device: &Device) -> Result<Tensor<D>, String> {
        let (shape, values) = self.tensors.get(key).ok_or_else(|| format!("the model has no `{key}`"))?;
        if shape.len() != D {
            return Err(format!("`{key}` has {} dimensions, expected {D}", shape.len()));
        }
        let t: Tensor<D> = Tensor::from_data(TensorData::new(values.clone(), shape.clone()), device);
        Ok(t.cast(self.float_dtype()))
    }

    /// An integer tensor (stored as floats here; indices are small enough to be exact).
    pub fn int_tensor<const D: usize>(&self, key: &str, device: &Device) -> Result<Tensor<D, Int>, String> {
        let (shape, values) = self.tensors.get(key).ok_or_else(|| format!("the model has no `{key}`"))?;
        if shape.len() != D {
            return Err(format!("`{key}` has {} dimensions, expected {D}", shape.len()));
        }
        let ints: Vec<i32> = values.iter().map(|&v| v as i32).collect();
        Ok(Tensor::from_data(TensorData::new(ints, shape.clone()), device))
    }
}

fn read_pytorch(path: &Path) -> Result<HashMap<String, (Vec<usize>, Vec<f32>)>, String> {
    let reader = pytorch_reader::PytorchReader::new(path).map_err(|e| e.to_string())?;
    let mut all = HashMap::new();
    for (key, tensor) in reader.into_tensors() {
        let bytes = tensor.read().map_err(|e| e.to_string())?;
        let values = to_f32(tensor.dtype(), &bytes);
        all.insert(key, (tensor.shape().to_vec(), values));
    }
    // Training checkpoints keep two copies: the exponential moving average is the one meant
    // for use. Strip the prefix so every model is addressed the same way.
    for prefix in ["params_ema.", "params."] {
        if all.keys().any(|k| k.starts_with(prefix)) {
            return Ok(all
                .into_iter()
                .filter_map(|(k, v)| k.strip_prefix(prefix).map(|k| (k.to_string(), v)))
                .collect());
        }
    }
    Ok(all)
}

fn to_f32(dtype: pytorch_reader::DType, bytes: &[u8]) -> Vec<f32> {
    use pytorch_reader::DType;
    match dtype {
        DType::F32 => bytes.chunks_exact(4).map(|c| f32::from_ne_bytes(c.try_into().unwrap())).collect(),
        DType::F64 => bytes.chunks_exact(8).map(|c| f64::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::F16 => bytes
            .chunks_exact(2)
            .map(|c| half::f16::from_ne_bytes(c.try_into().unwrap()).to_f32())
            .collect(),
        DType::BF16 => bytes
            .chunks_exact(2)
            .map(|c| half::bf16::from_ne_bytes(c.try_into().unwrap()).to_f32())
            .collect(),
        DType::I64 => bytes.chunks_exact(8).map(|c| i64::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::I32 => bytes.chunks_exact(4).map(|c| i32::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::I16 => bytes.chunks_exact(2).map(|c| i16::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::U64 => bytes.chunks_exact(8).map(|c| u64::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::U32 => bytes.chunks_exact(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::U16 => bytes.chunks_exact(2).map(|c| u16::from_ne_bytes(c.try_into().unwrap()) as f32).collect(),
        DType::I8 => bytes.iter().map(|&b| b as i8 as f32).collect(),
        DType::U8 | DType::Bool => bytes.iter().map(|&b| b as f32).collect(),
    }
}

fn read_safetensors(path: &Path) -> Result<HashMap<String, (Vec<usize>, Vec<f32>)>, String> {
    use safetensors::Dtype;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let file = safetensors::SafeTensors::deserialize(&bytes).map_err(|e| e.to_string())?;
    let mut all = HashMap::new();
    for (key, view) in file.tensors() {
        let data = view.data();
        let values = match view.dtype() {
            Dtype::F32 => data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
            Dtype::F16 => data
                .chunks_exact(2)
                .map(|c| half::f16::from_le_bytes(c.try_into().unwrap()).to_f32())
                .collect(),
            Dtype::BF16 => data
                .chunks_exact(2)
                .map(|c| half::bf16::from_le_bytes(c.try_into().unwrap()).to_f32())
                .collect(),
            Dtype::I64 => data.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap()) as f32).collect(),
            Dtype::I32 => data.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f32).collect(),
            other => return Err(format!("`{key}` has an unsupported element type {other:?}")),
        };
        all.insert(key, (view.shape().to_vec(), values));
    }
    Ok(all)
}
