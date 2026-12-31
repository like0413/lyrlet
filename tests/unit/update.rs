use super::*;

#[test]
fn cleanup_retries_locked_installer_and_removes_empty_dirs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("app");
    let dir = root.join("updates");
    fs::create_dir_all(&dir)?;
    let installer = dir.join("pending.exe");
    fs::write(&installer, b"installer")?;
    fs::write(dir.join("pending.part"), b"partial")?;
    let lock = File::options().read(true).share_mode(1).open(&installer)?;
    cleanup_updates(&root);
    assert!(installer.exists());
    assert!(!dir.join("pending.part").exists());
    drop(lock);
    cleanup_updates(&root);
    assert!(!root.exists());
    cleanup_updates(&root);
    assert!(!root.exists());
    Ok(())
}

#[test]
fn cleanup_preserves_logs_and_unknown_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("app");
    let dir = root.join("updates");
    fs::create_dir_all(&dir)?;
    let log = root.join("last-error.log");
    let other = dir.join("other.exe");
    fs::write(&log, b"log")?;
    fs::write(&other, b"other")?;
    cleanup_updates(&root);
    assert_eq!(fs::read(&other)?, b"other");
    fs::remove_file(other)?;
    cleanup_updates(&root);
    assert!(!dir.exists());
    assert_eq!(fs::read(log)?, b"log");
    Ok(())
}

#[test]
fn idle_threshold_and_tick_wrap() {
    assert_eq!(remaining_idle_ms(100, 100), IDLE_MS);
    assert_eq!(remaining_idle_ms(IDLE_MS, 1), 1);
    assert_eq!(remaining_idle_ms(IDLE_MS, 0), 0);
    assert_eq!(remaining_idle_ms(IDLE_MS + 5, 0), 0);
    assert_eq!(remaining_idle_ms(99, u32::MAX - 99), IDLE_MS - 199);
    assert_eq!(remaining_idle_ms(IDLE_MS - 1, u32::MAX), 0);
    // 在即将更新时收到输入，下一次检查必须延后。
    assert_eq!(remaining_idle_ms(IDLE_MS, IDLE_MS - 50), IDLE_MS - 50);
}

#[test]
fn schedules_automatic_checks_and_verified_installs() -> Result<()> {
    use std::io::Write;
    let (tx, events) = mpsc::channel();
    let mut updater = Updater {
        sender: tx.clone(),
        automatic: false,
        wake: Waker::new(|| {}),
        events,
        state: State::Idle,
        timer: 0,
    };
    assert!(updater.request_exit());
    for state in [
        State::Checking,
        State::Current,
        State::Failed,
        State::Downloading,
    ] {
        tx.send(state).unwrap();
        assert!(updater.poll());
        assert_eq!(updater.timer, 0);
    }
    updater.automatic = true;
    for state in [State::Current, State::Failed] {
        tx.send(state).unwrap();
        assert!(updater.poll());
        assert_ne!(updater.timer, 0);
        updater.stop_timer();
    }
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(b"abc")?;
    let release = latest(fixture().to_string().as_bytes(), &Version::new(0, 1, 0))?.unwrap();
    let pkg = Package::verify(tmp.into_temp_path(), release)?;
    tx.send(State::Ready(pkg)).unwrap();
    assert!(updater.poll());
    let id = updater.timer;
    assert_ne!(id, 0);
    assert!(!updater.on_timer(id.wrapping_add(1)));
    assert_eq!(updater.timer, id);
    updater.stop_timer();
    assert!(!updater.on_timer(id));
    // 测试进程不属于安装目录，启动更新必须失败，不能随之退出或卡在就绪状态。
    assert!(!installed());
    assert!(!updater.request_exit());
    assert!(matches!(updater.state, State::Failed));
    assert_ne!(updater.timer, 0);
    assert!(updater.request_exit());
    Ok(())
}

fn fixture() -> Value {
    serde_json::json!({"tag_name":"v0.10.0","draft":false,"prerelease":false,"assets":[{
        "name":"lyrlet_0.10.0_x64-setup.exe",
        "browser_download_url":"https://github.com/like0413/lyrlet/releases/download/v0.10.0/lyrlet_0.10.0_x64-setup.exe",
        "size":3,"digest":format!("sha256:{:x}",Sha256::digest(b"abc"))
    }]})
}
#[test]
fn stable_version_and_asset_validation() {
    let parse = |v: &Value, n| latest(v.to_string().as_bytes(), &Version::new(0, n, 0));
    assert!(parse(&fixture(), 9).unwrap().is_some());
    for n in [10, 11] {
        assert!(parse(&fixture(), n).unwrap().is_none());
    }
    for key in ["draft", "prerelease"] {
        let mut value = fixture();
        value[key] = true.into();
        assert!(parse(&value, 9).is_err());
    }
    for key in ["name", "browser_download_url", "size", "digest"] {
        let mut value = fixture();
        value["assets"][0][key] = "invalid".into();
        assert!(parse(&value, 9).is_err());
    }
}

#[test]
fn checks_file_and_locks_verified_bytes() -> Result<()> {
    use std::io::Write;
    for bytes in [b"abc".as_slice(), b"abd", b"ab"] {
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(bytes)?;
        let release = latest(fixture().to_string().as_bytes(), &Version::new(0, 1, 0))?.unwrap();
        let pkg = Package::verify(tmp.into_temp_path(), release);
        if bytes == b"abc" {
            let pkg = pkg?;
            assert!(File::options().write(true).open(&pkg.path).is_err());
        } else {
            assert!(pkg.is_err());
        }
    }
    Ok(())
}

#[test]
#[ignore = "在线验证实际 GitHub 发布包，仅下载和校验，不运行"]
fn github_download() -> Result<()> {
    let mut data = Vec::new();
    http::get("api.github.com", LATEST, 1024 * 1024, &mut data)?;
    let release = latest(&data, &Version::new(0, 0, 0))?.unwrap();
    let dir = tempfile::tempdir()?;
    let pkg = download(release, dir.path())?;
    println!(
        "verified v{} ({} bytes)",
        pkg.version,
        pkg._guard.metadata()?.len()
    );
    Ok(())
}
