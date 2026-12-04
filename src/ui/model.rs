use crate::core::model::hub::{
    self, ModelStatus, clear_model_folder, get_model_status, quantize_downloaded_model,
};
use inquire::Confirm;
use owo_colors::OwoColorize;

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
                quantize_downloaded_model(&model_dir)?;
            }
        }
        ModelStatus::NotInstalled => {
            println!("{}", "Not installed".red());

            let to_install = Confirm::new("Do you wanna install?")
                .with_default(true)
                .prompt()?;

            if to_install {
                hub::download_model()?;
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