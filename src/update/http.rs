use super::Result;
use std::{
    ffi::c_void,
    io::Write,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{Error, HSTRING, PCWSTR, w},
};

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 每个 WinHTTP 句柄只有一个所有者，按创建顺序的逆序释放。
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

// 仅在检查线程同步请求。使用系统代理、证书校验和 HTTPS 重定向策略。
pub(super) fn get(host: &str, path: &str, limit: u64, mut out: impl Write) -> Result<()> {
    let start = Instant::now();
    // SAFETY: WinHTTP 同步调用，字符串及可写缓冲区在调用期间均有效。
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Lyrlet"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10000, 10000, 15000, 30000)?;
        let conn = Handle::new(WinHttpConnect(
            session.0,
            &HSTRING::from(host),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &HSTRING::from(path),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, null_mut())?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut len,
            null_mut(),
        )?;
        if status != 200 {
            return Err(format!("GitHub HTTP {status}").into());
        }
        let mut buf = [0u8; 32768];
        let mut total = 0u64;
        loop {
            if start.elapsed() > Duration::from_secs(180) {
                return Err("下载超时".into());
            }
            let mut n = 0;
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n)?;
            if n == 0 {
                return Ok(());
            }
            total += u64::from(n);
            if total > limit {
                return Err("响应超过大小限制".into());
            }
            out.write_all(&buf[..n as usize])?;
        }
    }
}
