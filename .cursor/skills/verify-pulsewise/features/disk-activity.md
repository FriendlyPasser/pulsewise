# Disk activity

Disk Activity ranks apps by bytes written (default) or read over the last 1 minute, 5 minutes (default), 1 hour or 24 hours, with a 60-second rate chart. Expanding an app shows its processes with PIDs, totals and rates.

## Sub-features

- `activity-default`: the Disk page opens on Disk Activity, Write, 5 min.
- `activity-sort`: switching to Read re-ranks by bytes read.
- `activity-window`: 1 min, 5 min, 1 hr, 24 hr each request their window.
- `activity-expand`: expanding an app shows its processes.
- `activity-attribution`: a process that writes is attributed to its app.

## How to get to it (user POV)

- Click the menu bar icon, then click the **Disk** area of the panel. The detail window opens on Disk, with **Disk Activity** / **读写活动** selected.
- In the detail window, click **Disk** / **硬盘** in the sidebar, then **Disk Activity**.

## Driving it with verify-pulsewise

Preconditions:

- Baseline preconditions from README.md hold; `doctor` prints OK.

- **Open page.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" activity 'wait=#activityTab' 'text=#ioList'`. `#activityTab` has `aria-pressed="true"`, and `#sortWrite` and `#io5m` are pressed.
- **Generate writes.** In another shell run `for i in 1 2 3; do dd if=/dev/urandom of="$RUN/scratch/io-probe.bin" bs=1m count=20; done`. Wait up to 6 s, then `curl -fsS "$URL/api/disk/activity?window=5m" > "$EV/activity-5m.json"`. `available` is true and `apps` is non-empty.
- **Sort by Read.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" activity-read 'click=#sortRead' 'wait=#sortRead[aria-pressed="true"]' 'text=#ioList'`. The list is ordered by read totals from `/api/disk/activity?window=5m`.
- **Change window.** For each of `1m`, `1h`, `24h`, run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" activity-<w> 'click=#io<w>' 'wait=#io<w>[aria-pressed="true"]' 'sleep=1500' 'text=#ioList'`. `activity-<w>.json` lists no failed request to `/api/disk/activity?window=<w>`.
- **Expand an app.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" activity-expand 'wait=#ioList button.app-row:not([disabled])' 'click=#ioList button.app-row:not([disabled])' 'wait=#ioList .app-item.expanded .proc-row'`. Process rows show `PID <n>`.

## Gotchas

- Sampling runs every 5 s in the background and every 1 s only while the panel or Disk Activity is visible. Allow up to 6 s after the probe writes.
- Only the current user's readable processes are counted; short-lived processes can be missed. An empty list right after launch on an idle Mac is not a failure; generate writes first.
- An app row with no activity in the selected direction is disabled and cannot expand.
- Bytes are per-process I/O across disks, not physical SSD writes.
