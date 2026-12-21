use core::fmt;
use std::{
    path::{Path, PathBuf},
    str::FromStr,
};

use burn::tensor::{
    Device,
    quantization::{QuantScheme, QuantValue, ScaleDtype},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Quantization {
    #[default]
    Q4,
    Q8,
    None,
}

impl Quantization {
    pub fn filename(&self) -> &'static str {
        match self {
            Quantization::Q4 => "model-q4.bpk",
            Quantization::Q8 => "model-q8.bpk",
            Quantization::None => "model-f16.bpk",
        }
    }

    pub fn build_scheme(&self, device: &Device) -> Option<QuantScheme> {
        let value = match self {
            Quantization::Q4 => QuantValue::Q4F,
            Quantization::Q8 => QuantValue::Q8F,
            Quantization::None => return None,
        };

        Some(
            device
                .settings()
                .quantization
                .scheme
                .with_value(value)
                .per_block([32], ScaleDtype::F32),
        )
    }
}

impl fmt::Display for Quantization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Quantization::Q4 => write!(f, "Q4"),
            Quantization::Q8 => write!(f, "Q8"),
            Quantization::None => write!(f, "F16 (Unquantized)"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ModelMemoryRequirements {
    pub min_conversion_ram_mb: u64,
    pub min_inference_q4_mb: u64,
    pub min_inference_q8_mb: u64,
    pub min_inference_unquantized_mb: u64,
}

impl ModelMemoryRequirements {
    pub fn min_inference_mb(&self, quant: Quantization) -> u64 {
        match quant {
            Quantization::Q4 => self.min_inference_q4_mb,
            Quantization::Q8 => self.min_inference_q8_mb,
            Quantization::None => self.min_inference_unquantized_mb,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFamily {
    Qwen,
}

impl ModelFamily {
    pub fn all() -> &'static [ModelFamily] {
        &[ModelFamily::Qwen]
    }

    pub fn models(&self) -> &'static [Models] {
        match self {
            ModelFamily::Qwen => &[Models::Qwen0_5B, Models::Qwen1_5B, Models::Qwen3B],
        }
    }
}

impl fmt::Display for ModelFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelFamily::Qwen => write!(f, "Qwen"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Models {
    Qwen0_5B,
    Qwen1_5B,
    Qwen3B,
}

impl Models {
    pub fn display_label(&self) -> &'static str {
        match self {
            Models::Qwen0_5B => "Qwen2.5 0.5B",
            Models::Qwen1_5B => "Qwen2.5 1.5B (default)",
            Models::Qwen3B => "Qwen2.5 3B",
        }
    }
}

impl fmt::Display for Models {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Models::Qwen0_5B => write!(f, "Qwen/Qwen2.5-0.5B-Instruct"),
            Models::Qwen1_5B => write!(f, "Qwen/Qwen2.5-1.5B-Instruct"),
            Models::Qwen3B => write!(f, "Qwen/Qwen2.5-3B-Instruct"),
        }
    }
}

impl FromStr for Models {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Qwen/Qwen2.5-0.5B-Instruct" | "bartowski/Qwen2.5-0.5B-Instruct-GGUF" => {
                Ok(Models::Qwen0_5B)
            }
            "Qwen/Qwen2.5-1.5B-Instruct" => Ok(Models::Qwen1_5B),
            "Qwen/Qwen2.5-3B-Instruct" => Ok(Models::Qwen3B),
            _ => Err(()),
        }
    }
}

pub enum InferenceProgress<'a> {
    LoadingModel,
    Generating {
        current: usize,
        total: usize,
        label: Option<&'a str>,
        prompt_tokens: usize,
        generated_tokens: usize,
    },
    CleaningUp,
}

pub trait ModelBase {
    fn repo_id() -> &'static str
    where
        Self: Sized;

    fn required_download_files() -> &'static [&'static str]
    where
        Self: Sized;

    fn memory_requirements() -> ModelMemoryRequirements
    where
        Self: Sized;

    fn convert_and_quantize(
        &self,
        model_dir: &Path,
        quant: Quantization,
        device: &Device,
    ) -> color_eyre::Result<PathBuf>;

    fn run(
        &self,
        model_path: String,
        prompt: String,
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<String>;

    fn run_batch(
        &self,
        model_path: String,
        prompts: Vec<String>,
        labels: &[Option<&str>],
        on_progress: &mut dyn FnMut(InferenceProgress<'_>),
    ) -> color_eyre::Result<Vec<String>>;

    fn prepare_prompt(&self, prompt: String) -> String;
}
