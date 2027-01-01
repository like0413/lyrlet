# Lyrlet 0.6.0 性能检查记录

本次对照以工作区优化前的功能为基线。环境为 Windows x64、20 个逻辑处理器、系统缩放 125%、Rust 1.100.1。除明确标注的 DEV 观察外，均使用锁定依赖的 Release 构建。

## 绘制开销

同机交替执行优化前后两个测试程序各六轮，单线程运行。表中取各项输出的中位数，歌词滚动和切换每轮各输出三次。微秒数仅覆盖对应绘制操作。

| 场景 | 优化前 | 优化后 |
| --- | ---: | ---: |
| 24 字符标题滚动，每帧 | 10.81 µs | 6.75 µs |
| 96 字符标题滚动，每帧 | 13.06 µs | 7.97 µs |
| 胶囊圆环，5,400 次采样合计 | 9.45 ms | 4.55 ms |
| 歌词滚动，1.25 倍，每帧 | 20.01 µs | 21.78 µs |
| 歌词滚动，2 倍，每帧 | 46.74 µs | 50.18 µs |
| 歌词切换，每帧 | 39.24 µs | 40.09 µs |
| 歌词移位，单轮帧耗时中位数 | 149.10 µs | 148.45 µs |

标题合成改用等价的无符号整数计算。圆环在几何变化时按角度排序，常规推进只访问变化的弧段，端点跨过起点时整圈重绘。跳播和不同缩放下均与完整重绘逐像素比对。歌词滚动本轮慢了约 2–3 µs，单帧仍约占 15 ms 调度间隔的 0.34% 以内，保留现有绘制逻辑，后续关注高倍缩放的耗时分布。

基线中 800 px JPEG 封面处理约 20.46 ms/张，淡入淡出约 0.18 ms/帧。拖动缩放时复用画布约 0.55 ms/帧，强制重建约 6.27 ms/帧。继续使用后台封面任务和画布复用，保留原有图像质量。

## CPU 与内存

桌面胶囊测试使用合成封面和歌词，实际创建分层窗口。各组合约 6 秒，下表选取歌词与旋转同时开启的结果。CPU 按进程消耗的处理器时间除以经过时间和逻辑处理器数计算。

| 桌面缩放 | 帧率，前 → 后 | 平均绘制耗时，前 → 后 | P95，前 → 后 | 整机 CPU 占比，前 → 后 |
| --- | ---: | ---: | ---: | ---: |
| 100% | 32.2 → 32.2 | 197 → 223 µs | 318 → 349 µs | 0.039% → 0.013% |
| 200% | 32.0 → 32.2 | 341 → 320 µs | 490 → 445 µs | 0.091% → 低于计时粒度 |

关闭旋转且没有歌词动画时，两档缩放均未产生动画帧。本机 CPU 时间常以约 15.6 ms 跳变，短测无法确认整体 CPU 降幅。100% 缩放帧耗时有上升。最终构建仅开歌词时两档 P95 约 1.03 和 1.11 ms，若有卡顿反馈优先复测这一组合。

每 500 ms 采样进程私有提交量、工作集和句柄数。比较进程启动后第 8–27 秒和第 28–47 秒，分别涵盖两档缩放的多种动画状态。

| 桌面缩放 | 私有提交量，前 → 后（MiB） | 工作集，前 → 后（MiB） |
| --- | ---: | ---: |
| 100% | 2.88–3.06 → 2.86–3.02 | 16.76–16.99 → 12.44–12.73 |
| 200% | 4.04–4.78 → 3.96–4.76 | 18.63–19.20 → 14.37–14.92 |

私有提交量基本持平。基线进程还包含其他测试，最终复测单独运行胶囊场景，工作集受共享页和加载环境影响，不能把差额全部归因于代码。最终句柄数在 132–133 之间。单独运行设置窗口、悬浮交互、贴边取色短测，私有提交量采样峰值分别约为 3.76、3.39、1.65 MiB。

另对已有 DEV 进程观察 30 秒，私有提交量约 7.37 MiB，工作集约 34.84 MiB，未测到 CPU 时间增量。该进程未重启，播放状态未固定。上述短测无法排除长时间切歌、多屏切换后的资源泄漏。

## 数据访问与模块职责

- [布局持久化](../src/layout/settings.rs)只写变化的设置，兼容旧版透明背景配置。[设置窗口](../src/desktop/settings.rs)单独同步布局，拖动滑块无需反复读开机自启状态。外观和交互变化跳过无关的任务栏按钮查询。
- [标题滚动](../src/ui/marquee.rs)集中处理排版、遮罩和滚动。[离屏合成](../src/ui/surface.rs)按首次绘制尺寸分配输出缓冲，拉宽时分段增长，受画布大小约束。
- [贴边细条](../src/taskbar/tab.rs)管理几何、配色和观察生命周期。[分层窗口](../src/taskbar/layer.rs)复用取色位图和设备上下文，退出贴边隐藏时释放。仅在隐藏时低频取色，前台窗口变化时刷新。
- [通用 LRC 解析](../src/lyrics/lrc.rs)只接收歌词文本。各播放器分别负责自己的缓存定位、读取和曲目匹配。汽水音乐本地样本 15 MiB、332 条记录，索引保留数据 22,207 字节，扫描、重载、命中、未命中的 P50 分别为 3.79、4.40、0.15、0.04 ms。缓存规模和磁盘状态会影响结果。
- 保留媒体线程的事件合并、窗口线程的消息顺序和播放器各自的专有逻辑。后续拆分优先选择能独立验证的职责，避免为单一实现增加接口层。目录索引见[贡献指南](../CONTRIBUTING.md)。

## 构建体积

| 产物 | 优化前（字节） | 优化后（字节） | 增量 |
| --- | ---: | ---: | ---: |
| lyrlet.exe | 4,686,848 | 4,696,064 | +9 KiB |
| NSIS x64 安装包 | 1,971,118 | 1,974,824 | +3.62 KiB |

安装包增加约 0.19%。保留现有 LTO、单代码生成单元、符号剥离和 LZMA 压缩。未新增依赖或修改安装模板。

## 复测

在 Windows 交互式桌面执行。窗口测试会短暂显示测试窗口，最后一项缓存测试需要本地汽水音乐缓存。

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --release --locked
cargo test --release --locked -- --ignored ui::tests::scroll_cost animated_progress_cost lyric_frame_cost shift_frame_cost lyric_scroll_cost --nocapture --test-threads=1
cargo test --release --locked -- --ignored ui::tests::resize_cost ui::tests::cover_cost --nocapture --test-threads=1
cargo test --release --locked -- --ignored capsule_rotation_perf --nocapture --test-threads=1
cargo test --release --locked -- --ignored settings_window_smoke floating_smoke desktop_smoke backdrop_switch_smoke tab_sampling_smoke --test-threads=1
cargo test --release --locked -- --ignored soda_index_cost --nocapture --test-threads=1
./scripts/package-windows.ps1
Get-Item target/release/lyrlet.exe, target/installers/*setup.exe | Select-Object Name, Length
```

采样内存时选择实际运行的测试进程，记录 PowerShell 的 `PrivateMemorySize64`、`WorkingSet64` 和 `HandleCount`。排查长期增长时，固定显示器和缩放，重复切歌、展开收起、开关设置，再回到同一静止状态比较私有提交量和 GDI 句柄趋势。
