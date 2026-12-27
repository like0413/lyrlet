#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cover;
mod desktop;
mod layout;
mod lyrics;
mod media;
mod taskbar;
mod ui;
mod update;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    use cpui_desktop::{Acquired, SingleInstance};
    match SingleInstance::acquire(desktop::APP_ID)? {
        Acquired::Held(instance) => taskbar::run(instance),
        Acquired::Forwarded => Ok(()),
    }
}
