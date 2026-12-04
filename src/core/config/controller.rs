use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::core::model::models::base::Quantization;

const CONFIG_FILENAME: &str = "git_auto_config";

#[derive(Debug, Serialize, Deserialize)]
pub struct GitAutoConfig {
    pub model_name: String,
    pub model_folder: String,
    #[serde(default)]
    pub quantization: Quantization,
}

impl Default for GitAutoConfig {
    fn default() -> Self {
        let project_dirs = ProjectDirs::from("io", "github", "GitAuto")
            .unwrap();

        let model_name = String::from("Qwen/Qwen2.5-0.5B-Instruct");

        let model_folder = String::from(project_dirs.data_dir().to_str().unwrap());

        Self {
            model_name,
            model_folder,
            quantization: Quantization::Q4,
        }
    }
}

pub fn reset_to_default() -> color_eyre::Result<()> {
    let config_reseted = GitAutoConfig::default();

    confy::store(CONFIG_FILENAME, None, config_reseted)?;

    Ok(())
}

pub fn set_model(new_model: &String) -> color_eyre::Result<()> {
    let mut config = get_configuration()?;
    config.model_name = new_model.into();

    confy::store(CONFIG_FILENAME, None, config)?;

    Ok(())
}

pub fn set_folder(new_folder: &String) -> color_eyre::Result<()> {
    let mut config = get_configuration()?;
    config.model_folder = new_folder.into();

    confy::store(CONFIG_FILENAME, None, config)?;

    Ok(())
}

pub fn set_quantization(new_quant: Quantization) -> color_eyre::Result<()> {
    let mut config = get_configuration()?;
    config.quantization = new_quant;

    confy::store(CONFIG_FILENAME, None, config)?;

    Ok(())
}

pub fn get_configuration() -> color_eyre::Result<GitAutoConfig> {
    let config: GitAutoConfig = confy::load(CONFIG_FILENAME, None)?;

    Ok(config)
}