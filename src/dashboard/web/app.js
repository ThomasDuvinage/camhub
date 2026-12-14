const $ = id => document.getElementById(id);
let selected = null; // container id

async function fetchText(url) {
  const r = await fetch(url);
  const text = await r.text();
  if (!r.ok) throw new Error(text || r.statusText);
  return text;
}

// Text only, never innerHTML: names and logs come from devices and containers.
function cell(tr, main, sub, cls) {
  const td = tr.insertCell();
  td.textContent = main;
  if (cls) td.className = cls;
  if (sub) td.appendChild(document.createElement("small")).textContent = sub;
}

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
  const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 5;
  pre.textContent = text;
  if (atEnd) pre.scrollTop = pre.scrollHeight;
}

const mib = b => (b / 1048576).toFixed(0) + " MiB";

async function showGpus() {
  const gpus = JSON.parse(await fetchText("api/gpus"));
  $("gpus").textContent = gpus.map(g =>
    [g.name,
     g.percent != null && `${g.percent} % busy`,
     `memory ${mib(g.memory_bytes)} of ${mib(g.memory_total_bytes)}`,
     g.temperature != null && `${g.temperature} °C`].filter(Boolean).join(" · ")).join("\n");
}

// "-" when the camera has nothing to do with a GPU.
function gpuText(c, gpu) {
  if (gpu) return mib(gpu.memory_bytes) + (gpu.percent != null ? ` · ${gpu.percent} %` : "");
  return c?.gpu_requested ? "requested" : "-";
}

async function showRows() {
  const rows = JSON.parse(await fetchText("api/cameras"));
  const body = $("rows");
  body.replaceChildren();
  for (const { rule, camera: cam, container: c, problem, gpu } of rows) {
    const tr = body.insertRow();
    cell(tr, rule ?? "-");
    cell(tr, cam ? cam.devnode : "-", cam && `${cam.vendor_id}:${cam.product_id} ${cam.serial}`);
    cell(tr, c ? c.name : "-", c?.image);
    cell(tr, c ? c.state : "-", c?.status);
    cell(tr, c?.ports.join(", ") || "-");
    cell(tr, gpuText(c, gpu));
    cell(tr, problem ?? "ok", null, problem ? "bad" : "good");
    if (!c) continue;
    tr.className = c.id === selected ? "pick selected" : "pick";
    tr.onclick = () => { if (selected !== c.id) stopVideo(); selected = c.id; $("title").textContent = c.name; $("log").textContent = $("usage").textContent = "loading…"; refresh.now(); };
  }
  if (!rows.length) cell(body.insertRow(), "No camera plugged in and no camera container.");
  if (selected && !rows.some(r => r.container?.id === selected)) selected = null;
  offerVideo(rows.find(r => r.container && r.container.id === selected)?.container);
  $("detail").hidden = !selected;
  return rows;
}

async function showDetail(rows) {
  const id = selected;
  if (!id) return;
  const running = rows.some(r => r.container?.id === id && r.container.state === "running");
  const log = await fetchText(`api/containers/${id}/logs`);
  if (id !== selected) return;
  setLog($("log"), log || "(no output)");
  if (!running) { $("usage").textContent = "Not running."; return; }
  const u = JSON.parse(await fetchText(`api/containers/${id}/usage`));
  if (id !== selected) return;
  $("usage").textContent = `CPU ${u.cpu_percent.toFixed(1)} % · memory ${mib(u.memory_bytes)} of ${mib(u.memory_limit_bytes)}`;
}

// One request chain at a time, restarted 2 s after it ends.
const refresh = {
  busy: false, again: false, timer: 0,
  async now() {
    if (this.busy) { this.again = true; return; }
    this.busy = true;
    clearTimeout(this.timer);
    try {
      await showGpus();
      const rows = await showRows();
      await showDetail(rows);
      setLog($("supervisor"), await fetchText("api/supervisor-log").catch(e => e.message));
      $("error").textContent = "";
    } catch (e) {
      $("error").textContent = e.message;
    }
    this.busy = false;
    this.timer = setTimeout(() => this.now(), this.again ? 0 : 2000);
    this.again = false;
  },
};
refresh.now();
