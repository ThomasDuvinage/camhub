const $ = id => document.getElementById(id);
let selected = null; // container id
const usage = new Map(); // container id -> CPU and memory

async function showCpu() {
  const cpu = JSON.parse(await fetchText("api/cpu"));
  $("cpu").textContent = `${cpu.percent.toFixed(0)} %`;
  $("cpu-meter").value = cpu.percent;
  $("cpu-cores").textContent = `${cpu.cores} cores`;
}

// Docker needs about a second per container, so ask for all of them at once
// and don't hold up the table.
async function loadUsage(rows) {
  const ids = [...new Set(rows.filter(r => r.container?.state === "running").map(r => r.container.id))];
  const found = await Promise.all(ids.map(id =>
    fetchText(`api/containers/${id}/usage`).then(JSON.parse).catch(() => null))); // it may just have stopped
  usage.clear();
  ids.forEach((id, i) => found[i] && usage.set(id, found[i]));
  for (const td of document.querySelectorAll("td[data-cpu]")) td.textContent = cpuText(td.dataset.cpu);
  showUsage(rows);
}

const cpuText = id => (usage.has(id) ? `${usage.get(id).cpu_percent.toFixed(1)} %` : "–");

function showUsage(rows) {
  if (!selected) return;
  const u = usage.get(selected);
  const running = rows.some(r => r.container?.id === selected && r.container.state === "running");
  if (!running) $("usage").textContent = "Not running.";
  else if (u) $("usage").textContent = `CPU ${u.cpu_percent.toFixed(1)} % · memory ${mib(u.memory_bytes)} of ${mib(u.memory_limit_bytes)}`;
}

async function fetchText(url) {
  const r = await fetch(url);
  const text = await r.text();
  if (!r.ok) throw new Error(text || r.statusText);
  return text;
}

// Text only, never innerHTML: names and logs come from devices and containers.
function el(tag, text, cls) {
  const node = document.createElement(tag);
  node.textContent = text;
  if (cls) node.className = cls;
  return node;
}

function cell(tr, ...children) {
  tr.insertCell().append(...children.filter(Boolean));
}

const badge = (text, kind = "") => el("span", text, `badge ${kind}`);

// The webcam image sends each frame as one binary JPEG message.
let stream = null;

function stopVideo(note = "") {
  if (stream) {
    stream.onclose = stream.onmessage = null;
    stream.close();
    stream = null;
  }
  URL.revokeObjectURL($("frame").src);
  $("frame").removeAttribute("src");
  $("frame").hidden = true;
  $("video").textContent = "Show video";
  $("video-note").textContent = note;
}

function startVideo(port) {
  stream = new WebSocket(`ws://${location.hostname}:${port}/stream`);
  stream.binaryType = "blob";
  stream.onmessage = ({ data }) => {
    URL.revokeObjectURL($("frame").src);
    $("frame").src = URL.createObjectURL(new Blob([data], { type: "image/jpeg" }));
    $("frame").hidden = false;
    $("video-note").textContent = "";
  };
  stream.onclose = () => stopVideo(`No video on port ${port}.`);
  $("video").textContent = "Hide video";
  $("video-note").textContent = "connecting…";
}

// Offered only while the selected container runs and publishes a port.
function offerVideo(container) {
  const port = container?.state === "running" ? container.ports[0] : undefined;
  $("video").hidden = !port;
  $("video").onclick = () => (stream ? stopVideo() : startVideo(port));
  if (!port && stream) stopVideo();
}

// Follow new lines unless the reader has scrolled up.
function setLog(pre, text) {
  if (pre.textContent === text) return; // keeps the reader's text selection
  const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 5;
  pre.replaceChildren(...text.split(/(?<=\n)/).map(line =>
    el("span", line, /\bERROR\b/.test(line) ? "error" : /\bWARN\b/.test(line) ? "warn" : "")));
  if (atEnd) pre.scrollTop = pre.scrollHeight;
}

const mib = b => (b / 1048576).toFixed(0) + " MiB";

function stat(label, value, ...more) {
  const card = el("div", "", "stat");
  card.append(el("span", label, "muted"), el("strong", value), ...more);
  return card;
}

async function showGpus() {
  const gpus = JSON.parse(await fetchText("api/gpus"));
  $("gpus").replaceChildren(...gpus.map(g => {
    const meter = document.createElement("meter");
    meter.max = g.memory_total_bytes;
    meter.value = g.memory_bytes;
    meter.title = "GPU memory";
    const details = [`${mib(g.memory_bytes)} of ${mib(g.memory_total_bytes)}`,
      g.temperature != null && `${g.temperature} °C`].filter(Boolean).join(" · ");
    return stat(g.name, g.percent != null ? `${g.percent} %` : "–", meter, el("small", details));
  }));
}

// A dash when the camera has nothing to do with a GPU.
function gpuText(c, gpu) {
  if (gpu) return mib(gpu.memory_bytes) + (gpu.percent != null ? ` · ${gpu.percent} %` : "");
  return c?.gpu_requested ? "requested" : "–";
}

function select(c) {
  if (selected !== c.id) stopVideo();
  selected = c.id;
  $("title").textContent = c.name;
  $("usage").textContent = "loading…";
  $("log").textContent = "";
  refresh.now();
}

function showSummary(rows) {
  const bad = rows.filter(r => r.problem).length;
  $("count").textContent = new Set(rows.filter(r => r.camera).map(r => r.camera.devnode)).size;
  $("healthy").textContent = rows.length - bad;
  $("attention").textContent = bad;
  $("healthy").parentElement.className = rows.length > bad ? "stat good" : "stat";
  $("attention").parentElement.className = bad ? "stat bad" : "stat";
}

async function showRows() {
  const rows = JSON.parse(await fetchText("api/cameras"));
  const body = $("rows");
  const focused = document.activeElement?.dataset.id; // the rows are rebuilt
  body.replaceChildren();
  for (const { rule, camera: cam, container: c, problem, gpu } of rows) {
    const tr = body.insertRow();
    cell(tr, el("b", rule ?? "no rule"),
      cam && el("small", `${cam.devnode} · ${cam.vendor_id}:${cam.product_id} ${cam.serial}`));
    cell(tr, el("span", c?.name ?? "–"), c && el("small", c.image));
    cell(tr, c ? badge(c.state, c.state === "running" ? "good" : "bad") : el("span", "–"), c && el("small", c.status));
    cell(tr, el("span", c?.ports.join(", ") || "–"));
    const cpu = tr.insertCell();
    cpu.textContent = cpuText(c?.id);
    if (c) cpu.dataset.cpu = c.id;
    cell(tr, el("span", gpuText(c, gpu)));
    cell(tr, badge(problem ?? "ok", problem ? "bad" : "good"));
    if (!c) continue;
    tr.className = c.id === selected ? "pick selected" : "pick";
    tr.tabIndex = 0;
    tr.dataset.id = c.id;
    tr.onclick = () => select(c);
    tr.onkeydown = e => { if (e.key === "Enter") select(c); };
    if (c.id === focused) tr.focus({ preventScroll: true });
  }
  if (!rows.length) {
    cell(body.insertRow(), el("span", "No camera plugged in and no camera container.", "muted"));
    body.rows[0].cells[0].colSpan = 7;
  }
  showSummary(rows);
  if (selected && !rows.some(r => r.container?.id === selected)) selected = null;
  offerVideo(rows.find(r => r.container && r.container.id === selected)?.container);
  $("detail").hidden = !selected;
  return rows;
}

async function showDetail(rows) {
  const id = selected;
  if (!id) return;
  showUsage(rows);
  const log = await fetchText(`api/containers/${id}/logs`);
  if (id === selected) setLog($("log"), log || "(no output)");
}

// One request chain at a time, restarted 2 s after it ends.
const refresh = {
  busy: false, again: false, timer: 0,
  async now() {
    if (this.busy) { this.again = true; return; }
    this.busy = true;
    clearTimeout(this.timer);
    try {
      const [rows] = await Promise.all([showRows(), showCpu(), showGpus()]);
      const measured = loadUsage(rows);
      await showDetail(rows);
      setLog($("supervisor"), await fetchText("api/supervisor-log").catch(e => e.message));
      await measured;
      $("error").hidden = true;
      $("live").textContent = "live";
      $("live").className = "badge good";
    } catch (e) {
      $("error").textContent = e.message;
      $("error").hidden = false;
      $("live").textContent = "not updating";
      $("live").className = "badge bad";
    }
    this.busy = false;
    this.timer = setTimeout(() => this.now(), this.again ? 0 : 2000);
    this.again = false;
  },
};
refresh.now();
