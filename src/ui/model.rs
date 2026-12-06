use std::path::Path;

use crate::core::model::controller::{
    self, ModelStatus, clear_model_folder, get_model_status, quantize_downloaded_model,
    remove_original_weights,
};
use inquire::Confirm;
use owo_colors::OwoColorize;

pub fn prompt_cleanup_original_weights(bpk_path: &Path) -> color_eyre::Result<()> {
    let Some(model_dir) = bpk_path.parent() else {
        return Ok(());
    };

    if !model_dir.join("model.safetensors").exists() {
        return Ok(());
    }

    let delete_original = Confirm::new(
        "Delete original unquantized weights (model.safetensors) to free disk space?",
    )
    .with_default(true)
    .prompt()?;

    if delete_original && remove_original_weights(model_dir)? {
        println!(
            "{}",
            "Original unquantized weights removed from disk.".green()
        );
    }

    Ok(())
}

pub fn install() -> color_eyre::Result<()> {
    let bpk_path = controller::download_model()?;
    prompt_cleanup_original_weights(&bpk_path)?;
    Ok(())
}

pub fn render() -> color_eyre::Result<()> {
    match get_model_status()? {
        ModelStatus::Installed(path) => {
            println!("{} on {}", "Installed".green(), path.blue());
        }
        ModelStatus::DownloadedNeedsQuantization(model_dir) => {
            println!(
                "{}",
                "Model files already downloaded, quantization pending.".yellow()
            );

            let to_quantize = Confirm::new("Do you wanna quantize now?")
                .with_default(true)
                .prompt()?;

            if to_quantize {
                let bpk_path = quantize_downloaded_model(&model_dir)?;
                prompt_cleanup_original_weights(&bpk_path)?;
            }
        }
        ModelStatus::NotInstalled => {
            println!("{}", "Not installed".red());

            let to_install = Confirm::new("Do you wanna install?")
                .with_default(true)
                .prompt()?;

            if to_install {
                install()?;
            }
        }
    }

    Ok(())
}

pub fn clear() -> color_eyre::Result<()> {
    match clear_model_folder() {
        Ok(()) => {
            println!("{}", "All models installed has been deleted.".green());
        },
        Err(err) => {
            println!("{} {}", "Error on clear models: ".red(), err.red());
        }
    }

    Ok(())
}