// Shared by the overview and detail pages. Each WebView owns its own DOM.
const panelUI = (() => {
  "use strict";
  const $ = id => document.getElementById(id);
  const isVisible = () => document.visibilityState !== "hidden" && !document.hidden;
  const zh = () => document.documentElement?.lang?.toLowerCase().startsWith("zh");
  const pct = v => Math.round(v) + "%";

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function setText(node, text) {
    if (node.textContent !== text) node.textContent = text;
  }

  function diskCapacity(d, detail = false) {
    const field = key => $((detail ? "detailDisk" : "disk") + key);
    const available = d?.total > 0;
    const usage = available ? Math.max(0, Math.min(100, d.used / d.total * 100)) : 0;
    const size = bytes => !detail && bytes < 1e9 ? Math.round(bytes / 1e6) + " MB" : diskSize(bytes);
    field(detail ? "Usage" : "Value").textContent = available ? pct(usage) : "–";
    for (const key of ["Used", "Total", "Available"]) {
      field(key).textContent = available ? size(d[key.toLowerCase()]) : "–";
    }
    field("Fill").style.width = usage + "%";
    const meter = field("Meter");
    meter.classList.toggle("low-space", available && usage >= 90);
    if (available) {
      meter.setAttribute("aria-valuenow", usage.toFixed(1));
      const free = size(d.available);
      meter.setAttribute("aria-valuetext", zh() ? `已用 ${pct(usage)}，可用 ${free}` : `Used ${pct(usage)}, available ${free}`);
    } else {
      meter.removeAttribute("aria-valuenow");
      meter.setAttribute("aria-valuetext", zh() ? "容量暂不可用" : "Capacity unavailable");
    }
  }

  function diskSize(bytes) {
    if (bytes >= 1e12) return (bytes / 1e12).toFixed(2) + " TB";
    if (bytes >= 1e9) return (bytes / 1e9).toFixed(1) + " GB";
    if (bytes >= 1e6) return (bytes / 1e6).toFixed(1) + " MB";
    if (bytes >= 1e3) return Math.round(bytes / 1e3) + " KB";
    return bytes + " B";
  }

  function memorySize(bytes, detail = true) {
    if (bytes >= 2 ** 30) return (bytes / 2 ** 30).toFixed(1) + " GB";
    if (!detail || bytes === 0 || bytes >= 2 ** 20) return Math.round(bytes / 2 ** 20) + " MB";
    return Math.max(1, Math.round(bytes / 1024)) + " KB";
  }

  // Draw one extra point beyond the viewport, then slide left by one sample.
  const step = 288 / 15;
  function curve(ys, reverse) {
    const start = reverse ? ys.length - 1 : 0, dir = reverse ? -1 : 1;
    const x = i => (step * i).toFixed(1);
    let path = (reverse ? "L" : "M") + x(start) + "," + ys[start];
    for (let i = start + dir; i >= 0 && i < ys.length; i += dir) {
      const mid = x(i - dir / 2);
      path += `C${mid},${ys[i - dir]} ${mid},${ys[i]} ${x(i)},${ys[i]}`;
    }
    return path;
  }

  let previous, previousTotal;
  function memory(m, detail = false) {
    const field = key => $((detail ? "detailMem" : "mem") + key);
    const valid = !detail || m.total > 0;
    setText(field("Used"), valid ? (m.used / 2 ** 30).toFixed(1) : "–");
    setText(field("Total"), valid ? String(Math.round(m.total / 2 ** 30)) : "–");
    for (const key of ["App", "Wired", "Comp", "Swap"]) {
      const value = m[key === "Comp" ? "compressed" : key.toLowerCase()];
      setText(field(key), valid ? memorySize(value, detail) : "–");
    }
    const group = field("Area");
    const h = (m.history || []).slice(-17);
    if (!h.length || !(m.total > 0)) {
      if (!detail) return;
      for (const key of ["App", "Wired", "Comp"]) field(key + "Area").setAttribute("d", "");
      group.style.transition = "none";
      group.style.transform = "translateX(0)";
      previous = null;
      return;
    }
    while (h.length < 17) h.unshift(h[0]);
    if (previousTotal === m.total && previous && h.every((p, i) => {
      const old = previous[i];
      return p.app === old.app && p.wired === old.wired && p.compressed === old.compressed;
    })) return;
    previous = h;
    previousTotal = m.total;
    let bottom = h.map(() => "40.0");
    const totals = h.map(() => 0);
    for (const [layer, prop] of [["App", "app"], ["Wired", "wired"], ["Comp", "compressed"]]) {
      const top = h.map((p, i) => {
        totals[i] += p[prop];
        return (40 - Math.min(totals[i] / m.total, 1) * 40).toFixed(1);
      });
      field(layer + "Area").setAttribute("d", curve(top, false) + curve(bottom, true) + "Z");
      bottom = top;
    }
    group.style.transition = "none";
    group.style.transform = "translateX(0)";
    group.getBoundingClientRect();
    group.style.transition = "transform 1s linear";
    group.style.transform = `translateX(-${step.toFixed(2)}px)`;
  }

  function trimRows(container, count) {
    while (container.children.length > count) container.removeChild(container.children[container.children.length - 1]);
  }

  // Retain expanded rows across polls. Disk processes are sorted only on display.
  function processes(list, procs, sort = "memory", compare) {
    const io = sort !== "memory";
    if (io) procs = procs.filter(p => p[sort] > 0).sort(compare);
    procs.forEach((p, i) => {
      let row = list.children[i];
      if (!row) {
        row = list.appendChild(el("div", io ? "proc-row io-cols" : "proc-row"));
        const info = row.appendChild(el("span", "proc-info"));
        info.appendChild(el("span", "proc-name"));
        info.appendChild(el("span", "proc-pid"));
        if (io) row.appendChild(el("span"));
        row.appendChild(el("span", "proc-mem"));
      }
      const info = row.children[0];
      setText(info.children[0], p.name);
      setText(info.children[1], "PID " + p.pid);
      setText(row.children[1], io ? diskSize(p[sort]) : memorySize(p.memory));
      if (io) {
        info.children[0].title = p.name;
        setText(row.children[2], diskSize(Math.round(p[sort + "Rate"])) + "/s");
      }
    });
    trimRows(list, procs.length);
  }

  function appRow(name, expand, io = false) {
    const item = el("div", "app-item");
    const button = item.appendChild(el("button", "app-row"));
    button.type = "button";
    const cols = button.appendChild(io ? el("span", "io-cols") : el("div", "app-row-top"));
    const main = cols.appendChild(el("span", "app-main"));
    const chevron = main.appendChild(el("span", "row-chevron", "›"));
    chevron.setAttribute("aria-hidden", "true");
    const label = main.appendChild(el("span", "app-name", name || (zh() ? "其他进程" : "Other processes")));
    if (io) label.title = name;
    const count = !io && main.appendChild(el("span", "app-procs"));
    const total = cols.appendChild(el("span", "app-mem"));
    const speed = io && cols.appendChild(el("span", "section-meta"));
    const fill = button.appendChild(el("span", "app-bar")).appendChild(el("span", "app-bar-fill"));
    const list = item.appendChild(el("div", "proc-list"));
    const row = { item, button, chevron, count, total, speed, fill, list, procs: [] };
    list.hidden = true;
    button.setAttribute("aria-expanded", "false");
    button.addEventListener("click", () => {
      list.hidden = !list.hidden;
      if (!list.hidden) expand(row);
      item.classList.toggle("expanded", !list.hidden);
      button.setAttribute("aria-expanded", String(!list.hidden));
    });
    return row;
  }

  return { $, el, zh, isVisible, pct, setText, diskSize, diskCapacity, memorySize, memory, trimRows, processes, appRow };
})();
