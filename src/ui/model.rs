use std::path::Path;

use crate::core::model::{
    controller::{
        self, ModelStatus, clear_model_folder, get_model_status, has_original_weights,
        quantize_downloaded_model, remove_original_weights, remove_quantized_weights,
    },
    models::base::Quantization,
};
use owo_colors::OwoColorize;

pub fn prompt_cleanup_original_weights(bpk_path: &Path) -> color_eyre::Result<()> {
    let Some(model_dir) = bpk_path.parent() else {
        return Ok(());
    };

    if !has_original_weights(model_dir) {
        return Ok(());
    }

    let delete_original = crate::ui::confirm(
        "Delete original unquantized weights (*.safetensors) to free disk space?",
    )?;

    if delete_original && remove_original_weights(model_dir)? {
        println!(
            "{}",
            "Original unquantized weights removed from disk.".green()
        );
    }

    Ok(())
}

pub fn prompt_cleanup_old_quantization(
    bpk_path: &Path,
    old_quant: Quantization,
    new_quant: Quantization,
) -> color_eyre::Result<()> {
    if old_quant == new_quant {
        return Ok(());
    }

    let Some(model_dir) = bpk_path.parent() else {
        return Ok(());
    };

    let old_filename = old_quant.filename();
    if !model_dir.join(old_filename).is_file() {
        return Ok(());
    }

    let delete_old = crate::ui::confirm(&format!(
        "Delete previous quantized model ({} - {}) to free disk space?",
        old_quant, old_filename
    ))?;

    if delete_old && remove_quantized_weights(model_dir, old_filename)? {
        println!(
            "{}",
            format!("Previous quantized model ({}) removed from disk.", old_filename).green()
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

            let to_quantize = crate::ui::confirm("Do you wanna quantize now?")?;

            if to_quantize {
                let bpk_path = quantize_downloaded_model(&model_dir)?;
                prompt_cleanup_original_weights(&bpk_path)?;
            }
        }
        ModelStatus::NotInstalled => {
            println!("{}", "Not installed".red());

            let to_install = crate::ui::confirm("Do you wanna install?")?;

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