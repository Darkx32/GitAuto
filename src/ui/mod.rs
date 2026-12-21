use std::time::{SystemTime, UNIX_EPOCH};

pub mod branch;
pub mod commit;
pub mod config;
pub mod log;
pub mod model;
pub mod status;
pub mod update;

pub fn confirm(message: &str) -> color_eyre::Result<bool> {
    Ok(inquire::Confirm::new(message).with_default(true).prompt()?)
}

pub fn format_relative_time(timestamp_secs: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let diff = (now - timestamp_secs).max(0);

    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 2_592_000 {
        format!("{}d ago", diff / 86400)
    } else if diff < 31_536_000 {
        format!("{}mo ago", diff / 2_592_000)
    } else {
        format!("{}y ago", diff / 31_536_000)
    }
}