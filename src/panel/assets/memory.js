(function () {
  "use strict";

  const { $, el, setText, trimRows, memory, memorySize: size, processes: renderProcesses, appRow, isVisible } = panelUI;

  var MESSAGES = {
    zh: {
      appsCount: function (n) { return n + " 个应用"; },
      procsCount: function (n) { return n + " 个进程"; },
      emptyApps: "暂无可统计的应用进程"
    },
    en: {
      appsCount: function (n) { return n + (n === 1 ? " app" : " apps"); },
      procsCount: function (n) { return n + (n === 1 ? " process" : " processes"); },
      emptyApps: "No application processes reported"
    }
  };

  function messages() {
    return panelUI.zh() ? MESSAGES.zh : MESSAGES.en;
  }

  var appRows = new Map();
  var latestUnattributed = [];
  var unattributedOpen = false;
  var timer = null;
  const expand = row => renderProcesses(row.list, row.procs);

  function renderApps(apps, msg) {
    var list = $("appList");
    setText($("appCount"), msg.appsCount(apps.length));

    if (!apps.length) {
      if (appRows.size || !list.children.length) {
        list.textContent = "";
        list.appendChild(el("div", "empty-state"));
      }
      setText(list.children[0], msg.emptyApps);
      appRows.clear();
      return;
    }

    var nextRows = new Map();
    var maxMem = apps[0].memory || 0;
    for (var i = 0; i < apps.length; i++) {
      var app = apps[i];
      var entry = appRows.get(app.name) || appRow(app.name, expand);
      nextRows.set(app.name, entry);
      entry.procs = app.processes || [];
      setText(entry.count, msg.procsCount(entry.procs.length));
      setText(entry.total, size(app.memory));
      var pct = maxMem > 0 ? Math.max(2, Math.min(100, app.memory / maxMem * 100)) : 0;
      entry.fill.style.width = pct.toFixed(1) + "%";
      if (!entry.list.hidden) expand(entry);
      var target = list.children[i];
      if (target !== entry.item) list.insertBefore(entry.item, target || null);
    }
    trimRows(list, apps.length);
    appRows = nextRows;
  }

  function syncUnattributedVisibility() {
    var card = $("unattributedCard");
    var toggle = $("unattributedToggle");
    var list = $("unattributedList");
    card.classList.toggle("expanded", unattributedOpen);
    toggle.setAttribute("aria-expanded", String(unattributedOpen));
    list.hidden = !unattributedOpen;
  }

  function render(d) {
    var m = (d && d.memory) || {};
    var msg = messages();

    memory(m, true);
    renderApps((d && d.apps) || [], msg);

    var unattr = latestUnattributed = (d && d.unattributed) || [];
    var card = $("unattributedCard");
    if (!unattr.length) {
      card.hidden = true;
      $("unattributedList").textContent = "";
      return;
    }
    card.hidden = false;
    $("unattributedCount").textContent = msg.procsCount(unattr.length);
    $("unattributedMem").textContent = size((d && d.unattributedMemory) || 0);
    if (unattributedOpen) renderProcesses($("unattributedList"), unattr);
    syncUnattributedVisibility();
  }

  $("unattributedToggle").addEventListener("click", function () {
    unattributedOpen = !unattributedOpen;
    if (unattributedOpen) renderProcesses($("unattributedList"), latestUnattributed);
    syncUnattributedVisibility();
  });

  function tick() {
    fetch("/api/memory", { cache: "no-store" })
      .then(function (r) { return r.json(); })
      .then(render)
      .catch(function () {});
  }

  function startPolling() {
    if (timer !== null || !isVisible()) return;
    tick();
    timer = setInterval(tick, 1000);
  }

  function stopPolling() {
    if (timer === null) return;
    clearInterval(timer);
    timer = null;
  }

  document.addEventListener("visibilitychange", function () {
    if (isVisible()) {
      startPolling();
    } else {
      stopPolling();
    }
  });
  window.addEventListener("pagehide", stopPolling);
  window.addEventListener("beforeunload", stopPolling);

  startPolling();
})();
