fn embed_changelog() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=CHANGELOG.md");
    let log = std::fs::read_to_string("CHANGELOG.md")?;
    // 日志按时间倒序排列，跳过草稿和空条目，只把最近五版写入编译产物。
    let releases: Vec<_> = log
        .split("\n## [")
        .skip(1)
        .filter_map(|entry| {
            let (header, body) = entry.split_once('\n')?;
            let version = header.split_once(']')?.0;
            let body = body.trim();
            if version == "未发布" || body.is_empty() {
                return None;
            }
            Some((
                format!("v{version}"),
                body.replace("**", "").replace('`', ""),
            ))
        })
        .take(5)
        .collect();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("changelog.rs"), format!("&{releases:?}"))
}

fn main() -> std::io::Result<()> {
    embed_changelog()?;
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=app.manifest");
    // 默认调试构建与显式开启 dev 的优化构建共用开发版身份。
    let dev = std::env::var("PROFILE").as_deref() == Ok("debug")
        || std::env::var_os("CARGO_FEATURE_DEV").is_some();
    let (name, id, icon, tray) = if dev {
        (
            "Lyrlet DEV",
            "com.like0413.lyrlet.dev",
            "assets/lyrlet-dev.ico",
            "tray-dev.png",
        )
    } else {
        (
            "Lyrlet",
            "com.like0413.lyrlet",
            "assets/lyrlet.ico",
            "tray.png",
        )
    };
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rustc-env=LYRLET_NAME={name}");
    println!("cargo:rustc-env=LYRLET_ID={id}");
    println!("cargo:rustc-env=LYRLET_TRAY={tray}");
    let mut resources = winresource::WindowsResource::new();
    resources
        .set_icon(icon)
        .set("ProductName", name)
        .set("FileDescription", name)
        .set("OriginalFilename", "lyrlet.exe");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:app.manifest");
    } else {
        resources.set_manifest_file("app.manifest");
    }
    resources.compile()
}
