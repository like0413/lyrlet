use super::*;

fn toggle_entry(key: &Key, command: &str) -> windows_registry::Result<()> {
    if registered(key, command) {
        key.remove_value(NAME)
    } else {
        key.set_string(NAME, command)
    }
}

#[test]
fn startup_round_trip() -> windows_registry::Result<()> {
    // 测试使用自动回滚的事务，不触碰实际登录启动项。
    let tx = windows_registry::Transaction::new()?;
    let key = CURRENT_USER
        .options()
        .read()
        .write()
        .create()
        .transaction(&tx)
        .open(r"Software\Lyrlet\Test")?;
    let cmd = command().unwrap();
    assert_eq!(
        cmd,
        format!("\"{}\"", std::env::current_exe().unwrap().display())
    );
    toggle_entry(&key, &cmd)?;
    assert!(registered(&key, &cmd));
    toggle_entry(&key, &cmd)?;
    assert!(key.get_value(NAME).is_err());
    assert_eq!(preference(&key), None);
    assert_eq!(startup_enabled(preference(&key)), NAME == "Lyrlet");
    set_preference(&key, false)?;
    assert_eq!(preference(&key), Some(false));
    assert!(!startup_enabled(preference(&key)));
    set_preference(&key, true)?;
    assert_eq!(preference(&key), Some(true));
    assert!(startup_enabled(preference(&key)));
    Ok(())
}
