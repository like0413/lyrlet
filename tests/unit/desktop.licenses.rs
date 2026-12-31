use super::*;

#[test]
fn embedded_licenses_are_readable_and_read_only() -> Result<()> {
    let hwnd = create()?;
    unsafe {
        let edit = GetDlgItem(Some(hwnd), 1)?;
        let mut rect = RECT::default();
        GetClientRect(edit, &mut rect)?;
        assert!(rect.right > 0 && rect.bottom > 0);
        assert_ne!(GetWindowLongW(edit, GWL_STYLE) & ES_READONLY, 0);
        let mut buf = vec![0; GetWindowTextLengthW(edit) as usize + 1];
        let count = GetWindowTextW(edit, &mut buf);
        let text = String::from_utf16_lossy(&buf[..count as usize]).replace("\r\n", "\n");
        for source in [
            include_str!("../../LICENSE"),
            include_str!("../../docs/THIRD-PARTY-NOTICES.txt"),
        ] {
            assert!(text.contains(source.replace("\r\n", "\n").trim()));
        }
        DestroyWindow(hwnd)?;
    }
    Ok(())
}
