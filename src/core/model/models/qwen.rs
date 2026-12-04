use std::path::{Path, PathBuf};

use burn::{
    module::Module,
    tensor::{Device, Int, Tensor, TensorData},
};
use color_eyre::eyre::eyre;
use tokenizers::Tokenizer;

use crate::core::model::{
    helper::get_device,
    models::{
        base::{ModelBase, ModelMemoryRequirements, Quantization},
        qwen2_arch::{KvCache, Qwen2Config},
    },
};

pub struct QwenModel;

impl ModelBase for QwenModel {
    fn repo_id() -> &'static str {
        "Qwen/Qwen2.5-0.5B-Instruct"
    }

    fn required_download_files() -> &'static [&'static str] {
        &["model.safetensors", "config.json", "tokenizer.json"]
    }

    fn memory_requirements() -> ModelMemoryRequirements {
        ModelMemoryRequirements {
            min_conversion_ram_mb: 2048,
            min_inference_q4_mb: 450,
            min_inference_q8_mb: 700,
            min_inference_unquantized_mb: 1200,
        }
    }

    fn convert_and_quantize(
        &self,
        model_dir: &Path,
        quant: Quantization,
        device: &Device,
    ) -> color_eyre::Result<PathBuf> {
        let config_path = model_dir.join("config.json");
        let safetensors_path = model_dir.join("model.safetensors");
        let output_path = model_dir.join(quant.filename());
        let tmp_output_path = model_dir.join(format!("{}.tmp", quant.filename()));

        let cfg = Qwen2Config::from_file(&config_path)?;
        let mut model = cfg
            .init(&Device::flex())
            .load_safetensors(&safetensors_path)?
            .to_device(device);

        if let Some(scheme) = quant.build_scheme(device) {
            println!("Quantizing model weights ({})...", quant);
            model = model.quantize_linear_weights(scheme);
        }

        println!("Saving Burnpack model to {}...", output_path.display());
        if let Err(err) = model.save_burnpack(&tmp_output_path) {
            let _ = std::fs::remove_file(&tmp_output_path);
            return Err(err);
        }
        std::fs::rename(&tmp_output_path, &output_path)?;

        if safetensors_path.is_file() {
            std::fs::remove_file(&safetensors_path)?;
        }

        Ok(output_path)
    }

    fn run(&self, model_path: String, prompt: String) -> color_eyre::Result<String> {
        let device = get_device()?;
        let model_bpk_path = PathBuf::from(&model_path);
        let model_dir = model_bpk_path
            .parent()
            .ok_or_else(|| eyre!("Invalid model path: {}", model_path))?;

        let config_path = model_dir.join("config.json");
        let tokenizer_path = model_dir.join("tokenizer.json");

        let cfg = Qwen2Config::from_file(&config_path)?;
        let model = cfg.init(&device).load_burnpack(&model_bpk_path)?;

        let tokenizer = Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| eyre!("Error loading tokenizer from {}: {}", tokenizer_path.display(), e))?;

        let system = self.prepare_prompt(prompt);
        let encoded = tokenizer
            .encode(system, true)
            .map_err(|e| eyre!("Error encoding prompt: {}", e))?;
        let prompt_tokens: Vec<u32> = encoded.get_ids().to_vec();

        if prompt_tokens.is_empty() {
            return Err(eyre!("Encoded prompt produced zero tokens"));
        }
        if prompt_tokens.len() > cfg.max_position_embeddings {
            return Err(eyre!(
                "Prompt token count ({}) exceeds model max_position_embeddings ({})",
                prompt_tokens.len(),
                cfg.max_position_embeddings
            ));
        }

        let eos_tokens: Vec<u32> = ["<|im_end|>", "<|endoftext|>", "</s>"]
            .into_iter()
            .filter_map(|tok| tokenizer.token_to_id(tok))
            .collect();

        let mut cache = KvCache::new(cfg.num_hidden_layers);
        let prompt_i64: Vec<i64> = prompt_tokens.iter().map(|&t| t as i64).collect();
        let prompt_len = prompt_i64.len();
        let input = Tensor::<2, Int>::from_data(TensorData::new(prompt_i64, [1, prompt_len]), &device);

        let logits_tensor = model.forward_last_logits(input, &mut cache);
        let mut logits: Vec<f32> = logits_tensor
            .to_data()
            .try_to_vec()
            .map_err(|e| eyre!("Error reading logits: {:?}", e))?;

        let mut next_token = sample_greedy(&logits);
        let mut generated_tokens = Vec::<u32>::new();

        for _ in 0..32 {
            if eos_tokens.contains(&next_token) {
                break;
            }

            let piece = tokenizer.decode(&[next_token], false).unwrap_or_default();
            if piece.contains('\n') && !generated_tokens.is_empty() {
                if !piece.trim().is_empty() {
                    generated_tokens.push(next_token);
                }
                break;
            }

            generated_tokens.push(next_token);

            let step_input = Tensor::<2, Int>::from_data(
                TensorData::new(vec![next_token as i64], [1, 1]),
                &device,
            );
            logits = model
                .forward_last_logits(step_input, &mut cache)
                .to_data()
                .try_to_vec()
                .map_err(|e| eyre!("Error reading step logits: {:?}", e))?;

            apply_repeat_penalty(&mut logits, 1.1, &generated_tokens);
            next_token = sample_greedy(&logits);
        }

        let output = tokenizer
            .decode(&generated_tokens, false)
            .map_err(|e| eyre!("Error decoding output tokens: {}", e))?;

        let first_line = output
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim()
            .to_string();

        Ok(first_line)
    }

    fn prepare_prompt(&self, prompt: String) -> String {
        format!(include_str!("../../../../prompts/qwen.txt"), prompt)
    }
}

pub(crate) fn apply_repeat_penalty(logits: &mut [f32], penalty: f32, tokens: &[u32]) {
    if (penalty - 1.0).abs() < f32::EPSILON {
        return;
    }

    for &token in tokens {
        if let Some(logit) = logits.get_mut(token as usize) {
            if *logit >= 0.0 {
                *logit /= penalty;
            } else {
                *logit *= penalty;
            }
        }
    }
}

pub(crate) fn sample_greedy(logits: &[f32]) -> u32 {
    logits
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(idx, _)| idx as u32)
        .unwrap_or(0)
}
