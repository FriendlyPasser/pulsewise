# Pulsewise 的模块边界

Pulsewise 是单进程 macOS 应用。采样与更新各自管理状态，原生宿主和浏览器宿主管理运行环境，面板管理页面与 HTTP 协议。

## 依赖方向

```text
main
  ├─ gui ── panel ── stats
  │    ├─ stats   └─ update
  │    └─ update
  └─ web ── panel
       └─ stats
```

只有 `gui` 可以依赖 Wails。`panel` 不依赖宿主实现，通过它自己定义的 `Host`、`DiskUI`、`SnapshotSource`、`DiskScanner` 和 `Updates` 接口访问能力。`stats` 和 `update` 不依赖界面或宿主包。

## 调用方式与职责

原生宿主创建采样器、磁盘扫描器和更新器，将它们传给面板：

```go
sampler := stats.NewSampler(time.Second)
diskScanner := stats.NewDiskScanner(ctx)
updater := update.New(ctx)
handler := panel.Handler(host, sampler, diskScanner, updater, loc)

go sampler.Run(ctx)
go updater.Run()
for snapshot := range sampler.Subscribe(ctx) {
	// 生成图标，并通过 Wails 的 UI 线程提交。
}
```

浏览器宿主传入 `nil` 更新器。这个可选能力只在 HTTP 边界处理，浏览器宿主不需要实现虚假的重启方法。

| 模块 | 管理的职责 |
| --- | --- |
| `stats` | 系统读数、CPU 与网络吞吐差值计算、历史、快照和订阅 |
| `update` | 版本判断、更新状态、下载、校验、安装和重启 |
| `panel` | 内嵌页面、HTTP 路由、请求校验和响应 |
| `gui` | Wails 窗口、菜单栏、UI 线程和原生应用生命周期 |
| `web` | HTTP 监听、浏览器宿主和服务器生命周期 |

`stats` 的系统读取函数持有前一次 CPU tick，采样器只消费读数，不负责调用具体的 macOS API。采样器使用私有读取函数注入点进行确定性测试，不公开通用驱动框架。

`Snapshot` 是两个界面共用的读模型，保留现有 JSON 字段。为它再建立一套同形 DTO 不会减少当前的依赖。

硬盘容量也由 `stats` 采样，通过 `Snapshot.Disk` 和 `/api/state` 的 `disk` 字段传给两个界面。每秒对系统数据卷 `/System/Volumes/Data` 调用 `statfs`，该路径不存在时读取 `/`。总容量取总块数乘块大小，可用容量取普通用户可用块数乘块大小，已用容量为两者之差，包含其他 APFS 共享卷和系统保留空间的占用。读取失败时总容量为零，界面显示不可用。

容量属于当前状态，沿用已有采样循环，无需增加后台任务或独立状态缓存。面板以十进制 GB、TB 展示容量，使用率达到 90% 时容量条变色。容量没有秒级历史曲线，菜单栏悬停提示显示其使用率。

网络吞吐量由 `stats` 每秒通过 `sysctl` 的 `IFMIB_IFALLDATA` 批量读取 64 位收发字节计数器 `ifi_ibytes` 和 `ifi_obytes`，无需 root 权限。采样只保留已启用 `IFF_UP` 且非回环 `IFF_LOOPBACK`、非点对点 `IFF_POINTOPOINT` 的以太网物理接口，接口类型须为 `IFT_ETHER` 且名称为 `en` 加数字后缀，以此排除回环、VPN 和虚拟网卡。若单个接口计数器回退或重置，该接口本次差值钳制为 0。两次采样之间使用 `CLOCK_MONOTONIC_RAW` 单调时钟计算时间差，首次采样或间隔超过 5 秒休眠阈值时重置基线并输出 0 速率。`Snapshot.Network` 携带当前下行与上行速率以及最近 21 个 `NetPoint` 样本。总览网络面积图共用纵轴，量程下限为 1 KB/s；只要连接峰值的曲线段仍在窗口内，量程就会覆盖该峰值，曲线段进入前、离开后各有 600 毫秒的量程缓动。「峰值」标签显示窗口内实际采样峰值，不显示过渡中的量程。菜单栏只保留百分比柱，不加入无固定上限的瞬时网速。

应用内存占用详情按需在独立窗口中展示，不进入每秒一次的 `Snapshot` 采样循环。用户点击总览面板的内存区域时，页面请求 `POST /api/memory/open`，原生宿主按需创建名为 `memory` 的标准 Wails 窗口加载 `/memory.html`；关闭窗口时由 Wails 销毁窗口实例，重新打开再创建，避免后台常驻 WebView。详情页仅在 `document.visibilityState` 可见时每秒请求 `GET /api/memory`，页面隐藏或关闭后立即停止轮询。

进程内存统计在 `internal/stats` 中按 macOS“活动监视器”口径读取当前用户进程的物理内存占用（`proc_pid_rusage` 的 `ri_phys_footprint`），无需 root 权限。多进程合并依次依据可执行文件路径最外层 `.app` / `.app.bundle` 名称（覆盖嵌套 helper 与 Chromium `code_sign_clone`）、macOS `responsibility_get_pid_responsible_for_pid` 责任进程（覆盖由 `launchd` 拉起的 WebKit/AppKit XPC 服务）及父进程 `ppid` 链（覆盖子命令行进程）。仍无法归属到 `.app` 包的当前用户进程归入 `unattributed`，并在页面说明中标明其他系统账户进程与内核联动内存因权限边界不纳入单进程列表。

磁盘读写由 `stats.diskTracker` 在启动时建立基线，复用 `Sampler.Run` 的时钟。每秒发布系统快照后检查是否需要采样，后台约 5 秒一次。详情页默认打开“读写活动”，可见时每秒请求 `GET /api/disk/activity?window=5m`，可选范围为 `1m`、`5m`、`1h` 和 `24h`。总览面板通过原有的 `/api/state` 请求取得 `diskIO`，只读取最近 25 秒的读写速率与样本年龄，供 16 秒曲线、显示缓冲和低频采样的边界绘制使用。两种请求都会将逐秒采样延长 2.5 秒，两处都不可见后自动恢复低频。读写排行按需建立，不进入 `Snapshot` 或菜单栏订阅。速率曲线展示近 60 秒的采样点，横轴使用真实时间间隔。

采样时用 `proc_listpids(PROC_UID_ONLY)` 限定当前用户，在 C 中批量读取 `proc_pid_rusage` 的 `ri_diskio_bytesread` 和 `ri_diskio_byteswritten`。PID 与启动时间共同标识进程实例，只为新实例查询名称和归属信息。内存和磁盘共用应用归属规则，读写排行将没有所属应用的进程按可执行文件名归组。进程在上轮采样后新启动时计入首次读数，计数回退、读取失败或间隔超过 10 秒时重新建立基线。两次采样间启动又退出的进程可能漏计。统计跨卷，不能与系统盘容量变化或 SSD 物理写入量直接对比。

内存中的三组环形缓冲区分别保留最近 302 次采样、60 个分钟段和 288 个五分钟段。长时间范围包含当前段，起点按整段取舍。每段只存有变化的进程，最多保留 256 个进程实例的明细，超出的读写量合计到“其他进程”。已完成的时间段用可复用的紧凑数组存储，进程退出后保留已记录的用量。1 小时和 24 小时排行首次查询时汇总历史，同一时间段内只累加新读写量，进入下一段后按需重建。查询结果单独复制，并用最新一次采样计算速率。退出应用即清空。可用 `go test ./internal/stats -run '^$' -bench DiskActivity -benchmem` 测量本机采样成本和模拟一天的保留堆内存。

磁盘大文件扫描独立于每秒一次的 `Snapshot` 采样循环，由 `stats.DiskScanner` 按需执行。用户点击总览面板的硬盘区域时，页面请求 `POST /api/disk/open`，原生宿主打开名为 `disk` 的标准 Wails 窗口加载 `/disk.html`，并在窗口关闭事件（`WindowWillClose`）触发时取消进行中的扫描。详情页在加载时读取 `GET /api/disk`，仅在扫描处于 `scanning` 且“大文件”页可见时每 300 毫秒轮询一次状态。`POST /api/disk/scan` 与 `POST /api/disk/cancel` 控制异步遍历。原生的目录选择对话框（`POST /api/disk/choose`）与“在 Finder 中显示”（`POST /api/disk/reveal`）通过可选接口 `panel.DiskUI` 暴露，浏览器宿主无需实现虚假原生弹窗。扫描按文件实际分配磁盘空间（Darwin 下为 `st_blocks * 512`）保留前 100 个最大文件，不跟随符号链接、不跨文件系统挂载点、对多硬链接按 `(dev, ino)` 去重，并记录因权限或读取失败跳过的目录，以便与 APFS 容器 `statfs` 容量统计互为对照。

菜单栏显示偏好由 `gui` 管理。右键菜单“菜单栏显示”选择 1 到 4 项监控，默认 CPU、GPU、内存，三柱恢复原来的柱宽。监控定义统一管理保存键名、菜单标签、取值和排列顺序，图标与悬停提示只显示已选项目。原生 UI 线程复用 PNG 编码缓冲区，按柱数和半像素高度缓存最多 64 个图标，缓存已满且下一帧未命中时清空。详情面板继续显示全部监控。

偏好保存在 `os.UserConfigDir()/Pulsewise/tray.json`，先写同目录临时文件再重命名。不存在时使用默认值；内容无效或读取失败时回退到默认值并记录错误。保存失败时保留先前选择并提示用户。启动完成后，选择状态、设置写入和图标刷新都在原生 UI 线程上执行，采样协程只提交快照。

入口比较了面板内设置区和原生右键菜单。这里选择原生菜单，沿用已有菜单栏交互，避免为原生显示偏好增加浏览器 API 和共享状态。最后一个已选项禁用取消勾选，同时提供“恢复默认”。

登录启动项也由 `gui` 管理，仅在打包的发布版菜单显示“登录时打开”。该状态直接由 macOS `SMAppService.mainAppService` 持有，每次打开右键菜单或切换开关时实时读取系统状态，不在 `tray.json` 或本地配置中持久化，避免应用内状态与“系统设置 > 通用 > 登录项”漂移；当系统需要用户重新授权时引导打开系统设置。

## 数据流与生命周期

1. 构造采样器时立即采样，宿主随后启动带 `context.Context` 的采样循环。
2. 每次采样更新缓存，保留最近 17 个内存历史点，以及最近 21 个 CPU、GPU 和网络历史点。滚动曲线共用 `loadHistoryAt` 的采样时间戳。
3. 每个订阅者有一个容量为 1 的通道。未消费的旧快照会被最新快照替换，采样不等待界面处理。
4. `Latest()` 和每个订阅通道都返回独立的历史切片，调用方修改自己的快照不会污染其他读者。
5. 总览面板可见时每秒读取 `/api/state`，菜单栏通过订阅更新。CPU、GPU 百分比、磁盘读写和网络速率立即显示最新值；它们的曲线共用单调时钟，在 16 秒窗口内以 2.25 秒缓冲滚动。面板收起时停止动画和轮询；启用「减弱动态效果」时，曲线和量程仅在收到新样本时更新。内存曲线不使用该滚动时钟。
6. 宿主退出时取消采样、订阅和更新检查。原生退出仍调用 `Quitting()`，尝试安装已下载的更新。

更新器的自动调度和检查请求共享构造时传入的应用生命周期。HTTP 请求结束不会中断已经开始的更新；应用退出会取消请求和下载。

发布版启动 5 秒后首次检查更新，之后每 6 小时检查一次（调试时可用环境变量 `PULSEWISE_UPDATE_EVERY`，如 `10m`，改变间隔）。下一次检查按墙上时钟计时、每分钟核对一次，Mac 休眠期间错过的检查在唤醒后一分钟内合并为一次。手动检查不推迟下一次自动检查；已有检查或下载进行时会跳过本次触发。

## 设计取舍

这次重构比较了两种结构：

- 集中式应用服务统一转发采样、窗口、HTTP 和更新操作。它提供单一入口，但也让一个对象知道所有模块，且大部分方法只是转发。
- 按职责分包，由宿主组装依赖，面板定义消费端接口，采样器发布有界快照通道。这个结构让状态留在所属模块，也允许不启动 Wails 就测试 HTTP 协议，因此采用此方案。

通道只传递最新状态，不保证交付每一次采样。这适合菜单栏展示，不能直接用于需要完整数据的记录器。采样历史仍由采样器维护，不依赖订阅者是否及时读取。

自动更新的签名检查、安装回滚、退出安装和脱离父进程的重启保留原实现。提交 `95f73c0` 明确记录了这些发布行为；提交 `addeefd` 记录了不加载运行时应用图标以减少内存的原因。

## 验证

运行 `sh tools/check.sh`，执行包依赖检查、竞态测试、静态检查、JavaScript 语法检查，以及真实二进制的浏览器模式检查。依赖检查会阻止核心包反向引用宿主，或在 `gui` 之外引入 Wails。

比较性能时，在同一台 Mac 上多次运行并取中位数。菜单栏基准覆盖图标和提示文字的准备工作，Recurring 只改变 CPU，Random 同时改变三项指标。实时排行基准从一天历史开始，固定追加 1,200 次前台采样和查询。页面基准使用模拟 DOM，持续推进扫描计数，前 100 个文件不变。

```sh
go test ./internal/gui -run '^$' -bench TrayRefresh -benchmem -count=3 -benchtime=400ms
go test ./internal/stats -run '^$' -bench DiskActivityLiveDay -benchmem -count=3 -benchtime=1200x
go test ./internal/stats -run '^$' -bench 'DiskScan|NetworkSample|DiskActivityDay' -benchmem -count=3 -benchtime=300ms
node tools/check_panel.js --bench-files
```

自动检查不覆盖菜单栏点击、Spaces、全屏窗口和真实签名应用的升级，这些仍需要在 macOS 上手工验证。
