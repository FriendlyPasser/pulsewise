# Pulsewise verification map

This directory is the maintained source for verifying Pulsewise's user-facing behavior. Read this index, then use the matching feature file as the recipe. The harness commands are defined in [../SKILL.md](../SKILL.md).

## Baseline preconditions

- macOS. On any other OS the app does not build; only `node tools/check_panel.js` runs, and it is not an app run.
- Launch the browser host with `$SK/helpers/web.sh launch "$RUN"` and set `URL` as SKILL.md shows.
- `$SK/helpers/web.sh doctor "$RUN"` prints `doctor: OK`.
- Evidence goes to `$EV` (`.audit/verify-pulsewise/<run-id>/`).
- Never drive an instance this verification run did not start. Never start the native app while the user's own Pulsewise runs.

## Driving conventions

- Drive pages with `node "$SK/helpers/drive.mjs" "$URL" <path> "$EV" <name> [steps...]`.
- Use the element ids listed in each recipe; they come from `internal/panel/assets/*.html`.
- Labels differ by language: the browser host picks zh-CN or English from macOS preferred languages. Assert ids and numbers, or accept both labels (each recipe lists them).
- Pages poll once a second while visible. Use `wait=` on the element that changes, not a fixed sleep, except where a recipe says otherwise.
- The browser host keeps state in memory only; a new launch starts clean.

## Proof and skip reporting

- Capture the action and the resulting state (before/after screenshots, step log, API cross-check).
- Record feature id, entry point, commit and host (browser or native) with every artifact.
- Report an unreachable path with the attempted command and the unmet precondition.
- Do not report a native-only entry point as verified through the browser host.

## Feature entry contract

Each feature file starts with an H1 and one paragraph, then exactly four H2 sections: `Sub-features`, `How to get to it (user POV)`, `Driving it with <harness>`, `Gotchas`.

## Features

- [Overview panel](./overview-panel.md): live CPU, GPU, memory, startup disk, disk activity and network readings.
- [Memory by app](./memory-by-app.md): the memory detail page ranking apps by footprint, with per-process expansion.
- [Disk activity](./disk-activity.md): apps ranked by bytes read or written over 1 min to 24 h.
- [Large files](./large-files.md): scan a folder for the 100 largest files, cancel, and native-only reveal/trash.
- [Menu bar and right-click menu](./menu-bar.md): tray bars, tooltip, Menu Bar Display, Open at Login, updates, quit. Native only, manual on a Mac.
