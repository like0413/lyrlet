use windows_registry::{CURRENT_USER, Key};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_KEY: &str = concat!(r"Software\", env!("LYRLET_ID"));
const PREFERENCE: &str = "startupEnabled";
use super::NAME;

fn command() -> std::io::Result<String> {
    let exe = std::env::current_exe()?;
    let path = exe.to_str().ok_or(std::io::ErrorKind::InvalidData)?;
    Ok(format!("\"{path}\""))
}

fn registered(key: &Key, command: &str) -> bool {
    key.get_string(NAME)
        .is_ok_and(|value| value.eq_ignore_ascii_case(command))
}

fn preference(key: &Key) -> Option<bool> {
    key.get_u32(PREFERENCE).ok().map(|value| value != 0)
}

fn set_preference(key: &Key, enabled: bool) -> windows_registry::Result<()> {
    key.set_u32(PREFERENCE, u32::from(enabled))
}

fn set_registered(key: &Key, command: &str, enabled: bool) -> windows_registry::Result<()> {
    if enabled {
        key.set_string(NAME, command)
    } else if key.get_value(NAME).is_ok() {
        key.remove_value(NAME)
    } else {
        Ok(())
    }
}

pub fn enabled() -> bool {
    match (CURRENT_USER.open(RUN), command()) {
        (Ok(key), Ok(command)) => registered(&key, &command),
        _ => false,
    }
}

fn startup_enabled(saved: Option<bool>) -> bool {
    saved.unwrap_or(!cfg!(any(debug_assertions, feature = "dev")))
}

pub fn initialize() {
    let saved = CURRENT_USER
        .open(APP_KEY)
        .ok()
        .and_then(|key| preference(&key));
    if let Err(error) = apply(startup_enabled(saved)) {
        crate::diagnostic("startup", format_args!("无法应用开机自启设置 {error}"));
    }
}

fn apply(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let command = command()?;
    set_registered(&CURRENT_USER.create(RUN)?, &command, enabled)?;
    set_preference(&CURRENT_USER.create(APP_KEY)?, enabled)?;
    Ok(())
}

pub fn toggle() -> Result<(), Box<dyn std::error::Error>> {
    apply(!enabled())
}

#[cfg(test)]
#[path = "../../tests/unit/desktop.startup.rs"]
mod tests;
