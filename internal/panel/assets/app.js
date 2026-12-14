// The panel: reads /api/state once a second and draws it, with no
// framework. The window is sized to the page through /api/fit.
(function () {
  "use strict";

  var $ = function (id) { return document.getElementById(id); };
  var GB = 1024 * 1024 * 1024;
  var MB = 1024 * 1024;

  var MESSAGES = {
    zh: {
      diskUsed: function (used, avail) { return "已用 " + used + "，可用 " + avail; },
      diskUnavailable: "容量暂不可用",
      downloading: "下载中",
      update: "更新",
      restartTo: "重启以更新到 ",
      newVersion: "新版本",
      translocated: "先把 Pulsewise 移到“应用程序”文件夹，它才能自己更新",
      readOnly: "Pulsewise 在只读的磁盘上，没法自己更新",
      downloadLine: "\n下载 ",
      restarting: "正在重启…",
      checkUpdates: "检查更新",
      upToDate: "已是最新版本 ",
      checkFailed: "检查更新失败"
    },
    en: {
      diskUsed: function (used, avail) { return "Used " + used + ", available " + avail; },
      diskUnavailable: "Capacity unavailable",
      downloading: "Downloading",
      update: "Update",
      restartTo: "Restart to update to ",
      newVersion: "New Version",
      translocated: "Move Pulsewise to the Applications folder so it can update itself",
      readOnly: "Pulsewise is on a read-only disk and cannot update itself",
      downloadLine: "\nDownload ",
      restarting: "Restarting…",
      checkUpdates: "Check for Updates",
      upToDate: "Up to date: ",
      checkFailed: "Update check failed"
    }
  };

  function messages() {
    var lang = (document.documentElement && document.documentElement.lang) || "";
    return lang.toLowerCase().indexOf("zh") === 0 ? MESSAGES.zh : MESSAGES.en;
  }

  function pct(v) { return Math.round(v) + "%"; }

  function size(bytes) {
    if (bytes >= GB) return (bytes / GB).toFixed(1) + " GB";
    return Math.round(bytes / MB) + " MB";
  }

  // Disk capacities use decimal units, as macOS storage settings do.
  function diskSize(bytes) {
    if (bytes >= 1e12) return (bytes / 1e12).toFixed(2) + " TB";
    if (bytes >= 1e9) return (bytes / 1e9).toFixed(1) + " GB";
    return Math.round(bytes / 1e6) + " MB";
  }

  // Network and disk rates use decimal SI units.
  function rate(bytesPerSec) {
    var v = Math.max(0, bytesPerSec || 0);
    if (v >= 1e9) return (v / 1e9).toFixed(2) + " GB/s";
    if (v >= 1e6) return (v / 1e6).toFixed(1) + " MB/s";
    if (v >= 1e3) return (v / 1e3).toFixed(1) + " KB/s";
    return Math.round(v) + " B/s";
  }

  // Fritsch–Butland monotone cubic Hermite spline: keeps horizontal crests at
  // peaks/troughs and prevents overshoot above peaks or below the baseline.
  function smoothLine(pts, precision = 1) {
    var n = pts.length;
    if (!n) return "";
    if (n === 1) return "M" + pts[0][0].toFixed(1) + "," + pts[0][1].toFixed(precision);
    var d = [], i;
    for (i = 0; i < n - 1; i++) {
      var dx = pts[i + 1][0] - pts[i][0];
      d.push(dx === 0 ? 0 : (pts[i + 1][1] - pts[i][1]) / dx);
    }
    var m = new Array(n);
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for (i = 1; i < n - 1; i++) {
      m[i] = d[i - 1] * d[i] <= 0 ? 0 : (2 * d[i - 1] * d[i]) / (d[i - 1] + d[i]);
    }
    var path = "M" + pts[0][0].toFixed(1) + "," + pts[0][1].toFixed(precision);
    for (i = 0; i < n - 1; i++) {
      var x0 = pts[i][0], y0 = pts[i][1], x1 = pts[i + 1][0], y1 = pts[i + 1][1];
      var dx3 = (x1 - x0) / 3;
      path += "C" + (x0 + dx3).toFixed(1) + "," + (y0 + m[i] * dx3).toFixed(precision) +
        " " + (x1 - dx3).toFixed(1) + "," + (y1 - m[i + 1] * dx3).toFixed(precision) +
        " " + x1.toFixed(1) + "," + y1.toFixed(precision);
    }
    return path;
  }

  function smoothArea(linePath, pts, baseY) {
    if (!linePath || pts.length < 2) return "";
    return linePath +
      "L" + pts[pts.length - 1][0].toFixed(1) + "," + baseY.toFixed(1) +
      "L" + pts[0][0].toFixed(1) + "," + baseY.toFixed(1) + "Z";
  }

  function renderDisk(d) {
    var available = d.total > 0;
    var usage = available ? Math.max(0, Math.min(100, d.used / d.total * 100)) : 0;
    $("diskValue").textContent = available ? pct(usage) : "–";
    $("diskUsed").textContent = available ? diskSize(d.used) : "–";
    $("diskTotal").textContent = available ? diskSize(d.total) : "–";
    $("diskAvailable").textContent = available ? diskSize(d.available) : "–";
    $("diskFill").style.width = usage + "%";
    var meter = $("diskMeter");
    meter.classList.toggle("low-space", available && usage >= 90);
    var m = messages();
    if (available) {
      meter.setAttribute("aria-valuenow", usage.toFixed(1));
      meter.setAttribute("aria-valuetext", m.diskUsed(pct(usage), diskSize(d.available)));
    } else {
      meter.removeAttribute("aria-valuenow");
      meter.setAttribute("aria-valuetext", m.diskUnavailable);
    }
  }

  var sparkWidth = 288;
  var sparkWindow = 16000;
  var sparkDelay = 2250;
  var sparkResetGap = 4000;
  var rateScaleEase = 600;
  var rateScaleMin = 1000;
  var pixelsPerMs = sparkWidth / sparkWindow;
  function sparkPlot(id) {
    return { line: $(id + "Spark"), area: $(id + "Area") };
  }
  var sparkPlots = ["cpu", "gpu"].map(sparkPlot);
  var scrollGroups = ["cpuPlot", "gpuPlot"].map($);
  // Both rate charts follow the CPU/GPU clock but keep separate scales.
  function rateChart(prefix, keys) {
    return {
      keys: keys,
      plots: keys.map(function (key) { return sparkPlot(prefix + key[0].toUpperCase() + key.slice(1)); }),
      plot: $(prefix + "Plot"), scale: $(prefix + "Scale"), peak: $(prefix + "Peak"),
      graph: null
    };
  }
  var netChart = rateChart("net", ["down", "up"]);
  var diskChart = rateChart("disk", ["write", "read"]);
  var rateCharts = [netChart, diskChart];
  var reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
  var nativeReducedMotion;
  var sparkState = null;
  var sparkClock = null;
  var sparkFrame = null;
  var lastSparkFrame = 0;

  function drawSpark(plot, pts, breaks, base, precision) {
    var line = "", area = "", start = 0;
    breaks.concat(pts.length).forEach(function (end) {
      var segment = pts.slice(start, end);
      var d = smoothLine(segment, precision);
      line += segment.length === 1 ? d + "L" + d.slice(1) : d;
      area += smoothArea(d, segment, base);
      start = end;
    });
    plot.line.setAttribute("d", line);
    plot.area.setAttribute("d", area);
  }

  function spark(plot, history, xs, breaks = []) {
    var pts = xs.map(function (x, i) {
      return [x, 26 - Math.max(0, Math.min(100, history[i])) * 0.24];
    });
    drawSpark(plot, pts, breaks, 26);
  }

  function sampleSpark(plot, history) {
    var n = 17, step = sparkWidth / (n - 1);
    var pad = Array(Math.max(0, n - history.length)).fill(history[0] || 0);
    spark(plot, pad.concat(history.slice(-n)), Array.from({ length: n }, function (_, i) { return i * step; }));
  }

  function moveSparks(offset) {
    var transform = "translate(" + offset.toFixed(3) + " 0)";
    scrollGroups.forEach(function (group) { group.setAttribute("transform", transform); });
    rateCharts.forEach(function (chart) {
      if (chart.graph) chart.plot.setAttribute("transform", transform);
    });
  }

  function drawRates(chart, history, xs, breaks, times) {
    var peaks = history.map(function (p) { return Math.max(0, p[chart.keys[0]] || 0, p[chart.keys[1]] || 0); });
    var reference = peaks.reduce(function (m, p) { return Math.max(m, p); }, rateScaleMin);
    chart.plots.forEach(function (plot, i) {
      var key = chart.keys[i];
      var pts = xs.map(function (x, j) {
        return [x, 30 - 28 * (Math.max(0, history[j][key] || 0) / reference)];
      });
      drawSpark(plot, pts, breaks, 30, times ? 8 : 1);
    });
    if (times) {
      var edges = times.map(function (at, i) {
        return {
          start: i > 0 && !breaks.includes(i) ? times[i - 1] : at,
          end: i + 1 < times.length && !breaks.includes(i + 1) ? times[i + 1] : at
        };
      });
      chart.graph = { times: times, peaks: peaks, reference: reference, edges: edges };
    } else {
      chart.graph = null;
    }
    if (!times) setRateScale(chart, 1, Math.max(0, ...peaks));
  }

  function sampleNetwork(history) {
    var n = 17, step = sparkWidth / (n - 1);
    var slice = history.slice(-n);
    var win = Array(n - slice.length).fill({ down: 0, up: 0 }).concat(slice);
    drawRates(netChart, win, Array.from({ length: n }, function (_, i) { return i * step; }), [], null);
    netChart.plot.setAttribute("transform", "translate(0.000 0)");
  }

  function drawDiskRates(s) {
    // Disk points arrive newest first. Keep actual spacing across the
    // transition from five-second background polls to one-second polls.
    var history = (s.diskIO || []).slice().reverse();
    var latest = history[history.length - 1];
    $("diskWrite").textContent = latest ? rate(latest.write) : "–";
    $("diskRead").textContent = latest ? rate(latest.read) : "–";
    var times = history.map(function (p) { return s.at - p.age * 1000; });
    var xs = history.map(function (p) { return sparkWidth - p.age * 1000 * pixelsPerMs; });
    drawRates(diskChart, history, xs, [], latest ? times : null);
    if (!latest) {
      diskChart.peak.textContent = "–";
      diskChart.visiblePeak = undefined;
    }
  }

  function setRateScale(chart, factor, peak) {
    if (factor !== chart.factor) {
      chart.scale.setAttribute("transform", "translate(0 30) scale(1 " + factor + ") translate(0 -30)");
      chart.factor = factor;
    }
    if (peak !== chart.visiblePeak) {
      chart.peak.textContent = rate(peak);
      chart.visiblePeak = peak;
    }
  }

  function scaleRates(chart, right, animate) {
    var graph = chart.graph;
    if (!graph) return;
    var left = right - sparkWindow, scale = rateScaleMin, peak = 0;
    for (var i = 0; i < graph.times.length; i++) {
      var at = graph.times[i], value = graph.peaks[i];
      if (left <= at && at <= right) peak = Math.max(peak, value);
      var edge = graph.edges[i];
      var distance = Math.max(left - edge.end, edge.start - right, 0);
      if (distance && (!animate || distance >= rateScaleEase)) continue;
      // Keep the peak's scale while either of its spline segments is visible.
      var t = 1 - distance / rateScaleEase;
      scale = Math.max(scale, rateScaleMin + (value - rateScaleMin) * t * t * (3 - 2 * t));
    }
    setRateScale(chart, graph.reference / scale, peak);
  }

  function stopSpark() {
    if (sparkFrame !== null) cancelAnimationFrame(sparkFrame);
    sparkFrame = null;
    sparkClock = null;
  }

  function sparkTime(now) {
    return sparkClock.at + Math.max(0, now - sparkClock.now);
  }

  function scrollSparks(now) {
    var right = Math.min(sparkTime(now), sparkState.at);
    moveSparks((sparkState.at - right) * pixelsPerMs);
    for (var chart of rateCharts) scaleRates(chart, right, true);
    lastSparkFrame = now;
    if (right < sparkState.at && sparkFrame === null) {
      sparkFrame = requestAnimationFrame(function (frameTime) {
        sparkFrame = null;
        if (document.visibilityState === "hidden" || frameTime - lastSparkFrame > sparkResetGap) {
          stopSpark();
          return;
        }
        scrollSparks(frameTime);
      });
    }
  }

  function renderSparks(s, force) {
    var histories = [s.cpu.history || [], s.gpu.history || []];
    var net = s.network || {};
    var network = Array.isArray(net.history) ? net.history : [];
    var times = s.loadHistoryAt;
    var previous = sparkState;
    sparkState = s;
    if (!force && previous && previous.at === s.at && s.at > 0) return;
    drawDiskRates(s);

    if (!Array.isArray(times) || !times.length ||
        times[times.length - 1] !== s.at || histories.some(function (h) { return h.length !== times.length; })) {
      stopSpark();
      moveSparks(0);
      sparkPlots.forEach(function (plot, i) { sampleSpark(plot, histories[i]); });
      sampleNetwork(network);
      return;
    }

    var now = performance.now();
    var visible = document.visibilityState !== "hidden";
    var animate = !(nativeReducedMotion ?? reducedMotion.matches);
    if (!visible || !animate) stopSpark();
    var gap = previous ? s.at - previous.at : 0;
    if (visible && animate) {
      if (!sparkClock || gap < 0 || gap > sparkResetGap ||
          Math.abs(s.at - sparkDelay - sparkTime(now)) > sparkResetGap) {
        sparkClock = { at: s.at - sparkDelay, now: now };
      } else if (sparkTime(now) > previous.at) {
        // If a delivery arrived after the curve ran out of samples, resume
        // from the held position instead of skipping over the unseen interval.
        sparkClock = { at: previous.at, now: now };
      }
    }

    var first = times.length - 1;
    while (first > 0 && times[first] > times[first - 1]) first--;
    var sampleTimes = times.slice(first);
    var xs = sampleTimes.map(function (at) { return sparkWidth + (at - s.at) * pixelsPerMs; });
    var breaks = [];
    for (var i = 1; i < sampleTimes.length; i++) {
      if (sampleTimes[i] - sampleTimes[i - 1] > sparkResetGap) breaks.push(i);
    }
    if (network.length === times.length) {
      drawRates(netChart, network.slice(first), xs, breaks, sampleTimes);
    } else {
      sampleNetwork(network);
    }
    var delay = animate ? sparkDelay : 0;
    var left = sparkWidth - (sparkWindow + delay) * pixelsPerMs;
    var pad = xs[0] > left;
    if (pad) {
      xs.unshift(left);
      breaks = breaks.map(function (i) { return i + 1; });
    }
    sparkPlots.forEach(function (plot, i) {
      var values = histories[i].slice(first);
      if (pad) values.unshift(values[0]);
      spark(plot, values, xs, breaks);
    });
    if (visible && animate) {
      scrollSparks(now);
    } else {
      moveSparks(delay * pixelsPerMs);
      for (var chart of rateCharts) scaleRates(chart, s.at - delay, animate);
    }
  }

  function motionChanged() {
    stopSpark();
    if (sparkState) renderSparks(sparkState, true);
  }
  if (typeof reducedMotion.addEventListener === "function") {
    reducedMotion.addEventListener("change", motionChanged);
  } else if (typeof reducedMotion.addListener === "function") {
    reducedMotion.addListener(motionChanged);
  }
  window.addEventListener("pulsewise:reduced-motion", function (event) {
    if (nativeReducedMotion === event.detail) return;
    var previous = nativeReducedMotion ?? reducedMotion.matches;
    nativeReducedMotion = event.detail;
    if (previous !== nativeReducedMotion) motionChanged();
  });

  // memory's stacked area, 288×40 with 0 at the foot and the total at the
  // top. One more point than fits is drawn, the newest past the right
  // edge; the group then slides a step left over the second, so each new
  // sample glides in where the last one ended.
  function area(history, total) {
    var n = 17, step = 288 / (n - 2), H = 40;
    var h = history.slice(-n);
    while (h.length && h.length < n) h.unshift(h[0]);
    if (!h.length || total <= 0) return;
    var y = function (v) { return H - Math.min(v / total, 1) * H; };
    var base = h.map(function () { return H; });
    var app = h.map(function (p) { return y(p.app); });
    var wired = h.map(function (p) { return y(p.app + p.wired); });
    var comp = h.map(function (p) { return y(p.app + p.wired + p.compressed); });
    $("memAppArea").setAttribute("d", band(app, base, step));
    $("memWiredArea").setAttribute("d", band(wired, app, step));
    $("memCompArea").setAttribute("d", band(comp, wired, step));

    var g = $("memArea");
    g.style.transition = "none";
    g.style.transform = "translateX(0)";
    g.getBoundingClientRect();
    g.style.transition = "transform 1s linear";
    g.style.transform = "translateX(" + (-step).toFixed(2) + "px)";
  }

  // the band between two curves, each drawn smooth through its points
  function band(top, bottom, step) {
    var pts = function (ys) { return ys.map(function (v, i) { return [i * step, v]; }); };
    var back = pts(bottom).reverse();
    return curve(pts(top), "M") + curve(back, "L") + "Z";
  }

  function curve(p, start) {
    var d = start + p[0][0].toFixed(1) + "," + p[0][1].toFixed(1);
    for (var i = 1; i < p.length; i++) {
      var m = ((p[i - 1][0] + p[i][0]) / 2).toFixed(1);
      d += "C" + m + "," + p[i - 1][1].toFixed(1) + " " + m + "," + p[i][1].toFixed(1) +
        " " + p[i][0].toFixed(1) + "," + p[i][1].toFixed(1);
    }
    return d;
  }

  function render(s) {
    var c = s.cpu, g = s.gpu, m = s.memory;

    $("cpuValue").textContent = pct(c.usage);
    $("cpuUser").textContent = pct(c.user);
    $("cpuSys").textContent = pct(c.system);

    $("gpuValue").textContent = g.usage < 0 ? "–" : pct(g.usage);
    $("gpuModel").textContent = g.model || "–";
    $("gpuCores").textContent = g.cores > 0 ? String(g.cores) : "–";
    renderSparks(s, false);

    $("memUsed").textContent = (m.used / GB).toFixed(1);
    $("memTotal").textContent = String(Math.round(m.total / GB));
    area(m.history || [], m.total);
    $("memApp").textContent = size(m.app);
    $("memWired").textContent = size(m.wired);
    $("memComp").textContent = size(m.compressed);
    $("memSwap").textContent = size(m.swap);

    renderDisk(s.disk);
    var net = s.network || {};
    $("netDown").textContent = rate(net.down);
    $("netUp").textContent = rate(net.up);
    fit();
  }

  var fitted = 0;
  function fit() {
    var h = Math.ceil(document.body.getBoundingClientRect().height);
    if (h === fitted) return;
    fitted = h;
    post("/api/fit", { height: h });
  }

  function post(path, body) {
    return fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body || {})
    }).catch(function () {});
  }

  var pollGeneration = 0, requested = 0, rendered = 0;
  function tick() {
    var generation = pollGeneration;
    var request = ++requested;
    fetch("/api/state", { cache: "no-store" })
      .then(function (r) { return r.json(); })
      .then(function (s) {
        if (generation !== pollGeneration || request <= rendered) return;
        rendered = request;
        render(s);
      })
      .catch(function () {});
    fetch("/api/update", { cache: "no-store" })
      .then(function (r) { return r.json(); })
      .then(function (u) {
        if (generation === pollGeneration) renderUpdate(u);
      })
      .catch(function () {});
  }

  // the update's state (internal/update's Status), a pill at the header's
  // right: what it does is the button's do; drawn again only when it
  // changes, so a hover isn't lost each second
  var shown = "";
  function renderUpdate(u) {
    renderCheck(u);
    var m = messages();
    var label = "", title = "", act = "", busy = false;
    switch (u.state) {
      case "downloading":
        label = m.downloading + (u.total > 0 ? " " + Math.floor(u.done / u.total * 100) + "%" : "…");
        busy = true;
        break;
      case "ready":
        label = m.update;
        act = "restart";
        title = m.restartTo + u.latest + (u.notes ? "\n\n" + u.notes : "");
        break;
      case "available":
        label = m.newVersion;
        act = "page";
        title = (u.stuck === "translocated" ? m.translocated : m.readOnly) + m.downloadLine + u.latest;
        break;
    }
    var key = [label, title, act, busy].join("\n");
    if (key === shown) return;
    shown = key;
    var el = $("update");
    $("updateLabel").textContent = label;
    el.title = title;
    el.dataset.do = act;
    el.classList.toggle("busy", busy);
    el.hidden = label === "";
  }

  // the check button beside the pill: it spins while the feed is asked,
  // and for a moment after a click, as a check often ends within one tick
  var checkShown = "", lastUpdate = { state: "off" }, spinUntil = 0;
  function renderCheck(u) {
    lastUpdate = u;
    var m = messages();
    var view = {
      hidden: u.state === "off",
      spinning: u.state === "checking" || Date.now() < spinUntil,
      title: u.state === "current" ? m.upToDate + u.current
        : u.state === "error" ? m.checkFailed
        : m.checkUpdates
    };
    var key = JSON.stringify(view);
    if (key === checkShown) return;
    checkShown = key;
    var el = $("checkUpdate");
    el.hidden = view.hidden;
    el.title = view.title;
    el.classList.toggle("spinning", view.spinning);
  }

  $("checkUpdate").addEventListener("click", function () {
    spinUntil = Date.now() + 700;
    renderCheck(lastUpdate);
    post("/api/update/check");
  });

  $("openDetails").addEventListener("click", function () { post("/api/memory/open"); });

  $("update").addEventListener("click", function () {
    var el = $("update");
    if (el.dataset.do === "restart") {
      el.classList.add("busy");
      $("updateLabel").textContent = messages().restarting;
      // the app quits; if it couldn't, the next tick draws the pill again
      post("/api/update/restart").then(function () { shown = ""; });
    } else if (el.dataset.do === "page") {
      post("/api/update/page");
    }
  });

  function bindOpen(id, endpoint) {
    var el = $(id);
    el.addEventListener("click", function () { post(endpoint); });
    el.addEventListener("keydown", function (e) {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        post(endpoint);
      }
    });
  }

  bindOpen("memMetric", "/api/memory/open");
  bindOpen("diskMetric", "/api/disk/open");

  $("quit").addEventListener("click", function () { post("/api/quit"); });

  // WebKit reports the panel hidden while its window is ordered out, so
  // nothing polls or redraws when nobody can see it
  var timer = null;
  function start() {
    if (timer !== null || document.visibilityState === "hidden") return;
    timer = setInterval(tick, 1000);
  }
  function stop() {
    pollGeneration++;
    stopSpark();
    if (timer === null) return;
    clearInterval(timer);
    timer = null;
  }
  function resume() {
    if (document.visibilityState === "hidden") return stop();
    if (timer === null) {
      sparkState = null;
      tick();
    }
    start();
  }
  document.addEventListener("visibilitychange", resume);
  window.addEventListener("pagehide", stop);
  window.addEventListener("pageshow", resume);
  // one draw even while hidden, so the window is fitted before it first shows
  tick();
  start();
})();
