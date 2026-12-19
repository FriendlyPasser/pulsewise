# Menu bar and right-click menu

The menu bar icon shows live bars for the selected metrics (CPU, GPU, memory by default; disk optional), updated every second, with percentages in its tooltip. The right-click menu offers Menu Bar Display, Open at Login (release builds), Check for Updates (release builds) and Quit Pulsewise.

## Sub-features

- `tray-bars`: the icon shows one bar per selected metric and refreshes every second.
- `tray-tooltip`: hovering shows the selected metrics' percentages.
- `tray-display`: Menu Bar Display toggles metrics, keeps at least one, and Restore Defaults returns to CPU, GPU, memory.
- `tray-persist`: the selection survives a restart (`~/Library/Application Support/Pulsewise/tray.json`).
- `tray-login`: Open at Login toggles the macOS login item (packaged release builds only).
- `tray-updates`: Check for Updates (release builds only).
- `tray-quit`: Quit Pulsewise exits.

## How to get to it (user POV)

- Look at the macOS menu bar after launching Pulsewise. Hover for percentages.
- Right-click the icon to open the menu. Left-click opens the panel.

## Driving it with verify-pulsewise

Preconditions:

- A Mac with a logged-in GUI session. The browser host has no tray, so none of this is reachable through `drive.mjs`.
- No other Pulsewise instance is running. Save the current `~/Library/Application Support/Pulsewise/tray.json` (or note that it does not exist) before changing it, and restore it afterwards.

- **Launch native.** Run `./bin/pulsewise > "$EV/native.log" 2>&1 & echo $! > "$EV/native.pid"`. A Pulsewise icon appears in the menu bar; there is no Dock icon.
- **Bars and tooltip.** Capture the menu bar with `screencapture -x "$EV/tray.png"`. Hover the icon and capture again for the tooltip.
- **Menu Bar Display.** Right-click the icon, open **Menu Bar Display** / **菜单栏显示**, toggle **Disk** / **硬盘**. Capture the menu and the icon, then `cat ~/Library/Application\ Support/Pulsewise/tray.json | tee "$EV/tray.json"`; it lists the selected metric keys (`cpu`, `gpu`, `memory`, `disk`).
- **Last metric.** Uncheck metrics until one remains; that item is disabled. **Restore Defaults** / **恢复默认** returns to three bars.
- **Persistence.** Quit with **Quit Pulsewise**, relaunch, and confirm the icon shows the saved selection.
- **Cleanup native.** `kill "$(cat "$EV/native.pid")"` if it is still running, then restore the saved `tray.json`.

## Gotchas

- There is no automation harness for the menu bar, Spaces or full-screen behavior; `docs/architecture.md` lists these as manual checks. Do not claim them from browser-host or test results.
- Open at Login and Check for Updates appear only in packaged release builds, not in `cargo build` output.
- Changing Menu Bar Display writes the user's real preferences file.
