<p align="center">
  <img src="build/icon/pulsewise.svg" width="128" height="128" alt="Pulsewise">
</p>

<h1 align="center">Pulsewise</h1>

<p align="center">在 Mac 菜单栏随时查看 CPU、GPU、内存、硬盘和网络，并找出占用内存的应用和占满硬盘的大文件。</p>

<p align="center">
  <a href="https://github.com/FriendlyPasser/pulsewise/releases/latest"><img src="https://img.shields.io/github/v/release/FriendlyPasser/pulsewise?label=download" alt="最新版本"></a>
  <img src="https://img.shields.io/badge/platform-macOS%2013%2B-lightgrey" alt="macOS 13+">
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT">
  <a href="https://github.com/FriendlyPasser/pulsewise/stargazers"><img src="https://img.shields.io/github/stars/FriendlyPasser/pulsewise?style=flat" alt="GitHub stars"></a>
</p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b></p>

<p align="center">
  <img src="docs/screenshots/demo-zh.gif" width="760" alt="打开 Pulsewise 面板，在内存详情中展开 Google Chrome，再扫描 /System/Applications 中最大的文件">
</p>

- **菜单栏实时柱状图**：CPU、GPU、内存、硬盘每秒刷新，显示哪几项由你选择。
- **一键打开面板**：CPU 与 GPU 走势、内存分类、系统盘空间、磁盘读写和网络速率。
- **按应用统计内存**：辅助进程计入所属应用，口径与“活动监视器”一致。
- **读写活动**按最近 1 分钟至 24 小时的累计读写量排列应用，展开可查看各进程的用量和实时速率。
- **找出大文件**：扫描任意目录中占用空间最大的 100 个文件，并可在 Finder 中显示。
- **无需 root 辅助程序或特殊权限**即可读取全部指标。已签名、公证，自动更新。

## 下载安装

打开最新的 DMG，将 `Pulsewise.app` 拖入“应用程序”并启动。菜单栏出现三根柱子就表示 Pulsewise 已在运行，Dock 中没有单独的图标。[前往 GitHub Releases 下载](https://github.com/FriendlyPasser/pulsewise/releases/latest)

发布版已签名并通过 Apple 公证，支持 macOS 13 及以上版本，适用于 Apple 芯片和 Intel Mac。界面跟随系统语言，支持简体中文和英文。

## 查看菜单栏和面板

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/panel-dark-zh.png">
    <img src="docs/screenshots/panel-light-zh.png" width="340" alt="Pulsewise 面板显示 CPU、GPU、内存、系统盘和网络用量">
  </picture>
</p>

三根柱子默认显示 CPU、GPU 和内存使用率，每秒刷新。将指针移到图标上可查看百分比。要加入硬盘使用率或隐藏某项指标，右键点击图标，打开 **菜单栏显示** 并勾选需要的项目。下次启动时会保留你的选择。

点击图标可查看全部指标，包括菜单栏中隐藏的项目。面板以滚动曲线显示 16 秒的 CPU、GPU、磁盘读写和网络走势，同时显示内存分类占用及系统盘的已用和可用容量。CPU、GPU 百分比、磁盘读写和网络上下行速率显示最新读数，曲线则保留少量缓冲以平滑滚动。开启「减弱动态效果」后，曲线改为每次采样更新。按 Esc 可收起面板。

## 查看应用内存、磁盘读写和大文件

点击面板中的 **内存** 或 **硬盘** 打开详情窗口。通过左侧导航可以在两者之间切换。

- **内存** 页用曲线显示 App、联动和压缩内存的变化，并单列交换空间用量。下方按物理内存占用排列当前用户的应用，辅助进程计入所属应用。展开应用可查看各进程的用量，没有归属应用的进程单独列出。
- **硬盘 → 读写活动** 默认按最近 5 分钟的写入量排序。可以切换到读取量，或查看最近 1 分钟、1 小时和 24 小时的排行。曲线显示近 60 秒的读写速率。点击应用可查看进程名和 PID，退出的进程会保留已采集的用量。
- **硬盘 → 大文件** 可选择目录，按文件实际占用的磁盘空间列出最大的 100 个文件。扫描可以中途取消，结果可在 Finder 中显示。遇到当前用户无权读取的目录，扫描摘要会列出跳过的情况。

Pulsewise 启动后每 5 秒采样一次，总览面板或读写活动页可见时每秒采样。历史只保存在内存中，退出后清空。1 小时和 24 小时排行分别按 1 分钟和 5 分钟汇总。统计涵盖当前用户可读取的进程在各磁盘上的活动，可能漏掉短时进程，无法据此推算 SSD 实际写入量。

## 登录启动与更新

右键点击菜单栏图标，勾选 **登录时打开** 即可随登录启动。发布版会自动检查并下载更新，准备就绪后点击面板中的 **更新** 即可重启。也可以从右键菜单选择 **检查更新**。如果替换已安装的应用需要管理员权限，macOS 会提示授权。

## 从源码构建

需要 macOS、Rust 1.85+ 以及 Xcode 命令行工具。

```sh
git clone https://github.com/FriendlyPasser/pulsewise.git
cd pulsewise
cargo build --release
./target/release/pulsewise
```

调试面板页面时，可以让它在浏览器里运行，不启动菜单栏：

```sh
./target/release/pulsewise -web 127.0.0.1:8765
```

在浏览器中打开 `http://127.0.0.1:8765/` 即可查看面板。

## 开发

[架构说明](docs/architecture.md)介绍模块职责、依赖方向和并发约定。

运行完整检查需要 Node.js 和 Python 3：

```sh
sh tools/check.sh
```

## 许可证

[MIT](LICENSE)。如果 Pulsewise 对你有帮助，点个 Star 能让更多 Mac 用户找到它。
