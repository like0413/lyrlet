<div align="center">

<h1 align="center">
  <img src="assets/logo.png" width="64" height="64" align="absmiddle" alt="Lyrlet 项目 Logo">
  Lyrlet
</h1>

**轻量的 Windows 任务栏音乐面板**

播放时显示逐字歌词，鼠标移入即可切歌、暂停或调节 QQ 音乐音量。

<p>
  <img src="https://img.shields.io/badge/%E5%AE%89%E8%A3%85%E5%8C%85-1.68_MiB-2ea44f?style=flat-square" alt="安装包 1.68 MiB" height="28">
  <img src="https://img.shields.io/badge/%E5%B9%B3%E5%9D%87%E4%B8%93%E7%94%A8%E5%B7%A5%E4%BD%9C%E9%9B%86-3.27_MiB-0ea5e9?style=flat-square" alt="平均专用工作集 3.27 MiB" height="28">
  <img src="https://img.shields.io/badge/%E5%B9%B3%E5%9D%87_CPU_%E5%8D%A0%E7%94%A8-0.008%25-8b5cf6?style=flat-square" alt="平均 CPU 占用 0.008%" height="28">
</p>

</div>

## 🖼️ 界面概览

<p align="center">
  <img src="docs/images/lyrics.png" width="400" alt="逐字歌词：当前行逐字高亮，第二行显示下一句或翻译"><br>
  <strong>逐字歌词</strong>
</p>

<p align="center">
  <img src="docs/images/player.png" width="400" alt="播放控制：正在播放周杰伦《告白气球》，鼠标移入显示上一曲、暂停和下一曲按钮"><br>
  <strong>播放控制</strong>
</p>

<p align="center">
  <img src="docs/images/volume.png" width="400" alt="应用音量：音量滑块和百分比"><br>
  <strong>应用音量</strong>
</p>

---

## ⚡ 性能一览

Lyrlet 用 Rust 与 CPUI 直接绘制在任务栏内，不携带浏览器运行时。下面的数据来自本机 v0.1.0 Release 构建实测：

| 实测项目 | 结果 |
| :--- | ---: |
| 📦 x64 安装包 | **1.68 MiB** |
| 🧠 平均专用工作集 | **3.27 MiB**<br><sub>采样范围 3.22–3.37 MiB</sub> |
| ⚡ 进程 CPU 占用 | **0.008%**<br><sub>平均占整机 CPU</sub> |
| 🧩 主程序 | 3.82 MiB |
| 🔗 平均总工作集 | 25.41 MiB<br><sub>采样范围 25.33–25.58 MiB</sub> |

**实测环境**　Release 构建 · Windows 11 x64 · Intel Core i5-13600KF · 125% 缩放 · 面板 296 × 60 像素 · QQ 音乐播放、逐字歌词开启 · 预热 8 秒后每秒采样一次，共 60 次。

### 轻在哪？

- **原生绘制，不带浏览器内核。** 界面由 Rust 与 CPUI 直接在任务栏中绘制，无需 WebView，也不打包 Electron 或额外的浏览器运行时。
- **按需重绘，不做无用功。** 进度条只更新发生变化的区域，歌词复用已经绘制的字形，逐字高亮时只重绘颜色变化的部分；静止时等待媒体事件或下一次动画，避免持续刷新整个面板。
- **功能够用，体积克制。** 逐字歌词、逐字高亮、封面主题色、播放控制、应用音量、托盘菜单和自动更新，都收在同一个 **1.68 MiB** 的安装包里。

<details>
<summary><strong>测试条件与统计口径</strong></summary>

- **构建**　使用当前源码在本机打包，直接运行同批 Release 主程序，60 次采样时面板均可见。
- **环境**　Windows 11 x64、Intel Core i5-13600KF（20 个逻辑处理器）、125% 缩放、面板 296 × 60 像素。
- **负载**　QQ 音乐播放、逐字歌词开启；预热 8 秒后每秒采样一次，共 60 次。
- **CPU**　按进程累计 CPU 时间增量除以采样时长和逻辑处理器数计算，即平均占整机 CPU。
- **范围**　数据仅包含 Lyrlet 进程。专用工作集是该进程独占的驻留内存，已计入总工作集；硬件、缩放比例、封面和播放状态都会影响结果。

</details>

---

## 📥 安装包

<a href="https://github.com/like0413/lyrlet/releases/latest"><strong>前往 GitHub Releases 下载最新版 →</strong></a>

| 项目 | 说明 |
| :--- | :--- |
| **文件名** | `lyrlet_<版本>_x64-setup.exe` |
| **体积** | **1.68 MiB** |
| **主要平台** | Windows 11 x64，主要面向主屏底部任务栏 |
| **播放器** | QQ 音乐桌面客户端（目前仅支持它） |
| **运行环境** | 原生 Rust 程序，无需 WebView 或额外的浏览器运行时 |
| **签名** | 当前安装包未签名 |

### 三步开始

1. 打开[最新 Release](https://github.com/like0413/lyrlet/releases/latest)，在 **Assets** 中下载 `lyrlet_<版本>_x64-setup.exe`。
2. 运行安装并启动 Lyrlet。
3. 打开 QQ 音乐桌面客户端播放歌曲。面板会在检测到 QQ 音乐媒体会话后出现；退出播放器后，面板隐藏，托盘图标保留。

---

## 🎛️ 操作

| 操作 | 效果 |
| --- | --- |
| 鼠标移入面板 | 查看歌曲信息和播放按钮 |
| 点击播放按钮 | 上一曲、播放或暂停、下一曲 |
| 右键面板 | 显示 QQ 音乐窗口，再次右键恢复之前的状态 |
| 在面板上滚动滚轮 | 每格调整 2 个百分点，拖动滑块可连续调整 |
| 拖动封面左侧的竖线 | 移动面板，靠近边缘时自动吸附 |
| 拖动面板边缘 | 调整宽度，贴边时拖动另一侧 |
| 左键托盘图标 | 隐藏或恢复面板 |
| 右键托盘图标 | 设置面板位置、允许拖动、背景样式、遮挡策略、进度条位置、歌词和开机自启，或检查更新 |

> [!TIP]
> **歌词**默认开启。当前行按播放进度高亮，长句自动横向滚动，第二行优先显示翻译，没有翻译时预告下一句。暂停、鼠标移入或没有可用歌词时，面板显示歌曲信息。只想保留播放控制时，在托盘取消勾选「显示歌词」。

**背景样式**　右键托盘图标，在「背景样式」中选择「模糊封面」「透明」或「背景模糊」。默认使用模糊封面；「透明」会随 Windows 深浅主题自动切换文字、图标和歌词等前景色；「背景模糊」保持深色磨砂底和当前的浅色前景。在「允许拖动」中，「位置」「宽度」默认勾选表示允许拖动，取消勾选即可锁定。

面板位置默认「自动」，进度条默认在「顶部」，开机自启默认开启。

---

## ❓ 常见问题

### 启动后找不到面板？

先确认托盘图标存在，QQ 音乐正在播放，且 Windows 媒体控制中能看到它。左键托盘图标可以切换面板可见性。如果任务栏按钮较多，尝试在「遮挡策略」中选择「面板优先」。

### 设置和数据保存在哪里？

正式版面板设置保存在当前用户的 `HKCU\Software\com.like0413.lyrlet`，开发版使用带 `.dev` 后缀的独立项。程序读取 Windows 媒体会话和本机 QQ 音乐歌词缓存。检查更新时会访问 GitHub，更新请求不需要歌名、歌词或 QQ 账号。

---

## 🔄 更新

- **自动检查**　正式安装版启动 3 分钟后检查 GitHub 最新正式版，此后每 12 小时检查一次，失败后 1 小时重试。
- **后台下载**　发现新版后自动下载，并核对文件大小和 GitHub 提供的 SHA-256。
- **空闲安装**　校验完成 10 分钟后开始检查空闲状态，连续 10 分钟没有键鼠输入时静默安装并重启面板。播放音乐不会阻止更新，QQ 音乐不会被重启。
- **手动更新**　右键托盘选择「检查更新」；也可选择「重启并更新」立即安装，或「退出并更新」在安装后保持退出。开发版和便携版支持手动检查并打开发布页。

---

## 🛠️ 技术栈

Lyrlet 使用 Rust 和 [CPUI](https://cpui.io/) 构建，直接在 Windows 任务栏中绘制界面，无需 WebView 或额外的浏览器运行时。

| 模块 | 技术 | 用途 |
| --- | --- | --- |
| 应用与界面 | Rust 2024、CPUI、cpui-render | 面板布局、文字排版、离屏绘制与动画 |
| 桌面集成 | Win32、GDI、cpui-desktop | 任务栏子窗口、分层窗口呈现、托盘和单实例 |
| 播放控制 | Windows 媒体会话（GSMTC）、Core Audio | 播放状态、时间轴、切歌和应用音量 |
| 封面处理 | image、OKLCH | 封面缩放、背景模糊和主题色提取 |
| 打包与更新 | cargo-packager、NSIS、WinHTTP、SHA-256 | 生成 EXE 安装包、下载和校验更新 |

---

## 🧑‍💻 开发

在已安装 Rust stable MSVC、Visual Studio C++ 构建工具和 Windows SDK 的 Windows x64 环境中，从仓库根目录运行：

```powershell
cargo run --locked
```

开发版有独立的图标、单实例标识和设置。模块说明、测试和本地打包见[贡献指南](CONTRIBUTING.md)。

---

## 📄 许可

本项目的原创代码采用 [MIT 许可证](LICENSE)。图标和安装模板的许可见[第三方声明](docs/THIRD-PARTY-NOTICES.txt)。第三方依赖和素材遵循各自的许可。

Lyrlet 是独立项目，与 QQ 音乐无官方关联。
