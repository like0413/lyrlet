# 参与 Lyrlet

反馈界面问题时，请附上应用版本、Windows 内部版本号、显示缩放比例和复现步骤。公开截图前请遮挡账号、通知和私人路径。无需上传歌曲、歌词缓存或完整的用户配置。

## 在本机运行

准备 Windows x64、Rust stable（`x86_64-pc-windows-msvc`）、Visual Studio 的「使用 C++ 的桌面开发」工作负载和 Windows SDK。以下命令均在仓库根目录执行。

```powershell
rustc -vV
cargo run --locked
```

首次构建会下载依赖。应用常驻托盘，没有主窗口。需要重新编译时，先从托盘退出开发版，避免 Windows 锁定可执行文件。

测量动画性能时使用 `cargo run --release --features dev --locked`。这会开启优化，同时保留开发版身份。普通的 `cargo run --release` 与安装版使用相同的单实例标识，安装版运行时你可能看不到新构建的程序。

## 从哪里读代码

| 想了解的行为 | 入口 |
| --- | --- |
| 启动、单实例和托盘菜单 | [main.rs](src/main.rs)、[desktop.rs](src/desktop.rs) |
| 任务栏挂载、窗口消息与悬浮交互 | [taskbar.rs](src/taskbar.rs)、[消息循环](src/taskbar/events.rs)、[悬浮窗口](src/taskbar/floating.rs) |
| 贴边细条、取色与窗口像素提交 | [细条几何和配色](src/taskbar/tab.rs)、[分层窗口](src/taskbar/layer.rs) |
| 位置、宽度、遮挡和设置持久化 | [layout.rs](src/layout.rs)、[任务栏按钮边界](src/layout/buttons.rs)、[布局设置](src/layout/settings.rs) |
| 媒体事件与线程通信 | [media.rs](src/media.rs)、[消息合并](src/media/mailbox.rs) |
| 播放器识别和专有功能 | [播放器配置](src/media/players.rs)、[QQ 音乐歌词](src/media/players/qq.rs)、[汽水音乐托盘](src/media/players/soda.rs) |
| 会话选择、播放控制和应用音量 | [会话](src/media/session.rs)、[主窗口](src/media/window.rs)、[音量](src/media/volume.rs) |
| 曲目切换、时间轴和封面加载 | [曲目](src/media/track.rs)、[进度](src/media/progress.rs)、[后台封面任务](src/media/artwork.rs) |
| 封面处理与主题色 | [cover.rs](src/cover.rs)、[theme.rs](src/cover/theme.rs) |
| 按钮、文字、指针交互与动画 | [ui.rs](src/ui.rs)、[离屏合成](src/ui/surface.rs)、[歌词绘制](src/ui/lyrics.rs)、[标题滚动](src/ui/marquee.rs) |
| 歌词校验和播放时钟 | [lyrics.rs](src/lyrics.rs)、[通用 LRC 解析](src/lyrics/lrc.rs) |
| 更新状态、下载和校验 | [update.rs](src/update.rs)、[HTTP](src/update/http.rs) |

媒体线程用 `Update` 向窗口线程发送状态，窗口线程通过 `Panel::apply` 更新面板。按钮操作沿 `Event` 返回媒体线程。修改渲染时，请避免在每帧读取文件、查询播放器或重建字体。涉及 Win32 的 `unsafe` 代码，请写清句柄归属和有效期。

## 接入新的播放器

先在 [Players::new](src/media/players.rs) 里登记播放器。可执行文件名用于核对主窗口和音频进程，也会参与媒体来源匹配。其他来源标识放入 `aliases`，按完整名称匹配，避免误认浏览器或辅助进程。

- 确认播放器能持续提供有效的时间轴后，再启用 `timeline`。
- 需要特殊唤起方式时提供 `restore_from_tray`。返回 `false` 会回退到显示已有窗口。
- 有本地歌词来源时实现 `LyricsProvider`。同一媒体线程内复用索引，首次请求歌词时才读取缓存。

通用的播放控制、音量和窗口操作由所有播放器共享。仅在有专用逻辑时增加 `src/media/players/` 下的模块。切歌时重置单曲状态，切换播放器时才替换会话订阅。新增来源后，在 [播放器测试](tests/unit/media.players.rs) 中覆盖合法别名、相似名称和可用能力，并检查多播放器同时运行时的选择顺序。

## 验证改动

仓库提供 `pre-push` 钩子，首次克隆后执行一次即可启用：

```powershell
git config core.hooksPath .githooks
```

之后每次 `git push` 前都会自动运行 `cargo check --locked --all-targets`，检查不通过时推送会被中止。也可以在仓库根目录手动执行该命令。

单元测试统一放在 `tests/unit/`，用点号连接模块名。例如，[src/media.rs](src/media.rs) 对应 [tests/unit/media.rs](tests/unit/media.rs)，[src/media/window.rs](src/media/window.rs) 对应 [tests/unit/media.window.rs](tests/unit/media.window.rs)。源码通过 `#[cfg(test)]` 和 `#[path]` 加载测试模块，测试可以访问模块内部实现。共享样本放在 `tests/fixtures/`。直接放在 `tests/` 根目录的 `.rs` 文件由 Cargo 作为独立集成测试编译。

运行 `cargo test --locked` 检查全部默认测试，包括 QQ 音乐歌词缓存测试。只改动面板时，可用 `cargo test --locked -- ui::` 快速验证。标有 `#[ignore]` 的测试默认跳过。

- 修改动画时，使用 `cargo test --release --locked shift_frame_cost -- --ignored --nocapture` 测量模拟数据的离屏合成耗时。对比前后结果时保持缩放、构建模式和机器负载一致。该测试不包含系统窗口呈现时间。
- 修改窗口行为时，确认 100% 和 125% 缩放下的显示、遮挡后恢复、拖动和鼠标离开。修改媒体状态时，检查暂停、恢复和连续切歌。
- 部分 `#[ignore]` 测试会访问本机桌面、媒体会话或网络。先读测试说明，再按名称单独运行。

提交时说明复现步骤和验证结果。界面变更尽量附前后截图。提交标题可使用 `feat:`、`fix:`、`perf:` 或 `docs:`，方便整理更新说明。

可按[性能检查记录](docs/performance.md)中的命令复测桌面动画、离屏绘制和安装包体积。

## 构建与版本记录

本地安装包入口为 [scripts/package-windows.cmd](scripts/package-windows.cmd)，脚本检查工具链并在 `target/tools` 中准备指定版本的 cargo-packager。产物位于 `target/installers/`。日常调试无需打包。

面向用户的变更写入 [CHANGELOG.md](CHANGELOG.md) 的「未发布」条目。发版时将标题改为实际的 `## [主版本.次版本.修订号]`，并核对 Cargo.toml、Cargo.lock 与版本标签的一致性。使用 PowerShell 7 运行 [`./scripts/release-notes.ps1`](scripts/release-notes.ps1) 可预览说明，输出到 `target/release-notes.md`。预览优先读取「未发布」，正式标签只读取匹配的版本条目，缺少时按提交标题分组。

[Windows Release](.github/workflows/release.yml) 仅在版本标签推送或手动运行时触发。分支提交和 PR 不会运行或发布安装包，正式发布由版本标签触发。
