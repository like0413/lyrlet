//! 许可文本随程序嵌入，使用现有 UI 线程的消息循环。
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, Result, w},
};

const CLASS: windows::core::PCWSTR = w!("LyrletLicenses");
const TEXT: &str = concat!(
    "Lyrlet\n\n",
    include_str!("../../LICENSE"),
    "\n\n",
    include_str!("../../docs/THIRD-PARTY-NOTICES.txt")
);

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: 编辑框是本窗口的子控件，由 Windows 随父窗口销毁。
    unsafe {
        if matches!(msg, WM_SIZE | WM_SETFOCUS)
            && let Ok(edit) = GetDlgItem(Some(hwnd), 1)
        {
            if msg == WM_SIZE {
                let _ = MoveWindow(
                    edit,
                    0,
                    0,
                    lp.0 as u16 as i32,
                    (lp.0 >> 16) as u16 as i32,
                    true,
                );
            } else {
                let _ = SetFocus(Some(edit));
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn create() -> Result<HWND> {
    // SAFETY: 窗口类及回调在进程存续期间有效，创建时系统会复制标题及控件文本。
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_thread());
        }
        let scale = GetDpiForSystem() as i32;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &HSTRING::from(format!("{} · 开源许可", super::NAME)),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760 * scale / 96,
            560 * scale / 96,
            None,
            None,
            Some(instance),
            None,
        )?;
        let text = TEXT.lines().collect::<Vec<_>>().join("\r\n");
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect).inspect_err(|_| {
            let _ = DestroyWindow(hwnd);
        })?;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            &HSTRING::from(text),
            WS_CHILD
                | WS_VISIBLE
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32),
            0,
            0,
            rect.right,
            rect.bottom,
            Some(hwnd),
            Some(HMENU(1 as _)),
            Some(instance),
            None,
        )
        .inspect_err(|_| {
            let _ = DestroyWindow(hwnd);
        })?;
        let font = GetStockObject(DEFAULT_GUI_FONT);
        SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        Ok(hwnd)
    }
}

pub(super) fn show() -> Result<()> {
    // SAFETY: 只复用当前 UI 线程创建的许可窗口。
    unsafe {
        let hwnd = match FindWindowW(CLASS, None) {
            Ok(h)
                if GetWindowThreadProcessId(h, None)
                    == windows::Win32::System::Threading::GetCurrentThreadId() =>
            {
                h
            }
            _ => create()?,
        };
        let _ = ShowWindow(
            hwnd,
            if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/desktop.licenses.rs"]
mod tests;
