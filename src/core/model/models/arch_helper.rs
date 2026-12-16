use burn::{
    module::{ModuleMapper, Param},
    nn::Linear,
    tensor::{
        DType, Device, Tensor, TensorData,
        quantization::{Calibration, QuantScheme, compute_q_params, compute_range},
    },
};

#[derive(Debug, Clone)]
pub struct KvCache {
    layers: Vec<Option<(Tensor<4>, Tensor<4>)>>,
}

impl KvCache {
    pub fn new(num_layers: usize) -> Self {
        Self {
            layers: vec![None; num_layers],
        }
    }

    pub fn seq_len(&self) -> usize {
        self.layers
            .first()
            .and_then(|l| l.as_ref())
            .map(|(k, _)| k.dims()[2])
            .unwrap_or(0)
    }

    pub fn append(&mut self, layer_idx: usize, k: Tensor<4>, v: Tensor<4>) -> (Tensor<4>, Tensor<4>) {
        let (next_k, next_v) = match self.layers[layer_idx].take() {
            Some((prev_k, prev_v)) => (
                Tensor::cat(vec![prev_k, k], 2),
                Tensor::cat(vec![prev_v, v], 2),
            ),
            None => (k, v),
        };
        self.layers[layer_idx] = Some((next_k.clone(), next_v.clone()));
        (next_k, next_v)
    }
}

pub struct FloatCastMapper {
    pub target: DType,
}

impl ModuleMapper for FloatCastMapper {
    fn map_float<const D: usize>(&mut self, param: Param<Tensor<D>>) -> Param<Tensor<D>> {
        param.map(|tensor| {
            let dtype = tensor.dtype();
            if dtype != self.target && !matches!(dtype, DType::QFloat(_)) {
                tensor.cast(self.target)
            } else {
                tensor
            }
        })
    }
}

pub struct LinearWeightQuantizer {
    path: Vec<String>,
    scheme: QuantScheme,
}

impl LinearWeightQuantizer {
    pub fn new(scheme: QuantScheme) -> Self {
        Self {
            path: Vec::new(),
            scheme,
        }
    }
}

impl ModuleMapper for LinearWeightQuantizer {
    fn enter_module(&mut self, name: &str, _container_type: &str) {
        self.path.push(name.to_string());
    }

    fn exit_module(&mut self, _name: &str, _container_type: &str) {
        self.path.pop();
    }

    fn map_float<const D: usize>(&mut self, param: Param<Tensor<D>>) -> Param<Tensor<D>> {
        let is_embedding = self.path.iter().any(|p| p == "embed_tokens");
        if D == 2 && !is_embedding {
            let block_cols = self
                .scheme
                .block_size()
                .and_then(|b| b.as_slice().last().copied())
                .unwrap_or(1) as usize;
            return param.map(|tensor| {
                if tensor.dims()[D - 1] % block_cols != 0 {
                    return tensor;
                }
                let range = compute_range(&self.scheme, &tensor, &Calibration::MinMax);
                let qparams = compute_q_params(&self.scheme, range);
                tensor.quantize(&self.scheme, qparams)
            });
        }

        param
    }
}

// Dequantization of weight and use it on forward
pub fn linear_forward<const D: usize>(layer: &Linear, input: Tensor<D>) -> Tensor<D> {
    let weight = layer.weight.val();
    let weight = if matches!(weight.dtype(), DType::QFloat(_)) {
        weight.dequantize()
    } else {
        weight
    };
    let bias = layer.bias.as_ref().map(|b| b.val());
    burn::tensor::module::linear(input, weight, bias)
}

// Generate Cosseno and seno for apply on RoPE
pub fn rope_cos_sin(
    seq_len: usize,
    head_dim: usize,
    start_pos: usize,
    rope_theta: f64,
    device: &Device,
) -> (Tensor<4>, Tensor<4>) {
    let half = head_dim / 2;
    let inv_freq: Vec<f64> = (0..half)
        .map(|i| 1.0 / rope_theta.powf((2 * i) as f64 / head_dim as f64))
        .collect();

    let mut cos_vals = Vec::with_capacity(seq_len * head_dim);
    let mut sin_vals = Vec::with_capacity(seq_len * head_dim);

    for pos in start_pos..(start_pos + seq_len) {
        for &freq in &inv_freq {
            let angle = (pos as f64) * freq;
            cos_vals.push(angle.cos() as f32);
            sin_vals.push(angle.sin() as f32);
        }
        for &freq in &inv_freq {
            let angle = (pos as f64) * freq;
            cos_vals.push(angle.cos() as f32);
            sin_vals.push(angle.sin() as f32);
        }
    }

    let cos = Tensor::from_data(TensorData::new(cos_vals, [1, 1, seq_len, head_dim]), device);
    let sin = Tensor::from_data(TensorData::new(sin_vals, [1, 1, seq_len, head_dim]), device);
    (cos, sin)
}

// Apply Cos and Sin in RoPE algorithm to better longer contexts
pub fn apply_rope(x: Tensor<4>, cos: &Tensor<4>, sin: &Tensor<4>) -> Tensor<4> {
    let [batch, heads, seq_len, head_dim] = x.dims();
    let half = head_dim / 2;
    let x1 = x.clone().slice([0..batch, 0..heads, 0..seq_len, 0..half]);
    let x2 = x.clone().slice([0..batch, 0..heads, 0..seq_len, half..head_dim]);
    let rotated = Tensor::cat(vec![-x2, x1], 3);
    x * cos.clone() + rotated * sin.clone()
}

// GQA Algorithm to reduce memory usage
pub fn repeat_kv(x: Tensor<4>, num_heads: usize, num_kv_heads: usize) -> Tensor<4> {
    let groups = num_heads / num_kv_heads;
    if groups == 1 {
        return x;
    }
    let [batch, _, seq_len, head_dim] = x.dims();
    x.unsqueeze_dim::<5>(2)
        .expand([batch, num_kv_heads, groups, seq_len, head_dim])
        .reshape([batch, num_heads, seq_len, head_dim])
}

// Prevents the KvCache from running with previous weight in this model
pub fn causal_mask(seq_len: usize, total_seq: usize, start_pos: usize, device: &Device) -> Tensor<4> {
    let mut mask = vec![0.0f32; seq_len * total_seq];
    for i in 0..seq_len {
        let query_pos = start_pos + i;
        for j in 0..total_seq {
            if j > query_pos {
                mask[i * total_seq + j] = -1e9f32;
            }
        }
    }
    Tensor::from_data(TensorData::new(mask, [1, 1, seq_len, total_seq]), device)
}
