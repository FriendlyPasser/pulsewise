---
name: verify-pulsewise
description: Drive Pulsewise (macOS menu bar monitor for CPU, GPU, memory, disk and network; Rust, AppKit and WKWebView) and capture proof that a change works. Use when verifying a pulsewise change end to end, before opening or approving a PR, or when asked whether a panel, memory, disk activity or large-file feature still behaves.
---

# Verify Pulsewise

Pulsewise is a macOS-only menu bar app. Users touch two surfaces:

1. **Native menu bar (primary).** The tray icon with live bars, its tooltip, the right-click menu (Menu Bar Display, Open at Login, Check for Updates, Quit Pulsewise), the dropdown panel, and one detail window with Memory and Disk pages. Built by `gui::run()` on AppKit (`src/gui/native`).
2. **Browser host (same pages, no native shell).** `./bin/pulsewise -web 127.0.0.1:8765` serves the same panel (`/`), memory (`/memory`) and disk (`/disk`) pages and the same JSON API from `src/web`. This is the surface an agent can drive with a browser.

This skill drives surface 2 in headless Chrome and checks surface 2's API. Surface 1 has no automation harness in this repo; its checks are listed as manual Mac steps.

**Platform:** the binary builds and runs only on macOS (samplers and updater are Darwin-only; a Linux build compiles but reads zeros and has no menu bar). On Linux, only `node tools/check_panel.js` (simulated DOM) and `node --check` on the page scripts run. Say so in any report; do not present those as an app run.

Paths below are relative to the repo root. `SK=.cursor/skills/verify-pulsewise`.

## Launch

```sh
RUN_ID=$(date +%Y%m%d-%H%M%S)
RUN=$(mktemp -d "${TMPDIR:-/tmp}/pulsewise-verify-$RUN_ID.XXXX")   # scratch, deleted by cleanup
EV=.audit/verify-pulsewise/$RUN_ID                                   # evidence, kept by cleanup
mkdir -p "$EV"
echo "$RUN" > "$EV/run-dir.txt"
"$SK/helpers/web.sh" launch "$RUN" | tee "$EV/launch.txt"
URL=$("$SK/helpers/web.sh" url "$RUN")
```

- `launch` refuses non-macOS (exit 3), builds `bin/pulsewise` with `cargo build --locked --release` and copies it there, starts `bin/pulsewise -web 127.0.0.1:0` with `HOME` pointed at the run's scratch dir, and records the pid, URL and commit in `$RUN`.
- Ready signal: the log line `pulsewise: serving the panel at http://127.0.0.1:<port>` (from `src/web/mod.rs`), then `GET /api/state` returning `at > 0` and `memory.total > 0`. Port `0` gives each run its own port, so runs can go side by side.
- No seed data or migration: the sampler starts with the process and history lives in memory only.
- The browser host needs no GUI session for the HTTP API. Headless Chrome needs no display either.
- Native app launch, only for manual checks: `./bin/pulsewise` (no flag). It adds a menu bar icon and reads `~/Library/Application Support/Pulsewise/tray.json`. Do not start it while the user's own Pulsewise is running; two tray icons and shared preferences make the result ambiguous. Stop it with the panel's Quit button or `kill <pid>` of the pid you started.

Teardown is in Cleanup.

## Doctor

```sh
"$SK/helpers/web.sh" doctor "$RUN" | tee "$EV/doctor.txt"
```

Read-only. It checks: the recorded pid is alive and is a `pulsewise ... -web` process, the port is owned by that pid (`lsof`, or `ss` where `lsof` is missing), `HEAD` still equals the commit the binary was built from, and `/api/state`, `/api/memory`, `/api/disk`, `/api/disk/activity?window=5m`, `/api/update`, `/`, `/memory`, `/disk` answer 200. It prints `doctor: OK <url>` and exits 0, or `doctor: NOT OK` and exits 1. Run it first whenever anything looks off. Never drive an instance this run did not launch.

## Drive

Browser driver (headless Chrome over DevTools; needs Node 22+ and Chrome/Chromium, or `CHROME=/path/to/browser`):

```sh
node "$SK/helpers/drive.mjs" "$URL" /disk "$EV" disk-activity 'click=#sortRead' 'text=#ioList'
```

Arguments: base URL, page path (`/`, `/memory`, `/disk`), evidence dir, artifact name, then steps: `wait=<css>`, `click=<css>`, `fill=<css>=<value>`, `press=<css>=<key>`, `text=<css>`, `sleep=<ms>`, `shot=<label>`. It writes `<name>.png`, `<name>.txt` (visible text) and `<name>.json` (steps, console errors, failed HTTP responses). It exits 1 if the page did not load or a step failed. The viewport is 340x760 for `/` (the panel width in `src/gui/mod.rs`) and 760x700 for detail pages.

Stable handles (ids from `src/panel/assets/*.html`):

| Page | Handle | What it is |
| --- | --- | --- |
| `/` | `#cpuValue`, `#gpuValue`, `#memUsed`, `#diskValue`, `#netDown`, `#netUp` | live readings |
| `/` | `#memMetric`, `#diskMetric`, `#openDetails` | open detail (native window; no-op in browser host) |
| `/` | `#quit` | Quit button, sends `POST /api/quit` |
| `/memory`, `/disk` | `nav.detail-nav a[href="memory.html"]`, `a[href="disk.html"]` | sidebar switch |
| `/memory` | `#appList`, `#appList button.app-row`, `#unattributedToggle` | app ranking and expansion |
| `/disk` | `#activityTab`, `#filesTab` | Disk Activity / Large Files tabs |
| `/disk` | `#sortWrite`, `#sortRead`, `#io1m`, `#io5m`, `#io1h`, `#io24h`, `#ioList` | activity ranking controls |
| `/disk` | `#scanRootInput`, `#startScanBtn`, `#cancelScanBtn`, `#scanStatusBadge`, `#fileList`, `#scopePresets` | large-file scan |

API, for cross-checking what the page shows (read-only GETs are fine any time):

```sh
curl -fsS "$URL/api/state" | tee "$EV/api-state.json"
curl -fsS "$URL/api/memory" | tee "$EV/api-memory.json"
curl -fsS "$URL/api/disk" | tee "$EV/api-disk.json"
curl -fsS "$URL/api/disk/activity?window=5m" | tee "$EV/api-disk-activity.json"
curl -fsS "$URL/api/update"     # browser host: {"state":"off"}
```

Feature recipes are in [features/README.md](features/README.md).

## Evidence

Put every artifact in `$EV` (`.audit/verify-pulsewise/<run-id>/`; `.audit/` is gitignored).

Proof standards:

- Drive the page the user sees: click the real control in headless Chrome. An API `POST` alone (`/api/disk/scan`, `/api/quit`) shows the server works, not that the button does.
- Capture the action and the result: a `shot=` before and the final screenshot after, plus the step log in `<name>.json`.
- Cross-check the rendered value against the API and, where possible, the OS (e.g. disk capacity against `statvfs`, as `tools/smoke_web.py` does).
- Check side effects: `<name>.json` must have empty `consoleErrors`; `failedRequests` may only list `favicon.ico`.
- Record the commit (`git rev-parse HEAD`), the feature id, and the entry point with the artifacts.
- A browser-host proof does not prove the native menu bar, tray icon, right-click menu, detail window opening, folder picker, Show in Finder, Move to Trash, Open at Login, or updates. Report those as "needs Mac, manual" unless they were done on a Mac.
- `tools/check.sh` (race tests, vet, JS checks, `tools/smoke_web.py`) is supporting evidence, not a substitute for driving a feature.

## Cleanup

```sh
"$SK/helpers/web.sh" cleanup "$RUN"
ls "$EV"          # evidence must still be here
curl -fsS "$URL/api/state" && echo "still up: investigate" || echo "instance stopped"
```

`cleanup` sends SIGTERM to the pid this run recorded (then SIGKILL if it is still alive after 3 s) and deletes `$RUN`. It never kills by process name, and never touches `$EV`. Run it after every failed attempt too. If a drive was interrupted, check for leftover headless Chrome profiles: `ls "${TMPDIR:-/tmp}" | grep pulsewise-drive` (the driver removes its own profile on exit).

## Helpers

| Script | Invocation |
| --- | --- |
| `$SK/helpers/web.sh` | `web.sh launch \| doctor \| url \| cleanup <run-dir>` |
| `$SK/helpers/drive.mjs` | `node drive.mjs <base-url> <path> <evidence-dir> <name> [step ...]` |

Both are executable. `web.sh` with no arguments prints its usage.
