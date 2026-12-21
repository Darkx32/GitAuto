use std::path::{Path, PathBuf};

use burn::tensor::Device;
use color_eyre::eyre::eyre;
use hf_hub::{Cache, Repo, api::sync::ApiBuilder};
use inquire::Confirm;
use owo_colors::OwoColorize;

use crate::core::{
    config::{self, get_configuration},
    git,
    model::{
        helper::{
            available_system_ram_mb, choose_quantization_device, create_folder_it_not_exists,
            get_model_metadata, warn_if_low_inference_memory,
        },
        models::{
            base::{InferenceProgress, ModelBase, Models},
            qwen::{Qwen0_5B, Qwen1_5B, Qwen3B},
        },
    },
};

fn instantiate_model(model: Models) -> Box<dyn ModelBase> {
    match model {
        Models::Qwen0_5B => Box::new(Qwen0_5B),
        Models::Qwen1_5B => Box::new(Qwen1_5B),
        Models::Qwen3B => Box::new(Qwen3B),
    }
}

pub enum ModelStatus {
    Installed(String),
    DownloadedNeedsQuantization(PathBuf),
    NotInstalled,
}

pub fn quantize_downloaded_model(model_dir: &Path) -> color_eyre::Result<PathBuf> {
    let config = config::get_configuration()?;
    let parsed_model: Models = config
        .model_name
        .parse()
        .map_err(|_| eyre!("Unsupported model in configuration: {}", config.model_name))?;
    let meta = get_model_metadata(parsed_model);
    let model = instantiate_model(parsed_model);
    let device = choose_quantization_device(meta.memory_requirements)?;

    let bpk_path = match model.convert_and_quantize(model_dir, config.quantization, &device) {
        Ok(path) => path,
        Err(gpu_err) => {
            let avail_ram = available_system_ram_mb()?;
            let min_ram = meta.memory_requirements.min_conversion_ram_mb;
            println!(
                "{}",
                format!("Conversion failed on selected device: {}", gpu_err).yellow()
            );

            if avail_ram < min_ram {
                return Err(eyre!(
                    "Conversion failed ({}) and available CPU RAM ({} MB) is below required {} MB.",
                    gpu_err,
                    avail_ram,
                    min_ram
                ));
            }

            let retry_cpu = Confirm::new(&format!(
                "Retry conversion & quantization on CPU instead? ({} MB RAM available; warning: this will be slower)",
                avail_ram
            ))
            .with_default(true)
            .prompt()?;

            if !retry_cpu {
                return Err(gpu_err);
            }

            println!(
                "{}",
                "Quantizing on CPU (Flex). This may take a little longer...".yellow()
            );
            model.convert_and_quantize(model_dir, config.quantization, &Device::flex())?
        }
    };

    println!("Model is installed on: {}", bpk_path.display().green());

    Ok(bpk_path)
}

pub fn has_original_weights(model_dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(model_dir) else {
        return false;
    };

    entries.flatten().any(|entry| {
        entry
            .path()
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext == "safetensors")
            .unwrap_or(false)
    })
}

pub fn remove_original_weights(model_dir: &Path) -> color_eyre::Result<bool> {
    let entries = std::fs::read_dir(model_dir)?;
    let mut removed_any = false;

    for entry in entries {
        let path = entry?.path();
        let is_safetensors = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext == "safetensors")
            .unwrap_or(false);

        if !is_safetensors {
            continue;
        }

        let blob_target = std::fs::canonicalize(&path).ok();
        std::fs::remove_file(&path)?;
        removed_any = true;

        if let Some(target) = blob_target {
            if target != path && target.is_file() {
                std::fs::remove_file(&target)?;
            }
        }
    }

    Ok(removed_any)
}

pub fn remove_quantized_weights(model_dir: &Path, filename: &str) -> color_eyre::Result<bool> {
    let target = model_dir.join(filename);
    if !target.is_file() {
        return Ok(false);
    }

    std::fs::remove_file(&target)?;
    Ok(true)
}

pub fn download_model() -> color_eyre::Result<PathBuf> {
    let config = config::get_configuration()?;
    let path_buf = PathBuf::from(&config.model_folder);

    create_folder_it_not_exists(&path_buf)?;

    let parsed_model: Models = config
        .model_name
        .parse()
        .map_err(|_| eyre!("Unsupported model in configuration: {}", config.model_name))?;
    let meta = get_model_metadata(parsed_model);

    let api = ApiBuilder::new().with_cache_dir(path_buf).build()?;
    let repo = api.model(meta.repo_id.to_string());

    println!("Downloading model: {}", meta.repo_id.bold());

    let mut config_path: Option<PathBuf> = None;
    for filename in meta.required_files {
        println!("Fetching {}...", filename);
        let downloaded = repo
            .get(filename)
            .map_err(|e| eyre!("Failed to download {}: {}", filename, e))?;
        if *filename == "config.json" {
            config_path = Some(downloaded);
        }
    }

    let model_dir = config_path
        .as_ref()
        .and_then(|p| p.parent())
        .ok_or_else(|| eyre!("Could not determine downloaded model directory"))?
        .to_path_buf();

    quantize_downloaded_model(&model_dir)
}

pub fn run(
    filter: Option<&[String]>,
    on_progress: &mut dyn FnMut(InferenceProgress<'_>),
) -> color_eyre::Result<String> {
    let (is_installed, model_path) = model_is_installed()?;
    if !is_installed {
        return Err(eyre!("{}", "Model not found.".red()));
    }

    let config = get_configuration()?;
    let diff = git::controller::get_all_lines_changed(filter)?;

    if diff.is_empty() {
        return Ok("chore: no changes".into());
    }

    let prompt = git::controller::prepare_diff(&diff, None);

    let parsed_model: Models = config
        .model_name
        .parse()
        .map_err(|_| eyre!("Unsupported model in configuration: {}", config.model_name))?;
    let meta = get_model_metadata(parsed_model);
    warn_if_low_inference_memory(meta.memory_requirements, config.quantization)?;

    let model = instantiate_model(parsed_model);
    let output = model.run(model_path, prompt, on_progress)?;

    Ok(output)
}

pub fn run_batch(
    groups: &[git::controller::CommitGroup],
    on_progress: &mut dyn FnMut(InferenceProgress<'_>),
) -> color_eyre::Result<Vec<String>> {
    let (is_installed, model_path) = model_is_installed()?;
    if !is_installed {
        return Err(eyre!("{}", "Model not found.".red()));
    }

    let config = get_configuration()?;
    let parsed_model: Models = config
        .model_name
        .parse()
        .map_err(|_| eyre!("Unsupported model in configuration: {}", config.model_name))?;
    let meta = get_model_metadata(parsed_model);
    warn_if_low_inference_memory(meta.memory_requirements, config.quantization)?;

    let mut active_indices = Vec::new();
    let mut prompts = Vec::new();
    let mut labels = Vec::new();
    let mut outputs = vec![String::from("chore: no changes"); groups.len()];

    for (idx, group) in groups.iter().enumerate() {
        let diff = git::controller::get_all_lines_changed(Some(&group.files))?;
        if !diff.is_empty() {
            active_indices.push(idx);
            labels.push(Some(group.label.as_str()));
            prompts.push(git::controller::prepare_diff(&diff, Some(&group.label)));
        }
    }

    if !prompts.is_empty() {
        let model = instantiate_model(parsed_model);
        let generated = model.run_batch(model_path, prompts, &labels, on_progress)?;
        for (idx, msg) in active_indices.into_iter().zip(generated) {
            outputs[idx] = msg;
        }
    }

    Ok(outputs)
}

pub fn delete_model(start: String, target: String) -> color_eyre::Result<()> {
    let start_buf = PathBuf::from(&start);
    let mut current = Some(start_buf.as_path());
    let hf_dir_name = format!("models--{}", target.replace('/', "--"));
    let resolved_hf_dir_name = target
        .parse::<Models>()
        .ok()
        .map(|m| format!("models--{}", get_model_metadata(m).repo_id.replace('/', "--")));

    let mut deleted = false;
    while let Some(path) = current {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let matches_resolved = resolved_hf_dir_name
                .as_deref()
                .map(|r| name == r)
                .unwrap_or(false);
            if name == target.as_str() || name == hf_dir_name.as_str() || matches_resolved {
                if path.is_dir() {
                    std::fs::remove_dir_all(path)?;
                    deleted = true;
                }
                break;
            }
        }

        current = path.parent();
    }

    if !deleted && start_buf.is_file() {
        std::fs::remove_file(&start_buf)?;
    }

    Ok(())
}

pub fn clear_model_folder() -> color_eyre::Result<()> {
    let config = config::get_configuration()?;

    std::fs::remove_dir_all(&config.model_folder)?;
    std::fs::create_dir(&config.model_folder)?;

    Ok(())
}

pub fn get_model_status() -> color_eyre::Result<ModelStatus> {
    let config = config::get_configuration()?;
    let path_buf = PathBuf::from(config.model_folder);

    let parsed_model: Models = config
        .model_name
        .parse()
        .map_err(|_| eyre!("Unsupported model in configuration: {}", config.model_name))?;
    let meta = get_model_metadata(parsed_model);

    let cache = Cache::new(path_buf);
    let repo = Repo::model(meta.repo_id.to_string());
    let cache_repo = cache.repo(repo);

    let Some(config_path) = cache_repo.get("config.json") else {
        return Ok(ModelStatus::NotInstalled);
    };

    let Some(model_dir) = config_path.parent() else {
        return Ok(ModelStatus::NotInstalled);
    };

    if !model_dir.join("tokenizer.json").is_file() {
        return Ok(ModelStatus::NotInstalled);
    }

    let candidate = model_dir.join(config.quantization.filename());
    if candidate.is_file() {
        return Ok(ModelStatus::Installed(candidate.display().to_string()));
    }

    let all_weights_present = meta
        .required_files
        .iter()
        .filter(|f| f.ends_with(".safetensors"))
        .all(|f| model_dir.join(f).is_file());

    if all_weights_present {
        return Ok(ModelStatus::DownloadedNeedsQuantization(
            model_dir.to_path_buf(),
        ));
    }

    Ok(ModelStatus::NotInstalled)
}

pub fn model_is_installed() -> color_eyre::Result<(bool, String)> {
    match get_model_status()? {
        ModelStatus::Installed(path) => Ok((true, path)),
        ModelStatus::DownloadedNeedsQuantization(_) | ModelStatus::NotInstalled => {
            Ok((false, String::new()))
        }
    }
}
