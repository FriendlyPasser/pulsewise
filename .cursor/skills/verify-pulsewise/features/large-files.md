# Large files

Large Files scans a chosen folder for the 100 files taking the most space on disk, shows progress and skipped folders, can be cancelled, and in the native app can reveal a file in Finder or move it to the Trash.

## Sub-features

- `files-open`: the Large Files tab shows the folder field, presets and Scan.
- `files-scan`: scanning a folder lists its largest files, largest first.
- `files-invalid`: a missing folder shows an error and keeps the previous results.
- `files-cancel`: cancelling a running scan marks it cancelled with partial results.
- `files-native-actions`: Choose Folder, Show in Finder and Move to Trash (native only).

## How to get to it (user POV)

- Click the menu bar icon, click the **Disk** area of the panel, then click **Large Files** / **大文件**.
- Type a folder path or pick a preset (Downloads, Desktop, Documents, Home), then click **Scan** / **开始扫描** or press Enter in the field.

## Driving it with verify-pulsewise

Preconditions:

- Baseline preconditions from README.md hold; `doctor` prints OK.
- Create a fixture folder: `FIX="$RUN/scratch/scan"; mkdir -p "$FIX/sub"; dd if=/dev/zero of="$FIX/big.bin" bs=1k count=64; dd if=/dev/zero of="$FIX/sub/mid.bin" bs=1k count=32; dd if=/dev/zero of="$FIX/small.bin" bs=1k count=16`.

- **Open tab.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" files-open 'click=#filesTab' 'wait=#scanRootInput'`. `#filesTab` has `aria-pressed="true"` and `#scanStatusBadge` reads Ready / 就绪.
- **Scan fixture.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" files-scan 'click=#filesTab' 'wait=#scanRootInput' "fill=#scanRootInput=$FIX" 'click=#startScanBtn' 'wait=#scanStatusBadge.status-completed' 'text=#fileList'` so the shell expands `$FIX` to the absolute path. The list shows `big.bin`, `mid.bin`, `small.bin` in that order.
- **Cross-check.** Run `curl -fsS "$URL/api/disk" > "$EV/api-disk-after-scan.json"`. `scan.state` is `completed`, `scan.root` is the fixture, `scan.scannedFiles` is 3, `files[0].name` is `big.bin`. In the browser host `capabilities` is all false, so Choose Folder, Show in Finder and Move to Trash are hidden.
- **Enter key.** Repeat the scan with `"press=#scanRootInput=Enter"` instead of clicking Scan. Same result.
- **Invalid folder.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" files-invalid 'click=#filesTab' 'wait=#scanRootInput' "fill=#scanRootInput=$FIX/does-not-exist" 'click=#startScanBtn' 'wait=#scanWarning:not([hidden])' 'text=#scanWarningText'`. The warning reads "Folder not found. Check that the path exists." or "找不到该目录，请确认路径是否存在。", and the previous list stays.
- **Cancel.** Run `node "$SK/scripts/drive.mjs" "$URL" /disk "$EV" files-cancel 'click=#filesTab' 'wait=#scanRootInput' 'fill=#scanRootInput=/usr' 'click=#startScanBtn' 'wait=#cancelScanBtn' 'click=#cancelScanBtn' 'wait=#scanStatusBadge.status-cancelled'`. If the scan finishes before Cancel is visible, record `files-cancel` as not exercised and retry with a larger folder such as `/`.
- **Native actions (manual, Mac).** In the native detail window: Choose Folder opens the folder picker; Show in Finder reveals the file; Move to Trash asks for confirmation and the file ends up in the Trash. Use only fixture files you created.

## Gotchas

- Scan size is allocated space on disk, which can differ from logical size.
- Scanning `/` or the home folder is slow and skips unreadable folders; the summary then reports skipped folders. That is expected, not a failure.
- The browser host cannot reveal, trash or pick folders: `POST /api/disk/choose`, `/reveal` and `/trash` return 501 there.
- Closing the native detail window cancels a running scan. Not observable in the browser host.
