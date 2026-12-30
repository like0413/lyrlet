#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cover;
mod desktop;
mod layout;
mod lyrics;
mod media;
mod taskbar;
mod ui;
mod update;

// 每类只保留最后一次故障，方便无控制台的发布版排查启动问题。
fn diagnostic(kind: &str, message: std::fmt::Arguments<'_>) {
    eprintln!("{message}");
    if let Some(root) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(root).join(desktop::APP_ID);
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(
                dir.join(format!("last-{kind}.log")),
                format!(
                    "{:?} PID {}\n{message}\n",
                    std::time::SystemTime::now(),
                    std::process::id()
                ),
            );
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let result = run();
    if let Err(error) = &result
        && let Some(root) = std::env::var_os("LOCALAPPDATA")
    {
        let dir = std::path::PathBuf::from(root).join(desktop::APP_ID);
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(
                dir.join("last-error.log"),
                format!("PID {}\n{error:?}\n", std::process::id()),
            );
        }
    }
    result
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    use cpui_desktop::{Acquired, SingleInstance};
    match SingleInstance::acquire(desktop::APP_ID)? {
        Acquired::Held(instance) => taskbar::run(instance),
        Acquired::Forwarded => Ok(()),
    }
}
