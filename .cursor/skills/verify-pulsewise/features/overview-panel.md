# Overview panel

The overview panel shows live CPU and GPU usage with trend charts, memory used and its breakdown, startup disk capacity, disk read/write rates, and network download/upload rates, refreshed every second while visible.

## Sub-features

- `overview-readings`: CPU, GPU, memory, disk and network values render as numbers, not `–`.
- `overview-live`: values refresh; `/api/state.at` advances between two reads.
- `overview-disk-capacity`: disk used + available equals total, and matches the OS.
- `overview-charts`: CPU, GPU, memory, disk and network charts draw paths.
- `overview-details-entry`: the Memory and Disk areas and the Open Details button request the detail window (native only).
- `overview-quit`: the Quit button stops the app.

## How to get to it (user POV)

- Click the Pulsewise icon in the macOS menu bar. The panel drops down under it. Press Esc to close it.
- For panel development, run `./bin/pulsewise -web 127.0.0.1:8765` and open `http://127.0.0.1:8765/` in a browser.

## Driving it with verify-pulsewise

Preconditions:

- Baseline preconditions from README.md hold; `doctor` prints OK.

- **Open panel.** Run `node "$SK/helpers/drive.mjs" "$URL" / "$EV" overview 'text=#cpuValue' 'text=#gpuValue' 'text=#memUsed' 'text=#diskValue' 'text=#netDown' 'text=#netUp'`. `overview.txt` shows the Pulsewise header and the sections CPU, GPU, Memory/内存, Disk/硬盘 and Network/网络. Each `text` line in `overview.json` is a value, not `–` (GPU shows `–` only when `gpu.usage` is -1).
- **Live refresh.** Run `curl -fsS "$URL/api/state" > "$EV/state-1.json"; sleep 2; curl -fsS "$URL/api/state" > "$EV/state-2.json"`. `at` in `state-2.json` is greater than in `state-1.json`, and `loadHistoryAt` is strictly increasing with at most 21 entries.
- **Cross-check readings.** Compare `overview.txt` with `state-2.json`: CPU percent is `round(cpu.usage)`, memory used is `memory.used / 2^30` to one decimal.
- **Disk capacity.** In `state-2.json`, `disk.total > 0` and `disk.used == disk.total - disk.available`. Compare with `python3 -c 'import os; s=os.statvfs("/System/Volumes/Data" if os.path.exists("/System/Volumes/Data") else "/"); print(s.f_blocks*s.f_frsize)'`; totals must be equal.
- **Charts.** Check that `cpu.history`, `gpu.history` and `network.history` in `state-2.json` are non-empty, and that `overview.png` shows the charts drawn.
- **Quit.** Do this last. Run `node "$SK/helpers/drive.mjs" "$URL" / "$EV" overview-quit 'shot=before' 'click=#quit'`. The browser host shuts down: `kill -0 "$(cat "$RUN/pid")"` fails. Relaunch before driving anything else.

## Gotchas

- In the browser host, clicking `#memMetric`, `#diskMetric` or `#openDetails` sends `POST /api/memory/open` or `POST /api/disk/open`, which return 204 and do nothing (`internal/web/server.go`). Open `/memory` or `/disk` directly instead, and do not count the click as proof that the detail window opens.
- The panel stops polling while hidden. A headless tab is visible, but a backgrounded real tab is not.
- `#quit` stops the server for every page of this run.
- `/api/update` is `{"state":"off"}` in the browser host, so the update pill and check button stay hidden. Update UI needs a release build of the native app.
- Charts scroll continuously; a screenshot is one frame. Judge charts by drawn paths and API history, not by exact pixel positions.
