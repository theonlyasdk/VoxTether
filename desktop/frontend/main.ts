import policies from "./policies.js";

type Invoke = <T>(name: string, args?: object) => Promise<T>;
type AudioSettings = { gain_db: number; mode: string; gate: boolean; threshold_db: number; attack_ms: number;
  hold_ms: number; release_ms: number; suppression: boolean; engine: string; strength: number; };
type Format = { rate: number; channels: number; sample: string; source: string; raw: boolean; route: string; profile: string;
  device_rate: number | null; device_channels: number | null; device_encoding: string | null; effects: string; };
type Device = { name: string; address: string; usb: boolean; };
type Endpoint = { name: string; id: string; };
type Take = { id: string; name: string; created: number; size: number; format: Format; frames: number; container: string;
  processed: boolean; markers: { frame: number; label: string }[]; };
type Snapshot = { devices: Device[]; peers: Device[]; endpoints: Endpoint[]; selected_output: string | null; capture_name: string;
  status: { stage: string; name: string; usb: boolean; address: string; format: Format | null; input: number; output: number;
    muted: boolean; problem: string; dsp_ms: number; denoiser: string; compute_ms: number; jitter_ms: number; rtt_ms: number | null; };
  output_device: { format: string; buffer_ms: number; underruns: number; problem: string; };
  audio: AudioSettings; hotkeys: { mute: string; talk: string; marker: string }; autostart: boolean; close_to_tray: boolean; resume_usb: boolean; visualization: string; shortcut_problem: string;
  recording: [number, boolean] | null; saving: boolean; recording_problem: string;
};

const tauri = (window as unknown as { __TAURI__: { core: { invoke: Invoke; convertFileSrc: (path: string) => string } } }).__TAURI__;
const call = tauri.core.invoke;
const get = <T extends HTMLElement = HTMLElement>(id: string): T => {
  const node = document.getElementById(id);
  if (!node) throw new Error(`Missing ${id}`);
  return node as T;
};
const write = (id: string, text: string) => { get(id).textContent = text; };
const error = (problem: unknown) => { write("notice", String(problem)); };
const run = async (action: () => Promise<unknown>) => { try { write("notice", ""); await action(); } catch (problem) { error(problem); } };
const bind = (id: string, name: string, args?: () => object) => {
  get(id).addEventListener("click", () => void run(() => call(name, args?.())));
};
const svgNamespace = "http://www.w3.org/2000/svg";
const button = (icon: string, text: string, action: () => void) => {
  const element = document.createElement("button");
  element.type = "button";
  const svg = document.createElementNS(svgNamespace, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(svgNamespace, "use");
  use.setAttribute("href", `#${icon}-icon`);
  svg.append(use);
  const label = document.createElement("span");
  label.textContent = text;
  element.append(svg, label);
  element.addEventListener("click", action);
  return { element, label };
};
const buttonState = (id: string, icon: string, text: string) => {
  const node = get<HTMLButtonElement>(id);
  node.querySelector("use")?.setAttribute("href", `#${icon}-icon`);
  const label = node.querySelector("span");
  if (label && label.textContent !== text) label.textContent = text;
};
const seconds = (duration: number) => `${Math.floor(duration / 60)}:${String(Math.floor(duration % 60)).padStart(2, "0")}`;
const size = (bytes: number) => bytes >= 1048576 ? `${(bytes / 1048576).toFixed(1)} MB` : `${(bytes / 1024).toFixed(1)} KB`;
const value = (id: string) => get<HTMLInputElement>(id).value;
const checked = (id: string) => get<HTMLInputElement>(id).checked;
const number = (id: string) => Number(value(id));
let wired = false;
let cache: Snapshot | null = null;
let activePage = "connection";
let selectedName = "";
let deviceKey = "";
let endpointsKey = "";
let controlsKey = "";
let activeTake: Take | null = null;
let selectedPeaks: number[] = [];
let playbackRequest = 0;

function mode(usb: boolean, notify = true) {
  wired = usb;
  get("qr-panel").hidden = usb;
  get("usb-status").hidden = !usb;
  get<HTMLDetailsElement>("manual").open = false;
  write("usb-status", "");
  if (notify) void run(() => call("pairing_mode", { usb }));
  get("wifi-tab").setAttribute("aria-pressed", String(!usb));
  get("usb-tab").setAttribute("aria-pressed", String(usb));
  get("usb-help").hidden = !usb;
  get<HTMLInputElement>("address").value = "";
  get<HTMLInputElement>("pair-code").value = "";
  selectedName = "";
  if (cache) renderDevices(cache);
}

function choose(device: Device) {
  get<HTMLDetailsElement>("manual").open = true;
  get<HTMLInputElement>("address").value = device.address;
  selectedName = device.name;
  const paired = cache?.peers.some((peer) => peer.usb === wired && peer.address === device.address);
  if (paired) get("link-button").focus();
  else get("pair-code").focus();
}

function renderDevices(state: Snapshot) {
  const current = [...state.devices, ...state.peers].filter((device) => device.usb === wired && device.address !== "127.0.0.1:41874");
  const devices = [...new Map(current.map((device) => [device.address, device])).values()];
  const key = JSON.stringify([wired, devices, state.peers]);
  if (key === deviceKey) return;
  deviceKey = key;
  const list = get("devices");
  list.replaceChildren();
  for (const device of devices) {
    const { element, label } = button(device.usb ? "usb" : "phone", device.name, () => choose(device));
    label.className = "button-copy";
    const address = document.createElement("small");
    address.textContent = device.address.split(":")[0];
    label.append(address);
    list.append(element);
  }
  const peers = get("paired-list");
  peers.replaceChildren();
  for (const peer of state.peers) {
    const row = document.createElement("div");
    row.className = "setting-row";
    const label = document.createElement("p");
    label.textContent = `${peer.name} · ${peer.usb ? "USB" : "Wi-Fi"}`;
    row.append(label, button("unlink", "Forget", () => void run(async () => {
      if (await dialog("Forget this phone?", "You can pair it again from the phone.", "Forget", undefined, "unlink") !== null) {
        await call("forget", { address: peer.address, usb: peer.usb });
      }
    })).element);
    peers.append(row);
  }
}

function render(state: Snapshot) {
  if (!cache && (state.resume_usb || state.status.usb)) mode(true, false);
  cache = state;
  renderDevices(state);
  const status = state.status;
  const streaming = status.stage === "Streaming";
  updateWaveform(streaming);
  if (value("visualization") !== state.visualization) get<HTMLSelectElement>("visualization").value = state.visualization;
  const idle = ["Idle", "Error"].includes(status.stage);
  get("qr-panel").hidden = wired || !idle;
  get("usb-status").hidden = !wired || !idle;
  get("usb-help").hidden = !wired || !idle;
  const recorded = state.recording;
  const titles: Record<string, string> = { Streaming: "You’re live", Idle: "Connect your phone", Pairing: "Approve on your phone",
    Connecting: "Connecting…", Reconnecting: "Reconnecting…", Error: "Couldn’t connect" };
  write("status-title", titles[status.stage] ?? status.stage);
  write("status-label", streaming && status.muted ? "Muted" : status.stage);
  get("status-label").dataset.live = String(streaming && !status.muted);
  write("status-description", status.name ? `${status.name} · ${status.usb ? "USB" : "Wi-Fi"}` :
    wired ? "Start USB hosting on your phone." : "Tap “Scan PC QR code” in VoxTether on your phone.");
  write("link-problem", status.problem);
  const format = status.format;
  write("format", format ? `${format.source} · ${format.rate.toLocaleString()} Hz · ${format.sample.toUpperCase()} PCM · ${format.channels} ch` : "");
  write("device-format", format ? `Device: ${format.route} · ${format.device_rate ?? "unknown"} Hz · ${format.device_encoding ?? "unknown"} · ${format.device_channels ?? "unknown"} ch. Raw source ${format.raw ? "available" : "unavailable"}.${format.effects ? " Android effects: " + format.effects + "." : ""}` : "");
  write("health", format ? `Link RTT ${status.rtt_ms ?? "–"} ms · Jitter ${status.jitter_ms.toFixed(1)} ms · Playback queue ${state.output_device.buffer_ms.toFixed(0)} ms · ${state.output_device.underruns} underruns` : "");
  get<HTMLProgressElement>("input-meter").value = level(status.input);
  get<HTMLProgressElement>("output-meter").value = level(status.output);
  buttonState("mute-button", status.muted ? "muted" : "mic", status.muted ? "Unmute" : "Mute");
  get("mute-button").setAttribute("aria-pressed", String(status.muted));
  get<HTMLButtonElement>("disconnect-button").disabled = status.stage === "Idle";
  const selector = get<HTMLSelectElement>("outputs");
  const newEndpointKey = JSON.stringify([state.endpoints, state.selected_output]);
  if (endpointsKey !== newEndpointKey) {
    endpointsKey = newEndpointKey;
    selector.replaceChildren(new Option(state.endpoints.length ? "Automatic" : "No virtual output found", ""));
    for (const device of state.endpoints) selector.add(new Option(device.name, device.id));
    selector.value = state.selected_output ?? "";
  }
  write("output-help", state.output_device.problem || (state.endpoints.length
    ? `In your call or recording app, choose ${state.capture_name}. ${state.output_device.format}`.trim()
    : "Set up a virtual microphone to use your phone in other apps."));
  write("timer", recorded ? seconds(recorded[0]) : state.saving ? "Saving…" : "0:00");
  buttonState("pause-button", recorded?.[1] ? "play" : "pause", recorded?.[1] ? "Resume" : "Pause");
  get<HTMLButtonElement>("record-button").disabled = !streaming || Boolean(recorded) || state.saving;
  for (const id of ["pause-button", "stop-button", "marker-button"]) get<HTMLButtonElement>(id).disabled = !recorded;
  get<HTMLSelectElement>("container").disabled = Boolean(recorded) || state.saving;
  get<HTMLInputElement>("processed").disabled = Boolean(recorded) || state.saving;
  const flac = get<HTMLOptionElement>("flac");
  flac.disabled = format?.sample === "f32" || checked("processed");
  if (flac.disabled && value("container") === "flac") get<HTMLSelectElement>("container").value = "wav";
  write("record-problem", state.recording_problem);
  const processing = status.denoiser ? [status.denoiser, status.dsp_ms ? `${status.dsp_ms} ms delay` : "",
    status.compute_ms > 0 ? `${status.compute_ms.toFixed(2)} ms processing per block` : ""].filter(Boolean).join(" · ") : "";
  write("processing", processing);
  write("dsp-status", processing || (state.audio.suppression && state.audio.strength ? "Ready for microphone input" : "Off · Original audio passes through this stage."));
  const guidance: Record<string, string> = {
    deep_filter: "For speech in noisy rooms. Runs locally on CPU with 30 ms delay.",
    rnnoise: "For calls on slower computers. Runs locally on CPU with 10 ms delay.",
    spectral: "For steady hum and fans. No AI model required. Adds 20 ms."
  };
  write("engine-help", (guidance[state.audio.engine] ?? "") + (state.audio.engine === "spectral" ? "" :
    " AI needs 48 kHz mono or stereo. Other formats use spectral filtering.") + " Lower strength keeps more of the original sound.");
  write("shortcut-status", state.shortcut_problem);
  const next = JSON.stringify([state.audio, state.hotkeys, state.autostart, state.close_to_tray]);
  if (next !== controlsKey && !get("audio-controls").contains(document.activeElement) && !get("noise-controls").contains(document.activeElement)) {
    controlsKey = next;
    for (const [key, val] of Object.entries(state.audio)) {
      const node = get<HTMLInputElement>(key);
      if (typeof val === "boolean") node.checked = val; else node.value = String(val);
    }
    for (const [key, val] of Object.entries(state.hotkeys)) get<HTMLSelectElement>(`key-${key}`).value = val;
    get<HTMLInputElement>("autostart").checked = state.autostart;
    get<HTMLInputElement>("close-to-tray").checked = state.close_to_tray;
    updateSliders();
  }
}
function level(value: number) { return Math.sqrt(Math.min(1, Math.max(0, value))); }

async function refresh() {
  try { render(await call<Snapshot>("snapshot")); }
  catch (problem) { error(problem); }
  finally { window.setTimeout(refresh, 200); }
}

function dialog(title: string, description: string, confirm: string, initial?: string, icon = "check"): Promise<string | null> {
  const modal = get<HTMLDialogElement>("dialog");
  const input = get<HTMLInputElement>("dialog-input");
  write("dialog-title", title); write("dialog-copy", description); buttonState("dialog-ok", icon, confirm);
  input.hidden = initial === undefined;
  input.value = initial ?? "";
  modal.returnValue = "cancel";
  modal.showModal();
  if (!input.hidden) input.select();
  return new Promise((resolve) => modal.addEventListener("close",
    () => resolve(modal.returnValue === "ok" ? input.value : null), { once: true }));
}

async function loadLibrary(preferred?: string) {
  const takes = await call<Take[]>("library");
  const list = get("takes");
  list.replaceChildren();
  get("library-empty").hidden = takes.length !== 0;
  for (const take of takes) {
    const { element, label } = button("record", take.name, () => void run(() => openTake(take)));
    label.className = "button-copy";
    const meta = document.createElement("small");
    meta.textContent = `${new Date(take.created * 1000).toLocaleDateString()} · ${seconds(take.frames / take.format.rate)} · ${take.container.toUpperCase()} · ${size(take.size)}`;
    label.append(meta);
    list.append(element);
  }
  const candidate = takes.find((item) => item.id === preferred) ?? takes[0];
  if (candidate) await openTake(candidate);
  else { activeTake = null; get("take-details").hidden = true; }
}

async function openTake(take: Take) {
  const request = ++playbackRequest;
  activeTake = take;
  get("take-details").hidden = false;
  write("take-name", take.name);
  write("take-format", `${take.format.rate.toLocaleString()} Hz · ${take.format.sample.toUpperCase()} · ${take.format.channels} ch${take.processed ? " · Processed" : ""}`);
  const player = get<HTMLAudioElement>("player");
  player.pause();
  player.removeAttribute("src");
  player.load();
  selectedPeaks = [];
  const duration = take.frames / take.format.rate;
  get<HTMLInputElement>("trim-start").value = "0";
  get<HTMLInputElement>("trim-end").value = String(duration);
  const markers = get("take-markers");
  markers.replaceChildren();
  for (const marker of take.markers) {
    const position = marker.frame / take.format.rate;
    markers.append(button("marker", `${seconds(position)} ${marker.label}`, () => {
      if (Number.isFinite(player.duration)) player.currentTime = Math.min(player.duration, position);
    }).element);
  }
  draw();
  const result = await call<{ path: string; peaks: number[] }>("playback", { id: take.id });
  if (request !== playbackRequest) return;
  player.src = tauri.core.convertFileSrc(result.path);
  selectedPeaks = result.peaks;
  draw();
}

function draw() {
  const canvas = get<HTMLCanvasElement>("wave");
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  if (!width || !height) return;
  const density = window.devicePixelRatio || 1;
  canvas.width = width * density;
  canvas.height = height * density;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.scale(density, density);
  const colors = getComputedStyle(document.documentElement);
  const muted = colors.getPropertyValue("--muted").trim();
  const accent = colors.getPropertyValue("--accent").trim();
  const live = colors.getPropertyValue("--live").trim();
  const player = get<HTMLAudioElement>("player");
  const cursor = player.currentTime / player.duration;
  const step = width / selectedPeaks.length;
  selectedPeaks.forEach((peak, index) => {
    const size = Math.max(2, Math.min(peak, 1) * height * 0.9);
    ctx.fillStyle = index / selectedPeaks.length <= cursor ? live : accent;
    ctx.fillRect(index * step, (height - size) / 2, Math.max(1, step - .7), size);
  });
  if (activeTake) for (const marker of activeTake.markers) {
    ctx.fillStyle = muted;
    const x = marker.frame / Math.max(1, activeTake.frames) * width;
    ctx.fillRect(Math.min(width - 1, x), 0, 1, height);
  }
}

document.querySelectorAll<HTMLButtonElement>("nav button").forEach((node) => node.onclick = () => {
  activePage = node.dataset.page ?? "connection";
  window.scrollTo(0, 0);
  for (const page of ["connection", "library", "settings"]) get(`page-${page}`).hidden = page !== activePage;
  document.querySelectorAll("nav button").forEach((item) => item.removeAttribute("aria-current"));
  node.setAttribute("aria-current", "page");
  if (activePage === "library") void run(() => loadLibrary(activeTake?.id));
});
get("wifi-tab").onclick = () => mode(false);
get("usb-tab").onclick = () => mode(true);
get("connect-form").onsubmit = (event) => {
  event.preventDefault();
  void run(async () => {
    await call("connect", { address: value("address"), name: selectedName || "Android phone", usb: wired, code: value("pair-code") || null });
    get<HTMLInputElement>("pair-code").value = "";
  });
};
get("address").oninput = () => { selectedName = ""; };
get("processed").onchange = () => { if (cache) render(cache); };
for (const destination of ["creator", "source", "feedback", "website"]) {
  bind(destination, "open_link", () => ({ destination }));
}
const policyIcons: Record<string, string> = {
  "Microphone access": "mic", "Local discovery and pairing": "wifi",
  "What travels between devices": "arrow-left-right", "Recordings and other apps": "wave",
  "Storage and deletion": "hard-drive", "Feedback and external links": "external-link",
  "Using VoxTether": "wave", "Permission to record": "shield-check", "Paired devices": "monitor-smartphone",
  "Recordings and reliability": "cloud-backup", "Third-party software": "layout-grid",
  "Software license": "file-text", "Warranty and liability": "scale", "Questions": "circle-help"
};
for (const button of document.querySelectorAll<HTMLButtonElement>("[data-policy]")) {
  button.onclick = () => {
    const title = button.dataset.policy!;
    const modal = get<HTMLDialogElement>("policy");
    write("policy-title", title);
    const body = get("policy-body");
    body.replaceChildren();
    for (const [heading, text] of policies[title]) {
      const section = document.createElement("h3");
      const icon = document.createElementNS(svgNamespace, "svg");
      icon.setAttribute("class", "icon");
      icon.setAttribute("aria-hidden", "true");
      const use = document.createElementNS(svgNamespace, "use");
      use.setAttribute("href", `#${policyIcons[heading] ?? "file-text"}-icon`);
      icon.append(use);
      section.append(icon, heading);
      const paragraph = document.createElement("p");
      paragraph.textContent = text;
      body.append(section, paragraph);
    }
    modal.showModal();
    body.scrollTop = 0;
  };
}
bind("disconnect-button", "disconnect");
bind("mute-button", "mute");
bind("driver-button", "audio_setup");
get("usb-accessory").hidden = !navigator.userAgent.includes("Macintosh");
bind("usb-accessory", "usb_accessory");
bind("refresh-outputs", "refresh_outputs");
get("outputs").onchange = () => void run(() => call("choose_output", { id: value("outputs") || null }));
bind("record-button", "record_start", () => ({ container: value("container"), processed: checked("processed") }));
bind("pause-button", "record_pause");
bind("stop-button", "record_stop");
get("marker-button").onclick = () => void run(async () => {
  const label = await dialog("Add a marker", "The label is optional.", "Add marker", "", "marker");
  if (label !== null) await call("record_marker", { label });
});
get("gpu-option").hidden = !navigator.userAgent.includes("Windows");
bind("broadcast", "open_link", () => ({ destination: "broadcast" }));
get("audio-controls").onchange = get("noise-controls").onchange = () => void run(() => call("set_audio", { settings: {
  gain_db: number("gain_db"), mode: value("mode"), gate: checked("gate"), threshold_db: number("threshold_db"),
  attack_ms: number("attack_ms"), hold_ms: number("hold_ms"), release_ms: number("release_ms"),
  suppression: checked("suppression"), engine: value("engine"), strength: number("strength")
} }));
function updateSliders() {
  for (const id of ["gain_db", "strength"]) {
    const slider = get<HTMLInputElement>(id);
    slider.style.setProperty("--fill", ((slider.valueAsNumber - +slider.min) / (+slider.max - +slider.min) * 100) + "%");
  }
  write("gain-value", `${number("gain_db")} dB`);
  write("strength-value", Math.round(number("strength") * 100) + "%");
}
get("gain_db").oninput = get("strength").oninput = updateSliders;
get("close-to-tray").onchange = () => void run(() => call("set_close_to_tray", { enabled: checked("close-to-tray") }));
for (const key of ["mute", "talk", "marker"]) {
  const select = get<HTMLSelectElement>(`key-${key}`);
  for (let i = 1; i <= 12; i++) select.add(new Option(`F${i}`, `F${i}`));
}
let savedTimer = 0;
get("save-hotkeys").onclick = () => void run(async () => {
  await call("set_hotkeys", { keys: { mute: value("key-mute"), talk: value("key-talk"), marker: value("key-marker") } });
  window.clearTimeout(savedTimer);
  buttonState("save-hotkeys", "check", "Saved");
  savedTimer = window.setTimeout(() => buttonState("save-hotkeys", "save", "Save shortcuts"), 1600);
});
get("autostart").onchange = () => void run(() => call("set_autostart", { enabled: checked("autostart") }));
get("refresh-library").onclick = () => void run(() => loadLibrary(activeTake?.id));
get("rename-take").onclick = () => void run(async () => {
  if (!activeTake) return;
  const { id, name } = activeTake;
  const newName = await dialog("Rename recording", "", "Rename", name, "edit");
  if (newName !== null) { await call("rename_take", { id, name: newName }); await loadLibrary(id); }
});
get("delete-take").onclick = () => void run(async () => {
  if (!activeTake) return;
  const id = activeTake.id;
  if (await dialog("Delete recording?", "This removes the file from your recording library.", "Delete", undefined, "delete") !== null) {
    get<HTMLAudioElement>("player").removeAttribute("src");
    get<HTMLAudioElement>("player").load();
    await call("delete_take", { id }); await loadLibrary();
  }
});
for (const [id, command] of [["reveal-take", "reveal_take"], ["export-take", "export_take"]]) {
  get(id).onclick = () => void run(async () => { if (activeTake) await call(command, { id: activeTake.id }); });
}
for (const replace of [false, true]) {
  get(replace ? "replace-trim" : "save-trim").onclick = () => void run(async () => {
    if (!activeTake) return;
    const id = activeTake.id;
    if (replace && await dialog("Replace the original?", "Only the selected range will remain.", "Replace", undefined, "replace") === null) return;
    await call("trim_take", { id, start: number("trim-start"), end: number("trim-end"), replace });
    await loadLibrary(replace ? id : undefined);
  });
}
get("wave").onclick = (event) => {
  const player = get<HTMLAudioElement>("player");
  if (Number.isFinite(player.duration)) player.currentTime = event.offsetX / get("wave").clientWidth * player.duration;
};
get("player").ontimeupdate = draw;
get("player").onloadedmetadata = draw;
new ResizeObserver(draw).observe(get("wave"));
get("visualization").onchange = () => void run(() => call("set_visualization", { style: value("visualization") }));

const waveCanvas = get<HTMLCanvasElement>("live-wave");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
let sampling = false;
function updateWaveform(streaming: boolean) {
  waveCanvas.hidden = !streaming || reducedMotion.matches;
  if (!sampling && !waveCanvas.hidden && activePage === "connection" && !document.hidden) void sampleWaveform();
}

async function sampleWaveform() {
  if (waveCanvas.hidden || activePage !== "connection" || document.hidden) { sampling = false; return; }
  sampling = true;
  try {
    const peaks = await call<number[]>("live_waveform");
    drawLive(peaks, value("visualization"));
    window.setTimeout(sampleWaveform, 29);
  } catch (problem) { sampling = false; error(problem); }
}

function drawLive(peaks: number[], style: string) {
  const ctx = waveCanvas.getContext("2d");
  if (!ctx || !waveCanvas.clientWidth || !peaks.length) return;
  const width = Math.round(waveCanvas.clientWidth * devicePixelRatio);
  const height = Math.round(waveCanvas.clientHeight * devicePixelRatio);
  if (waveCanvas.width !== width || waveCanvas.height !== height) {
    waveCanvas.width = width;
    waveCanvas.height = height;
  }
  ctx.clearRect(0, 0, width, height);
  const mid = height / 2, step = width / peaks.length;
  const colors = getComputedStyle(waveCanvas);
  const tint = ctx.createLinearGradient(0, 0, width, 0);
  tint.addColorStop(0, colors.getPropertyValue("--live"));
  tint.addColorStop(.5, colors.getPropertyValue("--accent"));
  tint.addColorStop(1, colors.getPropertyValue("--live"));
  ctx.strokeStyle = ctx.fillStyle = tint;
  ctx.lineCap = "round";
  ctx.globalAlpha = 1;
  // Same dB scale and smoothstep edge envelope as Android's LiveWaveform.
  const heights = peaks.map((peak, i) => {
    const t = Math.min(1, Math.min(i, peaks.length - 1 - i) / 9);
    const level = Math.min(1, (60 + 20 * Math.log10(Math.max(.001, peak))) / 60);
    return level * mid * .88 * t * t * (3 - 2 * t);
  });
  if (style === "Ribbon") {
    ctx.beginPath();
    for (const sign of [-1, 1]) {
      ctx.moveTo(step / 2, mid);
      for (let i = 1; i < heights.length; i++) {
        const x = i * step, y = mid + sign * heights[i];
        ctx.bezierCurveTo(x, mid + sign * heights[i-1], x, y, x + step / 2, y);
      }
    }
    ctx.lineWidth = 1.6 * devicePixelRatio;
    ctx.stroke();
    ctx.globalAlpha = .16;
    ctx.fill();
    return;
  }
  heights.forEach((h, i) => {
    const x = step * (i + .5);
    const opacity = .48 + .52 * i / (heights.length - 1);
    ctx.beginPath();
    if (style === "Dots") {
      ctx.globalAlpha = opacity;
      const count = Math.round(h / step);
      for (let j = -count; j <= count; j++) {
        ctx.moveTo(x + step * .32, mid + j * step);
        ctx.arc(x, mid + j * step, step * .32, 0, Math.PI * 2);
      }
      ctx.fill();
    } else {
      ctx.moveTo(x, mid - h);
      ctx.lineTo(x, mid + h);
      ctx.lineWidth = step * 1.65;
      ctx.globalAlpha = h / mid * .13;
      ctx.stroke();
      ctx.lineWidth = step * .58;
      ctx.globalAlpha = opacity;
      ctx.stroke();
    }
  });
}

let lastPixels = "";
async function pollPairing() {
  const usb = wired;
  try {
    if (activePage !== "connection" || !cache || !["Idle", "Error"].includes(cache.status.stage)) return;
    const pixels = await call<string>("pairing_poll", { usb });
    if (usb !== wired) return;
    if (usb) { write("usb-status", pixels); return; }
    const canvas = get<HTMLCanvasElement>("qr");
    canvas.hidden = !pixels;
    if (!pixels) return;
    write("qr-caption", "Scan with VoxTether on your phone");
    if (lastPixels === pixels) return;
    lastPixels = pixels;
    const side = Math.sqrt(pixels.length);
    const scale = Math.max(3, Math.floor(210 / (side + 8)));
    canvas.width = canvas.height = (side + 8) * scale;
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = "#0c211a";
    for (let i = 0; i < pixels.length; i++) {
      if (pixels[i] === "1") ctx.fillRect((i % side + 4) * scale, (Math.floor(i / side) + 4) * scale, scale, scale);
    }
  } catch (e) {
    if (wired !== usb) return;
    if (!usb) get("qr").hidden = true;
    write(usb ? "usb-status" : "qr-caption", String(e));
  } finally { window.setTimeout(pollPairing, wired ? 1700 : 700); }
}
void refresh();
void pollPairing();
