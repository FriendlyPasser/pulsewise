<p align="center">
  <img src="build/icon/pulsewise.svg" width="128" height="128" alt="Pulsewise">
</p>

<h1 align="center">Pulsewise</h1>

<p align="center">See CPU, GPU, memory, disk and network at a glance in your Mac’s menu bar, then find the app eating your memory or the files filling your disk.</p>

<p align="center">
  <a href="https://github.com/FriendlyPasser/pulsewise/releases/latest"><img src="https://img.shields.io/github/v/release/FriendlyPasser/pulsewise?label=download" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-macOS%2013%2B-lightgrey" alt="macOS 13+">
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT">
  <a href="https://github.com/FriendlyPasser/pulsewise/stargazers"><img src="https://img.shields.io/github/stars/FriendlyPasser/pulsewise?style=flat" alt="GitHub stars"></a>
</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a></p>

<p align="center">
  <img src="docs/screenshots/demo-en.gif" width="760" alt="Opening the Pulsewise panel, expanding Google Chrome in the memory details, then scanning /System/Applications for the largest files">
</p>

- **Live menu bar bars** for CPU, GPU, memory and disk, updated every second. Pick the ones you want.
- **One-click panel** with CPU and GPU trends, a memory breakdown, startup disk space, disk activity and network throughput.
- **Memory by app**: helper processes are counted toward the app they belong to, the way Activity Monitor measures them.
- **Disk activity** ranks apps by bytes read or written over the last minute to 24 hours. Expand an app for per-process totals and rates.
- **Largest files**: scan any folder for the 100 files taking the most space, then reveal them in Finder.
- **No root helper or special permissions** to read any metric. Signed, notarized and updated automatically.

## Download and install

Open the latest DMG, drag `Pulsewise.app` into Applications, then launch it. Look for three bars in the menu bar. Pulsewise has no Dock icon. [Download from GitHub Releases](https://github.com/FriendlyPasser/pulsewise/releases/latest)

The signed and notarized app runs on macOS 13 or later and supports both Apple silicon and Intel Macs. The interface follows your system language and supports Simplified Chinese and English.

## Read the menu bar and panel

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/panel-dark-en.png">
    <img src="docs/screenshots/panel-light-en.png" width="340" alt="Pulsewise panel showing CPU, GPU, memory, startup disk and network usage">
  </picture>
</p>

The three bars show CPU, GPU and memory usage, refreshed once a second. Hover over the icon for percentages. To add disk usage or hide a metric, right-click the icon and open **Menu Bar Display**. Pulsewise remembers your selection.

Click the icon to open the full panel, including metrics hidden from the menu bar. The panel shows 16 seconds of CPU, GPU, disk and network activity in scrolling charts, a breakdown of memory use, and used and available space on the startup disk. CPU and GPU percentages, disk read and write rates, and network speeds show the latest readings, even though the charts use a short buffer for smooth scrolling. With Reduce Motion enabled, the charts update once per sample instead. Press Esc to close the panel.

## Check app memory, disk activity and large files

Click **Memory** or **Disk** in the panel to open the detail window. Use the sidebar to switch between them.

- **Memory** plots app, wired and compressed memory over time and shows swap usage separately. The list ranks your apps by physical memory footprint, including their helper processes. Expand an app to see its processes. Processes with no associated app appear in a separate group.
- **Disk → Disk Activity** ranks apps by bytes written in the last five minutes by default. Switch to reads or choose one minute, one hour or 24 hours. The chart shows the last 60 seconds of activity. Expand an app to see process names and PIDs, including recorded activity from processes that have exited.
- **Disk → Large Files** lets you choose a folder and scan for the 100 largest files by space occupied on disk. You can cancel a scan or reveal a result in Finder. The scan summary reports directories your account could not read.

Pulsewise samples every five seconds from launch and every second while the panel or Disk Activity is visible. History stays in memory until you quit. The one-hour and 24-hour views use one-minute and five-minute intervals respectively. Measurements cover readable processes for your account across disks. They can miss short-lived processes and differ from physical SSD writes.

## Login and updates

Right-click the menu bar icon and select **Open at Login** to start Pulsewise when you sign in. Release builds check for updates and download them automatically. When an update is ready, click **Update** in the panel to restart. For a manual check, choose **Check for Updates** from the right-click menu. macOS may ask for administrator approval to replace the installed app.

## Build from source

Requires macOS, Go 1.27.3+ and the Xcode command line tools (the sampler uses cgo).

```sh
git clone https://github.com/FriendlyPasser/pulsewise.git
cd pulsewise
go build -o bin/pulsewise .
./bin/pulsewise
```

To work on the panel page, serve it to a browser instead of the menu bar:

```sh
./bin/pulsewise -web 127.0.0.1:8765
```

Open `http://127.0.0.1:8765/` to view the panel.

## Development

The [architecture notes](docs/architecture.md), in Chinese, describe module ownership, dependency rules, and concurrency contracts.

Run the checks with Node.js and Python 3 installed:

```sh
sh tools/check.sh
```

## License

[MIT](LICENSE). If Pulsewise is useful to you, a star helps other Mac users find it.
