(function () {
  "use strict";

  const { $, el, diskSize, diskCapacity, isVisible } = panelUI;

  var MESSAGES = {
    zh: {
      presets: {
        downloads: "下载",
        desktop: "桌面",
        documents: "文稿",
        home: "个人目录"
      },
      states: {
        idle: "就绪",
        scanning: "扫描中",
        completed: "已完成",
        cancelled: "已取消",
        error: "扫描失败"
      },
      scan: "开始扫描",
      rescan: "重新扫描",
      idleHint: "选择目录后点击“开始扫描”以查找占用空间的大文件。",
      scanningHint: function (files, dirs, bytes) {
        return "已扫描 " + files + " 个文件（" + dirs + " 个目录，共 " + bytes + "）…";
      },
      completedHint: function (count) {
        return count > 0 ? "已列出占用最大的 " + count + " 个文件。" : "扫描完成。";
      },
      cancelledHint: "扫描已取消。",
      errorHint: "无法读取选定目录。",
      scopeMeta: function (root) { return "范围：" + root; },
      timeMeta: function (at, dur) { return at ? ("时间：" + at + " · 用时 " + dur) : ("用时 " + dur); },
      totalsMeta: function (files, dirs, bytes) {
        return files + " 个文件 · " + dirs + " 个目录 · 实占 " + bytes;
      },
      cancelledWarning: "扫描已提前取消，以下仅展示取消前已扫描到的部分结果。",
      skippedWarning: function (n) {
        return "有 " + n + " 个目录因权限受限或无法读取被跳过，结果可能不完整。";
      },
      truncatedNote: function (limit) {
        return "仅按实际磁盘占用展示前 " + limit + " 个文件。";
      },
      moreSkipped: function (n) { return "… 以及另外 " + n + " 个无法访问的目录"; },
      filesCount: function (n) { return n + " 项"; },
      emptyIdle: "尚未扫描目录",
      emptyScanning: "正在扫描文件…",
      emptyDone: "该目录中未找到占用本地空间的文件",
      revealInFinder: "在 Finder 中显示",
      revealFailed: "无法在 Finder 中显示该文件（可能已被移动或删除）。",
      moveToTrash: "移到废纸篓",
      trashConfirmTitle: "将此文件移到废纸篓？",
      trashConfirmNote: "之后可在废纸篓中恢复。",
      cancel: "取消",
      trashFailed: function (reason) {
        return reason ? "无法移到废纸篓：" + reason : "无法移到废纸篓。";
      },
      scanRequestFailed: "无法开始扫描，请检查目录路径是否存在且有权限读取。",
      scanErrors: {
        invalid_root: "请输入有效的绝对路径或以 ~/ 开头的路径。",
        not_found: "找不到该目录，请确认路径是否存在。",
        not_dir: "该路径不是目录，请选择文件夹。",
        permission: "没有权限访问该目录。"
      },
      allocatedTitle: function (alloc, logical) {
        return "实际磁盘占用 " + alloc + "（逻辑大小 " + logical + "）";
      }
    },
    en: {
      presets: {
        downloads: "Downloads",
        desktop: "Desktop",
        documents: "Documents",
        home: "Home"
      },
      states: {
        idle: "Ready",
        scanning: "Scanning",
        completed: "Completed",
        cancelled: "Cancelled",
        error: "Failed"
      },
      scan: "Scan",
      rescan: "Rescan",
      idleHint: "Choose a folder and click Scan to find large files.",
      scanningHint: function (files, dirs, bytes) {
        return "Scanned " + files + " files across " + dirs + " folders (" + bytes + ")…";
      },
      completedHint: function (count) {
        return count > 0 ? "Showing " + count + " largest files." : "Scan complete.";
      },
      cancelledHint: "Scan cancelled.",
      errorHint: "Unable to read the selected folder.",
      scopeMeta: function (root) { return "Scope: " + root; },
      timeMeta: function (at, dur) { return at ? ("Time: " + at + " · " + dur) : ("Duration: " + dur); },
      totalsMeta: function (files, dirs, bytes) {
        return files + " files · " + dirs + " folders · " + bytes + " on disk";
      },
      cancelledWarning: "Scan was cancelled early. Results below are partial.",
      skippedWarning: function (n) {
        return n + (n === 1 ? " folder" : " folders") + " could not be accessed and were skipped; results may be incomplete.";
      },
      truncatedNote: function (limit) {
        return "Showing the top " + limit + " files by allocated disk space.";
      },
      moreSkipped: function (n) { return "… and " + n + (n === 1 ? " more inaccessible folder" : " more inaccessible folders"); },
      filesCount: function (n) { return n + (n === 1 ? " item" : " items"); },
      emptyIdle: "No folder scanned yet",
      emptyScanning: "Scanning files…",
      emptyDone: "No files using local disk space were found",
      revealInFinder: "Show in Finder",
      revealFailed: "Unable to reveal this file in Finder (it may have been moved or removed).",
      moveToTrash: "Move to Trash",
      trashConfirmTitle: "Move this file to the Trash?",
      trashConfirmNote: "You can restore it from the Trash later.",
      cancel: "Cancel",
      trashFailed: function (reason) {
        return reason ? "Couldn't move to Trash: " + reason : "Couldn't move to Trash.";
      },
      scanRequestFailed: "Unable to start scan. Check that the folder exists and is readable.",
      scanErrors: {
        invalid_root: "Enter a valid absolute path or a path starting with ~/.",
        not_found: "Folder not found. Check that the path exists.",
        not_dir: "This path is not a folder. Choose a directory instead.",
        permission: "Permission denied for this folder."
      },
      allocatedTitle: function (alloc, logical) {
        return "Allocated " + alloc + " on disk (logical size " + logical + ")";
      }
    }
  };

  function messages() {
    return panelUI.zh() ? MESSAGES.zh : MESSAGES.en;
  }

  function formatDuration(ms) {
    if (!ms || ms < 1000) return Math.max(0, Math.round(ms || 0)) + " ms";
    if (ms < 60000) return (ms / 1000).toFixed(1) + "s";
    var totalSec = Math.round(ms / 1000);
    return Math.floor(totalSec / 60) + "m " + (totalSec % 60) + "s";
  }

  function pad2(n) { return n < 10 ? "0" + n : String(n); }

  function formatTime(ms) {
    if (!ms || ms <= 0) return "";
    var d = new Date(ms);
    return pad2(d.getHours()) + ":" + pad2(d.getMinutes()) + ":" + pad2(d.getSeconds());
  }

  var timer = null;
  var inputInitialized = false;
  var lastScan = null;
  const input = $("scanRootInput");
  let capabilities = {};
  var clientError = "";
  var mutationEpoch = 0;
  var refreshSeq = 0;
  var choosingDir = false;
  var pendingTrash = null;

  function syncActionButtons(scanning) {
    $("startScanBtn").disabled = scanning || choosingDir;
    $("chooseDirBtn").disabled = scanning || choosingDir;
    $("cancelScanBtn").hidden = !scanning;
  }

  function stopPolling() {
    if (timer === null) return;
    clearInterval(timer);
    timer = null;
  }

  function setRoot(path) {
    input.value = path;
    inputInitialized = true;
    const current = path.trim();
    for (const chip of $("scopePresets").children) chip.classList.toggle("active", chip.dataset.path === current);
  }

  function renderPresets(presets, msg) {
    const container = $("scopePresets");
    const current = input.value.trim();
    presets.forEach(({ id, path }, i) => {
      let chip = container.children[i];
      if (!chip) {
        chip = container.appendChild(el("button", "preset-chip"));
        chip.type = "button";
        chip.addEventListener("click", () => {
          clientError = "";
          setRoot(chip.dataset.path);
          if (lastScan) renderScan(lastScan);
        });
      }
      chip.dataset.path = chip.title = path;
      panelUI.setText(chip, msg.presets[id] || path);
      chip.classList.toggle("active", path === current);
    });
    panelUI.trimRows(container, presets.length);
  }

  function showRevealError(message) {
    $("revealError").textContent = message;
    $("revealError").hidden = !message;
  }

  async function post(action, body = {}) {
    const response = await fetch("/api/disk/" + action, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body)
    });
    if (!response.ok) {
      // Only scan and trash errors are structured. Other endpoints use plain text.
      let problem;
      try { problem = JSON.parse(await response.text()); } catch (_) {}
      throw problem || new Error(action);
    }
    if (action !== "reveal") return response.json();
  }

  async function revealFile(path) {
    showRevealError("");
    try { await post("reveal", { path }); }
    catch (_) { showRevealError(messages().revealFailed); }
  }

  function openTrashConfirm(file) {
    var msg = messages();
    pendingTrash = file;
    $("trashConfirmTitle").textContent = msg.trashConfirmTitle;
    $("trashConfirmName").textContent = file.name;
    $("trashConfirmSize").textContent = diskSize(file.size);
    $("trashConfirmPath").textContent = file.path;
    $("trashConfirmNote").textContent = msg.trashConfirmNote;
    $("trashCancelBtn").textContent = msg.cancel;
    $("trashConfirmBtn").textContent = msg.moveToTrash;
    $("trashConfirmBtn").disabled = false;
    $("trashConfirm").hidden = false;
    $("trashCancelBtn").focus();
  }

  function closeTrashConfirm() {
    pendingTrash = null;
    $("trashConfirm").hidden = true;
  }

  async function moveToTrash() {
    if (!pendingTrash || $("trashConfirmBtn").disabled) return;
    $("trashConfirmBtn").disabled = true;
    showRevealError("");
    const epoch = ++mutationEpoch;
    try {
      const scan = await post("trash", { path: pendingTrash.path });
      if (epoch === mutationEpoch) renderScan(scan);
    } catch (err) {
      showRevealError(messages().trashFailed(err.error || ""));
    } finally {
      closeTrashConfirm();
    }
  }

  function actionButton(actions, label, callback, cls = "reveal-btn") {
    const button = actions.appendChild(el("button", cls, label));
    button.type = "button";
    button.addEventListener("click", callback);
    return button;
  }

  // Progress counters can change every poll while the top 100 stay the same.
  // The available actions also depend on scan state, host and language.
  let shownFiles = [], shownActions = "";
  function renderFiles(scan, msg) {
    const files = scan.files || [];
    const scanning = scan.state === "scanning";
    const trash = capabilities.trash && !scanning;
    const actionsKey = [msg.revealInFinder, capabilities.reveal, trash].join("|");
    if (files.length && shownActions === actionsKey && files.length === shownFiles.length &&
        files.every((file, i) => {
          const old = shownFiles[i];
          return file.path === old.path && file.name === old.name && file.dir === old.dir &&
            file.size === old.size && file.logicalSize === old.logicalSize && file.protected === old.protected;
        })) return;
    shownFiles = files;
    shownActions = actionsKey;

    const list = $("fileList");
    list.textContent = "";
    $("fileListMeta").textContent = scan.state === "idle" ? "–" : msg.filesCount(files.length);
    if (!files.length) {
      const text = scan.state === "idle" ? msg.emptyIdle : scanning ? msg.emptyScanning : msg.emptyDone;
      list.appendChild(el("div", "empty-state", text));
      return;
    }
    for (const file of files) {
      const item = list.appendChild(el("div", "file-item"));
      const top = item.appendChild(el("div", "file-row-top"));
      top.appendChild(el("span", "file-name", file.name)).title = file.path;
      const actions = top.appendChild(el("span", "file-actions"));
      const size = actions.appendChild(el("span", "file-size", diskSize(file.size)));
      if (typeof file.logicalSize === "number" && file.logicalSize !== file.size) {
        size.title = msg.allocatedTitle(size.textContent, diskSize(file.logicalSize));
      }
      if (capabilities.reveal) {
        actionButton(actions, msg.revealInFinder, () => revealFile(file.path)).title = file.path;
      }
      if (trash && !file.protected) {
        actionButton(actions, msg.moveToTrash, () => openTrashConfirm(file), "reveal-btn trash-btn");
      }
      item.appendChild(el("div", "file-dir", file.dir)).title = file.dir;
      const fill = item.appendChild(el("span", "file-bar")).appendChild(el("span", "file-bar-fill"));
      const width = files[0].size ? Math.max(2, Math.min(100, file.size / files[0].size * 100)) : 0;
      fill.style.width = width.toFixed(1) + "%";
    }
  }

  function renderScan(scan) {
    lastScan = scan;
    var msg = messages();
    var state = scan.state || "idle";
    var scanning = state === "scanning";
    var files = scan.files || [];

    syncActionButtons(scanning);
    $("startScanBtn").textContent = (state === "completed" || state === "cancelled" || state === "error") ? msg.rescan : msg.scan;

    var badge = $("scanStatusBadge");
    badge.textContent = msg.states[state] || state;
    badge.className = "status-badge status-" + state;

    $("scanStatusCard").classList.toggle("status-scanning", scanning);
    const totals = [scan.scannedFiles || 0, scan.scannedDirs || 0, diskSize(scan.scannedBytes || 0)];
    $("scanStatusText").textContent = scanning ? msg.scanningHint(...totals)
      : state === "completed" ? msg.completedHint(files.length) : msg[state + "Hint"] || msg.idleHint;
    $("scanMetaRow").hidden = state === "idle";
    if (state !== "idle") {
      $("scanScopeMeta").textContent = msg.scopeMeta(scan.root || "");
      $("scanTimeMeta").textContent = msg.timeMeta(formatTime(scan.finishedAt || scan.startedAt), formatDuration(scan.elapsedMs));
      $("scanTotalsMeta").textContent = msg.totalsMeta(...totals);
    }

    var warningParts = [];
    if (clientError) {
      warningParts.push(clientError);
    } else if (state === "error") {
      if (scan.error) warningParts.push(scan.error);
    } else {
      if (state === "cancelled") {
        warningParts.push(msg.cancelledWarning);
      }
      if ((scan.skippedDirs || 0) > 0) {
        warningParts.push(msg.skippedWarning(scan.skippedDirs));
      } else if (scan.incomplete && state !== "cancelled") {
        warningParts.push(msg.skippedWarning(1));
      }
      if (scan.truncated) {
        warningParts.push(msg.truncatedNote(scan.limit || 100));
      }
    }

    $("scanWarning").hidden = !warningParts.length;
    $("scanWarningText").textContent = warningParts.join(" ");
    const skipped = $("skippedList");
    const samples = clientError || !warningParts.length ? [] : scan.skippedSamples || [];
    skipped.textContent = "";
    skipped.hidden = !samples.length;
    for (const path of samples) skipped.appendChild(el("li", "", path));
    const extra = scan.skippedDirs - samples.length;
    if (samples.length && extra > 0) skipped.appendChild(el("li", "", msg.moreSkipped(extra)));

    renderFiles(scan, msg);
    if (!scanning || !isVisible() || $("filesPane").hidden) stopPolling();
    else if (timer === null) timer = setInterval(refresh, 300);
  }

  async function refresh() {
    const seq = ++refreshSeq, epoch = mutationEpoch;
    try {
      const response = await fetch("/api/disk", { cache: "no-store" });
      const data = await response.json();
      if (seq !== refreshSeq || epoch !== mutationEpoch) return;
      const scan = data.scan || { state: "idle" };
      if (scan.id && scan.id < lastScan?.id) return;
      capabilities = data.capabilities || {};
      $("chooseDirBtn").hidden = !capabilities.chooseDir;
      diskCapacity(data.disk, true);
      const initial = scan.root || data.defaultRoot;
      if (!inputInitialized && initial) setRoot(initial);
      renderPresets(data.presets || [], messages());
      renderScan(scan);
    } catch (_) {
      // The next poll retries transient read failures.
    }
  }

  async function startScan() {
    stopPolling();
    clientError = "";
    showRevealError("");
    const epoch = ++mutationEpoch;
    try {
      const scan = await post("scan", { root: input.value.trim() });
      if (epoch !== mutationEpoch) return;
      if (scan.root) setRoot(scan.root);
      renderScan(scan);
    } catch (err) {
      if (epoch !== mutationEpoch) return;
      clientError = messages().scanErrors[err.code] || messages().scanRequestFailed;
      if (lastScan) renderScan(lastScan);
    }
  }

  $("startScanBtn").addEventListener("click", startScan);
  input.addEventListener("keydown", e => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (lastScan?.state !== "scanning") startScan();
  });
  input.addEventListener("input", () => {
    clientError = "";
    setRoot(input.value);
  });

  $("cancelScanBtn").addEventListener("click", async () => {
    stopPolling();
    const epoch = ++mutationEpoch;
    try {
      const scan = await post("cancel");
      if (epoch === mutationEpoch) renderScan(scan);
    } catch (_) {
      if (epoch === mutationEpoch) refresh();
    }
  });

  $("chooseDirBtn").addEventListener("click", async () => {
    if (choosingDir) return;
    choosingDir = true;
    syncActionButtons(lastScan?.state === "scanning");
    try {
      const res = await post("choose", { initial: input.value.trim() });
      if (res?.path && !res.cancelled) {
        setRoot(res.path);
        startScan();
      }
    } catch (_) {
      // The user can still enter the path manually.
    } finally {
      choosingDir = false;
      syncActionButtons(lastScan?.state === "scanning");
    }
  });

  $("trashCancelBtn").addEventListener("click", closeTrashConfirm);
  $("trashConfirmBtn").addEventListener("click", moveToTrash);
  $("trashConfirm").addEventListener("click", function (e) {
    if (e.target === $("trashConfirm")) closeTrashConfirm();
  });
  document.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && pendingTrash) {
      e.preventDefault();
      closeTrashConfirm();
    }
  });

  var activity = createDiskActivity();

  function pause() {
    activity.stop();
    stopPolling();
  }

  function resume() {
    pause();
    if (!isVisible()) return;
    if (!$("activityPane").hidden) activity.start();
    refresh();
  }

  function selectPane(files) {
    $("filesPane").hidden = !files;
    $("activityPane").hidden = files;
    $("filesTab").setAttribute("aria-pressed", String(files));
    $("activityTab").setAttribute("aria-pressed", String(!files));
    resume();
  }

  $("activityTab").addEventListener("click", function () { selectPane(false); });
  $("filesTab").addEventListener("click", function () { selectPane(true); });
  document.addEventListener("visibilitychange", resume);
  window.addEventListener("pagehide", pause);
  window.addEventListener("pageshow", function (e) { if (e.persisted) resume(); });
  window.addEventListener("beforeunload", pause);
  selectPane(false);
})();
