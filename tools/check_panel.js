// Exercise the embedded panel and memory detail scripts with real markup IDs.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const assets = path.join(__dirname, "../internal/panel/assets");

function runPageScripts(page, context) {
  const html = fs.readFileSync(path.join(assets, page), "utf8");
  for (const [, src] of html.matchAll(/<script src="([^"]+)">/g)) {
    vm.runInNewContext(fs.readFileSync(path.join(assets, src), "utf8"), context, { filename: src });
  }
}

function makeNode(tag, id) {
  const classes = new Set();
  const attributes = new Map();
  const listeners = new Map();
  const children = [];
  let text = "";
  const node = {
    tagName: tag.toUpperCase(),
    id: id || "",
    value: "",
    disabled: false,
    style: {},
    dataset: {},
    title: "",
    type: "",
    hidden: false,
    children,
    get className() { return Array.from(classes).join(" "); },
    set className(value) {
      classes.clear();
      for (const part of String(value || "").split(/\s+/)) {
        if (part) classes.add(part);
      }
    },
    get textContent() { return text; },
    set textContent(value) {
      text = String(value);
      if (value === "") children.length = 0;
    },
    classList: {
      toggle(name, on) {
        const next = on === undefined ? !classes.has(name) : !!on;
        if (next) classes.add(name); else classes.delete(name);
        return next;
      },
      contains(name) { return classes.has(name); },
      add(name) { classes.add(name); },
      delete(name) { classes.delete(name); },
    },
    setAttribute(name, value) { attributes.set(name, String(value)); },
    getAttribute(name) { return attributes.get(name); },
    removeAttribute(name) { attributes.delete(name); },
    addEventListener(type, fn) {
      const list = listeners.get(type) || [];
      list.push(fn);
      listeners.set(type, list);
    },
    dispatchEvent(type, event) {
      for (const fn of listeners.get(type) || []) fn(event || {});
    },
    click() { node.dispatchEvent("click", {}); },
    focus() { makeNode.focused = node; },
    appendChild(child) { children.push(child); return child; },
    insertBefore(child, target) {
      const from = children.indexOf(child);
      if (from !== -1) children.splice(from, 1);
      const to = target === null ? children.length : children.indexOf(target);
      assert.notEqual(to, -1);
      children.splice(to, 0, child);
      return child;
    },
    removeChild(child) {
      const at = children.indexOf(child);
      assert.notEqual(at, -1);
      children.splice(at, 1);
      return child;
    },
    getBoundingClientRect() { return { height: 40 }; },
  };
  return node;
}

function collectElements(htmlPath) {
  const html = fs.readFileSync(path.join(assets, htmlPath), "utf8");
  const elements = new Map();
  for (const match of html.matchAll(/\bid="([^"]+)"/g)) {
    elements.set(match[1], makeNode("div", match[1]));
  }
  return elements;
}

const flush = () => new Promise(setImmediate);

async function checkOverviewPanel() {
  const elements = collectElements("index.html");
  let disk = { total: 1e12, used: 750e9, available: 250e9 };
  let network = { down: 1500000, up: 42000, history: [{ down: 1500000, up: 42000 }] };
  let updateStatus = { state: "off" };
  let tick;
  const timers = new Map();
  const docListeners = new Map();
  let stateFetches = 0;
  let fits = 0;
  let memoryOpens = 0;
  let diskOpens = 0;
  let updateChecks = 0;

  const context = {
    matchMedia() { return { matches: false, addEventListener() {} }; },
    window: { addEventListener() {} },
    document: {
      documentElement: { lang: "zh-CN" },
      visibilityState: "visible",
      getElementById(id) { assert(elements.has(id), "missing markup ID: " + id); return elements.get(id); },
      body: { getBoundingClientRect() { return { height: 600 }; } },
      addEventListener(type, fn) {
        const list = docListeners.get(type) || [];
        list.push(fn);
        docListeners.set(type, list);
      },
    },
    fetch(url) {
      if (url === "/api/state") stateFetches++;
      if (url === "/api/fit") fits++;
      if (url === "/api/memory/open") memoryOpens++;
      if (url === "/api/disk/open") diskOpens++;
      if (url === "/api/update/check") updateChecks++;
      const state = url === "/api/update" ? updateStatus : {
        cpu: { usage: 20, user: 15, system: 5, idle: 80 },
        gpu: { usage: -1 },
        memory: { used: 4e9, total: 8e9, app: 2e9, wired: 1e9, compressed: 1e9, swap: 0 },
        disk,
        network,
      };
      return Promise.resolve({ json() { return Promise.resolve(state); } });
    },
    setInterval(callback) {
      tick = callback;
      const id = timers.size + 1;
      timers.set(id, callback);
      return id;
    },
    clearInterval(id) { timers.delete(id); },
  };

  runPageScripts("index.html", context);
  const el = id => elements.get(id);

  await flush();
  assert.equal(el("diskRead").textContent, "–");
  assert.equal(el("diskWrite").textContent, "–");
  assert.equal(el("diskPeak").textContent, "–");
  assert.equal(el("diskValue").textContent, "75%");
  assert.equal(el("diskUsed").textContent, "750.0 GB");
  assert.equal(el("diskTotal").textContent, "1.00 TB");
  assert.equal(el("diskAvailable").textContent, "250.0 GB");
  assert.equal(el("diskFill").style.width, "75%");
  assert.equal(el("diskMeter").getAttribute("aria-valuenow"), "75.0");
  assert.equal(el("diskMeter").getAttribute("aria-valuetext"), "已用 75%，可用 250.0 GB");
  assert.equal(el("diskMeter").classList.contains("low-space"), false);
  assert.equal(fits, 1, "the panel must resize after rendering disk capacity");

  el("memMetric").click();
  await flush();
  assert.equal(memoryOpens, 1, "clicking the memory section must open the detail window");

  let prevented = false;
  el("memMetric").dispatchEvent("keydown", { key: "Enter", preventDefault() { prevented = true; } });
  await flush();
  assert.equal(prevented, true);
  assert.equal(memoryOpens, 2, "pressing Enter on the memory section must open the detail window");

  el("diskMetric").click();
  await flush();
  assert.equal(diskOpens, 1, "clicking the disk section must open the disk detail window");

  let diskPrevented = false;
  el("diskMetric").dispatchEvent("keydown", { key: "Enter", preventDefault() { diskPrevented = true; } });
  await flush();
  assert.equal(diskPrevented, true);
  assert.equal(diskOpens, 2, "pressing Enter on the disk section must open the disk detail window");

  for (const [used, expected, warning] of [[899e9, "90%", false], [900e9, "90%", true], [1e12, "100%", true], [0, "0%", false]]) {
    disk = { total: 1e12, used, available: 1e12 - used };
    tick();
    await flush();
    assert.equal(el("diskValue").textContent, expected);
    assert.equal(el("diskMeter").classList.contains("low-space"), warning);
  }

  // A failed sample must clear a previous reading, including the warning.
  disk = { total: 1e12, used: 1e12, available: 0 };
  tick();
  await flush();
  disk = { total: 0, used: 0, available: 0 };
  tick();
  await flush();
  for (const id of ["diskValue", "diskUsed", "diskTotal", "diskAvailable"]) {
    assert.equal(el(id).textContent, "–");
  }
  assert.equal(el("diskFill").style.width, "0%");
  assert.equal(el("diskMeter").classList.contains("low-space"), false);
  assert.equal(el("diskMeter").getAttribute("aria-valuenow"), undefined);
  assert.equal(el("diskMeter").getAttribute("aria-valuetext"), "容量暂不可用");

  disk = { total: 2e12, used: 1.5e12, available: 500e9 };
  tick();
  await flush();
  assert.equal(el("diskValue").textContent, "75%");
  assert.equal(el("diskUsed").textContent, "1.50 TB");
  assert.equal(el("diskAvailable").textContent, "500.0 GB");

  assert.equal(el("checkUpdate").hidden, true, "a dev build must hide the check button");

  updateStatus = { state: "current", current: "0.1.0" };
  tick();
  await flush();
  assert.equal(el("checkUpdate").hidden, false);
  assert.equal(el("checkUpdate").title, "已是最新版本 0.1.0");
  assert.equal(el("checkUpdate").classList.contains("spinning"), false);

  el("checkUpdate").click();
  await flush();
  assert.equal(updateChecks, 1, "clicking the check button must ask for a check");
  assert.equal(el("checkUpdate").classList.contains("spinning"), true, "the check button must spin after a click");

  updateStatus = { state: "error" };
  tick();
  await flush();
  assert.equal(el("checkUpdate").title, "检查更新失败");

  el("openDetails").click();
  await flush();
  assert.equal(memoryOpens, 3, "clicking the gear must open the detail window");

  // Update states in Simplified Chinese.
  updateStatus = { state: "downloading", done: 50, total: 100 };
  tick();
  await flush();
  assert.equal(el("updateLabel").textContent, "下载中 50%");
  assert.equal(el("update").hidden, false);

  updateStatus = { state: "ready", latest: "0.2.0", notes: "Fix" };
  tick();
  await flush();
  assert.equal(el("updateLabel").textContent, "更新");
  assert.equal(el("update").title, "重启以更新到 0.2.0\n\nFix");

  updateStatus = { state: "available", latest: "0.2.0", stuck: "translocated" };
  tick();
  await flush();
  assert.equal(el("updateLabel").textContent, "新版本");
  assert.equal(el("update").title, "先把 Pulsewise 移到“应用程序”文件夹，它才能自己更新\n下载 0.2.0");

  // English localization checks.
  context.document.documentElement.lang = "en";
  disk = { total: 1e12, used: 750e9, available: 250e9 };
  updateStatus = { state: "downloading", done: 50, total: 100 };
  tick();
  await flush();
  assert.equal(el("diskMeter").getAttribute("aria-valuetext"), "Used 75%, available 250.0 GB");
  assert.equal(el("updateLabel").textContent, "Downloading 50%");

  updateStatus = { state: "downloading", done: 0, total: 0 };
  tick();
  await flush();
  assert.equal(el("updateLabel").textContent, "Downloading…");

  updateStatus = { state: "available", latest: "0.2.0", stuck: "translocated" };
  tick();
  await flush();
  assert.equal(el("updateLabel").textContent, "New Version");
  assert.equal(el("update").title, "Move Pulsewise to the Applications folder so it can update itself\nDownload 0.2.0");

  updateStatus = { state: "available", latest: "0.2.0", stuck: "readonly" };
  tick();
  await flush();
  assert.equal(el("update").title, "Pulsewise is on a read-only disk and cannot update itself\nDownload 0.2.0");

  updateStatus = { state: "ready", latest: "0.2.0", notes: "Fix" };
  disk = { total: 0, used: 0, available: 0 };
  tick();
  await flush();
  assert.equal(el("diskMeter").getAttribute("aria-valuetext"), "Capacity unavailable");
  assert.equal(el("updateLabel").textContent, "Update");
  assert.equal(el("update").title, "Restart to update to 0.2.0\n\nFix");

  el("update").click();
  await flush();
  assert.equal(el("updateLabel").textContent, "Restarting…");

  // Network rate formatting across B/s, KB/s, MB/s, GB/s and smooth adaptive curves.
  const parsePts = id => {
    const raw = el(id).getAttribute("d");
    assert(raw && !raw.includes("NaN") && !raw.includes("Infinity"), id + " must be a finite path: " + raw);
    const startMatch = raw.match(/^M(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)/);
    assert(startMatch, id + " must start with M command: " + raw);
    let rest = raw.slice(startMatch[0].length);
    const pts = [{ x: Number(startMatch[1]), y: Number(startMatch[2]) }];
    const segs = [];
    const segRe = /^C(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?) (-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?) (-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)/;
    while (rest.length > 0) {
      const m = rest.match(segRe);
      assert(m, id + " must consist only of cubic Bezier segments: " + rest);
      const seg = {
        c1x: Number(m[1]),
        c1y: Number(m[2]),
        c2x: Number(m[3]),
        c2y: Number(m[4]),
        x: Number(m[5]),
        y: Number(m[6]),
      };
      for (const v of Object.values(seg)) assert(Number.isFinite(v), "non-finite coord in " + id);
      const prev = pts[pts.length - 1];
      const lo = Math.min(prev.y, seg.y) - 0.11;
      const hi = Math.max(prev.y, seg.y) + 0.11;
      assert(seg.c1y >= lo && seg.c1y <= hi, id + " c1y overshoots segment bounds: " + JSON.stringify({ prev, seg }));
      assert(seg.c2y >= lo && seg.c2y <= hi, id + " c2y overshoots segment bounds: " + JSON.stringify({ prev, seg }));
      segs.push(seg);
      pts.push({ x: seg.x, y: seg.y });
      rest = rest.slice(m[0].length);
    }
    assert.equal(pts.length, 17, id + " must render 17 anchor points");
    pts.segs = segs;
    return pts;
  };

  const assertAreaClosed = (areaId, lineId, baseY) => {
    const lineD = el(lineId).getAttribute("d");
    const areaD = el(areaId).getAttribute("d");
    assert(areaD && areaD.startsWith(lineD), areaId + " must trace " + lineId);
    const suffix = "L288.0," + baseY.toFixed(1) + "L0.0," + baseY.toFixed(1) + "Z";
    assert(areaD.endsWith(suffix), areaId + " must close at baseline " + suffix + ", got: " + areaD);
  };

  assert.equal(el("netDown").textContent, "1.5 MB/s");
  assert.equal(el("netUp").textContent, "42.0 KB/s");
  assert.equal(el("netPeak").textContent, "1.5 MB/s");
  assert.equal(parsePts("netDownSpark")[16].y, 2);
  assertAreaClosed("netDownArea", "netDownSpark", 30);
  assertAreaClosed("netUpArea", "netUpSpark", 30);
  parsePts("cpuSpark");
  assertAreaClosed("cpuArea", "cpuSpark", 26);
  parsePts("gpuSpark");
  assertAreaClosed("gpuArea", "gpuSpark", 26);

  network = { down: 512, up: 2.5e9, history: [{ down: 512, up: 2.5e9 }] };
  tick();
  await flush();
  assert.equal(el("netDown").textContent, "512 B/s");
  assert.equal(el("netUp").textContent, "2.50 GB/s");
  assert.equal(el("netPeak").textContent, "2.50 GB/s");
  assert.equal(parsePts("netUpSpark")[16].y, 2);

  // Adaptive Y-axis scales up for a spike, then rescales down when it scrolls out.
  const spikeHistory = Array.from({ length: 16 }, () => ({ down: 5e6, up: 1e6 }));
  spikeHistory.unshift({ down: 10e6, up: 2e6 });
  network = { down: 5e6, up: 1e6, history: spikeHistory };
  tick();
  await flush();
  assert.equal(el("netPeak").textContent, "10.0 MB/s");
  let downPts = parsePts("netDownSpark");
  assert.equal(downPts[0].y, 2);
  assert.equal(downPts[16].y, 16);

  network = {
    down: 2000,
    up: 1000,
    history: Array.from({ length: 17 }, () => ({ down: 2000, up: 1000 })),
  };
  tick();
  await flush();
  assert.equal(el("netPeak").textContent, "2.0 KB/s");
  downPts = parsePts("netDownSpark");
  const upPts = parsePts("netUpSpark");
  assert.equal(downPts[16].y, 2);
  assert.equal(upPts[16].y, 16);

  // Alternating high-low waveform must have horizontal tangents at interior crests/troughs.
  network = {
    down: 800000,
    up: 35000,
    history: Array.from({ length: 17 }, (_, i) => ({
      down: i % 2 === 0 ? 800000 : 1300000,
      up: 35000,
    })),
  };
  tick();
  await flush();
  const sawPts = parsePts("netDownSpark");
  for (let i = 1; i < 16; i++) {
    assert.equal(sawPts.segs[i - 1].c2y, sawPts[i].y, "incoming tangent at crest/trough " + i + " must be horizontal");
    assert.equal(sawPts.segs[i].c1y, sawPts[i].y, "outgoing tangent at crest/trough " + i + " must be horizontal");
  }
  assertAreaClosed("netDownArea", "netDownSpark", 30);
  assertAreaClosed("netUpArea", "netUpSpark", 30);

  // All-zero and missing network data render a flat baseline without NaN.
  network = { down: 0, up: 0, history: [{ down: 0, up: 0 }] };
  tick();
  await flush();
  assert.equal(el("netDown").textContent, "0 B/s");
  assert.equal(el("netUp").textContent, "0 B/s");
  assert.equal(el("netPeak").textContent, "0 B/s");
  for (const pt of parsePts("netDownSpark")) assert.equal(pt.y, 30);
  for (const pt of parsePts("netUpSpark")) assert.equal(pt.y, 30);
  assertAreaClosed("netDownArea", "netDownSpark", 30);
  assertAreaClosed("netUpArea", "netUpSpark", 30);

  network = undefined;
  tick();
  await flush();
  assert.equal(el("netDown").textContent, "0 B/s");
  assert.equal(el("netUp").textContent, "0 B/s");
  assert.equal(el("netPeak").textContent, "0 B/s");
  for (const pt of parsePts("netDownSpark")) assert.equal(pt.y, 30);
  for (const pt of parsePts("netUpSpark")) assert.equal(pt.y, 30);

  const setVisibility = state => {
    context.document.visibilityState = state;
    for (const fn of docListeners.get("visibilitychange") || []) fn();
  };
  const runSeconds = n => { for (let i = 0; i < n; i++) for (const cb of Array.from(timers.values())) cb(); };

  assert.equal(timers.size, 1, "a visible panel must poll");
  setVisibility("hidden");
  assert.equal(timers.size, 0, "a hidden panel must stop polling");
  const hiddenFetches = stateFetches;
  runSeconds(5);
  await flush();
  assert.equal(stateFetches, hiddenFetches, "a hidden panel must not fetch");

  setVisibility("visible");
  assert.equal(stateFetches, hiddenFetches + 1, "showing the panel must fetch at once");
  assert.equal(timers.size, 1, "showing the panel must resume polling");
  setVisibility("visible");
  assert.equal(timers.size, 1, "a repeated visible event must not stack timers");
  runSeconds(2);
  assert.equal(stateFetches, hiddenFetches + 3);
}

async function checkLoadScroll(motionAPI = "modern") {
  const elements = collectElements("index.html");
  const docListeners = new Map();
  const winListeners = new Map();
  const frames = new Map();
  let now = 0;
  let at = 100000;
  let beforeSleep;
  let wokeAt;
  let id = 0;
  let tick;
  let reject = false;
  let mediaChange;
  let stateRequests = 0;
  const media = { matches: false };
  if (motionAPI === "legacy") {
    media.addListener = fn => { mediaChange = fn; };
  } else {
    media.addEventListener = (event, fn) => {
      assert.equal(event, "change");
      mediaChange = fn;
    };
  }
  const setReducedMotion = matches => {
    if (motionAPI === "native") {
      winListeners.get("pulsewise:reduced-motion")({ detail: matches });
    } else {
      media.matches = matches;
      mediaChange(media);
    }
  };
  const document = {
    visibilityState: "visible",
    body: { getBoundingClientRect() { return { height: 600 }; } },
    getElementById(id) { return elements.get(id); },
    addEventListener(type, fn) { docListeners.set(type, fn); },
  };
  const snapshot = () => {
    const times = [];
    const cpu = [], gpu = [], network = [];
    for (let t = 80000; t <= at; t += 1000) {
      if (t > beforeSleep && t < wokeAt) continue;
      times.push(t);
      cpu.push(t === 99000 ? 100 : t >= wokeAt ? 35 : 20);
      gpu.push(t === 99000 ? 50 : 10);
      network.push({ down: t === 99000 ? 10000 : 2500, up: t === 113000 ? 8000 : 1500 });
    }
    return {
      at,
      loadHistoryAt: times.slice(-21),
      cpu: { usage: at === 100000 ? 20 : 35, history: cpu.slice(-21) },
      gpu: { usage: 10, history: gpu.slice(-21) },
      network: { ...network.at(-1), history: network.slice(-21) },
      diskIO: [
        { age: 0, read: 2000, write: 4500000 },
        { age: 1, read: 500, write: 15000 },
        { age: 6, read: 800000, write: 3000 },
      ],
      memory: {},
      disk: {},
    };
  };
  const context = {
    document,
    window: { addEventListener(type, fn) { winListeners.set(type, fn); } },
    matchMedia(query) { assert.equal(query, "(prefers-reduced-motion: reduce)"); return media; },
    performance: { now: () => now },
    requestAnimationFrame(fn) { frames.set(++id, fn); return id; },
    cancelAnimationFrame(id) { frames.delete(id); },
    setInterval(fn) { tick = fn; return ++id; },
    clearInterval() { tick = null; },
    fetch(url) {
      if (url === "/api/state") {
        stateRequests++;
        if (reject) return Promise.reject(new Error("missed poll"));
      }
      return Promise.resolve({ json: () => Promise.resolve(url === "/api/state" ? snapshot() : { state: "off" }) });
    },
  };
  const frame = time => {
    now = time;
    const work = [...frames.values()];
    frames.clear();
    for (const fn of work) fn(now);
  };
  const get = (id, key) => elements.get(id).getAttribute(key);
  const offset = id => Number(get(id, "transform").match(/translate\(([-.\d]+)/)[1]);
  const scaleFactor = () => Number(get("netScale", "transform").match(/scale\(1 ([^)]+)\)/)[1]);
  const netPeak = () => elements.get("netPeak").textContent;
  const networkEdgeY = x => {
    const localX = x - offset("netPlot");
    let start;
    for (const command of get("netDownSpark", "d").matchAll(/([MCL])([^MCL]+)/g)) {
      const points = command[2].trim().split(/ +/).map(point => point.split(",").map(Number));
      const end = points.at(-1);
      if (command[1] === "C" && start[0] <= localX && localX <= end[0]) {
        const t = (localX - start[0]) / (end[0] - start[0]);
        const u = 1 - t;
        const y = u ** 3 * start[1] + 3 * u ** 2 * t * points[0][1] +
          3 * u * t ** 2 * points[1][1] + t ** 3 * end[1];
        return 30 + (y - 30) * scaleFactor();
      }
      start = end;
    }
    assert.fail("expected a continuous network segment at the viewport edge");
  };
  const peak = () => {
    // The 100% point has a y coordinate of exactly 2 and the neighboring
    // controls may have the same y; match only cubic segment endpoints.
    const d = get("cpuSpark", "d");
    const match = d.match(/C[^ ]+ [^ ]+ ([-.\d]+),2\.0(?=C|$)/);
    assert(match, d);
    return Number(match[1]) + offset("cpuPlot");
  };
  const visibility = state => {
    document.visibilityState = state;
    docListeners.get("visibilitychange")();
  };

  runPageScripts("index.html", context);
  await flush();
  const pathBefore = get("cpuSpark", "d");
  const netPathBefore = get("netDownSpark", "d");
  const diskPathBefore = get("diskWriteSpark", "d");
  assert.match(diskPathBefore, /^M180.0,.*270.0,.*288.0,/, "keep five-second spacing from background sampling");
  assert.equal(elements.get("diskRead").textContent, "2.0 KB/s");
  assert.equal(elements.get("diskWrite").textContent, "4.5 MB/s");
  assert.equal(elements.get("diskPeak").textContent, "800.0 KB/s", "disk peak uses its own viewport");
  assert.equal(frames.size, 1, "CPU, GPU, disk and network share a frame loop");
  assert.equal(offset("cpuPlot"), 40.5);
  assert(scaleFactor() > 1 && scaleFactor() < 4, "scale eases in before the spike's spline enters the viewport");
  frame(500);
  assert.equal(offset("cpuPlot"), 31.5);
  assert.equal(offset("cpuPlot"), offset("gpuPlot"));
  assert.equal(offset("cpuPlot"), offset("netPlot"));
  assert.equal(offset("cpuPlot"), offset("diskPlot"));
  assert.equal(get("diskWriteSpark", "d"), diskPathBefore, "do not rebuild disk curves between polls");
  assert.equal(get("cpuSpark", "d"), pathBefore, "frames must not regenerate the curve");
  const enteringY = networkEdgeY(288);
  assert(enteringY >= 2, `entering network curve crosses the scale ceiling: y=${enteringY}`);

  assert.equal(scaleFactor(), 1, "the interpolated edge must fit even while the peak sample is offscreen");
  assert.equal(netPeak(), "2.5 KB/s");
  frame(1000);
  assert.equal(scaleFactor(), 1);
  reject = true;
  tick();
  await flush();
  frame(1500);
  assert.equal(scaleFactor(), 1);
  assert.equal(get("netDownSpark", "d"), netPathBefore, "scale animation must not rebuild network path data");
  assert.equal(offset("cpuPlot"), 13.5, "a missed poll must not stop the delayed animation");
  frame(2000);
  assert.equal(scaleFactor(), 1);
  assert.equal(netPeak(), "10.0 KB/s", "peak reflects the visible window");
  const peakBefore = peak();
  reject = false;
  at += 2000;
  tick();
  await flush();
  assert.equal(elements.get("cpuValue").textContent, "35%", "the number does not use the chart delay");
  assert.equal(peak(), peakBefore, "redrawing the history must preserve onscreen peak position");
  assert.notEqual(get("cpuSpark", "d"), pathBefore);
  frame(2250);
  assert.equal(peak(), peakBefore - 4.5);
  frame(4500);
  assert.equal(offset("netPlot"), 0);
  assert.equal(offset("cpuPlot"), 0, "the path must stop at the last sample on data loss");
  assert.equal(frames.size, 0);

  visibility("hidden");
  assert.equal(tick, null);
  const hiddenRequests = stateRequests;
  const hiddenTransform = get("netPlot", "transform");
  frame(6000);
  assert.equal(stateRequests, hiddenRequests);
  assert.equal(get("netPlot", "transform"), hiddenTransform);
  visibility("visible");
  await flush();
  assert.equal(stateRequests, hiddenRequests + 1);
  assert.equal(offset("cpuPlot"), 40.5, "show must rebase even if the snapshot has not changed");
  assert.equal(frames.size, 1);
  frame(11000);
  assert.equal(frames.size, 0, "a suspended frame must wait for a fresh snapshot");
  beforeSleep = at;
  at += 10000;
  wokeAt = at;
  tick();
  await flush();
  assert.equal(offset("cpuPlot"), 40.5);
  assert.equal(frames.size, 1);
  assert.equal(peak(), 94.5, "the pre-sleep peak still lies inside the viewport");
  assert.match(get("cpuSpark", "d"), /108\.0,21\.2M288\.0,17\.6/, "CPU must not connect samples across sleep");
  assert.match(get("gpuSpark", "d"), /108\.0,23\.6M288\.0,23\.6/, "GPU must leave the same gap");
  assert.match(get("netDownSpark", "d"), /108\.0,23\.00000000M288\.0,23\.00000000/, "network must leave the same gap");
  assert.equal(netPeak(), "10.0 KB/s", "keep the visible pre-sleep peak");
  assert(!get("cpuArea", "d").includes("L288.0,"), "the pre-sleep area must end before the gap");
  frame(12000);
  at += 1000;
  tick();
  await flush();
  assert.equal((get("cpuArea", "d").match(/Z/g) || []).length, 2, "areas must close independently across sleep");
  assert.equal((get("netDownArea", "d").match(/Z/g) || []).length, 2, "network areas must close independently across sleep");
  assert.equal(elements.get("netUp").textContent, "8.0 KB/s", "latest numeric rate does not use the chart delay");

  setReducedMotion(true);
  assert.equal(frames.size, 0);
  assert.equal(offset("cpuPlot"), 0);
  assert.equal(offset("gpuPlot"), 0);
  assert.equal(offset("diskPlot"), 0);
  assert.equal(elements.get("diskPeak").textContent, "4.5 MB/s");
  assert.equal(offset("netPlot"), 0);
  assert.equal((get("cpuSpark", "d").match(/M/g) || []).length, 2, "reduced motion must also keep the gap");
  const reducedPath = get("cpuSpark", "d");
  frame(12500);
  assert.equal(get("cpuSpark", "d"), reducedPath, "reduced motion must hold between samples");
  at += 1000;
  tick();
  await flush();
  assert.equal(frames.size, 0, "reduced motion must not schedule frames on polls");
  assert.notEqual(get("cpuSpark", "d"), reducedPath, "reduced motion must still draw each new sample");
  if (motionAPI === "native") media.matches = true;
  setReducedMotion(false);
  assert.equal(frames.size, 1);
  assert.equal(offset("cpuPlot"), 40.5);
  frame(13000);
  assert.equal(offset("cpuPlot"), 31.5, "turning reduced motion off must restore scrolling");
  visibility("hidden");
  assert.equal(frames.size, 0, "hiding must actively cancel the scheduled frame");
  setReducedMotion(true);
  setReducedMotion(false);
  assert.equal(frames.size, 0, "preference changes must not animate a hidden panel");

  // Rebase just before the pre-sleep peak exits, with the post-sleep peak in view.
  at = 117000;
  visibility("visible");
  await flush();
  assert.equal(netPeak(), "10.0 KB/s");
  assert.equal(scaleFactor(), 1);
  frame(13500);
  assert.equal(netPeak(), "8.0 KB/s");
  const leavingY = networkEdgeY(0);
  assert(leavingY >= 2, `leaving network curve crosses the scale ceiling: y=${leavingY}`);
  assert.equal(scaleFactor(), 1, "the leaving spline still needs its peak scale");
  frame(14350);
  assert(scaleFactor() > 1 && scaleFactor() < 1.25, "scale eases out after the spike's spline leaves the viewport");
  setReducedMotion(true);
  assert.equal(offset("netPlot"), 0);
  assert.equal(scaleFactor(), 1.25, "reduced motion snaps to the latest window scale");
  assert.equal(frames.size, 0);
  setReducedMotion(false);
  frame(16300);
  assert.equal(scaleFactor(), 1.25);
}

async function checkMemoryDetail(benchmark = false) {
  const elements = collectElements("memory.html");
  const docListeners = new Map();
  const winListeners = new Map();
  const timers = new Map();
  let nextTimerID = 1;
  let memoryFetches = 0;
  let created = 0;

  let detail = {
    memory: {
      total: 16 * 1024 ** 3,
      used: 8 * 1024 ** 3,
      app: 5 * 1024 ** 3,
      wired: 2 * 1024 ** 3,
      compressed: 1024 ** 3,
      swap: 0,
      history: [
        { app: 4 * 1024 ** 3, wired: 2 * 1024 ** 3, compressed: 1024 ** 3 },
        { app: 5 * 1024 ** 3, wired: 2 * 1024 ** 3, compressed: 1024 ** 3 },
      ],
    },
    apps: [
      {
        name: "Google Chrome",
        memory: 3 * 1024 ** 3,
        processes: [
          { pid: 101, name: "Google Chrome Helper (Renderer)", memory: 2 * 1024 ** 3 },
          { pid: 100, name: "Google Chrome", memory: 1024 ** 3 },
        ],
      },
      {
        name: "WeChat",
        memory: 500 * 1024 ** 2,
        processes: [
          { pid: 200, name: "WeChat", memory: 500 * 1024 ** 2 },
        ],
      },
    ],
    unattributed: [
      { pid: 300, name: "sharingd", memory: 512 * 1024 },
    ],
    unattributedMemory: 512 * 1024,
    at: 1000,
  };

  const doc = {
    documentElement: { lang: "zh-CN" },
    visibilityState: "visible",
    hidden: false,
    getElementById(id) { assert(elements.has(id), "missing memory markup ID: " + id); return elements.get(id); },
    createElement(tag) { created++; return makeNode(tag, ""); },
    addEventListener(type, fn) {
      const list = docListeners.get(type) || [];
      list.push(fn);
      docListeners.set(type, list);
    },
  };
  const win = {
    addEventListener(type, fn) {
      const list = winListeners.get(type) || [];
      list.push(fn);
      winListeners.set(type, list);
    },
  };

  const context = {
    document: doc,
    window: win,
    fetch(url) {
      assert.equal(url, "/api/memory");
      memoryFetches++;
      return Promise.resolve({ json() { return Promise.resolve(detail); } });
    },
    setInterval(cb) {
      const id = nextTimerID++;
      timers.set(id, cb);
      return id;
    },
    clearInterval(id) {
      timers.delete(id);
    },
  };

  if (benchmark) {
    function processes(count, base) {
      return Array.from({ length: count }, (_, i) => ({
        pid: base + i, name: "Process " + i, memory: (count - i) * 1024 ** 2,
      }));
    }
    detail.apps = Array.from({ length: 12 }, (_, i) => ({
      name: "App " + i, memory: (12 - i) * 1024 ** 3, processes: processes(24, 1000 + i * 100),
    }));
    detail.unattributed = processes(96, 5000);
  }
  runPageScripts("memory.html", context);
  const el = id => elements.get(id);

  await flush();
  if (benchmark) {
    const [tick] = timers.values();
    for (const expanded of [false, true]) {
      if (expanded) el("appList").children[0].children[0].click();
      for (let i = 0; i < 30; i++) { tick(); await flush(); }
      created = 0;
      const samples = 500;
      const start = performance.now();
      for (let i = 0; i < samples; i++) {
        detail.apps[0].memory += 1024 ** 2;
        detail.apps[0].processes[0].memory += 1024 ** 2;
        tick();
        await flush();
      }
      console.log(`BenchmarkMemoryRender/${expanded ? "OneExpanded" : "Collapsed"}: ` +
        `${((performance.now() - start) * 1000 / samples).toFixed(1)} µs/render, ${created / samples} nodes/render (mock DOM)`);
    }
    return;
  }
  assert.equal(memoryFetches, 1);
  assert.equal(timers.size, 1);
  assert.equal(el("detailMemUsed").textContent, "8.0");
  assert.equal(el("detailMemTotal").textContent, "16");
  for (const id of ["detailMemAppArea", "detailMemWiredArea", "detailMemCompArea"]) {
    assert.match(el(id).getAttribute("d"), /^M.*Z$/);
  }
  assert.equal(el("detailMemArea").style.transform, "translateX(-19.20px)");
  const initialAppPath = el("detailMemAppArea").getAttribute("d");
  el("detailMemArea").style.transform = "translateX(-9.60px)";
  assert.equal(el("appCount").textContent, "2 个应用");
  assert.equal(el("appList").children.length, 2);
  assert.equal(el("unattributedCard").hidden, false);
  assert.equal(el("unattributedMem").textContent, "512 KB");
  assert.equal(el("unattributedList").hidden, true);

  const firstItem = el("appList").children[0];
  const firstRow = firstItem.children[0];
  const firstProcList = firstItem.children[1];
  assert.equal(firstRow.getAttribute("aria-expanded"), "false");
  assert.equal(firstProcList.hidden, true);
  assert.equal(firstProcList.children.length, 0, "collapsed apps need no process nodes");
  firstRow.click();
  assert.equal(firstRow.getAttribute("aria-expanded"), "true");
  assert.equal(firstProcList.hidden, false);
  assert.equal(firstProcList.children.length, 2);
  assert.equal(el("unattributedList").children.length, 0, "collapsed system processes need no nodes");

  el("unattributedToggle").click();
  assert.equal(el("unattributedToggle").getAttribute("aria-expanded"), "true");
  assert.equal(el("unattributedList").hidden, false);
  assert.equal(el("unattributedList").children.length, 1);

  doc.documentElement.lang = "en";
  const [activeTimer] = Array.from(timers.values());
  activeTimer();
  await flush();
  assert.equal(memoryFetches, 2);
  assert.equal(el("detailMemAppArea").getAttribute("d"), initialAppPath);
  assert.equal(el("detailMemArea").style.transform, "translateX(-9.60px)");
  assert.equal(el("appCount").textContent, "2 apps");
  assert.equal(el("appList").children[0].children[0].getAttribute("aria-expanded"), "true");
  assert.equal(el("appList").children[0].children[1].hidden, false);
  assert.equal(el("appList").children[0], firstItem, "polling should retain existing app rows");
  assert.equal(el("appList").children[1].children[0].getAttribute("aria-expanded"), "false");
  assert.equal(el("unattributedList").hidden, false);

  doc.visibilityState = "hidden";
  doc.hidden = true;
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  assert.equal(timers.size, 0, "polling must stop when the detail window becomes hidden");

  doc.visibilityState = "visible";
  doc.hidden = false;
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  await flush();
  assert.equal(memoryFetches, 3, "polling must resume immediately when visible again");
  assert.equal(timers.size, 1);
  assert.equal(el("detailMemArea").style.transform, "translateX(-9.60px)");

  detail = {
    ...detail,
    memory: {
      ...detail.memory,
      used: 9 * 1024 ** 3,
      app: 6 * 1024 ** 3,
      history: [
        ...detail.memory.history,
        { app: 6 * 1024 ** 3, wired: 2 * 1024 ** 3, compressed: 1024 ** 3 },
      ],
    },
  };
  const [resumedTimer] = Array.from(timers.values());
  resumedTimer();
  await flush();
  assert.equal(memoryFetches, 4);
  assert.notEqual(el("detailMemAppArea").getAttribute("d"), initialAppPath);
  assert.match(el("detailMemAppArea").getAttribute("d"), /^M.*Z$/);
  assert.equal(el("detailMemArea").style.transform, "translateX(-19.20px)");

  detail = {
    ...detail,
    memory: { total: 0, used: 0, app: 0, wired: 0, compressed: 0, swap: 0, history: [] },
  };
  resumedTimer();
  await flush();
  assert.equal(memoryFetches, 5);
  assert.equal(el("detailMemUsed").textContent, "–");
  assert.equal(el("detailMemTotal").textContent, "–");
  for (const id of ["detailMemAppArea", "detailMemWiredArea", "detailMemCompArea"]) {
    assert.equal(el(id).getAttribute("d"), "");
  }
  assert.equal(el("detailMemArea").style.transform, "translateX(0)");

  const secondItem = el("appList").children[1];
  const [chrome, wechat] = detail.apps;
  detail.apps = [wechat, { ...chrome, processes: [{ pid: 110, name: "Replacement", memory: 42 * 1024 ** 2 }] }];
  detail.unattributed = [{ pid: 310, name: "New system process", memory: 768 * 1024 }];
  resumedTimer();
  await flush();
  assert.equal(el("appList").children[0], secondItem);
  assert.equal(el("appList").children[1], firstItem);
  assert.equal(firstProcList.children.length, 1);
  assert.equal(firstProcList.children[0].children[0].children[0].textContent, "Replacement");
  assert.equal(el("unattributedList").children[0].children[0].children[0].textContent, "New system process");
  detail.apps = [];
  resumedTimer();
  await flush();
  assert.equal(el("appList").children[0].textContent, "No application processes reported");
  detail.apps = [chrome];
  resumedTimer();
  await flush();
  assert.equal(el("appList").children.length, 1);
  assert.equal(el("appList").children[0].children[0].getAttribute("aria-expanded"), "false");

  for (const fn of winListeners.get("pagehide") || []) fn();
  assert.equal(timers.size, 0, "polling must stop on pagehide");
}

async function checkDiskDetail(benchmark = false) {
  let created = 0;
  const elements = collectElements("disk.html");
  const docListeners = new Map();
  const winListeners = new Map();
  const timers = new Map();
  let nextTimerID = 1;
  let diskFetches = 0;
  const requests = [];
  const frames = [];
  const clockNow = 5000;
  const activityAt = 100000;

  let diskState = {
    disk: { total: 1e12, used: 750e9, available: 250e9 },
    defaultRoot: "/Users/demo/Downloads",
    presets: [
      { id: "downloads", path: "/Users/demo/Downloads" },
      { id: "desktop", path: "/Users/demo/Desktop" },
      { id: "home", path: "/Users/demo" },
    ],
    capabilities: { chooseDir: true, reveal: true, trash: true },
    scan: {
      id: 0,
      state: "idle",
      root: "",
      elapsedMs: 0,
      scannedFiles: 0,
      scannedDirs: 0,
      scannedBytes: 0,
      skippedDirs: 0,
      skippedSamples: [],
      incomplete: false,
      truncated: false,
      files: [],
      limit: 100,
    },
  };

  let nextScanResponse = null;
  let nextScanError = null;
  let deferredDiskFetch = null;
  let nextChooseResponse = { path: "/Users/demo/Projects", cancelled: false };
  let nextCancelResponse = null;
  let nextTrashResponse = null;

  const doc = {
    documentElement: { lang: "zh-CN" },
    visibilityState: "visible",
    hidden: false,
    getElementById(id) { assert(elements.has(id), "missing disk markup ID: " + id); return elements.get(id); },
    createElement(tag) { created++; return makeNode(tag, ""); },
    addEventListener(type, fn) {
      const list = docListeners.get(type) || [];
      list.push(fn);
      docListeners.set(type, list);
    },
  };
  const win = {
    addEventListener(type, fn) {
      const list = winListeners.get(type) || [];
      list.push(fn);
      winListeners.set(type, list);
    },
  };

  const context = {
    document: doc,
    window: win,
    fetch(url, opts) {
      const body = opts && opts.body ? JSON.parse(opts.body) : null;
      requests.push({ url, method: (opts && opts.method) || "GET", body });
      if (url.startsWith("/api/disk/activity?window=")) {
        const apps = [
          { name: "Alpha", write: 4000, read: 8000, writeRate: 3000, readRate: 2000 },
          { name: "Beta", write: 9000, read: 0, writeRate: 4000, readRate: 0 },
        ];
        for (const app of apps) app.processes = [{ ...app, pid: 120 }];
        const history = [{ age: 0, write: 7000, read: 2000 }, { age: 5, write: 0, read: 0 }];
        return Promise.resolve({ ok: true, json: async () => ({ available: true, seconds: 10, at: activityAt, apps, history }) });
      }
      if (url === "/api/disk") {
        diskFetches++;
        if (deferredDiskFetch) {
          const resolveDeferred = deferredDiskFetch;
          deferredDiskFetch = null;
          return new Promise(resolve => { resolveDeferred(() => resolve({ ok: true, json() { return Promise.resolve(diskState); } })); });
        }
        return Promise.resolve({ ok: true, json() { return Promise.resolve(diskState); } });
      }
      if (url === "/api/disk/scan") {
        if (nextScanError) {
          const errPayload = JSON.stringify(nextScanError);
          nextScanError = null;
          return Promise.resolve({ ok: false, text() { return Promise.resolve(errPayload); } });
        }
        return Promise.resolve({ ok: true, json() { return Promise.resolve(nextScanResponse); } });
      }
      if (url === "/api/disk/choose") {
        return Promise.resolve({ ok: true, json() { return Promise.resolve(nextChooseResponse); } });
      }
      if (url === "/api/disk/cancel") {
        return Promise.resolve({ ok: true, json() { return Promise.resolve(nextCancelResponse); } });
      }
      if (url === "/api/disk/reveal") {
        return Promise.resolve({ ok: true });
      }
      if (url === "/api/disk/trash") {
        const { ok, payload } = nextTrashResponse;
        return Promise.resolve({
          ok,
          json() { return Promise.resolve(payload); },
          text() { return Promise.resolve(JSON.stringify(payload)); },
        });
      }
      throw new Error("unexpected URL: " + url);
    },
    matchMedia(query) {
      assert.equal(query, "(prefers-reduced-motion: reduce)");
      return { matches: false };
    },
    performance: { now: () => clockNow },
    requestAnimationFrame(cb) {
      frames.push(cb);
      return frames.length;
    },
    cancelAnimationFrame(id) {
      frames[id - 1] = null;
    },
    setInterval(cb, ms) {
      assert.ok(ms === 300 || ms === 1000);
      const id = nextTimerID++;
      timers.set(id, cb);
      return id;
    },
    clearInterval(id) {
      timers.delete(id);
    },
  };

  runPageScripts("disk.html", context);
  const el = id => elements.get(id);

  await flush();
  assert.equal(diskFetches, 1);
  assert.equal(timers.size, 1);
  assert.equal(el("filesPane").hidden, true);
  assert.equal(el("ioWrite").textContent, "7 KB/s");
  assert.equal(el("ioRead").textContent, "2 KB/s");
  assert.match(el("ioWriteLine").getAttribute("d"), /^M480.*L440/);
  assert.match(el("ioPlot").getAttribute("transform"), /^translate\(18\.000 63\) scale\(1 1\)/, "chart trails the newest sample");
  frames.at(-1)(clockNow + 1125);
  assert.match(el("ioPlot").getAttribute("transform"), /^translate\(9\.000 /, "chart slides between samples");
  frames.at(-1)(clockNow + 2250);
  assert.match(el("ioPlot").getAttribute("transform"), /^translate\(0\.000 /, "chart reaches the newest sample");
  const list = el("ioList");
  const firstApp = () => list.children[0].children[0].children[0];
  assert.equal(firstApp().children[0].children[1].textContent, "Beta");
  assert.equal(firstApp().children[1].textContent, "9 KB");
  list.children[0].children[0].click();
  assert.equal(list.children[0].children[1].hidden, false);
  assert.equal(list.children[0].children[1].children[0].children[0].children[1].textContent, "PID 120");
  const ioProcess = list.children[0].children[1].children[0];
  timers.values().next().value();
  await flush();
  assert.equal(list.children[0].children[1].hidden, false);
  assert.equal(list.children[0].children[1].children[0], ioProcess, "keep expanded process nodes across polls");
  el("sortRead").click();
  assert.equal(list.children.length, 1);
  assert.equal(firstApp().children[0].children[1].textContent, "Alpha");
  assert.equal(firstApp().children[1].textContent, "8 KB");
  for (const key of ["1m", "1h", "24h", "5m"]) {
    el("io" + key).click();
    await flush();
    assert.equal(requests.at(-1).url, "/api/disk/activity?window=" + key);
    assert.equal(timers.size, 1);
  }
  doc.hidden = true;
  for (const fn of docListeners.get("visibilitychange")) fn();
  assert.equal(timers.size, 0);
  doc.hidden = false;
  el("filesTab").click();
  await flush();
  assert.equal(el("activityPane").hidden, true);
  assert.equal(timers.size, 0, "idle scan must not run either poller");
  assert.equal(el("detailDiskUsage").textContent, "75%");
  assert.equal(el("scanRootInput").value, "/Users/demo/Downloads");
  assert.equal(el("chooseDirBtn").hidden, false);
  assert.equal(el("cancelScanBtn").hidden, true);
  assert.equal(el("scopePresets").children.length, 3);
  assert.equal(el("scopePresets").children[0].classList.contains("active"), true);

  // Clicking a preset updates the input without triggering a scan automatically.
  el("scopePresets").children[1].click();
  assert.equal(el("scanRootInput").value, "/Users/demo/Desktop");
  assert.equal(el("scopePresets").children[1].classList.contains("active"), true);
  assert.equal(requests.filter(r => r.url === "/api/disk/scan").length, 0);

  // Start scan -> scanning state & active 300ms poll.
  nextScanResponse = {
    id: 1,
    state: "scanning",
    root: "/Users/demo/Desktop",
    startedAt: 1700000000000,
    elapsedMs: 120,
    scannedFiles: 12,
    scannedDirs: 2,
    scannedBytes: 5e9,
    skippedDirs: 0,
    skippedSamples: [],
    incomplete: false,
    truncated: false,
    files: [
      { name: "archive.dmg", dir: "/Users/demo/Desktop", path: "/Users/demo/Desktop/archive.dmg", size: 8e9, logicalSize: 8e9 },
    ],
    limit: 100,
  };
  el("startScanBtn").click();
  await flush();
  assert.deepEqual(el("fileList").children[0].children[0].children[1].children.map(n => n.textContent), ["8.0 GB", "在 Finder 中显示"],
    "a running scan must not offer Move to Trash");
  assert.equal(el("cancelScanBtn").hidden, false);
  assert.equal(el("startScanBtn").disabled, true);
  assert.equal(timers.size, 1, "scanning must start 300ms polling");

  if (benchmark) {
    // Keep scanning smaller files after filling the top 100. Each response
    // contains new JS objects, just like parsing JSON in the WebView.
    const [poll] = timers.values();
    const files = Array.from({ length: 100 }, (_, i) => ({
      name: "f" + i, path: "/tmp/f" + i, dir: "/tmp", size: (100 - i) * 1e6,
    }));
    async function sample() {
      diskState.scan = { ...nextScanResponse, files: files.map(f => ({ ...f })),
        scannedFiles: diskState.scan.scannedFiles + 512, elapsedMs: diskState.scan.elapsedMs + 300 };
      poll();
      await flush();
    }
    for (let i = 0; i < 20; i++) await sample();
    created = 0;
    const start = performance.now(), count = 300;
    for (let i = 0; i < count; i++) await sample();
    console.log(`BenchmarkScanProgress/StableTop100: ${((performance.now() - start) * 1000 / count).toFixed(1)} µs/poll, ${created / count} nodes/poll (mock DOM)`);
    assert.equal(el("fileList").children.length, 100);
    assert.match(el("scanStatusText").textContent, new RegExp(diskState.scan.scannedFiles));
    return;
  }

  const [scanPoll] = timers.values();
  const firstFile = el("fileList").children[0];
  diskState.scan = { ...nextScanResponse, scannedFiles: 100, files: nextScanResponse.files.map(f => ({ ...f })) };
  scanPoll();
  await flush();
  assert.equal(el("fileList").children[0], firstFile, "progress alone must not rebuild file rows");
  assert.match(el("scanStatusText").textContent, /100/);
  diskState.scan = { ...diskState.scan, state: "completed" };
  scanPoll();
  await flush();
  assert.equal(el("fileList").children[0].children[0].children[1].children.length, 3, "completion enables trash on unchanged files");

  // Resume polling before the next completion with skipped directories.
  el("startScanBtn").click();
  await flush();
  // Poll receives completed scan with skipped directories.
  diskState = {
    ...diskState,
    scan: {
      id: 1,
      state: "completed",
      root: "/Users/demo/Desktop",
      startedAt: 1700000000000,
      finishedAt: 1700000001200,
      elapsedMs: 1200,
      scannedFiles: 40,
      scannedDirs: 5,
      scannedBytes: 12e9,
      skippedDirs: 2,
      skippedSamples: ["/Users/demo/Desktop/Locked"],
      incomplete: true,
      truncated: false,
      files: [
        { name: "archive.dmg", dir: "/Users/demo/Desktop", path: "/Users/demo/Desktop/archive.dmg", size: 8e9, logicalSize: 8e9 },
        { name: "clip.mov", dir: "/Users/demo/Desktop/sub", path: "/Users/demo/Desktop/sub/clip.mov", size: 4e9, logicalSize: 0, protected: true },
      ],
      limit: 100,
    },
  };
  const [pollTimer] = Array.from(timers.values());
  pollTimer();
  await flush();
  assert.equal(timers.size, 0, "completed scan must stop polling");
  assert.equal(el("cancelScanBtn").hidden, true);
  assert.equal(el("startScanBtn").disabled, false);
  assert.equal(el("scanWarning").hidden, false);
  assert.equal(el("skippedList").hidden, false);
  assert.equal(el("skippedList").children.length, 2);
  assert.equal(el("fileList").children.length, 2);
  assert.equal(el("scanScopeMeta").textContent, "范围：/Users/demo/Desktop");
  assert.match(el("fileList").children[1].children[0].children[1].children[0].title, /逻辑大小 0 B/);

  // Localized validation error on invalid scan root in zh-CN.
  nextScanError = { code: "invalid_root", error: "invalid scan root" };
  el("startScanBtn").click();
  await flush();
  await flush();
  assert.equal(el("scanWarning").hidden, false);
  assert.match(el("scanWarningText").textContent, /绝对路径/);

  // Clicking "Show in Finder" posts /api/disk/reveal with exact file path.
  const firstFileItem = el("fileList").children[0];
  const revealBtn = firstFileItem.children[0].children[1].children[1];
  assert.equal(revealBtn.textContent, "在 Finder 中显示");
  revealBtn.click();
  await flush();
  const revealReq = requests.find(r => r.url === "/api/disk/reveal");
  assert.deepEqual(revealReq.body, { path: "/Users/demo/Desktop/archive.dmg" });

  const actionLabels = row => el("fileList").children[row].children[0].children[1].children.map(n => n.textContent);
  const trashButton = () => el("fileList").children[0].children[0].children[1].children[2];
  const trashRequests = () => requests.filter(r => r.url === "/api/disk/trash");
  assert.deepEqual(actionLabels(0), ["8.0 GB", "在 Finder 中显示", "移到废纸篓"]);
  assert.deepEqual(actionLabels(1), ["4.0 GB", "在 Finder 中显示"], "protected files must not offer Move to Trash");

  trashButton().click();
  assert.equal(el("trashConfirm").hidden, false);
  assert.equal(el("trashConfirmName").textContent, "archive.dmg");
  assert.equal(el("trashConfirmSize").textContent, "8.0 GB");
  assert.equal(el("trashConfirmPath").textContent, "/Users/demo/Desktop/archive.dmg");
  assert.equal(el("trashConfirmBtn").textContent, "移到废纸篓");
  assert.equal(makeNode.focused, el("trashCancelBtn"), "opening the confirmation must focus Cancel");
  for (const fn of docListeners.get("keydown") || []) fn({ key: "Escape", preventDefault() {} });
  assert.equal(el("trashConfirm").hidden, true, "Esc must dismiss the confirmation");

  trashButton().click();
  el("trashCancelBtn").click();
  assert.equal(el("trashConfirm").hidden, true);
  assert.equal(trashRequests().length, 0, "cancelling must not move anything to the Trash");

  nextTrashResponse = { ok: false, payload: { code: "trash_failed", error: "Operation not permitted" } };
  trashButton().click();
  el("trashConfirmBtn").click();
  await flush();
  await flush();
  assert.equal(el("trashConfirm").hidden, true);
  assert.equal(el("revealError").hidden, false);
  assert.equal(el("revealError").textContent, "无法移到废纸篓：Operation not permitted");
  assert.equal(el("fileList").children.length, 2, "a failed move must keep the row");

  const remainingScan = {
    ...diskState.scan,
    scannedFiles: 39,
    scannedBytes: 4e9,
    files: diskState.scan.files.slice(1),
  };
  nextTrashResponse = { ok: true, payload: remainingScan };
  trashButton().click();
  el("trashConfirmBtn").click();
  await flush();
  await flush();
  assert.deepEqual(trashRequests().at(-1).body, { path: "/Users/demo/Desktop/archive.dmg" });
  assert.equal(el("trashConfirm").hidden, true);
  assert.equal(el("revealError").hidden, true);
  assert.equal(el("fileList").children.length, 1);
  assert.equal(el("fileList").children[0].children[0].children[0].textContent, "clip.mov");
  assert.equal(el("scanTotalsMeta").textContent, "39 个文件 · 5 个目录 · 实占 4.0 GB");

  diskState = { ...diskState, capabilities: { chooseDir: true, reveal: true, trash: false }, scan: { ...diskState.scan, files: [diskState.scan.files[0]] } };
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  await flush();
  assert.deepEqual(actionLabels(0), ["8.0 GB", "在 Finder 中显示"], "hosts without trash support must not offer it");

  // Choosing folder starts scan on picked path.
  nextScanResponse = {
    id: 2,
    state: "scanning",
    root: "/Users/demo/Projects",
    startedAt: 1700000002000,
    elapsedMs: 10,
    scannedFiles: 0,
    scannedDirs: 0,
    scannedBytes: 0,
    skippedDirs: 0,
    skippedSamples: [],
    incomplete: false,
    truncated: false,
    files: [],
    limit: 100,
  };
  el("chooseDirBtn").click();
  await flush();
  await flush();
  assert.equal(el("scanRootInput").value, "/Users/demo/Projects");
  assert.equal(timers.size, 1);

  // Hiding stops polling while scanning.
  doc.visibilityState = "hidden";
  doc.hidden = true;
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  assert.equal(timers.size, 0, "hiding window must pause active scan polling");

  // Visible again in English mode resumes polling for active scan.
  doc.documentElement.lang = "en";
  doc.visibilityState = "visible";
  doc.hidden = false;
  diskState = { ...diskState, scan: nextScanResponse };
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  await flush();
  assert.equal(timers.size, 1);
  assert.equal(el("startScanBtn").textContent, "Scan");

  // Cancelling stops polling and shows partial-result warning.
  nextCancelResponse = {
    ...nextScanResponse,
    state: "cancelled",
    finishedAt: 1700000002500,
    elapsedMs: 500,
    incomplete: true,
  };
  el("cancelScanBtn").click();
  await flush();
  assert.equal(timers.size, 0);
  assert.equal(el("scanWarning").hidden, false);
  assert.match(el("scanWarningText").textContent, /cancelled/i);

  // Start another scan while a stale GET /api/disk (returning an older completed
  // scan) is in flight, then verify the stale GET does not overwrite the new scan
  // or stop polling, and pagehide stops it.
  diskState = { ...diskState, scan: { ...diskState.scan, id: 1, state: "completed" } };
  let resolveStaleRefresh = null;
  deferredDiskFetch = fn => { resolveStaleRefresh = fn; };
  for (const fn of docListeners.get("visibilitychange") || []) fn();
  assert.ok(resolveStaleRefresh, "expected in-flight /api/disk request");

  nextScanResponse = { ...nextScanResponse, id: 3, state: "scanning" };
  el("startScanBtn").click();
  await flush();
  assert.equal(timers.size, 1);

  resolveStaleRefresh();
  await flush();
  assert.equal(timers.size, 1, "stale /api/disk response must not stop new scan polling");

  for (const fn of winListeners.get("pagehide") || []) fn();
  assert.equal(timers.size, 0, "pagehide must clear timers");
}

async function check() {
  await checkOverviewPanel();
  await checkLoadScroll();
  await checkLoadScroll("legacy");
  await checkLoadScroll("native");
  await checkMemoryDetail();
  await checkDiskDetail();
  console.log("Panel check passed: disk capacity, warnings, unavailable readings, recovery, resize, i18n, memory details, and disk details.");
}

(process.argv.includes("--bench-memory") ? checkMemoryDetail(true) :
  process.argv.includes("--bench-files") ? checkDiskDetail(true) : check())
  .catch(error => { console.error(error); process.exitCode = 1; });
