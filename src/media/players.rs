//! 播放器差异集中在此处。每个媒体线程共享一份歌词索引，窗口和音量状态归当前会话所有。
mod qq;
mod soda;

use crate::lyrics::Sheet;
use std::rc::Rc;
use windows::{
    Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

pub(super) trait LyricsProvider {
    fn clear(&self) {}
    fn load(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: Option<u64>,
    ) -> Option<Sheet>;
}

#[derive(Clone)]
pub(super) struct Player {
    exe: &'static str,
    aliases: &'static [&'static str],
    pub window_class: PCWSTR,
    pub timeline: bool,
    pub extrapolate: bool,
    pub restore_from_tray: Option<fn() -> bool>,
    pub lyrics: Option<Rc<dyn LyricsProvider>>,
}

impl Player {
    fn matches_source(&self, source: &str) -> bool {
        source.eq_ignore_ascii_case(self.exe)
            || self
                .aliases
                .iter()
                .any(|id| source.eq_ignore_ascii_case(id))
    }

    pub fn matches_process(&self, pid: u32) -> bool {
        process_is(pid, self.exe)
    }
}

pub(super) struct Players(Vec<Player>);

impl Players {
    pub fn new() -> Self {
        Self(vec![
            Player {
                exe: "SodaMusic.exe",
                aliases: &["汽水音乐"],
                window_class: w!("Chrome_WidgetWin_1"),
                // 汽水音乐只在部分状态变化时推送位置，播放中读到的是旧快照。
                timeline: true,
                extrapolate: true,
                restore_from_tray: Some(soda::restore),
                lyrics: Some(Rc::new(soda::lyrics::Index::default())),
            },
            Player {
                exe: "cloudmusic.exe",
                aliases: &[],
                window_class: w!("OrpheusBrowserHost"),
                timeline: true,
                extrapolate: false,
                restore_from_tray: None,
                lyrics: None,
            },
            Player {
                exe: "QQMusic.exe",
                aliases: &["Tencent.QQMusic", "QQMusic"],
                window_class: w!("TXGuiFoundation"),
                timeline: true,
                extrapolate: false,
                restore_from_tray: None,
                lyrics: Some(Rc::new(qq::LyricsIndex::lazy())),
            },
        ])
    }

    pub fn resolve(&self, source: &str) -> Option<&Player> {
        self.0.iter().find(|p| p.matches_source(source))
    }
}

fn process_is(pid: u32, exe: &str) -> bool {
    // SAFETY: 仅申请查询映像路径所需权限，调用结束即关闭句柄。
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        read.is_ok()
            && String::from_utf16_lossy(&path[..len as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(exe))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/media.players.rs"]
mod tests;
