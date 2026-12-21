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
        arch_helper::KvCache,
        base::{InferenceProgress, ModelBase, ModelMemoryRequirements, Quantization},
        qwen2_arch::Qwen2Config,
    },
};

pub struct Qwen0_5B;
pub struct Qwen1_5B;
pub struct Qwen3B;

fn convert_and_quantize_qwen(
    model_dir: &Path,
    weight_files: &[&str],
    quant: Quantization,
    device: &Device,
) -> color_eyre::Result<PathBuf> {
    let config_path = model_dir.join("config.json");
    let safetensors_paths: Vec<PathBuf> = weight_files
        .iter()
        .filter(|f| f.ends_with(".safetensors"))
        .map(|f| model_dir.join(f))
        .collect();
    let output_path = model_dir.join(quant.filename());
    let tmp_output_path = model_dir.join(format!("{}.tmp", quant.filename()));

    let cfg = Qwen2Config::from_file(&config_path)?;
    let mut model = cfg
        .init(&Device::flex())
        .load_safetensors_files(&safetensors_paths)?
        .to_device(device);

    if let Some(scheme) = quant.build_scheme(device) {
        println!("Quantizing model weights ({})...", quant);
        model = model.quantize_linear_weights(scheme);
    }

    println!("Saving Burnpack model to {}...", output_path.display());
    if let Err(err) = model.save_burnpack(&tmp_output_path) {
        drop(model);
        device.memory_cleanup();
        let _ = std::fs::remove_file(&tmp_output_path);
        return Err(err);
    }
    drop(model);
    device.memory_cleanup();
    std::fs::rename(&tmp_output_path, &output_path)?;

    Ok(output_path)
}

fn prepare_qwen_prompt(prompt: String) -> String {
    format!(include_str!("../../../../prompts/qwen.txt"), prompt)
}

fn run_qwen_batch(
    model_path: String,
    system_prompts: Vec<String>,
    labels: &[Option<&str>],
    on_progress: &mut dyn FnMut(InferenceProgress<'_>),
) -> color_eyre::Result<Vec<String>> {
    if system_prompts.is_empty() {
        return Ok(Vec::new());
    }

    let device = get_device()?;
    let model_bpk_path = PathBuf::from(&model_path);
    let model_dir = model_bpk_path
        .parent()
        .ok_or_else(|| eyre!("Invalid model path: {}", model_path))?;

    let config_path = model_dir.join("config.json");
    let tokenizer_path = model_dir.join("tokenizer.json");

    on_progress(InferenceProgress::LoadingModel);

    let cfg = Qwen2Config::from_file(&config_path)?;
    let model = cfg.init(&device).load_burnpack(&model_bpk_path)?;

    let tokenizer = Tokenizer::from_file(&tokenizer_path)
        .map_err(|e| eyre!("Error loading tokenizer from {}: {}", tokenizer_path.display(), e))?;

    let eos_tokens: Vec<u32> = ["<|im_end|>", "<|endoftext|>", "</s>"]
        .into_iter()
        .filter_map(|tok| tokenizer.token_to_id(tok))
        .collect();

    let total = system_prompts.len();
    let mut results = Vec::with_capacity(total);

    let run_result: color_eyre::Result<()> = (|| {
        for (idx, system_prompt) in system_prompts.into_iter().enumerate() {
            let label = labels.get(idx).copied().flatten();

            let encoded = tokenizer
                .encode(system_prompt, false)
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

            let mut cache = KvCache::new(cfg.num_hidden_layers);
            let prompt_i64: Vec<i64> = prompt_tokens.iter().map(|&t| t as i64).collect();
            let prompt_len = prompt_i64.len();

            on_progress(InferenceProgress::Generating {
                current: idx + 1,
                total,
                label,
                prompt_tokens: prompt_len,
                generated_tokens: 0,
            });

            let input =
                Tensor::<2, Int>::from_data(TensorData::new(prompt_i64, [1, prompt_len]), &device);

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
                on_progress(InferenceProgress::Generating {
                    current: idx + 1,
                    total,
                    label,
                    prompt_tokens: prompt_len,
                    generated_tokens: generated_tokens.len(),
                });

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

            results.push(first_line);
        }
        Ok(())
    })();

    on_progress(InferenceProgress::CleaningUp);
    drop(model);
    device.memory_cleanup();

    run_result?;
    Ok(results)
}

fn run_qwen(
    model_path: String,
    system_prompt: String,
    on_progress: &mut dyn FnMut(InferenceProgress<'_>),
) -> color_eyre::Result<String> {
    let mut results = run_qwen_batch(model_path, vec![system_prompt], &[None], on_progress)?;
    Ok(results.pop().unwrap_or_default())
}

impl ModelBase for Qwen0_5B {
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
        convert_and_quantize_qwen(model_dir, Self::required_download_files(), quant, device)
    }

    fn run(
        &self,
        model_path: String,
        prompt: String,
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<String> {
        run_qwen(model_path, self.prepare_prompt(prompt), on_progress)
    }

    fn run_batch(
        &self,
        model_path: String,
        prompts: Vec<String>,
        labels: &[Option<&str>],
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<Vec<String>> {
        let prepared = prompts
            .into_iter()
            .map(|p| self.prepare_prompt(p))
            .collect();
        run_qwen_batch(model_path, prepared, labels, on_progress)
    }

    fn prepare_prompt(&self, prompt: String) -> String {
        prepare_qwen_prompt(prompt)
    }
}

impl ModelBase for Qwen1_5B {
    fn repo_id() -> &'static str {
        "Qwen/Qwen2.5-1.5B-Instruct"
    }

    fn required_download_files() -> &'static [&'static str] {
        &["model.safetensors", "config.json", "tokenizer.json"]
    }

    fn memory_requirements() -> ModelMemoryRequirements {
        ModelMemoryRequirements {
            min_conversion_ram_mb: 4500,
            min_inference_q4_mb: 1200,
            min_inference_q8_mb: 2000,
            min_inference_unquantized_mb: 3500,
        }
    }

    fn convert_and_quantize(
        &self,
        model_dir: &Path,
        quant: Quantization,
        device: &Device,
    ) -> color_eyre::Result<PathBuf> {
        convert_and_quantize_qwen(model_dir, Self::required_download_files(), quant, device)
    }

    fn run(
        &self,
        model_path: String,
        prompt: String,
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<String> {
        run_qwen(model_path, self.prepare_prompt(prompt), on_progress)
    }

    fn run_batch(
        &self,
        model_path: String,
        prompts: Vec<String>,
        labels: &[Option<&str>],
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<Vec<String>> {
        let prepared = prompts
            .into_iter()
            .map(|p| self.prepare_prompt(p))
            .collect();
        run_qwen_batch(model_path, prepared, labels, on_progress)
    }

    fn prepare_prompt(&self, prompt: String) -> String {
        prepare_qwen_prompt(prompt)
    }
}

impl ModelBase for Qwen3B {
    fn repo_id() -> &'static str {
        "Qwen/Qwen2.5-3B-Instruct"
    }

    fn required_download_files() -> &'static [&'static str] {
        &[
            "model-00001-of-00002.safetensors",
            "model-00002-of-00002.safetensors",
            "config.json",
            "tokenizer.json",
        ]
    }

    fn memory_requirements() -> ModelMemoryRequirements {
        ModelMemoryRequirements {
            min_conversion_ram_mb: 8500,
            min_inference_q4_mb: 2200,
            min_inference_q8_mb: 3800,
            min_inference_unquantized_mb: 6800,
        }
    }

    fn convert_and_quantize(
        &self,
        model_dir: &Path,
        quant: Quantization,
        device: &Device,
    ) -> color_eyre::Result<PathBuf> {
        convert_and_quantize_qwen(model_dir, Self::required_download_files(), quant, device)
    }

    fn run(
        &self,
        model_path: String,
        prompt: String,
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<String> {
        run_qwen(model_path, self.prepare_prompt(prompt), on_progress)
    }

    fn run_batch(
        &self,
        model_path: String,
        prompts: Vec<String>,
        labels: &[Option<&str>],
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<Vec<String>> {
        let prepared = prompts
            .into_iter()
            .map(|p| self.prepare_prompt(p))
            .collect();
        run_qwen_batch(model_path, prepared, labels, on_progress)
    }

    fn prepare_prompt(&self, prompt: String) -> String {
        prepare_qwen_prompt(prompt)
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
