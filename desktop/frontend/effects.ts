import {
  clamp, colors, db, engines, factoryPresets, fields, frequency, hasGain, maxHz, move,
  names, params, read, set, shapes, signature, signed, summary
} from "./fx-model.js";
import type { AudioSettings, Key, Reading, Slot } from "./fx-model.js";
import { bandPoint, drawCurve, plot, Scope } from "./fx-graph.js";

type Host = {
  call: <T>(name: string, args?: object) => Promise<T>;
  icon: (name: string) => SVGSVGElement;
  dialog: (title: string, description: string, confirm: string, initial?: string, icon?: string) => Promise<string | null>;
  error: (problem: unknown) => void;
};
type Status = { stage: string; format: { rate: number } | null; muted: boolean; compute_ms: number; dsp_ms: number; denoiser: string };
const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const select = (id: string) => el<HTMLSelectElement>(id);
const btn = (id: string) => el<HTMLButtonElement>(id);
const txt = (element: HTMLElement, text: string) => { if (element.textContent !== text) element.textContent = text; };
const pressed = (element: HTMLElement, state: boolean) => element.setAttribute("aria-pressed", String(state));
const storageKey = "voxtether.effects.v1";
const wide = matchMedia("(min-width: 760px)");
const guidance = {
  deep_filter: "Speech in noisy rooms · 30 ms. AI needs 48 kHz mono or stereo. Other formats use Spectral.",
  rnnoise: "Fast speech cleanup · 10 ms. AI needs 48 kHz mono or stereo. Other formats use Spectral.",
  spectral: "Steady background noise · 20 ms. Lower the strength to keep soft consonants."
};

export function createEffects({ call, icon, dialog, error }: Host) {
  const page = el("page-effects"), rack = el("fx-rack"), editor = el("fx-editor");
  const options = el("fx-options"), controls = el("fx-controls"), help = el("fx-help");
  const curve = el<HTMLCanvasElement>("fx-curve"), live = el<HTMLCanvasElement>("fx-spectrum");
  const presets = select("fx-preset");
  const scope = new Scope();
  const undo: AudioSettings[] = [], redo: AudioSettings[] = [];
  let s: AudioSettings, saved: AudioSettings, defaults: AudioSettings;
  let slot: Slot = "equalizer", band = 2, expanded = true;
  let rate = 48000, streaming = false, status: Status | undefined;
  let factory = new Map<string, AudioSettings>(), custom = new Map<string, AudioSettings>();
  let pending: AudioSettings | undefined, sending = false, preview = false, frame = 0;
  let timer = 0, metering = false;

  function action(image: string, label: string, onClick: () => void) {
    const b = document.createElement("button");
    b.type = "button";
    b.title = label;
    b.setAttribute("aria-label", label);
    b.append(icon(image));
    b.onclick = onClick;
    return b;
  }

  // One IPC in flight. A slow save cannot overtake a newer gesture, and a
  // burst of pointer events only previews its most recent value per frame.
  async function flush() {
    if (sending || (!pending && !preview)) return;
    sending = true;
    const commit = pending;
    pending = undefined;
    if (!commit) preview = false;
    try {
      await call("set_audio", { settings: commit ?? structuredClone(s), preview: !commit });
    } catch (problem) {
      error(problem);
      if (!pending && !preview) {
        const snapshot = await call<{audio: AudioSettings}>("snapshot").catch(() => null);
        if (snapshot && !pending && !preview) {
          s = snapshot.audio;
          saved = structuredClone(s);
          renderAll();
        }
      }
    } finally {
      sending = false;
      void flush();
    }
  }

  function audition() {
    if (!frame) frame = requestAnimationFrame(() => {
      frame = 0;
      preview = true;
      updateValues();
      void flush();
    });
  }

  function commit(history = true) {
    cancelAnimationFrame(frame);
    frame = 0;
    preview = false;
    if (history && JSON.stringify(s) !== JSON.stringify(saved)) {
      undo.push(saved);
      if (undo.length > 60) undo.shift();
      redo.length = 0;
    }
    saved = structuredClone(s);
    pending = saved;
    void flush();
    renderAll();
  }

  function restore(from: AudioSettings[], to: AudioSettings[]) {
    const state = from.pop();
    if (!state) return;
    to.push(saved);
    s = { ...structuredClone(state), mode: s.mode };
    commit(false);
  }
  btn("fx-undo").onclick = () => restore(undo, redo);
  btn("fx-redo").onclick = () => restore(redo, undo);
  btn("fx-bypass").onclick = () => { s.bypass = !s.bypass; commit(); };
  document.addEventListener("keydown", e => {
    if (page.hidden || !s || document.querySelector("dialog[open]") || e.target instanceof HTMLInputElement && e.target.type === "number") return;
    if ((e.ctrlKey || e.metaKey) && ["z", "y"].includes(e.key.toLowerCase())) {
      e.preventDefault();
      if (e.shiftKey || e.key.toLowerCase() === "y") restore(redo, undo);
      else restore(undo, redo);
    }
  });

  function listPresets() {
    presets.replaceChildren(new Option("Custom", ""));
    presets.options[0].disabled = true;
    for (const [label, entries] of [["Built in", factory], ["Your presets", custom]] as const) {
      if (!entries.size) continue;
      const group = document.createElement("optgroup");
      group.label = label;
      for (const name of entries.keys()) group.append(new Option(name, name));
      presets.append(group);
    }
  }
  function identifyPreset() {
    const key = signature(s);
    const match = [...custom, ...factory].find(([, value]) => signature(value) === key);
    presets.value = match?.[0] ?? "";
    presets.title = presets.value || "Custom chain";
    btn("fx-delete").hidden = !custom.has(presets.value);
  }
  function storePresets(next: Map<string, AudioSettings>) {
    try {
      localStorage.setItem(storageKey, JSON.stringify([...next]));
      custom = next;
      listPresets();
      identifyPreset();
    } catch { error("Could not save presets in local storage."); }
  }
  presets.onchange = () => {
    const preset = factory.get(presets.value) ?? custom.get(presets.value);
    if (!preset) return;
    s = { ...structuredClone(preset), mode: s.mode, bypass: s.bypass };
    commit();
  };
  btn("fx-save").onclick = async () => {
    const name = (await dialog("Save preset", "Name this effects chain.", "Save", custom.has(presets.value) ? presets.value : "", "save"))?.trim();
    if (!name) return;
    if (factory.has(name) || name === "Custom") return error("Choose a different name from the built-in presets.");
    if (custom.has(name) && await dialog("Replace preset?", name, "Replace", undefined, "replace") === null) return;
    storePresets(new Map(custom).set(name, structuredClone(s)));
  };
  btn("fx-delete").onclick = async () => {
    const name = presets.value;
    if (!custom.has(name) || await dialog("Delete preset?", name, "Delete", undefined, "delete") === null) return;
    const next = new Map(custom);
    next.delete(name);
    storePresets(next);
  };

  function changeOrder(key: Slot, to: number) {
    if (!move(s.order, key, to)) return;
    commit();
    txt(el("fx-announcement"), names[key] + " moved to position " + (to + 1));
  }
  function slotRow(key: Slot) {
    const row = document.createElement("div");
    row.className = "fx-row";
    row.dataset.slot = key;
    const grip = action("grip", "Move " + names[key] + " · Drag or use ↑ ↓", () => grip.focus());
    grip.className = "fx-grip";
    grip.onkeydown = e => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      e.preventDefault();
      changeOrder(key, s.order.indexOf(key) + (e.key === "ArrowUp" ? -1 : 1));
      grip.focus();
    };
    let startY = 0, target = -1;
    function clearDrop() {
      for (const r of rack.querySelectorAll("[data-drop]")) r.removeAttribute("data-drop");
    }
    grip.onpointerdown = e => {
      if (!e.isPrimary || e.button !== 0) return;
      startY = e.clientY;
      grip.setPointerCapture(e.pointerId);
    };
    grip.onpointermove = e => {
      if (!grip.hasPointerCapture(e.pointerId) || Math.abs(e.clientY - startY) < 3 && !row.classList.contains("dragging")) return;
      row.classList.add("dragging");
      const rows = [...rack.querySelectorAll<HTMLElement>(".fx-row")];
      const original = s.order.indexOf(key);
      target = rows.filter((node) => {
        const rect = node.getBoundingClientRect();
        return node !== row && e.clientY > rect.top + rect.height / 2;
      }).length;
      clearDrop();
      if (target !== original) rows[target].dataset.drop = target > original ? "after" : "before";
      const main = page.parentElement!;
      if (e.clientY < main.getBoundingClientRect().top + 30) main.scrollBy(0, -16);
      if (e.clientY > innerHeight - 30) main.scrollBy(0, 16);
    };
    const finish = (apply: boolean) => {
      if (target < 0) return;
      row.classList.remove("dragging");
      clearDrop();
      if (apply) changeOrder(key, target);
      target = -1;
    };
    grip.onpointerup = () => finish(true);
    grip.onlostpointercapture = grip.onpointercancel = () => finish(false);

    const power = action("power", names[key] + " on or off", () => { s[key] = !s[key]; commit(); });
    power.className = "fx-power";
    const edit = document.createElement("button");
    edit.className = "fx-edit";
    edit.setAttribute("aria-controls", "fx-editor");
    const title = document.createElement("strong"), info = document.createElement("span");
    title.textContent = names[key];
    edit.append(title, info, icon("chevron"));
    edit.onclick = () => {
      expanded = key !== slot || wide.matches || !expanded;
      slot = key;
      layout();
      if (expanded && !wide.matches) {
        const main = page.parentElement!;
        const bottom = editor.getBoundingClientRect().bottom;
        if (bottom > innerHeight - 10) main.scrollBy(0, bottom - innerHeight + 10);
        row.scrollIntoView({ block: "nearest" });
      }
    };
    row.append(grip, power, edit);
    return { row, power, edit, info };
  }
  const rows = new Map((Object.keys(names) as Slot[]).map(key => [key, slotRow(key)]));
  let layoutKey = "";
  function layout() {
    if (!s) return;
    if (wide.matches) expanded = true;
    const key = [slot, expanded, ...s.order].join(":");
    if (key !== layoutKey) {
      layoutKey = key;
      for (const id of s.order) {
        const { row, edit } = rows.get(id)!;
        row.classList.toggle("selected", expanded && id === slot);
        edit.setAttribute("aria-expanded", String(expanded && id === slot));
        rack.append(row);
        if (id === slot) rack.append(editor);
      }
      editor.hidden = !expanded;
      if (expanded) buildEditor();
    }
    updateValues();
  }
  wide.addEventListener("change", layout);

  const bindings = new Map<Key, () => void>();
  function parameter(k: Key) {
    const [name, min, max, step, unit, log] = params[k];
    const box = document.createElement("div");
    box.className = "fx-param";
    const label = document.createElement("label");
    label.textContent = name;
    const range = document.createElement("input");
    range.type = "range";
    range.id = "fx-" + k;
    label.htmlFor = range.id;
    const value = document.createElement("input");
    value.type = "number";
    value.id = range.id + "-value";
    value.setAttribute("aria-label", name + (unit ? " (" + unit + ")" : ""));
    range.title = name + " · Double-click to reset";
    const suffix = document.createElement("span");
    suffix.textContent = unit;
    box.append(label, value, suffix, range);
    const maximum = () => k === "hz" || k === "ess_hz" ? Math.min(max, maxHz(rate)) : max;
    const ratio = (x: number) => log ? Math.log(x / min) / Math.log(maximum() / min) : (x - min) / (max - min);
    const apply = (x: number) => {
      if (!Number.isFinite(x)) return;
      set(s, band, k, clamp(x, min, maximum()));
      if (k !== "output_db") {
        s[slot] = true;
        if (slot === "equalizer") s.bands[band].enabled = true;
      }
    };
    bindings.set(k, () => {
      const x = Math.min(maximum(), read(s, band, k));
      const off = k === "db" && !hasGain(s.bands[band]) || k === "gain_db" && s.auto_gain;
      range.disabled = value.disabled = off;
      value.min = String(min);
      value.max = String(maximum());
      value.step = String(step);
      range.min = log ? "0" : String(min);
      range.max = log ? "1000" : String(max);
      range.step = log ? "1" : String(step);
      if (document.activeElement !== value) value.value = off ? "" : String(Number(x.toFixed(2)));
      value.placeholder = off ? "—" : "";
      const fraction = ratio(x);
      range.value = String(log ? Math.round(1000 * fraction) : x);
      range.setAttribute("aria-valuetext", Number(x.toFixed(2)) + " " + unit);
      const zero = min < 0 && max > 0 ? ratio(0) : 0;
      range.style.setProperty("--from", 100 * Math.min(fraction, zero) + "%");
      range.style.setProperty("--to", 100 * Math.max(fraction, zero) + "%");
    });
    range.oninput = () => {
      apply(log ? min * (maximum() / min) ** (range.valueAsNumber / 1000) : range.valueAsNumber);
      audition();
    };
    range.onchange = () => commit();
    range.ondblclick = () => { apply(read(defaults, band, k)); commit(); };
    value.onfocus = () => value.select();
    value.oninput = () => {
      if (value.value === "") return;
      apply(value.valueAsNumber);
      audition();
    };
    value.onchange = () => {
      apply(value.valueAsNumber);
      value.value = String(Number(Math.min(maximum(), read(s, band, k)).toFixed(2)));
      commit();
    };
    value.onkeydown = e => { if (e.key === "Enter") value.blur(); };
    return box;
  }
  el("fx-trim").append(parameter("output_db"));

  function choices(id: string, label: string, entries: Record<string, string>) {
    const list = document.createElement("select");
    list.id = id;
    list.setAttribute("aria-label", label);
    for (const [value, name] of Object.entries(entries)) list.add(new Option(name, value));
    options.append(list);
    return list;
  }
  function buildEditor() {
    editor.dataset.slot = slot;
    txt(el("fx-name"), names[slot]);
    curve.setAttribute("aria-label", names[slot] + " response");
    options.replaceChildren();
    controls.replaceChildren();
    for (const key of bindings.keys()) if (key !== "output_db") bindings.delete(key);
    for (const key of fields[slot]) controls.append(parameter(key));
    controls.dataset.count = String(fields[slot].length);
    if (slot === "equalizer") {
      for (let i = 0; i < 6; i++) {
        const b = document.createElement("button");
        b.id = "fx-band-" + i;
        b.className = "fx-band";
        b.style.setProperty("--band", colors[i]);
        b.textContent = String(i + 1);
        b.onclick = () => { band = i; updateValues(); };
        options.append(b);
      }
      const shape = choices("fx-shape", "Filter type", shapes);
      shape.onchange = () => {
        s.bands[band].shape = shape.value as keyof typeof shapes;
        s.equalizer = s.bands[band].enabled = true;
        commit();
      };
      const power = action("power", "Selected band on or off", () => {
        const b = s.bands[band];
        b.enabled = !b.enabled;
        if (b.enabled) s.equalizer = true;
        commit();
      });
      power.id = "fx-band-power";
      power.className = "fx-power";
      options.append(power);
    } else if (slot === "suppression") {
      const engine = choices("fx-engine", "Noise reduction engine", engines);
      engine.onchange = () => { s.engine = engine.value as AudioSettings["engine"]; s.suppression = true; commit(); };
    } else if (slot === "gate") {
      const learn = action("mic", "Measure ambient noise for one second", async () => {
        learn.disabled = true;
        learn.textContent = "Measuring…";
        try {
          const result = await call<number>("measure_threshold");
          s.threshold_db = result;
          s.gate = true;
          commit();
        } catch (problem) { error(problem); }
        finally { learn.disabled = !streaming; learn.textContent = "Auto threshold"; }
      });
      learn.id = "fx-auto-threshold";
      learn.append("Auto threshold");
      options.append(learn);
    } else if (slot === "level") {
      const auto = action("gauge", "Auto gain", () => { s.auto_gain = !s.auto_gain; s.level = true; commit(); });
      auto.id = "fx-auto";
      auto.append("Auto gain");
      options.append(auto);
    }
    txt(el("fx-reading"), "");
    scope.draw(live, slot);
  }

  btn("fx-reset").onclick = () => {
    if (slot === "equalizer") s.bands = structuredClone(defaults.bands);
    else for (const key of fields[slot]) set(s, band, key, read(defaults, band, key));
    if (slot === "suppression") s.engine = defaults.engine;
    if (slot === "level") s.auto_gain = defaults.auto_gain;
    commit();
  };

  function draw() {
    if (!s || page.hidden || !expanded) return;
    drawCurve(curve, slot, s, rate, band);
  }
  function updateValues() {
    if (!s) return;
    for (const [key, item] of rows) {
      pressed(item.power, s[key]);
      item.row.dataset.enabled = String(s[key]);
      txt(item.info, summary(key, s));
    }
    for (const update of bindings.values()) update();
    if (!expanded) return;
    if (slot === "equalizer") {
      s.bands.forEach((b, i) => {
        const button = btn("fx-band-" + i);
        pressed(button, band === i);
        button.dataset.enabled = String(b.enabled);
        button.title = "Band " + (i + 1) + " · " + shapes[b.shape] + " · " + frequency(b.hz) + (b.enabled ? "" : " · Off");
        button.setAttribute("aria-label", button.title);
      });
      select("fx-shape").value = s.bands[band].shape;
      pressed(el("fx-band-power"), s.bands[band].enabled);
    } else if (slot === "suppression") select("fx-engine").value = s.engine;
    else if (slot === "level") pressed(el("fx-auto"), s.auto_gain);
    else if (slot === "gate") btn("fx-auto-threshold").disabled = !streaming;
    const hints: Record<Slot, string> = {
      equalizer: "Drag a point · Scroll over it for Q · Double-click to reset",
      gate: "Drag the threshold above room noise. Stay quiet during Auto.",
      compression: "Drag the orange point to set the threshold. Makeup restores level.",
      de_esser: "Drag to target harsh S sounds and set the maximum cut.",
      level: s.auto_gain ? "Auto follows speech and holds gain during silence." : "Set a fixed input gain. Watch Out for peaks near 0 dB.",
      suppression: guidance[s.engine], drive: "Drive adds harmonics. Mix blends in the soft-clipped signal.",
      delay: "Time sets the gap between repeats. Feedback sets their decay.",
      reverb: "Decay sets the tail length. Damping softens high frequencies."
    };
    txt(help, hints[slot]);
    txt(el("fx-reading"), s.bypass ? "Bypassed" : !s[slot] ? "Off" : streaming ? "" : "On");
    draw();
  }

  function renderAll() {
    if (!s) return;
    btn("fx-undo").disabled = undo.length === 0;
    btn("fx-redo").disabled = redo.length === 0;
    pressed(el("fx-bypass"), s.bypass);
    page.dataset.bypass = String(s.bypass);
    txt(btn("fx-bypass"), s.bypass ? "Bypassed" : "Bypass");
    el<HTMLInputElement>("quick-suppression").checked = s.suppression;
    el<HTMLInputElement>("quick-suppression").disabled = s.bypass;
    select("mode").value = s.mode;
    layout();
    identifyPreset();
    updateLoad();
  }

  // Keep the pointer captured through an edit, even outside the plot.
  let drag: { id: number; x: number; y: number; moved: boolean; offsetX: number; offsetY: number } | null = null;
  const bounds = () => plot(curve.clientWidth, curve.clientHeight);
  function hit(x: number, y: number) {
    let index = -1, distance = 18;
    const p = bounds();
    for (let i = 0; i < s.bands.length; i++) {
      const target = bandPoint(p, s.bands[i], rate);
      const d = Math.hypot(x - target.x, y - target.y);
      if (d < distance || d === distance && band === i) { index = i; distance = d; }
    }
    return index;
  }
  function editGraph(e: PointerEvent) {
    if (!drag || drag.id !== e.pointerId) return;
    const p = bounds();
    const x = e.offsetX - drag.offsetX, y = e.offsetY - drag.offsetY;
    if (slot === "equalizer") {
      if (!drag.moved && Math.hypot(e.offsetX - drag.x, e.offsetY - drag.y) < 2) return;
      set(s, band, "hz", Math.min(p.hzAt(x), maxHz(rate)));
      if (hasGain(s.bands[band])) set(s, band, "db", p.gainAt(y));
      s.bands[band].enabled = true;
    } else if (slot === "gate") set(s, band, "threshold_db", (p.ty(y) - 1) * 90);
    else if (slot === "compression") set(s, band, "comp_threshold_db", (p.tx(x) - 1) * 60);
    else if (slot === "de_esser") {
      set(s, band, "ess_hz", Math.min(p.hzAt(x), maxHz(rate)));
      set(s, band, "ess_range_db", (1 - p.ty(y)) * 18);
    } else return;
    s[slot] = true;
    drag.moved = true;
    audition();
  }
  curve.onpointerdown = e => {
    if (e.button !== 0 || !e.isPrimary || drag || !["equalizer", "gate", "compression", "de_esser"].includes(slot)) return;
    let offsetX = 0, offsetY = 0;
    if (slot === "equalizer") {
      const index = hit(e.offsetX, e.offsetY);
      if (index < 0) return;
      band = index;
      const point = bandPoint(bounds(), s.bands[band], rate);
      offsetX = e.offsetX - point.x;
      offsetY = e.offsetY - point.y;
      updateValues();
    }
    curve.setPointerCapture(e.pointerId);
    drag = { id: e.pointerId, x: e.offsetX, y: e.offsetY, moved: false, offsetX, offsetY };
    editGraph(e);
  };
  curve.onpointermove = e => {
    if (drag) editGraph(e);
    else if (slot === "equalizer") curve.style.cursor = hit(e.offsetX, e.offsetY) >= 0 ? "grab" : "";
  };
  curve.onlostpointercapture = e => {
    if (drag?.id !== e.pointerId) return;
    if (drag.moved) commit();
    drag = null;
  };
  curve.ondblclick = e => {
    if (slot !== "equalizer") return;
    const index = hit(e.offsetX, e.offsetY);
    if (index === -1) return;
    s.bands[index] = structuredClone(defaults.bands[index]);
    commit();
  };
  let wheelTimer = 0;
  curve.addEventListener("wheel", e => {
    if (slot !== "equalizer" || drag || e.ctrlKey || !e.deltaY) return;
    const index = hit(e.offsetX, e.offsetY);
    if (index < 0) return;
    e.preventDefault();
    band = index;
    set(s, band, "q", s.bands[band].q * (e.deltaY < 0 ? 1.1 : 1 / 1.1));
    s.bands[band].enabled = s.equalizer = true;
    audition();
    clearTimeout(wheelTimer);
    wheelTimer = window.setTimeout(() => commit(), 160);
  }, { passive: false });

  function updateLoad() {
    const st = status;
    if (!s || !st) return;
    txt(el("fx-state"), streaming ? st.muted ? "Muted" : s.bypass ? "Dry" : "Live" : "Offline");
    el("fx-state").dataset.live = String(streaming && !st.muted);
    txt(el("fx-load"), streaming ? st.compute_ms.toFixed(2) + " ms DSP · " + st.dsp_ms + " ms latency" : "Drag ⠿ to reorder");
    if (slot === "suppression" && st.denoiser && expanded) txt(help, st.denoiser + " · " + guidance[s.engine]);
  }
  const meters = [...page.querySelectorAll<HTMLElement>(".fx-meter")].map(node => ({
    bar: node.querySelector("i")!, output: node.querySelector("output")!, value: -60
  }));
  function meterValues(values?: Reading) {
    meters.forEach((meter, index) => {
      const value = values ? db(index === 0 ? values.input : values.output) : -120;
      meter.value = values ? Math.max(-60, value, meter.value - 2.4) : -60;
      meter.bar.style.transform = "scaleX(" + clamp(1 + meter.value / 60, 0, 1) + ")";
      txt(meter.output, meter.value <= -60 ? "−∞" : meter.value.toFixed(1));
      meter.output.classList.toggle("hot", meter.value >= -.2);
    });
    if (!expanded) return;
    if (values && s[slot] && !s.bypass) {
      const l = values.levels;
      const reduction = (n: number) => signed(Math.min(0, db(n))) + " dB";
      const label = slot === "compression" ? reduction(l.compressor) : slot === "de_esser" ? reduction(l.de_esser)
        : slot === "gate" ? (l.gate > .05 ? "Open" : "Closed") : slot === "level" ? signed(db(l.gain)) + " dB"
        : slot === "equalizer" ? "Out · dBFS" : "On";
      txt(el("fx-reading"), status?.muted ? "Muted" : label);
    }
    if (!values || ["equalizer", "de_esser", "level", "gate", "suppression"].includes(slot)) scope.draw(live, slot, values);
  }
  async function pollMeter() {
    if (page.hidden || document.hidden || metering || !streaming || !s) return;
    metering = true;
    const key = slot;
    try {
      const values = await call<Reading>("effects_meter", { spectrum: expanded && ["equalizer", "de_esser"].includes(slot) });
      if (streaming && !page.hidden && key === slot) meterValues(values);
    } catch (problem) { error(problem); }
    finally {
      metering = false;
      timer = window.setTimeout(pollMeter, 40);
    }
  }
  function visible() {
    clearTimeout(timer);
    if (page.hidden || document.hidden || !s) return;
    draw();
    if (!streaming) meterValues();
    else void pollMeter();
  }
  document.addEventListener("visibilitychange", visible);
  new ResizeObserver(() => {
    draw();
    if (!streaming && s) scope.draw(live, slot);
  }).observe(curve);

  return {
    visible,
    update(audio: AudioSettings, next: Status, initial: AudioSettings) {
      status = next;
      const nextRate = next.format?.rate ?? 48000;
      const nextStream = next.stage === "Streaming";
      const refresh = !s || nextRate !== rate || nextStream !== streaming;
      streaming = nextStream;
      rate = nextRate;
      if (!s) {
        defaults = initial;
        s = structuredClone(audio);
        saved = structuredClone(s);
        factory = factoryPresets(defaults);
        try {
          const stored = JSON.parse(localStorage.getItem(storageKey) || "[]");
          for (const [name, value] of stored) {
            if (typeof name === "string" && value?.bands?.length === 6 && value?.order?.length === defaults.order.length
              && defaults.order.every(id => value.order.includes(id))) custom.set(name, value);
          }
        } catch { error("Could not load local effects presets."); }
        listPresets();
        renderAll();
      }
      if (refresh) { updateValues(); visible(); }
      if (!page.hidden) updateLoad();
    },
    setMode(mode: string) { s.mode = mode; commit(false); },
    noise(enabled: boolean) { s.suppression = enabled; commit(); }
  };
}
