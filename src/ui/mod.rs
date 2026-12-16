pub mod commit;
pub mod config;
pub mod model;

pub fn confirm(message: &str) -> color_eyre::Result<bool> {
    Ok(inquire::Confirm::new(message).with_default(true).prompt()?)
}