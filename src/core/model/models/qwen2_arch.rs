use std::path::{Path, PathBuf};

use burn::{
    module::Module,
    nn::{Embedding, EmbeddingConfig, Linear, LinearConfig, RmsNorm, RmsNormConfig},
    store::{BurnpackStore, ModuleSnapshot, PyTorchToBurnAdapter, SafetensorsStore},
    tensor::{
        DType, Device, Int, Tensor,
        activation::{silu, softmax},
        quantization::QuantScheme,
    },
};
use color_eyre::eyre::eyre;
use serde::Deserialize;

use super::arch_helper::{
    FloatCastMapper, KvCache, LinearWeightQuantizer, apply_rope, causal_mask, linear_forward,
    repeat_kv, rope_cos_sin,
};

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
        cos: &Tensor<4>,
        sin: &Tensor<4>,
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

        let q = apply_rope(q, cos, sin);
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
        cos: &Tensor<4>,
        sin: &Tensor<4>,
        start_pos: usize,
        layer_idx: usize,
        cache: &mut KvCache,
    ) -> Tensor<3> {
        let residual = x.clone();
        let normed = self.input_layernorm.forward(x);
        let attn_out = self
            .self_attn
            .forward(normed, cos, sin, start_pos, layer_idx, cache);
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

        if let Some(first_layer) = self.model.layers.first() {
            let device = hidden.device();
            let (cos, sin) = rope_cos_sin(
                seq_len,
                first_layer.self_attn.head_dim,
                start_pos,
                first_layer.self_attn.rope_theta,
                &device,
            );

            for (layer_idx, layer) in self.model.layers.iter().enumerate() {
                hidden = layer.forward(hidden, &cos, &sin, start_pos, layer_idx, cache);
            }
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

    pub fn load_safetensors_files(mut self, paths: &[PathBuf]) -> color_eyre::Result<Self> {
        let is_sharded = paths.len() > 1;

        for path in paths {
            let mut store = SafetensorsStore::from_file(path)
                .with_from_adapter(PyTorchToBurnAdapter)
                .validate(!is_sharded)
                .allow_partial(is_sharded);

            let result = self.load_from(&mut store).map_err(|e| {
                eyre!(
                    "Failed to load safetensors from {}: {:?}",
                    path.display(),
                    e
                )
            })?;

            if !result.errors.is_empty() {
                return Err(eyre!(
                    "Errors loading safetensors from {}: {:?}",
                    path.display(),
                    result.errors
                ));
            }
        }

        let mut caster = FloatCastMapper { target: DType::F32 };
        Ok(self.map(&mut caster))
    }

    pub fn quantize_linear_weights(self, scheme: QuantScheme) -> Self {
        let mut mapper = LinearWeightQuantizer::new(scheme);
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
