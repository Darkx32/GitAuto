use std::path::Path;

use burn::{
    module::{Module, ModuleMapper, Param},
    nn::{Embedding, EmbeddingConfig, Linear, LinearConfig, RmsNorm, RmsNormConfig},
    store::{BurnpackStore, ModuleSnapshot, PyTorchToBurnAdapter, SafetensorsStore},
    tensor::{
        DType, Device, Int, Tensor, TensorData,
        activation::{silu, softmax},
        quantization::{Calibration, QuantScheme, compute_q_params, compute_range},
    },
};
use color_eyre::eyre::eyre;
use serde::Deserialize;

fn default_max_position_embeddings() -> usize {
    32768
}

#[derive(Debug, Clone, Deserialize)]
pub struct Qwen2Config {
    pub vocab_size: usize,
    pub hidden_size: usize,
    pub intermediate_size: usize,
    pub num_hidden_layers: usize,
    pub num_attention_heads: usize,
    pub num_key_value_heads: usize,
    pub rms_norm_eps: f64,
    pub rope_theta: f64,
    #[serde(default)]
    pub tie_word_embeddings: bool,
    #[serde(default = "default_max_position_embeddings")]
    pub max_position_embeddings: usize,
}

impl Qwen2Config {
    pub fn from_file(path: &Path) -> color_eyre::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&content)?;
        Ok(cfg)
    }

    pub fn head_dim(&self) -> usize {
        self.hidden_size / self.num_attention_heads
    }

    pub fn init(&self, device: &Device) -> Qwen2ForCausalLM {
        let model = Qwen2Model {
            embed_tokens: EmbeddingConfig::new(self.vocab_size, self.hidden_size).init(device),
            layers: (0..self.num_hidden_layers)
                .map(|_| Qwen2DecoderLayer::new(self, device))
                .collect(),
            norm: RmsNormConfig::new(self.hidden_size)
                .with_epsilon(self.rms_norm_eps)
                .init(device),
        };

        let lm_head = if self.tie_word_embeddings {
            None
        } else {
            Some(
                LinearConfig::new(self.hidden_size, self.vocab_size)
                    .with_bias(false)
                    .init(device),
            )
        };

        Qwen2ForCausalLM { model, lm_head }
    }
}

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

#[derive(Module, Debug)]
pub struct Qwen2Attention {
    pub q_proj: Linear,
    pub k_proj: Linear,
    pub v_proj: Linear,
    pub o_proj: Linear,
    pub num_heads: usize,
    pub num_kv_heads: usize,
    pub head_dim: usize,
    pub rope_theta: f64,
}

impl Qwen2Attention {
    fn new(cfg: &Qwen2Config, device: &Device) -> Self {
        let head_dim = cfg.head_dim();
        let q_dim = cfg.num_attention_heads * head_dim;
        let kv_dim = cfg.num_key_value_heads * head_dim;

        Self {
            q_proj: LinearConfig::new(cfg.hidden_size, q_dim)
                .with_bias(true)
                .init(device),
            k_proj: LinearConfig::new(cfg.hidden_size, kv_dim)
                .with_bias(true)
                .init(device),
            v_proj: LinearConfig::new(cfg.hidden_size, kv_dim)
                .with_bias(true)
                .init(device),
            o_proj: LinearConfig::new(q_dim, cfg.hidden_size)
                .with_bias(false)
                .init(device),
            num_heads: cfg.num_attention_heads,
            num_kv_heads: cfg.num_key_value_heads,
            head_dim,
            rope_theta: cfg.rope_theta,
        }
    }

    fn forward(
        &self,
        x: Tensor<3>,
        start_pos: usize,
        layer_idx: usize,
        cache: &mut KvCache,
    ) -> Tensor<3> {
        let [batch, seq_len, _] = x.dims();
        let device = x.device();

        let q = linear_forward(&self.q_proj, x.clone())
            .reshape([batch, seq_len, self.num_heads, self.head_dim])
            .swap_dims(1, 2);
        let k = linear_forward(&self.k_proj, x.clone())
            .reshape([batch, seq_len, self.num_kv_heads, self.head_dim])
            .swap_dims(1, 2);
        let v = linear_forward(&self.v_proj, x)
            .reshape([batch, seq_len, self.num_kv_heads, self.head_dim])
            .swap_dims(1, 2);

        let (cos, sin) = rope_cos_sin(seq_len, self.head_dim, start_pos, self.rope_theta, &device);
        let q = apply_rope(q, cos.clone(), sin.clone());
        let k = apply_rope(k, cos, sin);

        let (k, v) = cache.append(layer_idx, k, v);
        let total_seq = k.dims()[2];

        let k = repeat_kv(k, self.num_heads, self.num_kv_heads);
        let v = repeat_kv(v, self.num_heads, self.num_kv_heads);

        let scale = 1.0 / (self.head_dim as f32).sqrt();
        let mut scores = q.matmul(k.transpose()) * scale;

        if seq_len > 1 {
            let mask = causal_mask(seq_len, total_seq, start_pos, &device);
            scores = scores + mask;
        }

        let attn = softmax(scores, 3);
        let out = attn
            .matmul(v)
            .swap_dims(1, 2)
            .reshape([batch, seq_len, self.num_heads * self.head_dim]);

        linear_forward(&self.o_proj, out)
    }
}

#[derive(Module, Debug)]
pub struct Qwen2Mlp {
    pub gate_proj: Linear,
    pub up_proj: Linear,
    pub down_proj: Linear,
}

impl Qwen2Mlp {
    fn new(cfg: &Qwen2Config, device: &Device) -> Self {
        Self {
            gate_proj: LinearConfig::new(cfg.hidden_size, cfg.intermediate_size)
                .with_bias(false)
                .init(device),
            up_proj: LinearConfig::new(cfg.hidden_size, cfg.intermediate_size)
                .with_bias(false)
                .init(device),
            down_proj: LinearConfig::new(cfg.intermediate_size, cfg.hidden_size)
                .with_bias(false)
                .init(device),
        }
    }

    fn forward(&self, x: Tensor<3>) -> Tensor<3> {
        let gate = silu(linear_forward(&self.gate_proj, x.clone()));
        let up = linear_forward(&self.up_proj, x);
        linear_forward(&self.down_proj, gate * up)
    }
}

#[derive(Module, Debug)]
pub struct Qwen2DecoderLayer {
    pub input_layernorm: RmsNorm,
    pub self_attn: Qwen2Attention,
    pub post_attention_layernorm: RmsNorm,
    pub mlp: Qwen2Mlp,
}

impl Qwen2DecoderLayer {
    fn new(cfg: &Qwen2Config, device: &Device) -> Self {
        Self {
            input_layernorm: RmsNormConfig::new(cfg.hidden_size)
                .with_epsilon(cfg.rms_norm_eps)
                .init(device),
            self_attn: Qwen2Attention::new(cfg, device),
            post_attention_layernorm: RmsNormConfig::new(cfg.hidden_size)
                .with_epsilon(cfg.rms_norm_eps)
                .init(device),
            mlp: Qwen2Mlp::new(cfg, device),
        }
    }

    fn forward(
        &self,
        x: Tensor<3>,
        start_pos: usize,
        layer_idx: usize,
        cache: &mut KvCache,
    ) -> Tensor<3> {
        let residual = x.clone();
        let normed = self.input_layernorm.forward(x);
        let attn_out = self.self_attn.forward(normed, start_pos, layer_idx, cache);
        let h = residual + attn_out;

        let residual = h.clone();
        let normed = self.post_attention_layernorm.forward(h);
        let mlp_out = self.mlp.forward(normed);
        residual + mlp_out
    }
}

#[derive(Module, Debug)]
pub struct Qwen2Model {
    pub embed_tokens: Embedding,
    pub layers: Vec<Qwen2DecoderLayer>,
    pub norm: RmsNorm,
}

#[derive(Module, Debug)]
pub struct Qwen2ForCausalLM {
    pub model: Qwen2Model,
    pub lm_head: Option<Linear>,
}

impl Qwen2ForCausalLM {
    pub fn forward_last_logits(
        &self,
        input_ids: Tensor<2, Int>,
        cache: &mut KvCache,
    ) -> Tensor<2> {
        let start_pos = cache.seq_len();
        let mut hidden = self.model.embed_tokens.forward(input_ids);
        let [batch, seq_len, hidden_size] = hidden.dims();

        for (layer_idx, layer) in self.model.layers.iter().enumerate() {
            hidden = layer.forward(hidden, start_pos, layer_idx, cache);
        }

        let hidden = self.model.norm.forward(hidden);
        let last_hidden = hidden
            .slice([0..batch, (seq_len - 1)..seq_len, 0..hidden_size])
            .reshape([batch, hidden_size]);

        match &self.lm_head {
            Some(head) => linear_forward(head, last_hidden),
            None => {
                let weight_t = self.model.embed_tokens.weight.val().transpose();
                last_hidden.matmul(weight_t)
            }
        }
    }

    pub fn load_safetensors(mut self, path: &Path) -> color_eyre::Result<Self> {
        let mut store = SafetensorsStore::from_file(path)
            .with_from_adapter(PyTorchToBurnAdapter)
            .validate(true);

        let result = self
            .load_from(&mut store)
            .map_err(|e| eyre!("Failed to load safetensors from {}: {:?}", path.display(), e))?;

        if !result.errors.is_empty() {
            return Err(eyre!(
                "Errors loading safetensors from {}: {:?}",
                path.display(),
                result.errors
            ));
        }

        let mut caster = FloatCastMapper { target: DType::F32 };
        Ok(self.map(&mut caster))
    }

    pub fn quantize_linear_weights(self, scheme: QuantScheme) -> Self {
        let mut mapper = LinearWeightQuantizer {
            path: Vec::new(),
            scheme,
        };
        self.map(&mut mapper)
    }

    pub fn save_burnpack(&self, path: &Path) -> color_eyre::Result<()> {
        let mut store = BurnpackStore::from_file(path)
            .auto_extension(false)
            .overwrite(true);
        self.save_into(&mut store)
            .map_err(|e| eyre!("Failed to save burnpack to {}: {:?}", path.display(), e))?;
        Ok(())
    }

    pub fn load_burnpack(mut self, path: &Path) -> color_eyre::Result<Self> {
        let mut store = BurnpackStore::from_file(path)
            .auto_extension(false)
            .validate(true);
        let result = self
            .load_from(&mut store)
            .map_err(|e| eyre!("Failed to load burnpack from {}: {:?}", path.display(), e))?;

        if !result.errors.is_empty() {
            return Err(eyre!(
                "Errors loading burnpack from {}: {:?}",
                path.display(),
                result.errors
            ));
        }

        Ok(self)
    }
}

struct FloatCastMapper {
    target: DType,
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

struct LinearWeightQuantizer {
    path: Vec<String>,
    scheme: QuantScheme,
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

fn linear_forward<const D: usize>(layer: &Linear, input: Tensor<D>) -> Tensor<D> {
    let weight = layer.weight.val();
    let weight = if matches!(weight.dtype(), DType::QFloat(_)) {
        weight.dequantize()
    } else {
        weight
    };
    let bias = layer.bias.as_ref().map(|b| b.val());
    burn::tensor::module::linear(input, weight, bias)
}

fn rope_cos_sin(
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

fn apply_rope(x: Tensor<4>, cos: Tensor<4>, sin: Tensor<4>) -> Tensor<4> {
    let [batch, heads, seq_len, head_dim] = x.dims();
    let half = head_dim / 2;
    let x1 = x.clone().slice([0..batch, 0..heads, 0..seq_len, 0..half]);
    let x2 = x.clone().slice([0..batch, 0..heads, 0..seq_len, half..head_dim]);
    let rotated = Tensor::cat(vec![-x2, x1], 3);
    x * cos + rotated * sin
}

fn repeat_kv(x: Tensor<4>, num_heads: usize, num_kv_heads: usize) -> Tensor<4> {
    let groups = num_heads / num_kv_heads;
    if groups == 1 {
        return x;
    }
    let [batch, _, seq_len, head_dim] = x.dims();
    x.unsqueeze_dim::<5>(2)
        .expand([batch, num_kv_heads, groups, seq_len, head_dim])
        .reshape([batch, num_heads, seq_len, head_dim])
}

fn causal_mask(seq_len: usize, total_seq: usize, start_pos: usize, device: &Device) -> Tensor<4> {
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
