mod http;

use cpui::Waker;
use cpui_desktop::TrayItem;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};
use tempfile::TempPath;
use windows::Win32::{
    System::SystemInformation::GetTickCount,
    UI::{
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::{KillTimer, SetTimer},
    },
};
use windows_registry::CURRENT_USER;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "/repos/like0413/lyrlet/releases/latest";
const START: Duration = Duration::from_secs(180);
const INTERVAL: Duration = Duration::from_secs(12 * 3600);
const RETRY: Duration = Duration::from_secs(3600);
const IDLE_MS: u32 = 10 * 60 * 1000;

fn remaining_idle_ms(now: u32, last: u32) -> u32 {
    // 两个时间戳均为 32 位毫秒计数，每约 49.7 天回绕一次。
    IDLE_MS.saturating_sub(now.wrapping_sub(last))
}

fn idle_delay() -> u32 {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: 只查询当前 Windows 会话最后一次输入的时间，不读取输入内容。
    unsafe {
        if GetLastInputInfo(&mut input).as_bool() {
            remaining_idle_ms(GetTickCount(), input.dwTime)
        } else {
            IDLE_MS
        }
    }
}

struct Release {
    version: Version,
    path: String,
    size: u64,
    digest: String,
}

fn latest(data: &[u8], current: &Version) -> Result<Option<Release>> {
    let json: Value = serde_json::from_slice(data)?;
    if json["draft"] != false || json["prerelease"] != false {
        return Err("非正式版本".into());
    }
    let tag = json["tag_name"]
        .as_str()
        .and_then(|s| s.strip_prefix('v'))
        .ok_or("版本格式错误")?;
    let version = Version::parse(tag)?;
    if !version.pre.is_empty() || !version.build.is_empty() || version <= *current {
        return Ok(None);
    }
    let name = format!("lyrlet_{version}_x64-setup.exe");
    let path = format!("/like0413/lyrlet/releases/download/v{version}/{name}");
    let asset = json["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|v| v["name"] == name))
        .ok_or("未找到安装包")?;
    if asset["browser_download_url"] != format!("https://github.com{path}") {
        return Err("下载地址不匹配".into());
    }
    let size = asset["size"]
        .as_u64()
        .filter(|n| (1..=64 * 1024 * 1024).contains(n))
        .ok_or("大小异常")?;
    let digest = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("缺少 SHA-256")?
        .to_owned();
    Ok(Some(Release {
        version,
        path,
        size,
        digest,
    }))
}

// 只有与当前用户安装记录一致的正式版才允许就地升级。
fn installed() -> bool {
    if cfg!(debug_assertions) || cfg!(feature = "dev") {
        return false;
    }
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let Ok(key) = CURRENT_USER.open(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Lyrlet")
    else {
        return false;
    };
    key.get_string("DisplayVersion").is_ok_and(|s| s == CURRENT)
        && key
            .get_string("InstallLocation")
            .is_ok_and(|dir| Path::new(dir.trim_matches('"')).join("lyrlet.exe") == exe)
}

fn data_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("找不到本地目录")?)
            .join(crate::desktop::APP_ID),
    )
}

// 只回收更新器自己的两个文件。安装器仍在运行时，留到下次检查再处理。
fn cleanup_updates(root: &Path) {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let plain_dir = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
    };
    let dir = root.join("updates");
    if !plain_dir(root) || !plain_dir(&dir) {
        return;
    }
    for name in ["pending.part", "pending.exe"] {
        let _ = fs::remove_file(dir.join(name));
    }
    let _ = fs::remove_dir(dir);
    // 非递归删除，保留错误日志以及其他来源的文件。
    let _ = fs::remove_dir(root);
}

struct Package {
    version: Version,
    // 校验至启动期间仅允许其他进程读取，先释放句柄再清理文件。
    _guard: File,
    path: TempPath,
}

impl Package {
    fn verify(path: TempPath, release: Release) -> Result<Self> {
        let mut file = File::options().read(true).share_mode(1).open(&path)?;
        let mut hash = Sha256::new();
        if file.metadata()?.len() != release.size
            || io::copy(&mut file, &mut hash)? != release.size
            || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&release.digest)
        {
            return Err("安装包校验失败".into());
        }
        Ok(Self {
            version: release.version,
            _guard: file,
            path,
        })
    }

    fn launch(&mut self, restart: bool) -> Result<()> {
        if !installed() {
            return Err("安装位置或版本已改变".into());
        }
        let mut cmd = Command::new(&self.path);
        cmd.args(["/S", "/NS"])
            .arg(format!("/LYRLET_PID={}", std::process::id()));
        if restart {
            cmd.arg("/R");
        }
        cmd.current_dir(self.path.parent().ok_or("安装包路径无效")?)
            .spawn()?;
        self.path.disable_cleanup(true);
        Ok(())
    }
}

enum State {
    Idle,
    Checking,
    Current,
    Failed,
    Downloading,
    Available(Version),
    Ready(Package),
}

fn download(release: Release, dir: &Path) -> Result<Package> {
    fs::create_dir_all(dir)?;
    let partial = dir.join("pending.part");
    let _ = fs::remove_file(&partial);
    let mut tmp = File::create_new(&partial)?;
    let partial = TempPath::try_from_path(partial)?;
    http::get("github.com", &release.path, release.size, &mut tmp)?;
    drop(tmp);
    let path = dir.join("pending.exe");
    partial.persist(&path)?;
    Package::verify(TempPath::try_from_path(path)?, release)
}

fn check(automatic: bool, notify: &impl Fn(State)) -> Result<State> {
    if automatic && let Ok(root) = data_dir() {
        cleanup_updates(&root);
    }
    let mut data = Vec::new();
    http::get("api.github.com", LATEST, 1024 * 1024, &mut data)?;
    let Some(release) = latest(&data, &Version::parse(CURRENT)?)? else {
        return Ok(State::Current);
    };
    if !automatic || !installed() {
        return Ok(State::Available(release.version));
    }
    notify(State::Downloading);
    let root = data_dir()?;
    let package =
        download(release, &root.join("updates")).inspect_err(|_| cleanup_updates(&root))?;
    Ok(State::Ready(package))
}

pub struct Updater {
    sender: Sender<State>,
    wake: Waker,
    automatic: bool,
    events: Receiver<State>,
    state: State,
    timer: usize,
}

impl Drop for Updater {
    fn drop(&mut self) {
        self.stop_timer();
    }
}

#[cfg(test)]
#[path = "../tests/unit/update.rs"]
mod tests;

impl Updater {
    pub fn new(wake: Waker) -> Self {
        let (sender, events) = mpsc::channel();
        let mut updater = Self {
            sender,
            events,
            wake,
            automatic: installed(),
            state: State::Idle,
            timer: 0,
        };
        if updater.automatic {
            updater.schedule(START.as_millis() as u32);
        }
        updater
    }

    // 复用消息循环的低频计时器。仅在联网期间创建工作线程。
    fn start_check(&mut self) {
        self.stop_timer();
        self.state = State::Checking;
        let tx = self.sender.clone();
        let wake = self.wake.clone();
        let automatic = self.automatic;
        std::thread::spawn(move || {
            let notify = |state| {
                if tx.send(state).is_ok() {
                    wake.wake();
                }
            };
            let result = check(automatic, &notify).unwrap_or_else(|err| {
                eprintln!("更新检查失败: {err}");
                State::Failed
            });
            notify(result);
        });
    }

    pub fn poll(&mut self) -> bool {
        if let Some(event) = self.events.try_iter().last() {
            self.state = event;
            match self.state {
                State::Ready(_) => self.schedule(IDLE_MS),
                State::Failed if self.automatic => self.schedule(RETRY.as_millis() as u32),
                State::Current | State::Available(_) if self.automatic => {
                    self.schedule(INTERVAL.as_millis() as u32)
                }
                _ => {}
            }
            true
        } else {
            false
        }
    }

    fn stop_timer(&mut self) {
        if self.timer != 0 {
            // SAFETY: 仅在创建计时器的消息线程上注销本实例的计时器。
            unsafe {
                let _ = KillTimer(None, std::mem::take(&mut self.timer));
            }
        }
    }

    fn schedule(&mut self, ms: u32) {
        self.stop_timer();
        // 使用线程计时器，面板隐藏或没有媒体会话时仍然有效。
        self.timer = unsafe { SetTimer(None, 0, ms, None) };
        if self.timer == 0 {
            eprintln!("更新计时器创建失败，仍可通过托盘更新");
        }
    }

    pub fn on_timer(&mut self, id: usize) -> bool {
        if id == 0 || id != self.timer {
            return false;
        }
        self.stop_timer();
        if !self.ready() {
            self.start_check();
            return false;
        }
        let remaining = idle_delay();
        if remaining > 0 {
            self.schedule(remaining);
            return false;
        }
        self.install(true)
    }

    pub fn settings_status(&self) -> (String, bool) {
        let title = match &self.state {
            State::Idle => "检查更新".into(),
            State::Checking => "正在检查更新…".into(),
            State::Current => "已是最新版本".into(),
            State::Failed => "检查更新（失败，点击重试）".into(),
            State::Downloading => "正在下载更新…".into(),
            State::Available(v) => format!("查看新版 v{v}"),
            State::Ready(pkg) => format!("重启并更新到 v{}", pkg.version),
        };
        (
            title,
            matches!(self.state, State::Checking | State::Downloading),
        )
    }

    pub fn item(&self) -> TrayItem {
        let (title, busy) = match self.state {
            State::Idle => (format!("检查更新（v{CURRENT}）"), false),
            State::Current => (format!("检查更新（已是最新 v{CURRENT}）"), false),
            _ => self.settings_status(),
        };
        TrayItem::new("update", title).disabled(busy)
    }

    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }

    pub fn select(&mut self) -> bool {
        match &self.state {
            State::Ready(_) => return self.install(true),
            State::Checking | State::Downloading => {}
            State::Available(_) => {
                use windows::{
                    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
                    core::w,
                };
                // SAFETY: 只打开固定的项目发布页。
                unsafe {
                    let _ = ShellExecuteW(
                        None,
                        w!("open"),
                        w!("https://github.com/like0413/lyrlet/releases/latest"),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
            }
            _ => self.start_check(),
        }
        false
    }

    pub fn request_exit(&mut self) -> bool {
        !self.ready() || self.install(false)
    }

    fn install(&mut self, restart: bool) -> bool {
        let State::Ready(pkg) = &mut self.state else {
            return false;
        };
        if let Err(err) = pkg.launch(restart) {
            eprintln!("更新启动失败: {err}");
            // 释放失效的安装包，恢复普通退出和手动重试，避免反复启动同一个文件。
            let root = data_dir()
                .ok()
                .filter(|dir| *pkg.path == *dir.join("updates/pending.exe"));
            self.state = State::Failed;
            if let Some(root) = root {
                cleanup_updates(&root);
            }
            self.schedule(RETRY.as_millis() as u32);
            return false;
        }
        true
    }
}
