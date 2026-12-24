import policies from "./policies.js";
import { createEffects } from "./effects.js";
import type { AudioSettings } from "./fx-model.js";

type Invoke = <T>(name: string, args?: object) => Promise<T>;
type Format = { rate: number; channels: number; sample: string; source: string; raw: boolean; route: string; profile: string;
  device_rate: number | null; device_channels: number | null; device_encoding: string | null; effects: string; };
type Device = { name: string; address: string; usb: boolean; service: string | null; paired: boolean; peer_id: string | null; };
type Endpoint = { name: string; id: string; };
type Take = { id: string; name: string; created: number; size: number; format: Format; frames: number; container: string;
  processed: boolean; markers: { frame: number; label: string }[]; };
type UpdateInfo = { version: string; notes: string; asset_name: string; download_url: string; size: number; html_url: string; install_kind: string; };
type UpdateState = { checking: boolean; downloading: boolean; downloaded_bytes: number; total_bytes: number | null; speed_bps: number; available: UpdateInfo | null; message: string; error: string; };
type Snapshot = { app_version: string; devices: Device[]; peers: Device[]; endpoints: Endpoint[]; selected_output: string | null; capture_name: string;
  status: { stage: string; name: string; usb: boolean; address: string; format: Format | null; input: number; output: number;
    muted: boolean; manual_mute: boolean; problem: string; dsp_ms: number; denoiser: string; compute_ms: number; jitter_ms: number; rtt_ms: number | null;
    peer_version: string | null; version_mismatch: boolean; };
  output_device: { format: string; buffer_ms: number; underruns: number; problem: string; };
  audio: AudioSettings; hotkeys: { mute: string; talk: string; marker: string }; autostart: boolean; close_to_tray: boolean;
  suppress_version_warning: boolean; auto_update: boolean; update: UpdateState;
  resume_usb: boolean; visualization: string; theme: "system" | "light" | "dark"; shortcut_problem: string;
  recording: [number, boolean] | null; saving: boolean; last_take_id: string | null; recording_problem: string;
};

const tauri = (window as unknown as { __TAURI__: { core: { invoke: Invoke; convertFileSrc: (path: string) => string } } }).__TAURI__;
const call = tauri.core.invoke;
const get = <T extends HTMLElement = HTMLElement>(id: string): T => {
  const node = document.getElementById(id);
  if (!node) throw new Error(`Missing ${id}`);
  return node as T;
};
const write = (id: string, text: string) => {
  const node = get(id);
  if (node.textContent !== text) node.textContent = text;
};
const error = (problem: unknown) => { write("notice", String(problem)); };
const run = async (action: () => Promise<unknown>) => { try { write("notice", ""); await action(); } catch (problem) { error(problem); } };
const bind = (id: string, name: string, args?: () => object) => {
  get(id).addEventListener("click", () => void run(() => call(name, args?.())));
};
const svgNamespace = "http://www.w3.org/2000/svg";
const svgIcon = (name: string) => {
  const svg = document.createElementNS(svgNamespace, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(svgNamespace, "use");
  use.setAttribute("href", `#${name}-icon`);
  svg.append(use);
  return svg;
};
const button = (icon: string, text: string, action: () => void) => {
  const element = document.createElement("button");
  element.type = "button";
  const label = document.createElement("span");
  label.textContent = text;
  element.append(svgIcon(icon), label);
  element.addEventListener("click", action);
  return { element, label };
};
const buttonState = (id: string, icon: string, text: string) => {
  const node = get<HTMLButtonElement>(id);
  node.querySelector("use")?.setAttribute("href", `#${icon}-icon`);
  const label = node.querySelector("span:not(.ripple-wave)");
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
let takesList: Take[] = [];
let activeTake: Take | null = null;
let selectedPeaks: number[] = [];
let playbackRequest = 0;
let lastOutputConfigured: boolean | null = null;
let offlineOpen = false;
let wasSaving = false;
let showSavedTake = false;
let markerTimer = 0;
let holdingMute = false;
let revealedApp = false;
let warnedMismatchSession = "";
let promptedUpdateVersion = "";
let renderedNotesKey = "";
const deviceButtonMap = new WeakMap<HTMLElement, { device: Device; kind: "ready" | "new" | "offline" }>();

function fitMiddleEllipsis(el: HTMLElement, fullText: string) {
  el.textContent = fullText;
  el.title = fullText;
  if (el.scrollWidth <= el.clientWidth || el.clientWidth === 0) return;
  let low = 1;
  let high = Math.floor(fullText.length / 2);
  let best = "…";
  while (low <= high) {
    const mid = (low + high) >> 1;
    const candidate = `${fullText.slice(0, mid)}…${fullText.slice(fullText.length - mid)}`;
    el.textContent = candidate;
    if (el.scrollWidth <= el.clientWidth) {
      best = candidate;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  el.textContent = best;
}

function fitAllDeviceNames() {
  for (const el of document.querySelectorAll<HTMLElement>("#devices .device-name, #offline-devices .device-name")) {
    const full = el.dataset.fullName;
    if (full) fitMiddleEllipsis(el, full);
  }
}

function positionPillSlider(container: HTMLElement | null, activeSelector: string, instant = false) {
  if (!container) return;
  const slider = container.querySelector<HTMLElement>(":scope > .pill-slider");
  const active = container.querySelector<HTMLElement>(activeSelector);
  if (!slider || !active || active.offsetWidth === 0 || active.offsetHeight === 0) return;
  const snap = instant || !container.dataset.ready;
  if (snap) slider.style.transition = "none";
  slider.style.width = `${active.offsetWidth}px`;
  slider.style.height = `${active.offsetHeight}px`;
  slider.style.transform = `translate3d(${active.offsetLeft}px, ${active.offsetTop}px, 0)`;
  if (snap) {
    void slider.offsetWidth;
    slider.style.transition = "";
    container.dataset.ready = "true";
  }
}

function syncPillSliders(instant = false) {
  positionPillSlider(document.querySelector("nav.tabs"), 'button[aria-current="page"]', instant);
  positionPillSlider(document.querySelector(".segment"), 'button[aria-pressed="true"]', instant);
}

function mode(usb: boolean, notify = true) {
  wired = usb;
  get("pair-qr-button").hidden = usb;
  get("usb-status").hidden = !usb;
  const qrModal = get<HTMLDialogElement>("qr-dialog");
  if (usb && qrModal.open) qrModal.close();
  write("usb-status", "");
  if (notify) void run(() => call("pairing_mode", { usb }));
  get("wifi-tab").setAttribute("aria-pressed", String(!usb));
  get("usb-tab").setAttribute("aria-pressed", String(usb));
  positionPillSlider(document.querySelector(".segment"), 'button[aria-pressed="true"]');
  get("usb-help").hidden = !usb || get("usb-accessory").hidden;
  get<HTMLInputElement>("address").value = "";
  get<HTMLInputElement>("pair-code").value = "";
  selectedName = "";
  offlineOpen = false;
  if (cache) renderDevices(cache);
  if (notify) schedulePairingPoll(0);
}

function connectPeer(device: Device) {
  void run(() => call("connect", {
    address: device.address,
    name: device.name,
    usb: wired,
    code: null,
    service: device.service,
    peer_id: device.peer_id,
  }));
}

async function promptPair(device: Device) {
  const code = await dialog(
    `Pair with ${device.name}`,
    `Enter the pairing code shown on ${device.name}.`,
    "Connect",
    "",
    "link",
    true,
  );
  if (code === null) return;
  const trimmed = code.trim();
  if (!trimmed) {
    error("Enter the pairing code shown on the phone");
    return;
  }
  await run(() => call("connect", {
    address: device.address,
    name: device.name,
    usb: wired,
    code: trimmed,
    service: device.service,
    peer_id: null,
  }));
}

function isSameDevice(a: Device, b: Device): boolean {
  if (a.peer_id && b.peer_id) return a.peer_id === b.peer_id;
  if (a.address === b.address) return true;
  if (a.service && b.service && a.service === b.service) return true;
  const generic = new Set(["", "Android phone", "USB phone", "USB tethered phone", "USB accessory"]);
  return !generic.has(a.name) && a.name === b.name;
}

function renderDevices(state: Snapshot) {
  const liveMap = new Map<string, Device>();
  for (const device of state.devices) {
    if (device.usb !== wired || device.address === "127.0.0.1:41874") continue;
    const existing = liveMap.get(device.address);
    if (!existing || (!existing.paired && device.paired)) liveMap.set(device.address, device);
  }
  const discovered = [...liveMap.values()];
  const ready = discovered.filter((device) => device.paired);
  const unpaired = discovered.filter((device) => !device.paired);
  const offline = state.peers.filter((peer) =>
    peer.usb === wired &&
    peer.address !== "127.0.0.1:41874" &&
    !ready.some((device) => isSameDevice(device, peer))
  );
  const key = JSON.stringify([wired, ready, unpaired, offline, state.peers]);
  if (key === deviceKey) return;
  deviceKey = key;
  const list = get("devices");
  const offlineList = get("offline-devices");
  list.replaceChildren();
  offlineList.replaceChildren();
  const buildGroup = (target: HTMLElement, title: string, items: Device[], kind: "ready" | "new" | "offline") => {
    if (!items.length) return;
    const group = document.createElement("section");
    group.className = "device-group";
    if (title) {
      const heading = document.createElement("p");
      heading.className = "device-group-label";
      heading.textContent = title;
      group.append(heading);
    }
    const itemsBox = document.createElement("div");
    itemsBox.className = "device-list";
    for (const device of items) {
      const displayName = device.name.replace(/^VoxTether\s*·\s*/i, "") || device.name;
      const { element, label } = button(
        device.usb ? "usb" : "phone",
        "",
        kind === "new" ? () => void promptPair(device) : () => connectPeer(device),
      );
      if (kind === "offline") element.classList.add("device-offline");
      label.className = "button-copy";
      const nameSpan = document.createElement("span");
      nameSpan.className = "device-name";
      nameSpan.dataset.fullName = displayName;
      nameSpan.textContent = displayName;
      nameSpan.title = displayName;
      const address = document.createElement("small");
      const ip = device.address.split(":")[0];
      address.textContent = kind === "ready" ? `${ip} · Ready` : kind === "new" ? `${ip} · Pair` : `${ip} · Offline`;
      label.append(nameSpan, address);
      deviceButtonMap.set(element, { device, kind });
      itemsBox.append(element);
    }
    group.append(itemsBox);
    target.append(group);
  };
  buildGroup(list, "", ready, "ready");
  buildGroup(list, "Nearby phones", unpaired, "new");
  const hasOffline = offline.length > 0;
  get("offline-wrap").hidden = !hasOffline;
  if (!hasOffline) offlineOpen = false;
  get("offline-toggle").setAttribute("aria-expanded", String(offlineOpen));
  write("offline-toggle-label", `Saved offline (${offline.length})`);
  offlineList.hidden = !offlineOpen;
  if (hasOffline) buildGroup(offlineList, "", offline, "offline");
  requestAnimationFrame(fitAllDeviceNames);
  const peers = get("paired-list");
  peers.replaceChildren();
  for (const peer of state.peers) {
    const row = document.createElement("div");
    row.className = "setting-item static-row";
    const icon = svgIcon(peer.usb ? "usb" : "phone");
    icon.setAttribute("class", "icon setting-icon");
    const copy = document.createElement("span");
    copy.className = "setting-copy";
    const title = document.createElement("span");
    title.className = "setting-title";
    title.textContent = peer.name.replace(/^VoxTether\s*·\s*/i, "") || peer.name;
    const sub = document.createElement("small");
    sub.className = "setting-sub";
    const ip = peer.address.split(":")[0];
    sub.textContent = peer.usb ? "USB" : (ip && ip !== "0.0.0.0" ? `Wi-Fi · ${ip}` : "Wi-Fi");
    copy.append(title, sub);
    const forgetButton = button("unlink", "Forget", () => void run(async () => {
      if (await dialog("Forget this phone?", "You can pair it again from the phone.", "Forget", undefined, "unlink") !== null) {
        await call("forget", { address: peer.address, usb: peer.usb, peer_id: peer.peer_id });
      }
    })).element;
    forgetButton.classList.add("compact", "warning");
    row.append(icon, copy, forgetButton);
    peers.append(row);
  }
}

function renderChecklist(state: Snapshot) {
  const hasDriver = state.endpoints.length > 0;
  get("setup-checklist").hidden = hasDriver;
  if (hasDriver) return;
  write("step-driver-detail", "Install a virtual microphone driver so call and recording apps can hear your phone.");
}

function render(state: Snapshot) {
  if (!cache && (state.resume_usb || state.status.usb)) mode(true, false);
  else if (cache && lastStage === "Idle" && state.status.stage !== "Idle" && state.status.usb !== wired) {
    mode(state.status.usb, false);
  }
  lastStage = state.status.stage;
  cache = state;
  renderChecklist(state);
  renderDevices(state);
  const status = state.status;
  const streaming = status.stage === "Streaming";
  updateWaveform(streaming);
  effects.update(state.audio, status, audioDefaults);
  const themeSelect = get<HTMLSelectElement>("theme");
  if (document.activeElement !== themeSelect && themeSelect.value !== state.theme) {
    themeSelect.value = state.theme;
  }
  if (document.documentElement.dataset.theme !== state.theme) applyTheme(state.theme);
  if (value("visualization") !== state.visualization) get<HTMLSelectElement>("visualization").value = state.visualization;
  const idle = ["Idle", "Error"].includes(status.stage);
  const hasSavedPeers = state.peers.length > 0;
  const pairingCard = get("pairing-card");
  const pairingWasHidden = pairingCard.hidden;
  pairingCard.hidden = !idle;
  if (idle && pairingWasHidden) {
    positionPillSlider(document.querySelector(".segment"), 'button[aria-pressed="true"]', true);
  }
  get("pair-qr-button").hidden = wired || !idle;
  if (!idle) {
    const qrModal = get<HTMLDialogElement>("qr-dialog");
    if (qrModal.open) qrModal.close();
    const manualModal = get<HTMLDialogElement>("manual-dialog");
    if (manualModal.open) manualModal.close();
  }
  get("usb-status").hidden = !wired || !idle;
  get("usb-help").hidden = !wired || !idle || get("usb-accessory").hidden;
  const recorded = state.recording;
  const titles: Record<string, string> = { Streaming: "You’re live", Idle: "Connect your phone", Pairing: "Approve on your phone",
    Connecting: "Connecting…", Reconnecting: "Reconnecting…", Error: "Couldn’t connect" };
  write("status-title", titles[status.stage] ?? status.stage);
  const ptt = state.audio.mode === "push_to_talk";
  const ptm = state.audio.mode === "push_to_mute";
  write(
    "status-label",
    streaming && status.muted
      ? (ptt ? `Muted (Push-to-talk · Hold ${state.hotkeys.talk})` : ptm && !status.manual_mute && !holdingMute ? `Muted (Hold ${state.hotkeys.talk})` : "Muted")
      : status.stage,
  );
  get("status-label").dataset.live = String(streaming && !status.muted);
  get("status-label").hidden = status.stage === "Idle";
  get("status-label").dataset.concealed = String(streaming && !status.muted && !waveCanvas.hidden);
  const hasUsbWired = wired && state.devices.some((device) => device.usb && device.address !== "127.0.0.1:41874");
  write("status-description", status.name ? `${status.name} · ${status.usb ? "USB" : "Wi-Fi"}` :
    wired ? (hasUsbWired ? "Select your USB phone below, or start USB hosting on your phone." : "Connect your phone with a USB cable.") :
    hasSavedPeers ? "Open VoxTether on your phone to connect, or pair with QR." :
    "Scan a QR code in the VoxTether app on your phone.");
  write("link-problem", status.problem);
  const format = status.format;
  write("format", format ? `${format.source} · ${format.rate.toLocaleString()} Hz · ${format.sample.toUpperCase()} PCM · ${format.channels} ch` : "");
  write("device-format", format ? `Device: ${format.route} · ${format.device_rate ?? "unknown"} Hz · ${format.device_encoding ?? "unknown"} · ${format.device_channels ?? "unknown"} ch. Raw source ${format.raw ? "available" : "unavailable"}.${format.effects ? " Android effects: " + format.effects + "." : ""}` : "");
  write("health", format ? `Link RTT ${status.rtt_ms ?? "–"} ms · Jitter ${status.jitter_ms.toFixed(1)} ms · Playback queue ${state.output_device.buffer_ms.toFixed(0)} ms · ${state.output_device.underruns} underruns` : "");
  get("meters").hidden = !streaming;
  get("quick-audio").hidden = !streaming;
  get<HTMLProgressElement>("input-meter").value = level(status.input);
  get<HTMLProgressElement>("output-meter").value = level(status.output);
  const buttonMuted = (ptt || ptm || holdingMute) ? status.manual_mute : status.muted;
  buttonState("mute-button", buttonMuted ? "muted" : "mic", buttonMuted ? "Unmute" : "Mute");
  get("mute-button").setAttribute("aria-pressed", String(buttonMuted));
  get("status-actions").hidden = status.stage === "Idle";
  get("mute-button").hidden = !streaming;
  get("hold-mute-button").hidden = !streaming;
  if (!streaming) setHoldMute(false);
  get<HTMLButtonElement>("disconnect-button").disabled = status.stage === "Idle";
  const selector = get<HTMLSelectElement>("outputs");
  const newEndpointKey = JSON.stringify([state.endpoints, state.selected_output]);
  if (endpointsKey !== newEndpointKey) {
    endpointsKey = newEndpointKey;
    selector.replaceChildren(new Option(state.endpoints.length ? "Automatic" : "No virtual output found", ""));
    for (const device of state.endpoints) selector.add(new Option(device.name, device.id));
    selector.value = state.selected_output ?? "";
  }
  const configured = state.endpoints.length > 0 && !state.output_device.problem;
  if (lastOutputConfigured === null || lastOutputConfigured !== configured) {
    get<HTMLDetailsElement>("output-details").open = !configured;
    lastOutputConfigured = configured;
  }
  const selectedLabel = selector.selectedOptions[0]?.textContent || "Automatic";
  write("output-summary", !state.endpoints.length
    ? "Setup required"
    : state.output_device.problem
      ? "Attention needed"
      : selectedLabel);
  write("output-help", state.output_device.problem || (state.endpoints.length
    ? `In your call or recording app, choose ${state.capture_name}. ${state.output_device.format}`.trim()
    : "Set up a virtual microphone to use your phone in other apps."));
  if (recorded || state.saving) showSavedTake = false;
  else if (wasSaving && !state.recording_problem && state.last_take_id) showSavedTake = true;
  if (!state.last_take_id) showSavedTake = false;
  wasSaving = state.saving;
  get("record-saved").hidden = !showSavedTake;
  get("live-controls").hidden = !streaming && !recorded && !state.saving && !showSavedTake && !state.recording_problem;
  const timer = get("timer");
  timer.hidden = !recorded && !state.saving;
  timer.dataset.saving = String(!recorded && state.saving);
  write("timer", recorded ? seconds(recorded[0]) : state.saving ? "Saving…" : "0:00");
  const recordingState = get("recording-state");
  recordingState.hidden = !recorded;
  if (recorded) {
    recordingState.dataset.paused = String(Boolean(recorded[1]));
    recordingState.textContent = recorded[1] ? "Paused" : "Live";
  }
  buttonState("pause-button", recorded?.[1] ? "play" : "pause", recorded?.[1] ? "Resume" : "Pause");
  get<HTMLButtonElement>("record-button").hidden = Boolean(recorded);
  get("record-source").hidden = Boolean(recorded);
  get("original-warning").hidden = value("record-source") !== "original";
  get<HTMLButtonElement>("record-button").disabled = !streaming || Boolean(recorded) || state.saving;
  get("recording-active").hidden = !recorded;
  for (const id of ["pause-button", "stop-button", "marker-button"]) get<HTMLButtonElement>(id).disabled = !recorded;
  if (!recorded && markerTimer) {
    window.clearTimeout(markerTimer);
    markerTimer = 0;
    buttonState("marker-button", "marker", "Add marker");
  }
  write("record-problem", state.recording_problem);
  write("processing", streaming ? [status.denoiser, status.dsp_ms + " ms delay",
    status.compute_ms.toFixed(2) + " ms processing per block"].filter(Boolean).join(" · ") : "");
  if (!hotkeyInputError) write("shortcut-status", state.shortcut_problem);
  write("app-version", `v${state.app_version}`);
  renderUpdateState(state);
  if (status.stage === "Idle" || status.stage === "Searching") {
    warnedMismatchSession = "";
  }
  const mismatchKey = `${status.address}:${status.peer_version ?? ""}`;
  const versionModal = get<HTMLDialogElement>("version-dialog");
  const updateModal = get<HTMLDialogElement>("update-dialog");
  if ((status.stage === "Connected" || status.stage === "Streaming") &&
      status.version_mismatch &&
      !state.suppress_version_warning &&
      warnedMismatchSession !== mismatchKey &&
      !versionModal.open &&
      !updateModal.open) {
    warnedMismatchSession = mismatchKey;
    write(
      "version-dialog-copy",
      status.peer_version
        ? `Desktop is running v${state.app_version} while the phone is running v${status.peer_version}. Update both apps for the best compatibility.`
        : `Your phone is running an older version of VoxTether while desktop is running v${state.app_version}. Update both apps for the best compatibility.`,
    );
    get<HTMLInputElement>("version-dont-show").checked = false;
    versionModal.showModal();
  }
  const next = JSON.stringify([state.hotkeys, state.autostart, state.close_to_tray, state.auto_update]);
  if (next !== controlsKey) {
    controlsKey = next;
    for (const [key, val] of Object.entries(state.hotkeys)) get<HTMLSelectElement>(`key-${key}`).value = val;
    get<HTMLInputElement>("autostart").checked = state.autostart;
    get<HTMLInputElement>("close-to-tray").checked = state.close_to_tray;
    get<HTMLInputElement>("auto-update").checked = state.auto_update;
  }
}

function appendInlineMarkdown(parent: HTMLElement, text: string) {
  const isWord = (c: string) => /[\p{L}\p{N}]/u.test(c);
  const len = text.length;
  let i = 0;
  let plain = "";
  const flushPlain = () => {
    if (plain) {
      parent.append(document.createTextNode(plain));
      plain = "";
    }
  };
  while (i < len) {
    if (text.startsWith("**", i) || text.startsWith("__", i)) {
      const delim = text.slice(i, i + 2);
      const end = text.indexOf(delim, i + 2);
      if (end > i + 2) {
        flushPlain();
        const strong = document.createElement("strong");
        appendInlineMarkdown(strong, text.slice(i + 2, end));
        parent.append(strong);
        i = end + 2;
        continue;
      }
      plain += delim;
      i += 2;
    } else if (text.startsWith("~~", i)) {
      const end = text.indexOf("~~", i + 2);
      if (end > i + 2) {
        flushPlain();
        const del = document.createElement("del");
        appendInlineMarkdown(del, text.slice(i + 2, end));
        parent.append(del);
        i = end + 2;
        continue;
      }
      plain += "~~";
      i += 2;
    } else if (text[i] === "`") {
      const end = text.indexOf("`", i + 1);
      if (end > i + 1) {
        flushPlain();
        const code = document.createElement("code");
        code.className = "md-code";
        code.textContent = text.slice(i + 1, end);
        parent.append(code);
        i = end + 1;
        continue;
      }
      plain += "`";
      i += 1;
    } else if (text[i] === "[") {
      const labelEnd = text.indexOf("]", i + 1);
      if (labelEnd > i + 1 && labelEnd + 1 < len && text[labelEnd + 1] === "(") {
        const urlEnd = text.indexOf(")", labelEnd + 2);
        if (urlEnd > labelEnd + 2) {
          const label = text.slice(i + 1, labelEnd);
          const url = text.slice(labelEnd + 2, urlEnd).trim();
          flushPlain();
          if (url.startsWith("https://") || url.startsWith("http://")) {
            const link = document.createElement("a");
            link.className = "md-link";
            link.href = url;
            appendInlineMarkdown(link, label);
            link.addEventListener("click", (event) => {
              event.preventDefault();
              void run(() => call("open_url", { url }));
            });
            parent.append(link);
          } else {
            parent.append(document.createTextNode(label));
          }
          i = urlEnd + 1;
          continue;
        }
      }
      plain += "[";
      i += 1;
    } else if (text[i] === "*" && !text.startsWith("*", i + 1)) {
      const end = text.indexOf("*", i + 1);
      if (end > i + 1) {
        flushPlain();
        const em = document.createElement("em");
        appendInlineMarkdown(em, text.slice(i + 1, end));
        parent.append(em);
        i = end + 1;
        continue;
      }
      plain += "*";
      i += 1;
    } else if (text[i] === "_" && (i === 0 || !isWord(text[i - 1])) && !text.startsWith("_", i + 1)) {
      const end = text.indexOf("_", i + 1);
      if (end > i + 1 && (end + 1 >= len || !isWord(text[end + 1]))) {
        flushPlain();
        const em = document.createElement("em");
        appendInlineMarkdown(em, text.slice(i + 1, end));
        parent.append(em);
        i = end + 1;
        continue;
      }
      plain += "_";
      i += 1;
    } else {
      plain += text[i];
      i += 1;
    }
  }
  flushPlain();
}

function renderMarkdown(container: HTMLElement, raw: string) {
  container.replaceChildren();
  const lines = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
  let paragraph: string[] = [];
  let inCode = false;
  let codeLines: string[] = [];
  let listEl: HTMLUListElement | HTMLOListElement | null = null;
  let listKind: "ul" | "ol" | null = null;

  const flushParagraph = () => {
    if (!paragraph.length) return;
    const p = document.createElement("p");
    appendInlineMarkdown(p, paragraph.join(" "));
    container.append(p);
    paragraph = [];
  };
  const flushList = () => {
    if (listEl) {
      container.append(listEl);
      listEl = null;
      listKind = null;
    }
  };

  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("```")) {
      flushParagraph();
      flushList();
      if (inCode) {
        const pre = document.createElement("pre");
        pre.className = "md-pre";
        const code = document.createElement("code");
        code.textContent = codeLines.join("\n");
        pre.append(code);
        container.append(pre);
        codeLines = [];
        inCode = false;
      } else {
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      codeLines.push(line);
      continue;
    }
    if (!trimmed) {
      flushParagraph();
      flushList();
      continue;
    }
    if (/^(\*{3,}|-{3,}|_{3,})$/.test(trimmed)) {
      flushParagraph();
      flushList();
      const hr = document.createElement("hr");
      hr.className = "md-hr";
      container.append(hr);
      continue;
    }
    const headingMatch = /^(#{1,4})\s+(.*)$/.exec(trimmed);
    if (headingMatch) {
      flushParagraph();
      flushList();
      const level = headingMatch[1].length;
      const heading = document.createElement(level <= 2 ? "h3" : "h4");
      appendInlineMarkdown(heading, headingMatch[2].trim());
      container.append(heading);
      continue;
    }
    const bulletMatch = /^\s*[-*+]\s+(.*)$/.exec(line);
    if (bulletMatch) {
      flushParagraph();
      if (listKind !== "ul" || !listEl) {
        flushList();
        listEl = document.createElement("ul");
        listKind = "ul";
      }
      const li = document.createElement("li");
      appendInlineMarkdown(li, bulletMatch[1].trim());
      listEl.append(li);
      continue;
    }
    const orderedMatch = /^\s*\d+\.\s+(.*)$/.exec(line);
    if (orderedMatch) {
      flushParagraph();
      if (listKind !== "ol" || !listEl) {
        flushList();
        listEl = document.createElement("ol");
        listKind = "ol";
      }
      const li = document.createElement("li");
      appendInlineMarkdown(li, orderedMatch[1].trim());
      listEl.append(li);
      continue;
    }
    if (trimmed.startsWith(">")) {
      flushParagraph();
      flushList();
      const quote = document.createElement("blockquote");
      appendInlineMarkdown(quote, trimmed.slice(1).trim());
      container.append(quote);
      continue;
    }
    flushList();
    paragraph.push(trimmed);
  }
  if (inCode && codeLines.length) {
    const pre = document.createElement("pre");
    pre.className = "md-pre";
    const code = document.createElement("code");
    code.textContent = codeLines.join("\n");
    pre.append(code);
    container.append(pre);
  }
  flushParagraph();
  flushList();
}

function setUpdateModalContent(currentVersion: string, upd: UpdateState) {
  const heroIcon = get("update-hero-icon");
  const checkingBox = get("update-checking");
  const statusCopy = get("update-status-copy");
  const versionRow = get("update-version-row");
  const sizeCopy = get("update-size");
  const notes = get("update-notes");
  const progressWrap = get("update-progress-wrap");
  const progress = get<HTMLProgressElement>("update-progress");
  const laterBtn = get<HTMLButtonElement>("update-later");
  const installBtn = get<HTMLButtonElement>("update-install");
  const info = upd.available;

  heroIcon.dataset.error = String(!upd.checking && !info && Boolean(upd.error));
  if (upd.checking) {
    heroIcon.querySelector("use")?.setAttribute("href", "#export-icon");
    write("update-dialog-title", "Checking for updates");
    checkingBox.hidden = false;
    statusCopy.hidden = true;
    versionRow.hidden = true;
    sizeCopy.hidden = true;
    notes.hidden = true;
    progressWrap.hidden = true;
    write("update-error", "");
    buttonState("update-later", "close", "Close");
    laterBtn.disabled = false;
    installBtn.hidden = true;
    return;
  }

  checkingBox.hidden = true;
  if (!info) {
    const failed = Boolean(upd.error);
    heroIcon.querySelector("use")?.setAttribute("href", failed ? "#alert-circle-icon" : "#check-icon");
    write("update-dialog-title", failed ? "Update check failed" : "Up to date");
    statusCopy.hidden = failed;
    if (!failed) {
      write("update-status-copy", `You’re running the latest version of VoxTether (v${currentVersion}).`);
    }
    versionRow.hidden = true;
    sizeCopy.hidden = true;
    notes.hidden = true;
    progressWrap.hidden = true;
    write("update-error", failed ? upd.error : "");
    buttonState("update-later", "close", "Close");
    laterBtn.disabled = false;
    installBtn.hidden = !failed;
    if (failed) {
      buttonState("update-install", "refresh", "Retry");
      installBtn.disabled = false;
    }
    return;
  }

  heroIcon.querySelector("use")?.setAttribute("href", "#export-icon");
  write("update-dialog-title", "Update available");
  statusCopy.hidden = true;
  versionRow.hidden = false;
  write("update-ver-current", `v${currentVersion}`);
  write("update-ver-new", `v${info.version}`);
  sizeCopy.hidden = info.size <= 0;
  if (info.size > 0) write("update-size", `Download size: ${size(info.size)}`);

  const trimmedNotes = info.notes.trim();
  notes.hidden = !trimmedNotes;
  if (trimmedNotes) {
    if (renderedNotesKey !== trimmedNotes) {
      renderedNotesKey = trimmedNotes;
      renderMarkdown(notes, trimmedNotes);
    }
  } else if (renderedNotesKey) {
    renderedNotesKey = "";
    notes.replaceChildren();
  }

  progressWrap.hidden = !upd.downloading;
  if (upd.downloading) {
    if (upd.total_bytes && upd.total_bytes > 0) {
      progress.value = Math.min(1, upd.downloaded_bytes / upd.total_bytes);
      write("update-progress-bytes", `${size(upd.downloaded_bytes)} / ${size(upd.total_bytes)}`);
    } else {
      progress.removeAttribute("value");
      write("update-progress-bytes", size(upd.downloaded_bytes));
    }
    write("update-progress-speed", upd.speed_bps > 0 ? `${size(upd.speed_bps)}/s` : "");
  }
  write("update-error", upd.error);
  buttonState("update-later", "close", "Later");
  laterBtn.disabled = upd.downloading;
  installBtn.hidden = false;
  installBtn.disabled = upd.downloading;
  buttonState(
    "update-install",
    "export",
    upd.downloading
      ? "Downloading…"
      : info.install_kind === "browser_fallback"
        ? "Open page"
        : "Update",
  );
}

function renderUpdateState(state: Snapshot) {
  const upd = state.update;
  const badgeText = upd.downloading
    ? "Downloading…"
    : upd.checking
      ? "Checking…"
      : upd.available
        ? `v${upd.available.version} available`
        : (upd.message || "Check GitHub releases");
  write("update-badge", badgeText);

  const updateModal = get<HTMLDialogElement>("update-dialog");
  if (upd.available && promptedUpdateVersion !== upd.available.version && !updateModal.open && !get<HTMLDialogElement>("version-dialog").open) {
    promptedUpdateVersion = upd.available.version;
    setUpdateModalContent(state.app_version, upd);
    updateModal.showModal();
  } else if (updateModal.open) {
    setUpdateModalContent(state.app_version, upd);
  }
}

function revealApp() {
  if (revealedApp) return;
  revealedApp = true;
  requestAnimationFrame(() => { document.body.dataset.ready = "true"; });
}

function level(value: number) { return Math.sqrt(Math.min(1, Math.max(0, value))); }

async function refresh() {
  try {
    audioDefaults ??= await call<AudioSettings>("audio_defaults");
    render(await call<Snapshot>("snapshot"));
    revealApp();
  }
  catch (problem) {
    revealApp();
    error(problem);
  }
  finally { window.setTimeout(refresh, 250); }
}

function dialog(title: string, description: string, confirm: string, initial?: string, icon = "check", secret = false): Promise<string | null> {
  const modal = get<HTMLDialogElement>("dialog");
  const input = get<HTMLInputElement>("dialog-input");
  write("dialog-title", title); write("dialog-copy", description); buttonState("dialog-ok", icon, confirm);
  input.hidden = initial === undefined;
  input.type = secret ? "password" : "text";
  input.value = initial ?? "";
  modal.returnValue = "cancel";
  modal.showModal();
  if (!input.hidden) input.select();
  return new Promise((resolve) => modal.addEventListener("close",
    () => resolve(modal.returnValue === "ok" ? input.value : null), { once: true }));
}

function recordingTitle(take: Take): string {
  const match = /^(?:Take|Recording) \d+( \(trimmed\))?$/.exec(take.name);
  if (!match) return take.name;
  const formatted = new Date(take.created * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
  return `Recording · ${formatted}${match[1] ?? ""}`;
}

async function loadLibrary(preferred?: string, openSheet = false) {
  const takes = await call<Take[]>("library");
  takesList = takes;
  const list = get("takes");
  list.replaceChildren();
  get("library-empty").hidden = takes.length !== 0;
  for (const take of takes) {
    const { element, label } = button("record", recordingTitle(take), () => void run(() => openTake(take, true)));
    element.dataset.takeId = take.id;
    label.className = "button-copy";
    const meta = document.createElement("small");
    const duration = take.frames / take.format.rate;
    meta.textContent = `${seconds(duration)} · ${size(take.size)}`;
    label.append(meta);
    const trailing = svgIcon("play");
    trailing.setAttribute("class", "icon setting-trailing");
    element.append(trailing);
    list.append(element);
  }
  const sheet = get<HTMLDialogElement>("player-sheet");
  if (!takes.length) {
    activeTake = null;
    if (sheet.open) sheet.close();
    return;
  }
  if (openSheet) {
    const candidate = takes.find((item) => item.id === preferred) ?? takes[0];
    await openTake(candidate, false);
  } else if (activeTake && sheet.open) {
    const current = takes.find((item) => item.id === activeTake?.id);
    if (!current) sheet.close();
    else {
      for (const item of document.querySelectorAll<HTMLButtonElement>("#takes button")) {
        item.setAttribute("aria-pressed", String(item.dataset.takeId === current.id));
      }
    }
  }
}

function renderMarkers(take: Take) {
  const markers = get("take-markers");
  const player = get<HTMLAudioElement>("player");
  markers.replaceChildren();
  take.markers.forEach((marker, index) => {
    const position = marker.frame / take.format.rate;
    const chip = document.createElement("div");
    chip.className = "marker-chip";
    const jump = button("marker", `${seconds(position)} ${marker.label}`, () => {
      if (Number.isFinite(player.duration)) player.currentTime = Math.min(player.duration, position);
    }).element;
    const edit = document.createElement("button");
    edit.type = "button";
    edit.className = "marker-edit";
    edit.setAttribute("aria-label", `Rename marker ${marker.label}`);
    edit.append(svgIcon("edit"));
    edit.onclick = () => {
      const form = document.createElement("form");
      form.className = "marker-rename-form";
      const input = document.createElement("input");
      input.type = "text";
      input.maxLength = 100;
      input.value = marker.label;
      input.setAttribute("aria-label", "Marker label");
      const save = document.createElement("button");
      save.type = "submit";
      save.setAttribute("aria-label", "Save marker name");
      save.append(svgIcon("check"));
      const cancel = document.createElement("button");
      cancel.type = "button";
      cancel.setAttribute("aria-label", "Cancel");
      cancel.append(svgIcon("close"));
      cancel.onclick = () => renderMarkers(take);
      input.onkeydown = (event) => {
        if (event.key === "Escape") { event.preventDefault(); renderMarkers(take); }
      };
      form.onsubmit = (event) => {
        event.preventDefault();
        const label = input.value.trim();
        if (!label) { renderMarkers(take); return; }
        void run(async () => {
          await call("rename_marker", { id: take.id, index, label });
          marker.label = label;
          renderMarkers(take);
          draw();
        });
      };
      form.append(input, save, cancel);
      chip.replaceChildren(form);
      input.focus();
      input.select();
    };
    chip.append(jump, edit);
    markers.append(chip);
  });
}

function syncPlayerUi() {
  const player = get<HTMLAudioElement>("player");
  const duration = activeTake
    ? activeTake.frames / activeTake.format.rate
    : (Number.isFinite(player.duration) ? player.duration : 0);
  const current = Number.isFinite(player.currentTime) ? player.currentTime : 0;
  write("player-elapsed", seconds(current));
  write("player-duration", seconds(duration));
  const playing = !player.paused && !player.ended;
  buttonState("play-pause-take", playing ? "pause" : "play", playing ? "Pause" : "Play");
}

async function openTake(take: Take, autoPlay = false) {
  const request = ++playbackRequest;
  activeTake = take;
  for (const item of document.querySelectorAll<HTMLButtonElement>("#takes button")) {
    const selected = item.dataset.takeId === take.id;
    item.setAttribute("aria-pressed", String(selected));
    item.querySelector("use")?.setAttribute("href", `#${selected ? "play" : "record"}-icon`);
  }
  get<HTMLButtonElement>("prev-take").disabled = takesList.length < 2;
  get<HTMLButtonElement>("next-take").disabled = takesList.length < 2;
  const sheet = get<HTMLDialogElement>("player-sheet");
  if (!sheet.open) sheet.showModal();
  get<HTMLDetailsElement>("trim-details").open = false;
  write("take-name", recordingTitle(take));
  const duration = take.frames / take.format.rate;
  const khz = Number((take.format.rate / 1000).toFixed(1));
  const channels = take.format.channels === 1 ? "Mono" : take.format.channels === 2 ? "Stereo" : `${take.format.channels} ch`;
  write("take-format", `${seconds(duration)} · ${khz} kHz · ${channels} · ${size(take.size)}`);
  const player = get<HTMLAudioElement>("player");
  player.pause();
  player.removeAttribute("src");
  player.load();
  selectedPeaks = [];
  get<HTMLInputElement>("trim-start").value = "0";
  get<HTMLInputElement>("trim-end").value = String(duration);
  syncPlayerUi();
  renderMarkers(take);
  draw();
  const result = await call<{ path: string; peaks: number[] }>("playback", { id: take.id });
  if (request !== playbackRequest) return;
  player.src = tauri.core.convertFileSrc(result.path);
  selectedPeaks = result.peaks;
  draw();
  syncPlayerUi();
  if (autoPlay && player.src) {
    void player.play().catch(() => {});
  }
}

let paletteCache: { muted: string; accent: string; live: string; background: string; generation: number } | null = null;
let paletteGeneration = 0;
let liveGradient: { ctx: CanvasRenderingContext2D; width: number; generation: number; tint: CanvasGradient } | null = null;
function refreshPalette() {
  paletteGeneration++;
  paletteCache = null;
  liveGradient = null;
}
function themePalette() {
  if (!paletteCache) {
    const style = getComputedStyle(document.documentElement);
    paletteCache = {
      muted: style.getPropertyValue("--muted").trim(),
      accent: style.getPropertyValue("--accent").trim(),
      live: style.getPropertyValue("--live").trim(),
      background: style.getPropertyValue("--background").trim(),
      generation: paletteGeneration,
    };
  }
  return paletteCache;
}

function draw() {
  const canvas = get<HTMLCanvasElement>("wave");
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  if (!width || !height) return;
  const density = window.devicePixelRatio || 1;
  const pixelWidth = Math.round(width * density);
  const pixelHeight = Math.round(height * density);
  if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
    canvas.width = pixelWidth;
    canvas.height = pixelHeight;
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.setTransform(density, 0, 0, density, 0, 0);
  const swatch = themePalette();
  const muted = swatch.muted;
  const accent = swatch.accent;
  const live = swatch.live;
  const player = get<HTMLAudioElement>("player");
  const duration = activeTake ? activeTake.frames / activeTake.format.rate : player.duration;
  const trimStart = Math.max(0, number("trim-start") || 0);
  const trimEnd = Number.isFinite(number("trim-end")) && number("trim-end") > 0 ? number("trim-end") : duration;
  if (duration > 0) {
    ctx.fillStyle = swatch.background;
    ctx.globalAlpha = .45;
    const startX = Math.min(width, trimStart / duration * width);
    const endX = Math.max(startX, Math.min(width, trimEnd / duration * width));
    if (startX > 0) ctx.fillRect(0, 0, startX, height);
    if (endX < width) ctx.fillRect(endX, 0, width - endX, height);
    ctx.globalAlpha = 1;
  }
  const cursor = player.duration > 0 ? player.currentTime / player.duration : 0;
  const count = selectedPeaks.length;
  if (count > 0) {
    const step = width / count;
    const barW = Math.max(2, step * 0.64);
    const radius = barW / 2;
    for (let index = 0; index < count; index++) {
      const barH = Math.max(4, Math.min(selectedPeaks[index], 1) * height * 0.84);
      const x = index * step + (step - barW) / 2;
      const y = (height - barH) / 2;
      ctx.fillStyle = index / count <= cursor ? live : accent;
      ctx.globalAlpha = index / count <= cursor ? 1 : 0.45;
      ctx.beginPath();
      ctx.roundRect(x, y, barW, barH, radius);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    if (player.duration > 0) {
      const headX = Math.max(1, Math.min(width - 2, cursor * width));
      ctx.fillStyle = swatch.live;
      ctx.beginPath();
      ctx.roundRect(headX - 1, 6, 2.5, height - 12, 1.25);
      ctx.fill();
    }
  }
  if (activeTake) for (const marker of activeTake.markers) {
    ctx.fillStyle = muted;
    const x = marker.frame / Math.max(1, activeTake.frames) * width;
    ctx.fillRect(Math.min(width - 1, x), 0, 1.5, height);
  }
}

function navigateTo(pageName: string, preferredTakeId?: string, openSheet = false) {
  activePage = pageName;
  document.querySelector("main")?.scrollTo(0, 0);
  for (const page of ["connection", "effects", "library", "settings"]) get(`page-${page}`).hidden = page !== activePage;
  document.querySelectorAll<HTMLButtonElement>("nav button").forEach((item) => {
    if (item.dataset.page === activePage) item.setAttribute("aria-current", "page");
    else item.removeAttribute("aria-current");
  });
  positionPillSlider(document.querySelector("nav.tabs"), 'button[aria-current="page"]');
  if (activePage === "connection") {
    positionPillSlider(document.querySelector(".segment"), 'button[aria-pressed="true"]', true);
  }
  if (activePage === "library") void run(() => loadLibrary(preferredTakeId, openSheet));
  effects.visible();
}

document.querySelectorAll<HTMLButtonElement>("nav button").forEach((node) => node.onclick = () => {
  navigateTo(node.dataset.page ?? "connection");
});
get("wifi-tab").onclick = () => mode(false);
get("usb-tab").onclick = () => mode(true);
get("pair-qr-button").onclick = () => {
  get<HTMLDialogElement>("qr-dialog").showModal();
  schedulePairingPoll(0);
};
get("pair-manual-button").onclick = () => {
  get<HTMLDialogElement>("manual-dialog").showModal();
  get<HTMLInputElement>("address").focus();
};
get("qr-manual-switch").onclick = () => {
  get<HTMLDialogElement>("qr-dialog").close();
  get<HTMLDialogElement>("manual-dialog").showModal();
  get<HTMLInputElement>("address").focus();
};
get("manual-cancel").onclick = () => get<HTMLDialogElement>("manual-dialog").close();
get("offline-toggle").onclick = () => {
  offlineOpen = !offlineOpen;
  get("offline-toggle").setAttribute("aria-expanded", String(offlineOpen));
  get("offline-devices").hidden = !offlineOpen;
  if (offlineOpen) requestAnimationFrame(fitAllDeviceNames);
};
get("connect-form").onsubmit = (event) => {
  event.preventDefault();
  void run(async () => {
    await call("connect", { address: value("address"), name: selectedName || "Android phone", usb: wired, code: value("pair-code") || null, service: null, peer_id: null });
    get<HTMLInputElement>("pair-code").value = "";
    const manualModal = get<HTMLDialogElement>("manual-dialog");
    if (manualModal.open) manualModal.close();
  });
};
get("address").oninput = () => { selectedName = ""; };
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
function setHoldMute(held: boolean) {
  if (holdingMute === held) return;
  holdingMute = held;
  const node = get<HTMLButtonElement>("hold-mute-button");
  node.setAttribute("aria-pressed", String(held));
  buttonState("hold-mute-button", "muted", held ? "Muted" : "Hold to mute");
  void run(() => call("hold_mute", { held }));
}
{
  const holdButton = get<HTMLButtonElement>("hold-mute-button");
  holdButton.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || holdButton.hidden) return;
    try { holdButton.setPointerCapture(event.pointerId); } catch { /* ignore */ }
    setHoldMute(true);
  });
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"] as const) {
    holdButton.addEventListener(name, () => setHoldMute(false));
  }
  holdButton.addEventListener("keydown", (event) => {
    if ((event.key === " " || event.key === "Enter") && !event.repeat) {
      event.preventDefault();
      setHoldMute(true);
    }
  });
  holdButton.addEventListener("keyup", (event) => {
    if (event.key === " " || event.key === "Enter") {
      event.preventDefault();
      setHoldMute(false);
    }
  });
  window.addEventListener("blur", () => setHoldMute(false));
}
bind("driver-button", "audio_setup");
bind("checklist-driver", "audio_setup");
bind("checklist-refresh", "refresh_outputs");
get("usb-accessory").hidden = !navigator.userAgent.includes("Macintosh");
bind("usb-accessory", "usb_accessory");
bind("refresh-outputs", "refresh_outputs");
get("outputs").onchange = () => void run(() => call("choose_output", { id: value("outputs") || null }));
bind("record-button", "record_start", () => ({ container: "wav", processed: value("record-source") === "processed" }));
get("record-source").onchange = () => { get("original-warning").hidden = value("record-source") !== "original"; };
bind("pause-button", "record_pause");
bind("stop-button", "record_stop");
get("marker-button").onclick = () => void run(async () => {
  await call("record_marker", { label: "Marker" });
  window.clearTimeout(markerTimer);
  buttonState("marker-button", "check", "Marker added");
  markerTimer = window.setTimeout(() => {
    markerTimer = 0;
    buttonState("marker-button", "marker", "Add marker");
  }, 1200);
});
get("open-last-take").onclick = () => {
  showSavedTake = false;
  get("record-saved").hidden = true;
  navigateTo("library", cache?.last_take_id ?? undefined, true);
};
get("gpu-option").hidden = !navigator.userAgent.includes("Windows");
bind("broadcast", "open_link", () => ({ destination: "broadcast" }));
let audioDefaults: AudioSettings;
const effects = createEffects({ call, icon: svgIcon, dialog, error });
get("open-effects").onclick = () => navigateTo("effects");
get("mode").onchange = () => effects.setMode(value("mode"));
get("quick-suppression").onchange = () => effects.noise(checked("quick-suppression"));
get("close-to-tray").onchange = () => void run(() => call("set_close_to_tray", { enabled: checked("close-to-tray") }));
get("auto-update").onchange = () => void run(() => call("set_auto_update", { enabled: checked("auto-update") }));
get("version-dialog").addEventListener("close", () => {
  if (checked("version-dont-show")) {
    void run(() => call("set_suppress_version_warning", { suppressed: true }));
  }
});
function runManualUpdateCheck() {
  const modal = get<HTMLDialogElement>("update-dialog");
  const ver = cache?.app_version ?? "";
  if (cache?.update.downloading) {
    setUpdateModalContent(ver, cache.update);
    if (!modal.open) modal.showModal();
    return;
  }
  write("update-badge", "Checking…");
  setUpdateModalContent(ver, {
    checking: true,
    downloading: false,
    downloaded_bytes: 0,
    total_bytes: null,
    speed_bps: 0,
    available: null,
    message: "Checking for updates…",
    error: "",
  });
  if (!modal.open) modal.showModal();
  void (async () => {
    try {
      const info = await call<UpdateInfo | null>("check_updates");
      if (info) promptedUpdateVersion = info.version;
      setUpdateModalContent(cache?.app_version ?? ver, {
        checking: false,
        downloading: false,
        downloaded_bytes: 0,
        total_bytes: null,
        speed_bps: 0,
        available: info,
        message: info ? `Update available: v${info.version}` : "",
        error: "",
      });
    } catch (problem) {
      const msg = String(problem);
      write("update-badge", msg);
      setUpdateModalContent(cache?.app_version ?? ver, {
        checking: false,
        downloading: false,
        downloaded_bytes: 0,
        total_bytes: null,
        speed_bps: 0,
        available: null,
        message: msg,
        error: msg,
      });
    }
  })();
}
get("check-updates").onclick = runManualUpdateCheck;
get("update-dialog").addEventListener("cancel", (event) => {
  if (cache?.update.downloading) event.preventDefault();
});
get("update-install").onclick = () => {
  if (cache && !cache.update.available && !cache.update.checking && cache.update.error) {
    runManualUpdateCheck();
    return;
  }
  if (cache?.update.downloading) return;
  void call("install_update")
    .then(() => {
      if (cache?.update.available?.install_kind === "browser_fallback") {
        get<HTMLDialogElement>("update-dialog").close();
      }
    })
    .catch((problem) => {
      write("update-error", String(problem));
    });
};
let savedTimer = 0;
let hotkeyInputError = "";
for (const key of ["mute", "talk", "marker"]) {
  const select = get<HTMLSelectElement>(`key-${key}`);
  for (let i = 1; i <= 12; i++) select.add(new Option(`F${i}`, `F${i}`));
  select.onchange = () => {
    const keys = { mute: value("key-mute"), talk: value("key-talk"), marker: value("key-marker") };
    if (new Set([keys.mute, keys.talk, keys.marker]).size < 3) {
      hotkeyInputError = "Choose three different function keys";
      write("shortcut-status", hotkeyInputError);
      get("shortcut-saved").hidden = true;
      return;
    }
    hotkeyInputError = "";
    write("shortcut-status", cache?.shortcut_problem ?? "");
    void run(async () => {
      await call("set_hotkeys", { keys });
      window.clearTimeout(savedTimer);
      get("shortcut-saved").hidden = false;
      savedTimer = window.setTimeout(() => { get("shortcut-saved").hidden = true; }, 1600);
    });
  };
}
get("autostart").onchange = () => void run(() => call("set_autostart", { enabled: checked("autostart") }));
get("refresh-library").onclick = () => void run(() => loadLibrary(activeTake?.id));
get("close-player").onclick = () => get<HTMLDialogElement>("player-sheet").close();
{
  const sheet = get<HTMLDialogElement>("player-sheet");
  sheet.addEventListener("close", () => {
    get<HTMLAudioElement>("player").pause();
    for (const item of document.querySelectorAll<HTMLButtonElement>("#takes button")) {
      item.setAttribute("aria-pressed", "false");
      item.querySelector("use")?.setAttribute("href", "#record-icon");
    }
  });
  if (!("closedBy" in HTMLDialogElement.prototype)) {
    const outside = (e: PointerEvent) => {
      const r = sheet.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    let pressedOutside = false;
    sheet.addEventListener("pointerdown", (e) => { pressedOutside = outside(e); });
    sheet.addEventListener("pointerup", (e) => { if (pressedOutside && outside(e)) sheet.close(); });
  }
}
get("rename-take").onclick = () => void run(async () => {
  if (!activeTake) return;
  const { id } = activeTake;
  const newName = await dialog("Rename recording", "", "Rename", recordingTitle(activeTake), "edit");
  if (newName !== null) { await call("rename_take", { id, name: newName }); await loadLibrary(id, true); }
});
get("delete-take").onclick = () => void run(async () => {
  if (!activeTake) return;
  const id = activeTake.id;
  if (await dialog("Delete recording?", "This removes the file from your recording library.", "Delete", undefined, "delete") !== null) {
    get<HTMLAudioElement>("player").removeAttribute("src");
    get<HTMLAudioElement>("player").load();
    await call("delete_take", { id });
    const sheet = get<HTMLDialogElement>("player-sheet");
    if (sheet.open) sheet.close();
    await loadLibrary();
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
    await loadLibrary(replace ? id : undefined, true);
  });
}
function setTrimBound(bound: "start" | "end") {
  if (!activeTake) return;
  const player = get<HTMLAudioElement>("player");
  const duration = activeTake.frames / activeTake.format.rate;
  const current = Math.max(0, Math.min(duration, Number.isFinite(player.currentTime) ? player.currentTime : 0));
  const formatted = String(Number(current.toFixed(2)));
  get<HTMLInputElement>(bound === "start" ? "trim-start" : "trim-end").value = formatted;
  draw();
}
get("set-trim-start").onclick = () => setTrimBound("start");
get("set-trim-end").onclick = () => setTrimBound("end");
get("trim-start").oninput = get("trim-end").oninput = draw;
{
  const waveEl = get("wave");
  const seekAt = (clientX: number) => {
    const player = get<HTMLAudioElement>("player");
    const rect = waveEl.getBoundingClientRect();
    if (!rect.width || !Number.isFinite(player.duration)) return;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    player.currentTime = ratio * player.duration;
    draw();
    syncPlayerUi();
  };
  let scrubbing = false;
  waveEl.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    scrubbing = true;
    try { waveEl.setPointerCapture(event.pointerId); } catch { /* ignore */ }
    seekAt(event.clientX);
  });
  waveEl.addEventListener("pointermove", (event) => {
    if (scrubbing) seekAt(event.clientX);
  });
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"] as const) {
    waveEl.addEventListener(name, () => { scrubbing = false; });
  }
}
get("play-pause-take").onclick = () => {
  const player = get<HTMLAudioElement>("player");
  if (!player.src) return;
  if (player.paused || player.ended) void player.play().catch(() => {});
  else player.pause();
};
function stepTake(delta: number) {
  if (!takesList.length) return;
  const idx = activeTake ? takesList.findIndex((item) => item.id === activeTake?.id) : -1;
  const nextIdx = idx < 0 ? 0 : (idx + delta + takesList.length) % takesList.length;
  void run(() => openTake(takesList[nextIdx], true));
}
get("prev-take").onclick = () => stepTake(-1);
get("next-take").onclick = () => stepTake(1);
let playerRaf = 0;
function stopPlayerLoop() {
  if (playerRaf) {
    cancelAnimationFrame(playerRaf);
    playerRaf = 0;
  }
}
function tickPlayerLoop() {
  const player = get<HTMLAudioElement>("player");
  const sheet = get<HTMLDialogElement>("player-sheet");
  if (!sheet.open || player.paused || player.ended) {
    stopPlayerLoop();
    return;
  }
  draw();
  syncPlayerUi();
  playerRaf = requestAnimationFrame(tickPlayerLoop);
}
get("player").ontimeupdate = () => { draw(); syncPlayerUi(); };
get("player").onloadedmetadata = () => { draw(); syncPlayerUi(); };
get("player").onplay = () => { syncPlayerUi(); if (!playerRaf && !reducedMotion.matches) playerRaf = requestAnimationFrame(tickPlayerLoop); };
get("player").onpause = () => { stopPlayerLoop(); draw(); syncPlayerUi(); };
get("player").onended = () => { stopPlayerLoop(); draw(); syncPlayerUi(); };
new ResizeObserver(draw).observe(get("wave"));
new ResizeObserver(fitAllDeviceNames).observe(get("devices"));
new ResizeObserver(fitAllDeviceNames).observe(get("offline-devices"));
{
  const tabsNav = document.querySelector<HTMLElement>("nav.tabs");
  const segment = document.querySelector<HTMLElement>(".segment");
  if (tabsNav) new ResizeObserver(() => positionPillSlider(tabsNav, 'button[aria-current="page"]', true)).observe(tabsNav);
  if (segment) new ResizeObserver(() => positionPillSlider(segment, 'button[aria-pressed="true"]', true)).observe(segment);
  syncPillSliders(true);
  void document.fonts.ready.then(() => syncPillSliders(true));
}

{
  const menu = get("sidebar-menu");
  const pairingArea = get("pairing-card");
  const closeMenu = () => { menu.hidden = true; menu.replaceChildren(); };
  const addMenuItem = (icon: string, text: string, action: () => void, warning = false) => {
    const item = document.createElement("button");
    item.type = "button";
    item.setAttribute("role", "menuitem");
    if (warning) item.className = "warning";
    const span = document.createElement("span");
    span.textContent = text;
    item.append(svgIcon(icon), span);
    item.onclick = () => { closeMenu(); action(); };
    menu.append(item);
  };
  pairingArea.addEventListener("contextmenu", (event) => {
    const deviceBtn = (event.target as HTMLElement | null)?.closest<HTMLElement>(".device-list button");
    const entry = deviceBtn ? deviceButtonMap.get(deviceBtn) : undefined;
    if (!entry) return;
    event.preventDefault();
    menu.replaceChildren();
    const { device, kind } = entry;
    addMenuItem(
      "link",
      kind === "new" ? "Pair with code" : "Connect",
      kind === "new" ? () => void promptPair(device) : () => connectPeer(device),
    );
    if (device.paired || kind === "offline") {
      addMenuItem("unlink", "Forget phone", () => void run(async () => {
        if (await dialog("Forget this phone?", "You can pair it again from the phone.", "Forget", undefined, "unlink") !== null) {
          await call("forget", { address: device.address, usb: device.usb, peer_id: device.peer_id });
        }
      }), true);
    }
    menu.hidden = false;
    const rect = menu.getBoundingClientRect();
    const x = Math.min(event.clientX, window.innerWidth - rect.width - 8);
    const y = Math.min(event.clientY, window.innerHeight - rect.height - 8);
    menu.style.left = `${Math.max(8, x)}px`;
    menu.style.top = `${Math.max(8, y)}px`;
  });
  window.addEventListener("click", (event) => {
    if (!menu.hidden && !menu.contains(event.target as Node)) closeMenu();
  });
  window.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !menu.hidden) closeMenu();
  });
  window.addEventListener("blur", closeMenu);
}

function applyTheme(theme: string) {
  document.documentElement.dataset.theme = theme || "system";
  refreshPalette();
  if (activeTake) draw();
}
get("theme").onchange = () => {
  const theme = value("theme");
  applyTheme(theme);
  void run(() => call("set_theme", { theme }));
};
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
  refreshPalette();
  if (activeTake) draw();
});
get("visualization").onchange = () => void run(() => call("set_visualization", { style: value("visualization") }));

const waveCanvas = get<HTMLCanvasElement>("live-wave");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
document.addEventListener("pointerdown", (event) => {
  if (reducedMotion.matches || event.button !== 0 || (event.target as Element)?.closest("#page-effects")) return;
  const target = (event.target as HTMLElement | null)?.closest<HTMLElement>(
    "button:not(:disabled), summary, label.toggle, .settings label.setting-item:has(input[type=checkbox])",
  );
  if (!target) return;
  const rect = target.getBoundingClientRect();
  if (!rect.width || !rect.height) return;
  target.classList.add("ripple-host");
  const diameter = Math.hypot(rect.width, rect.height) * 2;
  const x = (event.clientX || rect.left + rect.width / 2) - rect.left - diameter / 2;
  const y = (event.clientY || rect.top + rect.height / 2) - rect.top - diameter / 2;
  const wave = document.createElement("i");
  wave.className = "ripple-wave";
  wave.setAttribute("aria-hidden", "true");
  wave.style.width = `${diameter}px`;
  wave.style.height = `${diameter}px`;
  wave.style.left = `${x}px`;
  wave.style.top = `${y}px`;
  target.append(wave);
  wave.addEventListener("animationend", () => wave.remove(), { once: true });
  window.setTimeout(() => wave.remove(), 600);
});
const waveBins = 48;
const targetWaveLevels = new Float32Array(waveBins);
const displayWaveLevels = new Float32Array(waveBins);
let sampling = false;
let waveRaf = 0;
let lastWaveFrame = 0;

function stopWaveform() {
  sampling = false;
  if (waveRaf) {
    cancelAnimationFrame(waveRaf);
    waveRaf = 0;
  }
  lastWaveFrame = 0;
  targetWaveLevels.fill(0);
  displayWaveLevels.fill(0);
}

function updateWaveform(streaming: boolean) {
  waveCanvas.hidden = !streaming || reducedMotion.matches;
  const active = !waveCanvas.hidden && activePage === "connection" && !document.hidden;
  if (!active) {
    if (waveRaf || sampling) stopWaveform();
    return;
  }
  if (!sampling) void sampleWaveform();
  if (!waveRaf) {
    lastWaveFrame = 0;
    waveRaf = requestAnimationFrame(animateWaveform);
  }
}

async function sampleWaveform() {
  if (waveCanvas.hidden || activePage !== "connection" || document.hidden) { sampling = false; return; }
  sampling = true;
  try {
    const peaks = await call<number[]>("live_waveform");
    const count = Math.min(waveBins, peaks.length);
    for (let i = 0; i < count; i++) {
      targetWaveLevels[i] = Math.min(1, Math.max(0, (60 + 20 * Math.log10(Math.max(0.001, peaks[i]))) / 60));
    }
    window.setTimeout(sampleWaveform, 24);
  } catch (problem) { sampling = false; error(problem); }
}

function animateWaveform(now: number) {
  if (waveCanvas.hidden || activePage !== "connection" || document.hidden) {
    stopWaveform();
    return;
  }
  const dt = lastWaveFrame > 0 ? Math.min(0.05, Math.max(0.001, (now - lastWaveFrame) / 1000)) : 1 / 60;
  lastWaveFrame = now;
  for (let i = 0; i < waveBins; i++) {
    const target = targetWaveLevels[i];
    const current = displayWaveLevels[i];
    const rate = target > current ? 28.0 : 12.0;
    const alpha = 1 - Math.exp(-dt * rate);
    displayWaveLevels[i] = current + (target - current) * alpha;
  }
  drawLiveLevels(displayWaveLevels, value("visualization"));
  waveRaf = requestAnimationFrame(animateWaveform);
}

function drawLiveLevels(levels: Float32Array, style: string) {
  const ctx = waveCanvas.getContext("2d");
  if (!ctx || !waveCanvas.clientWidth || !levels.length) return;
  const width = Math.round(waveCanvas.clientWidth * devicePixelRatio);
  const height = Math.round(waveCanvas.clientHeight * devicePixelRatio);
  if (waveCanvas.width !== width || waveCanvas.height !== height) {
    waveCanvas.width = width;
    waveCanvas.height = height;
  }
  ctx.clearRect(0, 0, width, height);
  const mid = height / 2, step = width / levels.length;
  const swatch = themePalette();
  if (!liveGradient || liveGradient.ctx !== ctx || liveGradient.width !== width || liveGradient.generation !== swatch.generation) {
    const tint = ctx.createLinearGradient(0, 0, width, 0);
    tint.addColorStop(0, swatch.live);
    tint.addColorStop(.5, swatch.accent);
    tint.addColorStop(1, swatch.live);
    liveGradient = { ctx, width, generation: swatch.generation, tint };
  }
  ctx.strokeStyle = ctx.fillStyle = liveGradient.tint;
  ctx.lineCap = "round";
  ctx.globalAlpha = 1;
  // Same dB scale and smoothstep edge envelope as Android's LiveWaveform.
  const heights = Array.from(levels, (level, i) => {
    const t = Math.min(1, Math.min(i, levels.length - 1 - i) / 9);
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
  if (style === "Horizon") {
    const base = height * 0.90;
    const maxRise = height * 0.80;
    const scale = mid * 0.88 || 1;
    ctx.beginPath();
    let prevY = base - (heights[0] / scale) * maxRise;
    ctx.moveTo(step * 0.5, prevY);
    for (let i = 1; i < heights.length; i++) {
      const prevX = step * (i - 0.5), curX = step * (i + 0.5), ctrlX = (prevX + curX) * 0.5;
      const curY = base - Math.min(1, heights[i] / scale) * maxRise;
      ctx.bezierCurveTo(ctrlX, prevY, ctrlX, curY, curX, curY);
      prevY = curY;
    }
    ctx.lineWidth = 2 * devicePixelRatio;
    ctx.stroke();
    ctx.lineTo(step * (heights.length - 0.5), base);
    ctx.lineTo(step * 0.5, base);
    ctx.closePath();
    ctx.globalAlpha = .22;
    ctx.fill();
    return;
  }
  if (style === "Pulse") {
    let energySum = 0;
    const tailCount = Math.min(12, levels.length);
    for (let i = levels.length - tailCount; i < levels.length; i++) energySum += levels[i];
    const energy = energySum / Math.max(1, tailCount);
    const cx = width / 2, cy = mid;
    const maxR = Math.min(width, height) * 0.44;
    const coreR = Math.max(4 * devicePixelRatio, maxR * (0.14 + 0.24 * energy));
    ctx.lineWidth = 2 * devicePixelRatio;
    ctx.globalAlpha = 0.16 + 0.16 * energy;
    ctx.beginPath();
    ctx.arc(cx, cy, maxR * (0.34 + 0.66 * energy), 0, Math.PI * 2);
    ctx.stroke();
    ctx.globalAlpha = 0.22 + 0.28 * energy;
    ctx.beginPath();
    ctx.arc(cx, cy, maxR * (0.22 + 0.48 * energy), 0, Math.PI * 2);
    ctx.fill();
    ctx.globalAlpha = 0.72 + 0.28 * energy;
    ctx.beginPath();
    ctx.arc(cx, cy, coreR, 0, Math.PI * 2);
    ctx.fill();
    const spokeBase = coreR + 3 * devicePixelRatio;
    const spokeRoom = Math.max(2 * devicePixelRatio, maxR - spokeBase);
    ctx.lineWidth = Math.max(1.5 * devicePixelRatio, step * 0.18);
    for (let i = 0; i < levels.length; i++) {
      const level = levels[i];
      const angle = (i / levels.length) * Math.PI * 2 - Math.PI / 2;
      const rEnd = spokeBase + spokeRoom * (0.15 + 0.85 * level);
      ctx.globalAlpha = 0.35 + 0.65 * level;
      ctx.beginPath();
      ctx.moveTo(cx + Math.cos(angle) * spokeBase, cy + Math.sin(angle) * spokeBase);
      ctx.lineTo(cx + Math.cos(angle) * rEnd, cy + Math.sin(angle) * rEnd);
      ctx.stroke();
    }
    return;
  }
  if (style === "Equalizer") {
    const segH = Math.max(3 * devicePixelRatio, step * 0.62);
    const segGap = Math.max(1.5 * devicePixelRatio, step * 0.28);
    const pitch = segH + segGap;
    const barW = step * 0.66;
    heights.forEach((h, i) => {
      const x = step * (i + 0.5) - barW / 2;
      const opacity = .48 + .52 * i / (heights.length - 1);
      const segs = Math.floor(h / pitch);
      ctx.globalAlpha = opacity * 0.65;
      ctx.fillRect(x, mid - segH / 2, barW, segH);
      ctx.globalAlpha = opacity;
      for (let s = 1; s <= segs; s++) {
        ctx.fillRect(x, mid - s * pitch - segH / 2, barW, segH);
        ctx.fillRect(x, mid + s * pitch - segH / 2, barW, segH);
      }
    });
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
let lastStage = "Idle";
let pairingTimer = 0;
let pollingPairing = false;
function schedulePairingPoll(delay: number) {
  window.clearTimeout(pairingTimer);
  pairingTimer = window.setTimeout(() => void pollPairing(), delay);
}
async function pollPairing() {
  if (pollingPairing) return;
  pollingPairing = true;
  const usb = wired;
  try {
    if (activePage !== "connection" || !cache || !["Idle", "Error"].includes(cache.status.stage)) return;
    const pixels = await call<string>("pairing_poll", { usb });
    if (usb !== wired) return;
    if (usb) {
      const hasWired = Boolean(cache?.devices.some((device) => device.usb && device.address !== "127.0.0.1:41874"));
      write("usb-status", pixels || (hasWired ? "USB cable detected via Tethering" : ""));
      return;
    }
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
    const hasWired = usb && Boolean(cache?.devices.some((device) => device.usb && device.address !== "127.0.0.1:41874"));
    write(usb ? "usb-status" : "qr-caption", hasWired ? "USB cable detected via Tethering" : String(e));
  } finally {
    pollingPairing = false;
    schedulePairingPoll(wired ? 1700 : 700);
  }
}
{
  const titlebar = get("titlebar");
  const maxBtn = get<HTMLButtonElement>("win-maximize");
  const applyMaximized = (maximized: boolean) => {
    titlebar.dataset.maximized = String(maximized);
    maxBtn.setAttribute("aria-label", maximized ? "Restore" : "Maximize");
    maxBtn.title = maximized ? "Restore" : "Maximize";
  };
  const syncMaximized = async () => {
    try {
      applyMaximized(Boolean(await call<boolean>("window_is_maximized")));
    } catch {
      /* ignore in non-window previews */
    }
  };
  get("win-minimize").onclick = () => void call("window_minimize").catch(() => {});
  maxBtn.onclick = () => void call<boolean>("window_toggle_maximize").then((max) => applyMaximized(Boolean(max))).catch(() => {});
  get("win-close").onclick = () => void call("window_close").catch(() => {});
  get("titlebar-drag").addEventListener("mousedown", (event) => {
    if (event.button !== 0) return;
    if (event.detail === 2) {
      void call<boolean>("window_toggle_maximize").then((max) => applyMaximized(Boolean(max))).catch(() => {});
    } else if (event.detail === 1) {
      void call("window_drag").catch(() => {});
    }
  });
  window.addEventListener("resize", () => void syncMaximized());
  void syncMaximized();
}

document.addEventListener("visibilitychange", () => {
  if (cache) updateWaveform(cache.status.stage === "Streaming");
});
window.setTimeout(revealApp, 600);
void refresh();
void pollPairing();
