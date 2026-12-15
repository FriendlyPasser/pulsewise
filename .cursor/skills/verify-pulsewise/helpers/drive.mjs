#!/usr/bin/env node
// verify-pulsewise browser driver: drives the real panel pages in headless
// Chrome over the DevTools protocol (Node 22+ has a built-in WebSocket).
//
//   drive.mjs <base-url> <path> <evidence-dir> <name> [step ...]
//
// Opens <base-url><path>, runs the steps in order, then writes
// <evidence-dir>/<name>.png, <name>.txt (visible text) and <name>.json
// (console errors, failed requests, step log).
//
// Steps (selectors are CSS, ids come from internal/panel/assets/*.html):
//   wait=<css>            wait until the element exists and is visible (10 s)
//   click=<css>           click the element
//   fill=<css>=<value>    set an input's value and fire an input event
//   press=<css>=<key>     focus the element and press a key, e.g. Enter
//   text=<css>            log the element's visible text
//   sleep=<ms>            wait a fixed time (prefer wait=)
//   shot=<label>          extra screenshot <name>-<label>.png
//
// Env: CHROME overrides the browser binary; PW_WIDTH/PW_HEIGHT set the viewport.
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const [base, pagePath, outDir, name, ...steps] = process.argv.slice(2);
if (!base || !pagePath || !outDir || !name) {
  console.error("usage: drive.mjs <base-url> <path> <evidence-dir> <name> [step ...]");
  process.exit(2);
}

function findChrome() {
  const candidates = [
    process.env.CHROME,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].filter(Boolean);
  const found = candidates.find((c) => fs.existsSync(c));
  if (!found) throw new Error("no Chrome/Chromium found; set CHROME=/path/to/browser");
  return found;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "pulsewise-drive-"));
const chrome = spawn(findChrome(), [
  "--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
  "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank",
], { stdio: ["ignore", "ignore", "pipe"] });

async function debuggerUrl() {
  const portFile = path.join(profile, "DevToolsActivePort");
  for (let i = 0; i < 100; i++) {
    if (fs.existsSync(portFile)) {
      const port = fs.readFileSync(portFile, "utf8").split("\n")[0].trim();
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const page = targets.find((t) => t.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    }
    if (chrome.exitCode !== null) throw new Error("browser exited before DevTools came up");
    await sleep(100);
  }
  throw new Error("DevTools did not come up within 10 s");
}

let ws, nextId = 0;
const pending = new Map();
const log = { steps: [], consoleErrors: [], failedRequests: [] };

function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
}

async function evaluate(expression) {
  const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.text + " " + (r.exceptionDetails.exception?.description || ""));
  return r.result.value;
}

const visible = (sel) => `(() => { const e = document.querySelector(${JSON.stringify(sel)});
  if (!e) return false; const r = e.getBoundingClientRect();
  return !e.hidden && r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden"; })()`;

async function waitFor(sel) {
  for (let i = 0; i < 100; i++) {
    if (await evaluate(visible(sel))) return;
    await sleep(100);
  }
  throw new Error(`${sel} not visible within 10 s`);
}

async function center(sel) {
  await waitFor(sel);
  return evaluate(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
}

async function screenshot(file) {
  const { data } = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: true });
  fs.writeFileSync(file, Buffer.from(data, "base64"));
}

async function runStep(step) {
  const eq = step.indexOf("=");
  const op = eq < 0 ? step : step.slice(0, eq);
  const arg = eq < 0 ? "" : step.slice(eq + 1);
  switch (op) {
    case "wait": await waitFor(arg); break;
    case "click": {
      const { x, y } = await center(arg);
      for (const type of ["mousePressed", "mouseReleased"]) {
        await send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
      }
      break;
    }
    case "fill": {
      const sep = arg.indexOf("=");
      const sel = arg.slice(0, sep), value = arg.slice(sep + 1);
      await waitFor(sel);
      await evaluate(`(() => { const e = document.querySelector(${JSON.stringify(sel)});
        e.focus(); e.value = ${JSON.stringify(value)};
        e.dispatchEvent(new Event("input", { bubbles: true })); })()`);
      break;
    }
    case "press": {
      const sep = arg.indexOf("=");
      const sel = arg.slice(0, sep), key = arg.slice(sep + 1);
      await waitFor(sel);
      await evaluate(`document.querySelector(${JSON.stringify(sel)}).focus()`);
      const code = key === "Enter" ? { windowsVirtualKeyCode: 13, key: "Enter", code: "Enter", text: "\r" } : { key };
      await send("Input.dispatchKeyEvent", { type: "keyDown", ...code });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...code });
      break;
    }
    case "text":
      log.steps.push(`text ${arg}: ` + await evaluate(`document.querySelector(${JSON.stringify(arg)})?.innerText ?? "<missing>"`));
      return;
    case "sleep": await sleep(Number(arg)); break;
    case "shot": await screenshot(path.join(outDir, `${name}-${arg}.png`)); break;
    default: throw new Error(`unknown step ${step}`);
  }
  log.steps.push(step);
}

let exitCode = 0;
try {
  fs.mkdirSync(outDir, { recursive: true });
  ws = new WebSocket(await debuggerUrl());
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id); pending.delete(msg.id);
      msg.error ? p.reject(new Error(msg.error.message)) : p.resolve(msg.result);
    } else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") {
      log.consoleErrors.push(msg.params.args.map((a) => a.value ?? a.description).join(" "));
    } else if (msg.method === "Runtime.exceptionThrown") {
      log.consoleErrors.push(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
    } else if (msg.method === "Network.loadingFailed") {
      log.failedRequests.push(msg.params.errorText);
    } else if (msg.method === "Network.responseReceived" && msg.params.response.status >= 400) {
      log.failedRequests.push(`${msg.params.response.status} ${msg.params.response.url}`);
    }
  };
  await send("Page.enable");
  await send("Runtime.enable");
  await send("Network.enable");
  const panel = pagePath === "/" || pagePath === "/index.html";
  await send("Emulation.setDeviceMetricsOverride", {
    width: Number(process.env.PW_WIDTH || (panel ? 340 : 760)),
    height: Number(process.env.PW_HEIGHT || (panel ? 760 : 700)),
    deviceScaleFactor: 2, mobile: false,
  });
  const loaded = new Promise((res) => {
    const handler = (m) => { if (JSON.parse(m.data).method === "Page.loadEventFired") { ws.removeEventListener("message", handler); res(); } };
    ws.addEventListener("message", handler);
  });
  await send("Page.navigate", { url: base + pagePath });
  await loaded;
  const mainStatus = await evaluate(`(performance.getEntriesByType("navigation")[0] || {}).responseStatus || 0`);
  const errorPage = await evaluate(`!!document.querySelector("#main-frame-error, .neterror")`);
  if (errorPage || mainStatus !== 200) {
    throw new Error(`${base + pagePath} did not load (status ${mainStatus})`);
  }
  await sleep(1500); // first poll of /api/state, /api/memory or /api/disk
  for (const step of steps) await runStep(step);
  await sleep(300);
  await screenshot(path.join(outDir, `${name}.png`));
  fs.writeFileSync(path.join(outDir, `${name}.txt`), await evaluate("document.body.innerText"));
} catch (err) {
  log.error = String(err.message || err);
  exitCode = 1;
  console.error("drive:", log.error);
} finally {
  log.url = base + pagePath;
  fs.mkdirSync(outDir, { recursive: true });
  fs.writeFileSync(path.join(outDir, `${name}.json`), JSON.stringify(log, null, 2) + "\n");
  try { ws?.close(); } catch {}
  chrome.kill("SIGTERM");
  await new Promise((r) => (chrome.exitCode !== null ? r() : chrome.once("exit", r)));
  fs.rmSync(profile, { recursive: true, force: true });
}
process.exit(exitCode);
