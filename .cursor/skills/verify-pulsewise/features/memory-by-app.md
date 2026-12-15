# Memory by app

The memory detail page plots app, wired and compressed memory over time, shows swap, and ranks apps by physical memory footprint with helper processes counted toward their app. Expanding an app shows its processes; processes with no app appear in a separate group.

## Sub-features

- `memory-summary`: used / total memory and app, wired, compressed, swap chips render.
- `memory-rank`: apps listed in descending footprint, with a count like "12 apps".
- `memory-expand`: expanding an app lists its processes with PID and memory; process memories sum to the app total.
- `memory-unattributed`: the unattributed group expands to its processes.
- `memory-nav`: the sidebar switches between Memory and Disk.

## How to get to it (user POV)

- Click the menu bar icon, then click the **Memory** area of the panel (or the gear-shaped **Open Details** button). The detail window opens on Memory.
- In the detail window, click **Memory** / **内存** in the sidebar.
- In the browser host, open `<URL>/memory`.

## Driving it with verify-pulsewise

Preconditions:

- Baseline preconditions from README.md hold; `doctor` prints OK.

- **Open page.** Run `node "$SK/scripts/drive.mjs" "$URL" /memory "$EV" memory 'wait=#appList button.app-row' 'text=#appCount'`. `memory.txt` shows the heading and the Applications / 应用占用 list.
- **Cross-check ranking.** Run `curl -fsS "$URL/api/memory" > "$EV/api-memory.json"`. `apps` is sorted by `memory` descending, each app has at least one process, and process memories sum to the app memory. The first app name in `api-memory.json` appears first in `memory.txt`, and the `text=#appCount` line equals the number of apps.
- **Expand an app.** Run `node "$SK/scripts/drive.mjs" "$URL" /memory "$EV" memory-expand 'wait=#appList button.app-row' 'shot=collapsed' 'click=#appList button.app-row' 'wait=#appList .app-item.expanded .proc-row'`. `memory-expand.txt` shows process rows with `PID <n>` under the first app.
- **Unattributed group.** If `api-memory.json` has a non-empty `unattributed`, run `node "$SK/scripts/drive.mjs" "$URL" /memory "$EV" memory-unattr 'click=#unattributedToggle' 'wait=#unattributedList .proc-row'`. Otherwise record `memory-unattributed` as not exercised: no unattributed processes on this machine.
- **Sidebar.** Run `node "$SK/scripts/drive.mjs" "$URL" /memory "$EV" memory-nav 'click=nav.detail-nav a[href="disk.html"]' 'wait=#activityTab'`. The disk page loads with Disk Activity selected.

## Gotchas

- The list re-renders every second and keeps expanded rows, but row order can change as memory changes. If the click lands on a different app, repeat and compare with `api-memory.json`.
- Process memory covers only the current user's readable processes. Totals will not match the panel's used memory.
- Opening the detail window from the panel is native only; the browser host's open endpoints are no-ops.
