use std::{fs, path::PathBuf, sync::OnceLock};

use burn::tensor::{
    Device,
    wgpu::wgpu::{Backend as WgpuApiBackend, DeviceType},
};
use color_eyre::eyre::{Context, eyre};
use inquire::Confirm;
use once_cell::sync::OnceCell;
use owo_colors::OwoColorize;
use sysinfo::System;

use crate::core::model::models::{
    base::{ModelBase, ModelMemoryRequirements, Models, Quantization},
    qwen::{Qwen0_5B, Qwen1_5B, Qwen3B},
};

#[derive(Debug, Clone)]
pub(super) struct GpuInfo {
    pub name: String,
    pub device_type: DeviceType,
    pub api: WgpuApiBackend,
    pub vram_free_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
}

#[derive(Debug, Clone)]
struct BackendState {
    device: Device,
    gpu: Option<GpuInfo>,
}

static BACKEND_STATE: OnceLock<BackendState> = OnceLock::new();
static TOTAL_SYSTEM_RAM_MB: OnceCell<u64> = OnceCell::new();

pub(super) fn create_folder_it_not_exists(folder: &PathBuf) -> color_eyre::Result<()> {
    if !folder.is_dir() {
        fs::create_dir_all(folder)?;
    }

    Ok(())
}

fn init_backend_state() -> &'static BackendState {
    BACKEND_STATE.get_or_init(|| {
        match Device::wgpu_options().init_with_setup() {
            Ok((device, setup)) => {
                let info = setup.adapter.get_info();

                if info.device_type == DeviceType::Cpu {
                    println!(
                        "{}",
                        "Only software WGPU adapter found; falling back to CPU (Flex) backend."
                            .yellow()
                    );
                    return BackendState {
                        device: Device::flex(),
                        gpu: None,
                    };
                }

                let (vram_free_mb, vram_total_mb) =
                    detect_vram_mb(info.device_type, info.vendor, info.device);

                match vram_total_mb {
                    Some(total) => println!(
                        "{} ({} via {:?}, {} MB VRAM)",
                        "WGPU (GPU) is using on backend!".bold(),
                        info.name,
                        info.backend,
                        total
                    ),
                    None => println!(
                        "{} ({} via {:?})",
                        "WGPU (GPU) is using on backend!".bold(),
                        info.name,
                        info.backend
                    ),
                }

                BackendState {
                    device,
                    gpu: Some(GpuInfo {
                        name: info.name,
                        device_type: info.device_type,
                        api: info.backend,
                        vram_free_mb,
                        vram_total_mb,
                    }),
                }
            }
            Err(err) => {
                println!(
                    "{} ({})",
                    "No compatible WGPU GPU found; falling back to CPU (Flex) backend.".yellow(),
                    err
                );
                BackendState {
                    device: Device::flex(),
                    gpu: None,
                }
            }
        }
    })
}

pub(super) fn get_device() -> color_eyre::Result<Device> {
    Ok(init_backend_state().device.clone())
}

pub(super) fn get_gpu_info() -> Option<GpuInfo> {
    init_backend_state().gpu.clone()
}

pub(super) fn available_system_ram_mb() -> color_eyre::Result<u64> {
    let mut sys = System::new().wrap_err("Error to create sysinfo on get available ram.")?;
    sys.refresh_memory();
    Ok(sys.available_memory() / (1024 * 1024))
}

pub(super) fn total_system_ram_mb() -> color_eyre::Result<u64> {
    TOTAL_SYSTEM_RAM_MB
        .get_or_try_init(|| {
            let mut sys = System::new().wrap_err("Error to create sysinfo on get total ram.")?;
            sys.refresh_memory();
            Ok(sys.total_memory() / (1024 * 1024))
        })
        .copied()
}

pub(super) fn choose_quantization_device(
    req: ModelMemoryRequirements,
) -> color_eyre::Result<Device> {
    let avail_ram = available_system_ram_mb()?;
        
    let total_ram = total_system_ram_mb()?;

    let Some(gpu) = get_gpu_info() else {
        if avail_ram < req.min_conversion_ram_mb {
            return Err(eyre!(
                "Insufficient system RAM for model quantization: {} MB available ({} MB total), model requires at least {} MB.",
                avail_ram,
                total_ram,
                req.min_conversion_ram_mb
            ));
        }

        println!(
            "{}",
            "Warning: Quantizing model on CPU. This will be slower than GPU quantization."
                .yellow()
        );
        return Ok(Device::flex());
    };

    let gpu_might_be_tight = match gpu.vram_free_mb {
        Some(free_mb) => free_mb < req.min_conversion_ram_mb,
        None => gpu.device_type != DeviceType::DiscreteGpu,
    };

    if gpu_might_be_tight {
        let vram_desc = match (gpu.vram_free_mb, gpu.vram_total_mb) {
            (Some(free), Some(total)) => format!("{} MB free / {} MB total VRAM", free, total),
            _ => format!("{:?}", gpu.device_type),
        };
        println!(
            "{}",
            format!(
                "Warning: GPU '{}' ({:?}, {}) may not have enough VRAM for unquantized conversion (requires ~{} MB).",
                gpu.name, gpu.api, vram_desc, req.min_conversion_ram_mb
            )
            .yellow()
        );

        if avail_ram >= req.min_conversion_ram_mb {
            let use_cpu = Confirm::new(&format!(
                "Your CPU has {} MB available RAM. Quantize on CPU instead? (Warning: CPU quantization is slower, but inference will still run on GPU)",
                avail_ram
            ))
            .with_default(true)
            .prompt()?;

            if use_cpu {
                println!(
                    "{}",
                    "Quantizing on CPU (Flex). This may take a little longer..."
                        .yellow()
                );
                return Ok(Device::flex());
            }
        } else {
            println!(
                "{}",
                format!(
                    "Warning: CPU available RAM ({} MB) is also below the recommended {} MB; attempting GPU conversion.",
                    avail_ram, req.min_conversion_ram_mb
                )
                .yellow()
            );
        }
    }

    get_device()
}

pub(super) struct ModelMetadata {
    pub repo_id: &'static str,
    pub required_files: &'static [&'static str],
    pub memory_requirements: ModelMemoryRequirements,
}

pub(super) fn get_model_metadata(model: Models) -> ModelMetadata {
    match model {
        Models::Qwen0_5B => ModelMetadata {
            repo_id: Qwen0_5B::repo_id(),
            required_files: Qwen0_5B::required_download_files(),
            memory_requirements: Qwen0_5B::memory_requirements(),
        },
        Models::Qwen1_5B => ModelMetadata {
            repo_id: Qwen1_5B::repo_id(),
            required_files: Qwen1_5B::required_download_files(),
            memory_requirements: Qwen1_5B::memory_requirements(),
        },
        Models::Qwen3B => ModelMetadata {
            repo_id: Qwen3B::repo_id(),
            required_files: Qwen3B::required_download_files(),
            memory_requirements: Qwen3B::memory_requirements(),
        },
    }
}

pub(super) fn warn_if_low_inference_memory(
    req: ModelMemoryRequirements,
    quant: Quantization,
) -> color_eyre::Result<()> {
    let required_mb = req.min_inference_mb(quant);
    if get_gpu_info().is_none() {
        let avail = available_system_ram_mb()?;
        if avail < required_mb {
            println!(
                "{}",
                format!(
                    "Warning: Available system RAM ({} MB) is below recommended {} MB for {} inference.",
                    avail, required_mb, quant
                )
                .yellow()
            );
        }
    }

    Ok(())
}

fn detect_vram_mb(
    device_type: DeviceType,
    vendor_id: u32,
    device_id: u32,
) -> (Option<u64>, Option<u64>) {
    if !matches!(device_type, DeviceType::DiscreteGpu | DeviceType::Other) {
        return (None, None);
    }

    if let Ok(gpu) = gfxinfo::active_gpu() {
        let info = gpu.info();
        let total_bytes = info.total_vram();
        if total_bytes > 0 {
            let used_bytes = info.used_vram();
            let total_mb = total_bytes / (1024 * 1024);
            let free_mb = total_bytes.saturating_sub(used_bytes) / (1024 * 1024);
            return (Some(free_mb), Some(total_mb));
        }
    }

    detect_linux_amd_vram_mb(vendor_id, device_id)
}

#[cfg(target_os = "linux")]
fn detect_linux_amd_vram_mb(vendor_id: u32, device_id: u32) -> (Option<u64>, Option<u64>) {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return (None, None);
    };

    for entry in entries.flatten() {
        let dev_dir = entry.path().join("device");
        let total_path = dev_dir.join("mem_info_vram_total");
        if !total_path.is_file() {
            continue;
        }

        if vendor_id != 0 && device_id != 0 {
            if let (Ok(v_str), Ok(d_str)) = (
                fs::read_to_string(dev_dir.join("vendor")),
                fs::read_to_string(dev_dir.join("device")),
            ) {
                let v = u32::from_str_radix(v_str.trim().trim_start_matches("0x"), 16).ok();
                let d = u32::from_str_radix(d_str.trim().trim_start_matches("0x"), 16).ok();
                if v != Some(vendor_id) || d != Some(device_id) {
                    continue;
                }
            }
        }

        let total_bytes = fs::read_to_string(&total_path)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let used_bytes = fs::read_to_string(dev_dir.join("mem_info_vram_used"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);

        if let Some(total) = total_bytes {
            let total_mb = total / (1024 * 1024);
            let free_mb = total.saturating_sub(used_bytes) / (1024 * 1024);
            return (Some(free_mb), Some(total_mb));
        }
    }

    (None, None)
}

#[cfg(not(target_os = "linux"))]
fn detect_linux_amd_vram_mb(_vendor_id: u32, _device_id: u32) -> (Option<u64>, Option<u64>) {
    (None, None)
}
