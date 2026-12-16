use core::fmt;
use std::path::Path;

use inquire::{Select, Text};
use owo_colors::OwoColorize;

use crate::{
    core::{
        config,
        model::{
            controller::{
                ModelStatus, delete_model, get_model_status, model_is_installed,
                quantize_downloaded_model,
            },
            models::base::{ModelFamily, Models, Quantization},
        },
    },
    ui::model::{
        install as install_model, prompt_cleanup_old_quantization,
        prompt_cleanup_original_weights,
    },
};

enum ModelChoice {
    Model(Models),
    Back,
}

impl fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelChoice::Model(model) => write!(f, "{}", model.display_label()),
            ModelChoice::Back => write!(f, "← Back"),
        }
    }
}

fn select_model() -> color_eyre::Result<Models> {
    loop {
        let family = Select::new("Select model family:", ModelFamily::all().to_vec()).prompt()?;

        let mut choices: Vec<ModelChoice> = family
            .models()
            .iter()
            .copied()
            .map(ModelChoice::Model)
            .collect();
        choices.push(ModelChoice::Back);

        let selected = Select::new(&format!("Select {} model:", family), choices).prompt()?;
        match selected {
            ModelChoice::Model(model) => return Ok(model),
            ModelChoice::Back => continue,
        }
    }
}

pub fn render() -> color_eyre::Result<()> {
    let option = Select::new(
        "Select option to change:",
        ["Model", "Quantization", "Folder"].into(),
    )
    .prompt()?;

    match option {
        "Model" => {
            let option = select_model()?;

            let (older_is_installed, older_path) = model_is_installed()?;
            if older_is_installed {
                let confirmation = crate::ui::confirm("Delete old model installed on system?")?;

                if confirmation {
                    let config = config::get_configuration()?;

                    delete_model(older_path, config.model_name)?;
                    println!("{}", "Old model has deleted successfully".green());
                }
            }

            config::set_model(&option.to_string())?;
            let (actual_is_installed, _) = model_is_installed()?;
            if !actual_is_installed {
                let confirmation = crate::ui::confirm("Download new model?")?;

                if confirmation {
                    install_model()?;
                }
            }
        },
        "Quantization" => {
            let old_quant = config::get_configuration()?.quantization;
            let quant_options = vec![Quantization::Q4, Quantization::Q8, Quantization::None];
            let selected = Select::new("What quantization do you want to use?", quant_options)
                .prompt()?;

            config::set_quantization(selected)?;
            println!(
                "Quantization set to: {}",
                selected.to_string().green()
            );

            match get_model_status()? {
                ModelStatus::Installed(path) => {
                    println!(
                        "{} ({})",
                        format!("{} model is already generated.", selected).green(),
                        path.blue()
                    );
                    prompt_cleanup_old_quantization(Path::new(&path), old_quant, selected)?;
                }
                ModelStatus::DownloadedNeedsQuantization(model_dir) => {
                    let confirmation = crate::ui::confirm(&format!(
                        "Selected quantization ({}) is not generated yet, but original weights exist. Generate now?",
                        selected
                    ))?;
                    if confirmation {
                        let bpk_path = quantize_downloaded_model(&model_dir)?;
                        prompt_cleanup_old_quantization(&bpk_path, old_quant, selected)?;
                        prompt_cleanup_original_weights(&bpk_path)?;
                    } else {
                        println!(
                            "{}",
                            format!(
                                "Warning: {} is not generated yet. Generate it before running commit generation.",
                                selected
                            )
                            .yellow()
                        );
                    }
                }
                ModelStatus::NotInstalled => {
                    let confirmation = crate::ui::confirm(&format!(
                        "Selected quantization ({}) is not generated yet (original weights not found on disk). Download weights and generate now?",
                        selected
                    ))?;
                    if confirmation {
                        install_model()?;
                        if let ModelStatus::Installed(path) = get_model_status()? {
                            prompt_cleanup_old_quantization(Path::new(&path), old_quant, selected)?;
                        }
                    } else {
                        println!(
                            "{}",
                            format!(
                                "Warning: {} is not generated yet. Run `gitauto model` or switch back quantization before generating commits.",
                                selected
                            )
                            .yellow()
                        );
                    }
                }
            }
        }
        "Folder" => {
            let new_folder = Text::new("What's your new folder?")
                .prompt()?;

            std::fs::create_dir_all(&new_folder)?;

            let old_folder = config::get_configuration()?.model_folder;
            let new_folder_path = Path::new(&new_folder);
            for entry in std::fs::read_dir(&old_folder)? {
                let entry = entry?;
                let entry_path = entry.path();

                let dest = new_folder_path.join(entry.file_name());
                std::fs::rename(&entry_path, dest)?;
            }
            std::fs::remove_dir_all(&old_folder)?;

            config::set_folder(&new_folder)?;
            println!("New folder location is: {}", new_folder.bold());
        },
        _ => {
            println!("{}", "Option not founded.".red());
        }
    }

    Ok(())
}

pub fn see() -> color_eyre::Result<()> {
    let configuration = config::get_configuration()?;

    println!("{}", "All configurations:".bold().yellow());
    println!("{}: {}", "Model name".blue(), configuration.model_name.green());
    println!(
        "{}: {}",
        "Quantization".blue(),
        configuration.quantization.to_string().green()
    );
    println!("{}: {}", "model folder".blue(), configuration.model_folder.green());
    println!("{}", "--- Final ---".bold().yellow());

    Ok(())
}

pub fn reset() -> color_eyre::Result<()> {
    config::reset_to_default()?;
    println!("{}", "Configurations is reseted to default factory".bold().yellow());

    Ok(())
}