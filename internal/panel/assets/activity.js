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

  // Like the overview, the chart trails the newest sample by a fixed delay
  // and slides between samples, so each one glides in instead of jumping.
  const span = 60000, pxPerMs = 480 / span, delay = 2250, resetGap = 4000;
  const scaleEase = 600, scaleMin = 1000;
  const motion = matchMedia("(prefers-reduced-motion: reduce)");
  let graph = null, clock = null, frame = null, lastFrame = 0;

  function stopScroll() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    clock = null;
  }

  // Ease the scale toward a peak as it nears the window, and keep it while
  // either of its segments is still visible.
  function place(right, animate) {
    const left = right - span;
    let scale = scaleMin;
    graph.times.forEach((at, i) => {
      const start = graph.times[i + 1] ?? at, end = graph.times[i - 1] ?? at;
      const distance = Math.max(left - end, start - right, 0);
      if (distance && (!animate || distance >= scaleEase)) return;
      const t = 1 - distance / scaleEase;
      scale = Math.max(scale, scaleMin + (graph.peaks[i] - scaleMin) * t * t * (3 - 2 * t));
    });
    $("ioPlot").setAttribute("transform", "translate(" + ((graph.at - right) * pxPerMs).toFixed(3) +
      " 63) scale(1 " + graph.reference / scale + ") translate(0 -63)");
  }

  function scroll(now) {
    const right = Math.min(clock.at + Math.max(0, now - clock.now), graph.at);
    place(right, true);
    lastFrame = now;
    if (right >= graph.at || frame !== null) return;
    frame = requestAnimationFrame(next => {
      frame = null;
      if (document.hidden || next - lastFrame > resetGap) stopScroll();
      else scroll(next);
    });
  }

  function chart(d) {
    const points = d && d.available ? d.history : [];
    for (const key of ["Read", "Write"]) {
      $("io" + key).textContent = points.length ? rate(points[0][key.toLowerCase()]) : "–";
    }
    if (!points.length) {
      stopScroll();
      graph = null;
      $("ioReadLine").setAttribute("d", "");
      $("ioWriteLine").setAttribute("d", "");
      return;
    }
    const previous = graph;
    if (previous && previous.at === d.at) return;
    const times = points.map(p => d.at - p.age * 1000);
    const peaks = points.map(p => Math.max(p.read, p.write));
    graph = { at: d.at, times, peaks, reference: Math.max(scaleMin, ...peaks) };
    for (const key of ["Read", "Write"]) {
      const field = key.toLowerCase();
      $("io" + key + "Line").setAttribute("d", points.map((p, i) => (i ? "L" : "M") +
        (480 + (times[i] - d.at) * pxPerMs).toFixed(1) + " " +
        (63 - p[field] / graph.reference * 61).toFixed(1)).join(" "));
    }
    if (motion.matches) {
      stopScroll();
      place(d.at, false);
      return;
    }
    const now = performance.now();
    const shown = clock && clock.at + Math.max(0, now - clock.now);
    if (!clock || d.at < previous.at || d.at - previous.at > resetGap ||
        Math.abs(d.at - delay - shown) > resetGap) {
      clock = { at: d.at - delay, now };
    } else if (shown > previous.at) {
      // The curve ran out of samples and held; resume from where it stopped.
      clock = { at: previous.at, now };
    }
    scroll(now);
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
      chart(data);
      render();
    } catch (_) {
      if (seq !== generation) return;
      data = { available: false, apps: [] };
      chart(null);
      render();
    } finally {
      if (seq === generation) loading = false;
    }
  }

  function stop() {
    stopScroll();
    graph = null;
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
