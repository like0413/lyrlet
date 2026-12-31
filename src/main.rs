#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cover;
mod desktop;
mod layout;
mod lyrics;
mod media;
mod taskbar;
mod ui;
mod update;

// 只在出错时记录最近一次故障，不为各模块单独建文件。
fn diagnostic(kind: &str, message: std::fmt::Arguments<'_>) {
    eprintln!("{kind}: {message}");
    if let Some(root) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(root).join(desktop::APP_ID);
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(
                dir.join("last-error.log"),
                format!(
                    "{} PID {} [{kind}]\n{message}\n",
                    env!("CARGO_PKG_VERSION"),
                    std::process::id()
                ),
            );
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    run().inspect_err(|error| diagnostic("main", format_args!("{error:?}")))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    use cpui_desktop::{Acquired, SingleInstance};
    match SingleInstance::acquire(desktop::APP_ID)? {
        Acquired::Held(instance) => taskbar::run(instance),
        Acquired::Forwarded => Ok(()),
    }
}
