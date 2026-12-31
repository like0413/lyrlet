pub(super) mod lyrics;
// 汽水音乐隐藏到托盘后会暂停渲染，优先让客户端自行唤起。
use windows::{
    Win32::{
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
                UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId,
                UIA_ControlTypePropertyId, UIA_InvokePatternId,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub(super) fn restore() -> bool {
    match invoke_soda_tray() {
        Ok(true) => return true,
        Ok(false) => crate::diagnostic(
            "soda",
            format_args!("未找到汽水音乐托盘图标，尝试恢复现有窗口"),
        ),
        Err(error) => crate::diagnostic(
            "soda",
            format_args!("托盘调用失败 {error}，尝试恢复现有窗口"),
        ),
    }
    false
}
fn soda_icon(name: &str) -> bool {
    matches!(name.trim(), "汽水音乐" | "SodaMusic")
}

fn invoke_soda_tray() -> windows::core::Result<bool> {
    // SAFETY: 媒体线程已初始化 WinRT MTA。仅查找通知图标，排除同名的任务栏应用按钮。
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let by_id = automation.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("NotifyItemIcon"),
        )?;
        let by_class = automation.CreatePropertyCondition(
            UIA_ClassNamePropertyId,
            &VARIANT::from("SystemTray.NormalButton"),
        )?;
        let modern = automation.CreateOrCondition(&by_id, &by_class)?;
        let button = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )?;
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok();
        let notification =
            bar.and_then(|hwnd| FindWindowExW(Some(hwnd), None, w!("TrayNotifyWnd"), None).ok());
        // 旧版图标没有 AutomationId。只在通知区和溢出窗口中按按钮名称匹配。
        for (hwnd, condition) in [
            (bar, &modern),
            (
                FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None).ok(),
                &modern,
            ),
            (notification, &button),
            (
                FindWindowW(w!("NotifyIconOverflowWindow"), None).ok(),
                &button,
            ),
        ] {
            let Some(hwnd) = hwnd else { continue };
            let Ok(root) = automation.ElementFromHandle(hwnd) else {
                continue;
            };
            let Ok(icons) = root.FindAll(TreeScope_Descendants, condition) else {
                continue;
            };
            for i in 0..icons.Length()? {
                let Ok(icon) = icons.GetElement(i) else {
                    continue;
                };
                if icon
                    .CurrentName()
                    .is_ok_and(|name| soda_icon(&name.to_string()))
                {
                    let Ok(invoke) =
                        icon.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    else {
                        continue;
                    };
                    invoke.Invoke()?;
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
#[path = "../../../tests/unit/media.players.soda.rs"]
mod tests;
