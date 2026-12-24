export const names = {
  suppression: "Noise reduction", gate: "Gate", level: "Gain", equalizer: "Equalizer",
  de_esser: "De-esser", compression: "Compressor", drive: "Saturation", delay: "Delay", reverb: "Reverb"
};
export type Slot = keyof typeof names;
export const shapes = {
  bell: "Bell", low_shelf: "Low shelf", high_shelf: "High shelf",
  high_pass: "Low cut", low_pass: "High cut", notch: "Notch"
};
export const engines = { deep_filter: "DeepFilterNet3", rnnoise: "RNNoise", spectral: "Spectral" };
export type Band = { enabled: boolean; shape: keyof typeof shapes; hz: number; db: number; q: number };
export type AudioSettings = Record<Slot, boolean> & {
  mode: string; bypass: boolean; order: Slot[]; output_db: number;
  auto_gain: boolean; gain_db: number; engine: keyof typeof engines; strength: number;
  threshold_db: number; attack_ms: number; hold_ms: number; release_ms: number;
  bands: Band[]; ess_hz: number; ess_threshold_db: number; ess_range_db: number;
  comp_threshold_db: number; ratio: number; knee_db: number; comp_attack_ms: number; comp_release_ms: number; makeup_db: number;
  drive_db: number; drive_mix: number; delay_ms: number; feedback: number; delay_mix: number;
  decay_s: number; damping: number; reverb_mix: number;
};
export type Reading = {
  input: number; output: number; spectrum: number[];
  levels: { gate: number; gain: number; compressor: number; de_esser: number; limiter: number };
};
export const clamp = (x: number, min: number, max: number) => Math.max(min, Math.min(max, x));
export const db = (x: number) => 20 * Math.log10(Math.max(x, 1e-6));
export const signed = (x: number) => (x > 0 ? "+" : "") + Number(x.toFixed(1));
export const frequency = (hz: number) => (hz >= 1000 ? Number((hz / 1000).toFixed(2)) + " k" : Math.round(hz) + " ") + "Hz";
export const hasGain = (band: Band) => ["bell", "low_shelf", "high_shelf"].includes(band.shape);
export const maxHz = (rate: number) => Math.min(20000, Math.floor(rate * .475));
export const colors = ["#ffba73", "#f6db71", "#79edb7", "#66d9fa", "#b6a6ff", "#ff97b8"];

type NumericKey<T> = { [K in keyof T]: T[K] extends number ? K : never }[keyof T];
export type Key = NumericKey<AudioSettings> | NumericKey<Band>;
export type Parameter = [label: string, min: number, max: number, step: number, unit: string, log?: boolean];
export const params: Record<Key, Parameter> = {
  strength: ["Strength", 0, 100, 1, "%"],
  threshold_db: ["Threshold", -90, 0, 1, "dB"],
  attack_ms: ["Attack", 1, 1000, 1, "ms", true],
  hold_ms: ["Hold", 0, 2000, 1, "ms"],
  release_ms: ["Release", 1, 3000, 1, "ms", true],
  gain_db: ["Gain", -24, 24, .1, "dB"],
  hz: ["Frequency", 20, 20000, 1, "Hz", true],
  db: ["Gain", -15, 15, .1, "dB"],
  q: ["Q", .2, 12, .01, "", true],
  ess_hz: ["Frequency", 2000, 12000, 1, "Hz", true],
  ess_threshold_db: ["Threshold", -60, 0, 1, "dB"],
  ess_range_db: ["Max cut", 0, 18, .1, "dB"],
  comp_threshold_db: ["Threshold", -60, 0, .1, "dB"],
  ratio: ["Ratio", 1, 20, .1, ":1", true],
  knee_db: ["Knee", 0, 24, .1, "dB"],
  comp_attack_ms: ["Attack", .1, 100, .1, "ms", true],
  comp_release_ms: ["Release", 5, 2000, 1, "ms", true],
  makeup_db: ["Makeup", -12, 18, .1, "dB"],
  drive_db: ["Drive", 0, 24, .1, "dB"],
  drive_mix: ["Mix", 0, 100, 1, "%"],
  delay_ms: ["Time", 10, 750, 1, "ms", true],
  feedback: ["Feedback", 0, 85, 1, "%"],
  delay_mix: ["Mix", 0, 100, 1, "%"],
  decay_s: ["Decay", .2, 5, .01, "s", true],
  damping: ["Damping", 0, 95, 1, "%"],
  reverb_mix: ["Mix", 0, 100, 1, "%"],
  output_db: ["Output", -24, 12, .1, "dB"]
};
export const fields: Record<Slot, Key[]> = {
  suppression: ["strength"], gate: ["threshold_db", "attack_ms", "hold_ms", "release_ms"], level: ["gain_db"],
  equalizer: ["hz", "db", "q"], de_esser: ["ess_hz", "ess_threshold_db", "ess_range_db"],
  compression: ["comp_threshold_db", "ratio", "knee_db", "comp_attack_ms", "comp_release_ms", "makeup_db"],
  drive: ["drive_db", "drive_mix"], delay: ["delay_ms", "feedback", "delay_mix"], reverb: ["decay_s", "damping", "reverb_mix"]
};
const isBandKey = (k: Key): k is NumericKey<Band> => k === "hz" || k === "db" || k === "q";
export function read(s: AudioSettings, band: number, k: Key) {
  if (isBandKey(k)) return s.bands[band][k];
  return s[k] * (params[k][4] === "%" ? 100 : 1);
}
export function set(s: AudioSettings, band: number, k: Key, value: number) {
  const [, min, max, step, unit] = params[k];
  const x = Number(clamp(Math.round(value / step) * step, min, max).toFixed(2));
  if (isBandKey(k)) s.bands[band][k] = x;
  else s[k] = unit === "%" ? x / 100 : x;
}

export function summary(slot: Slot, s: AudioSettings) {
  const percent = (mix: number) => Math.round(mix * 100) + "%";
  switch (slot) {
    case "suppression": return engines[s.engine] + " · " + percent(s.strength);
    case "gate": return s.threshold_db + " dB";
    case "level": return s.auto_gain ? "Auto" : signed(s.gain_db) + " dB";
    case "equalizer": return s.bands.filter(b => b.enabled).length + " bands";
    case "de_esser": return frequency(s.ess_hz) + " · " + s.ess_range_db + " dB";
    case "compression": return s.comp_threshold_db + " dB · " + s.ratio + ":1";
    case "drive": return signed(s.drive_db) + " dB · " + percent(s.drive_mix);
    case "delay": return s.delay_ms + " ms · " + percent(s.delay_mix);
    case "reverb": return s.decay_s + " s · " + percent(s.reverb_mix);
  }
}

// Presets change the signal path only. Never change a user's mic mode or mute.
export function factoryPresets(base: AudioSettings): Map<string, AudioSettings> {
  const presets = new Map([["Default", base]]);
  function preset(name: string, gains: number[], extras: Partial<AudioSettings>, lowCut?: number, highCut?: number) {
    const s = { ...structuredClone(base), equalizer: true, ...extras };
    s.bands.forEach((b, i) => { b.db = gains[i]; });
    if (lowCut) Object.assign(s.bands[0], { shape: "high_pass", hz: lowCut });
    if (highCut) Object.assign(s.bands[5], { shape: "low_pass", hz: highCut });
    presets.set(name, s);
  }
  preset("Clear voice", [0, -1.5, -2, 1, 2.5, 1], { de_esser: true, compression: true }, 75);
  preset("Warm studio", [1, 2.5, -1, 0, 1, -1.5], { compression: true, drive: true, drive_db: 3, drive_mix: .18 });
  preset("Broadcast", [0, 3, -2, 1.5, 3, 1], { gate: true, threshold_db: -48, de_esser: true, compression: true, ratio: 4, comp_threshold_db: -21 }, 85);
  preset("Phone line", [0, 0, 1, 3, -1, 0], { drive: true, drive_db: 11, drive_mix: .55, compression: true }, 320, 3300);
  preset("Small room", [0, -1, -1, 0, 1, 1], { reverb: true, decay_s: .65, reverb_mix: .22 }, 80);
  preset("Slapback", [0, 1.5, 0, 1, 1, -2], { drive: true, delay: true, delay_ms: 95, feedback: .08, delay_mix: .24 }, 90);
  return presets;
}

export function signature(s: AudioSettings) {
  return JSON.stringify({ ...s, mode: "", bypass: false });
}

export function move(order: Slot[], slot: Slot, target: number) {
  const index = order.indexOf(slot);
  if (index < 0 || target < 0 || target >= order.length || target === index) return false;
  order.splice(index, 1);
  order.splice(target, 0, slot);
  return true;
}
