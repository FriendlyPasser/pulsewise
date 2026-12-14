// The disk page owns visibility. Only a visible activity pane renews the
// sampler's one-second mode, and a slow request cannot queue more polls.
function createDiskActivity($, el, size) {
  "use strict";
  const zh = document.documentElement.lang.startsWith("zh");
  const windows = { "1m": 60, "5m": 300, "1h": 3600, "24h": 86400 };
  let period = "5m", sort = "write", timer = null, generation = 0;
  let data = null, loading = false;
  const rows = new Map();
  const rate = bytes => size(Math.round(bytes)) + "/s";
  const compare = (a, b) => b[sort] - a[sort] || a.name.localeCompare(b.name) || (a.pid || 0) - (b.pid || 0);

  function chart(points) {
    let peak = 1000;
    for (const p of points) peak = Math.max(peak, p.read, p.write);
    for (const key of ["Read", "Write"]) {
      const field = key.toLowerCase();
      $("io" + key).textContent = points.length ? rate(points[0][field]) : "–";
      const line = points.map((p, i) => (i ? "L" : "M") + (480 - p.age * 8).toFixed(1) +
        " " + (63 - p[field] / peak * 61).toFixed(1)).join(" ");
      $("io" + key + "Line").setAttribute("d", line);
    }
  }

  function processes(row) {
    row.list.textContent = "";
    for (const p of row.procs) {
      const line = el("div", "proc-row io-cols");
      const info = el("span", "proc-info");
      info.appendChild(el("span", "proc-name", p.name)).title = p.name;
      info.appendChild(el("span", "proc-pid", "PID " + p.pid));
      line.appendChild(info);
      line.appendChild(el("span", "", size(p[sort])));
      line.appendChild(el("span", "proc-mem", rate(p[sort + "Rate"])));
      row.list.appendChild(line);
    }
  }

  // Keep the button and its expanded state when an app changes rank.
  function newRow(name) {
    const item = el("div", "app-item");
    const button = item.appendChild(el("button", "app-row"));
    const cols = button.appendChild(el("span", "io-cols"));
    const main = cols.appendChild(el("span", "app-main"));
    const chevron = main.appendChild(el("span", "row-chevron", "›"));
    chevron.setAttribute("aria-hidden", "true");
    main.appendChild(el("span", "app-name", name || (zh ? "其他进程" : "Other processes"))).title = name;
    const total = cols.appendChild(el("span", "app-mem"));
    const speed = cols.appendChild(el("span", "section-meta"));
    const fill = button.appendChild(el("span", "app-bar")).appendChild(el("span", "app-bar-fill"));
    const list = item.appendChild(el("div", "proc-list"));
    const row = { item, button, chevron, total, speed, fill, list, procs: [] };
    list.hidden = true;
    button.setAttribute("aria-expanded", "false");
    button.addEventListener("click", () => {
      list.hidden = !list.hidden;
      if (!list.hidden) processes(row);
      item.classList.toggle("expanded", !list.hidden);
      button.setAttribute("aria-expanded", String(!list.hidden));
    });
    return row;
  }

  function render() {
    const container = $("ioList");
    const apps = data ? data.apps.filter(app => app[sort] > 0).sort(compare) : [];
    const active = new Set(apps.map(app => app.name));
    for (const [name, row] of rows) {
      if (active.has(name)) continue;
      container.removeChild(row.item);
      rows.delete(name);
    }
    apps.forEach((app, i) => {
      if (!rows.has(app.name)) rows.set(app.name, newRow(app.name));
      const row = rows.get(app.name);
      row.total.textContent = size(app[sort]);
      row.speed.textContent = rate(app[sort + "Rate"]);
      row.fill.style.width = (app[sort] / apps[0][sort] * 100).toFixed(2) + "%";
      row.procs = (app.processes || []).filter(p => p[sort] > 0).sort(compare);
      row.button.disabled = !row.procs.length;
      row.chevron.textContent = row.button.disabled ? "" : "›";
      if (!row.list.hidden) processes(row);
      if (container.children[i] !== row.item) container.insertBefore(row.item, container.children[i] || null);
    });
    const empty = $("ioEmpty");
    empty.hidden = apps.length > 0;
    if (data && !data.available) empty.textContent = zh ? "暂时无法读取进程数据" : "Process counters unavailable";
    else if (!data || !data.seconds) empty.textContent = zh ? "正在采样…" : "Collecting samples…";
    else empty.textContent = zh ? "这段时间未记录到相关读写" : "No matching activity in this period";
    const seconds = data && data.seconds;
    let note = "";
    if (seconds && seconds < windows[period]) {
      const elapsed = seconds < 60 ? seconds + (zh ? " 秒" : "s") : Math.floor(seconds / 60) + (zh ? " 分钟" : " min");
      note = zh ? " · 已监控 " + elapsed : " · " + elapsed + " tracked";
    }
    $("ioCoverage").textContent = note;
    $("ioCoverage").hidden = !note;
  }

  async function refresh() {
    if (loading) return;
    loading = true;
    const seq = generation;
    try {
      const response = await fetch("/api/disk/activity?window=" + period, { cache: "no-store" });
      if (!response.ok) throw new Error("Disk activity unavailable");
      const next = await response.json();
      if (seq !== generation) return;
      data = next;
      chart(data.available ? data.history : []);
      render();
    } catch (_) {
      if (seq !== generation) return;
      data = { available: false, apps: [] };
      chart([]);
      render();
    } finally {
      if (seq === generation) loading = false;
    }
  }

  function stop() {
    generation++;
    loading = false;
    if (timer !== null) clearInterval(timer);
    timer = null;
  }

  for (const key of Object.keys(windows)) {
    $("io" + key).addEventListener("click", () => {
      if (period === key) return;
      $("io" + period).setAttribute("aria-pressed", "false");
      period = key;
      $("io" + period).setAttribute("aria-pressed", "true");
      generation++;
      loading = false;
      data = null;
      render();
      refresh();
    });
  }
  for (const key of ["Read", "Write"]) {
    $("sort" + key).addEventListener("click", () => {
      sort = key.toLowerCase();
      $("sortRead").setAttribute("aria-pressed", String(sort === "read"));
      $("sortWrite").setAttribute("aria-pressed", String(sort === "write"));
      $("ioRank").classList.toggle("reading", sort === "read");
      render();
    });
  }
  return {
    start() {
      if (timer !== null) return;
      refresh();
      timer = setInterval(refresh, 1000);
    },
    stop
  };
}
