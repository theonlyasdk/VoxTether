import { clamp, colors, db, hasGain, maxHz, signed } from "./fx-model.js";
import type { AudioSettings, Band, Reading, Slot } from "./fx-model.js";

const mint = "#81edc0", text = "#adcbc1", grid = "#304840", paper = "#10241f";
const font = "11px Instrument, sans-serif";
const sq = (x: number) => x * x;
type Ctx = CanvasRenderingContext2D;

export function plot(width: number, height: number) {
  const left = 31, right = width - 18, top = 13, bottom = height - 23;
  const x = (t: number) => left + t * (right - left);
  const y = (t: number) => bottom - t * (bottom - top);
  const freqX = (hz: number) => x(Math.log10(hz / 20) / 3);
  const gainY = (gain: number) => y((gain + 15) / 30);
  const tx = (px: number) => clamp((px - left) / (right - left), 0, 1);
  const ty = (py: number) => clamp((bottom - py) / (bottom - top), 0, 1);
  return { width, height, left, right, top, bottom, x, y, freqX, gainY, tx, ty,
    hzAt: (px: number) => 20 * 1000 ** tx(px),
    gainAt: (py: number) => ty(py) * 30 - 15 };
}
type Plot = ReturnType<typeof plot>;

function surface(canvas: HTMLCanvasElement) {
  const ctx = canvas.getContext("2d");
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!ctx || !w || !h) return;
  const dpr = devicePixelRatio || 1;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  ctx.font = font;
  ctx.textBaseline = "middle";
  ctx.lineJoin = "round";
  ctx.lineCap = "round";
  return { ctx, p: plot(w, h) };
}

// Evaluate the analog prototype at the bilinear-warped frequency. This matches
// the Rust biquads, including shelf Q, without running a second audio engine.
export function response(band: Band, rate: number) {
  const center = Math.tan(Math.PI * Math.min(band.hz / rate, .475));
  const a = 10 ** (band.db / 40);
  return (warped: number) => {
    const r = warped / center, f = r * r, v = sq(1 - f), q = sq(r / band.q);
    let power: number;
    switch (band.shape) {
      case "high_pass": power = f * f / (v + q); break;
      case "low_pass": power = 1 / (v + q); break;
      case "notch": power = v / (v + q); break;
      case "bell": power = (v + q * a * a) / (v + q / (a * a)); break;
      case "low_shelf": power = a * a * (sq(a - f) + q * a) / (sq(1 - a * f) + q * a); break;
      case "high_shelf": power = a * a * (sq(1 - a * f) + q * a) / (sq(a - f) + q * a); break;
    }
    return 10 * Math.log10(Math.max(1e-10, power));
  };
}

function line(ctx: Ctx, x: number, y: number, x2: number, y2: number, color = grid, width = 1) {
  ctx.beginPath();
  ctx.moveTo(x, y);
  ctx.lineTo(x2, y2);
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.stroke();
}
function label(ctx: Ctx, value: string, x: number, y: number, align: CanvasTextAlign = "center", color = text) {
  ctx.fillStyle = color;
  ctx.textAlign = align;
  ctx.fillText(value, x, y);
}
function dot(ctx: Ctx, x: number, y: number, radius: number, color = mint) {
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(x, y, radius, 0, Math.PI * 2);
  ctx.fill();
}
function dbGrid(ctx: Ctx, p: Plot, min: number, max: number, step: number) {
  for (let value = min; value <= max; value += step) {
    const y = p.y((value - min) / (max - min));
    line(ctx, p.left, y, p.right, y, value === 0 ? "#648477" : grid);
    label(ctx, signed(value), p.left - 7, y, "right");
  }
}
function frequencies(ctx: Ctx, p: Plot, rate: number) {
  for (const hz of [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]) {
    const x = p.freqX(hz);
    line(ctx, x, p.top, x, p.bottom);
    if (p.width >= 400 || ![50, 200, 2000, 10000].includes(hz)) {
      label(ctx, hz >= 1000 ? hz / 1000 + "k" : String(hz), x, p.height - 9);
    }
  }
  if (rate < 40000) {
    ctx.fillStyle = "#06100d99";
    ctx.fillRect(p.freqX(rate / 2), 0, p.width - p.freqX(rate / 2), p.height);
  }
}
function trace(ctx: Ctx, p: Plot, fn: (t: number) => number, color = mint, baseline = 0, end = 1) {
  const steps = Math.ceil((p.right - p.left) * end);
  ctx.beginPath();
  for (let i = 0; i <= steps; i++) {
    const t = end * i / steps;
    ctx.lineTo(p.x(t), p.y(clamp(fn(t), 0, 1)));
  }
  ctx.lineWidth = 2;
  ctx.strokeStyle = color;
  ctx.stroke();
  ctx.lineTo(p.x(end), p.y(baseline));
  ctx.lineTo(p.left, p.y(baseline));
  ctx.closePath();
  ctx.fillStyle = color + "1c";
  ctx.fill();
}

export function bandPoint(p: Plot, b: Band, rate: number) {
  return { x: p.freqX(Math.min(b.hz, maxHz(rate))), y: p.gainY(hasGain(b) ? b.db : 0) };
}

function equalizer(ctx: Ctx, p: Plot, s: AudioSettings, rate: number, selected: number) {
  frequencies(ctx, p, rate);
  dbGrid(ctx, p, -15, 15, 7.5);
  const filters = s.bands.filter(b => b.enabled).map(b => response(b, rate));
  const end = Math.min(1, Math.log10(rate / 40) / 3);
  const warp = (t: number) => Math.tan(Math.PI * 20 * 1000 ** t / rate);
  const solo = response(s.bands[selected], rate);
  ctx.save();
  ctx.globalAlpha = .65;
  ctx.setLineDash([3, 4]);
  trace(ctx, p, t => .5 + solo(warp(t)) / 30, colors[selected], .5, end);
  ctx.restore();
  trace(ctx, p, t => {
    const w = warp(t);
    let gain = 0;
    for (const filter of filters) gain += filter(w);
    return .5 + gain / 30;
  }, mint, .5, end);
  ctx.font = "bold 11px Instrument, sans-serif";
  // Draw the selected handle last so it is reachable even at overlapping bands.
  for (const i of [...s.bands.keys()].filter(i => i !== selected).concat(selected)) {
    const b = s.bands[i], { x, y } = bandPoint(p, b, rate);
    const color = colors[i];
    if (i === selected) dot(ctx, x, y, 12, "#ffffff");
    dot(ctx, x, y, 10.5, paper);
    dot(ctx, x, y, 9, color);
    if (!b.enabled) dot(ctx, x, y, 7.5, paper);
    label(ctx, String(i + 1), x, y + .5, "center", b.enabled ? paper : color);
  }
}

export function transfer(x: number, s: AudioSettings) {
  const over = x - s.comp_threshold_db, half = s.knee_db / 2;
  const excess = over <= -half ? 0 : over >= half ? over : sq(over + half) / (2 * s.knee_db);
  return Math.min(db(.95), x + (1 / s.ratio - 1) * excess + s.makeup_db);
}

export function drawCurve(canvas: HTMLCanvasElement, slot: Slot, s: AudioSettings, rate: number, selected: number) {
  const view = surface(canvas);
  if (!view) return;
  const { ctx, p } = view;
  switch (slot) {
    case "equalizer": equalizer(ctx, p, s, rate, selected); break;
    case "gate": {
      dbGrid(ctx, p, -90, 0, 30);
      const total = s.attack_ms + s.hold_ms + s.release_ms;
      const attack = .14 + .5 * s.attack_ms / total;
      const hold = attack + .14 + .5 * s.hold_ms / total;
      for (const [start, end, name] of [[0, attack, "Attack"], [attack, hold, "Hold"], [hold, 1, "Release"]] as const) {
        line(ctx, p.x(start), p.top, p.x(start), p.bottom);
        label(ctx, name, p.x((start + end) / 2), p.height - 9);
      }
      trace(ctx, p, t => t < attack ? 1 - (1 - t / attack) ** 3 : t <= hold ? 1 : ((1 - t) / (1 - hold)) ** 3);
      const y = p.y(1 + s.threshold_db / 90);
      ctx.setLineDash([5, 4]);
      line(ctx, p.left, y, p.right, y, colors[0], 1.5);
      ctx.setLineDash([]);
      dot(ctx, p.right, y, 5, colors[0]);
      break;
    }
    case "compression": {
      dbGrid(ctx, p, -60, 0, 15);
      for (let i = 0; i <= 4; i++) {
        const x = p.x(i / 4);
        line(ctx, x, p.top, x, p.bottom);
        label(ctx, String(i * 15 - 60), x, p.height - 9);
      }
      line(ctx, p.left, p.bottom, p.right, p.top, "#59746b");
      trace(ctx, p, t => 1 + transfer(t * 60 - 60, s) / 60);
      const x = p.x(1 + s.comp_threshold_db / 60);
      line(ctx, x, p.top, x, p.bottom, colors[0]);
      dot(ctx, x, p.y(1 + transfer(s.comp_threshold_db, s) / 60), 5, colors[0]);
      label(ctx, "Output dB", p.left + 8, p.top + 12, "left");
      label(ctx, "Input dB", p.right - 6, p.bottom - 10, "right");
      break;
    }
    case "de_esser": {
      dbGrid(ctx, p, -18, 0, 6);
      frequencies(ctx, p, rate);
      const center = Math.min(s.ess_hz, maxHz(rate));
      const amount = 10 ** (-s.ess_range_db / 20);
      const cutoff = Math.tan(Math.PI * center / rate);
      trace(ctx, p, t => {
        const r = Math.tan(Math.PI * 20 * 1000 ** t / rate) / cutoff;
        const v = sq(1 - r * r);
        return 1 + 10 * Math.log10((v + sq(r * amount)) / (v + sq(r))) / 18;
      }, mint, 1, Math.min(1, Math.log10(rate / 40) / 3));
      dot(ctx, p.freqX(center), p.y(1 - s.ess_range_db / 18), 5, colors[0]);
      label(ctx, "Max cut", p.left + 6, p.top + 13, "left");
      break;
    }
    case "drive": {
      line(ctx, p.left, p.y(.5), p.right, p.y(.5));
      line(ctx, p.x(.5), p.top, p.x(.5), p.bottom);
      line(ctx, p.left, p.bottom, p.right, p.top, "#59746b");
      const gain = 10 ** (s.drive_db / 20);
      trace(ctx, p, t => {
        const x = clamp((2 * t - 1) * gain, -3, 3);
        return t + s.drive_mix * ((1 + x * (27 + x * x) / (27 + 9 * x * x)) / 2 - t);
      }, colors[0], .5);
      label(ctx, "Soft clipping", p.left + 4, p.top + 8, "left");
      label(ctx, "Input", p.x(.5), p.height - 9);
      break;
    }
    case "delay":
    case "reverb": {
      const echo = slot === "delay";
      const duration = echo ? Math.max(500, s.delay_ms * 5) : s.decay_s * 1000;
      for (let i = 0; i <= 4; i++) {
        const x = p.x(i / 4);
        line(ctx, x, p.top, x, p.bottom);
        label(ctx, Number((duration * i / 4000).toFixed(2)) + "s", x, p.height - 9);
      }
      const mix = echo ? s.delay_mix : s.reverb_mix;
      line(ctx, p.left, p.bottom, p.left, p.y(1 - mix), text, 3);
      if (echo) {
        for (let i = 1; i * s.delay_ms <= duration; i++) {
          const v = mix * s.feedback ** (i - 1);
          if (v <= .001) break;
          const x = p.x(i * s.delay_ms / duration);
          line(ctx, x, p.bottom, x, p.y(Math.sqrt(v)), mint, 3);
        }
      } else {
        trace(ctx, p, t => Math.sqrt(mix * .001 ** t));
      }
      label(ctx, echo ? "Repeats" : "Room decay", p.right - 5, p.top + 10, "right");
      break;
    }
    case "suppression":
    case "level": {
      dbGrid(ctx, p, -60, 0, 20);
      label(ctx, "Mic in", p.left, p.height - 9, "left", colors[3]);
      label(ctx, "Final output", p.left + 50, p.height - 9, "left", mint);
      label(ctx, "Last 3 seconds", p.right, p.height - 9, "right");
    }
  }
}

export class Scope {
  history: [number, number][] = [];
  spectrum: number[] = [];
  draw(canvas: HTMLCanvasElement, slot: Slot, reading?: Reading) {
    const view = surface(canvas);
    if (!view) return;
    const { ctx, p } = view;
    if (!reading) {
      this.history.length = 0;
      this.spectrum.length = 0;
      if (slot === "level" || slot === "suppression") {
        label(ctx, "Connect a mic to see levels", p.x(.5), p.y(.5));
      }
      return;
    }
    if (reading.spectrum.length) {
      this.spectrum = reading.spectrum.map((value, i) => Math.max(value, (this.spectrum[i] ?? -90) - 2.5));
      trace(ctx, p, t => {
        const index = clamp(t * this.spectrum.length - .5, 0, this.spectrum.length - 1);
        const lo = Math.floor(index), hi = Math.ceil(index);
        const v = this.spectrum[lo] + (this.spectrum[hi] - this.spectrum[lo]) * (index - lo);
        return 1 + v / 90;
      }, "#478b78");
    }
    if (["gate", "level", "suppression"].includes(slot)) {
      this.history.push([db(reading.input), db(reading.output)]);
      if (this.history.length > 75) this.history.shift();
      for (const ch of slot === "gate" ? [0] : [0, 1]) {
        ctx.strokeStyle = ch ? mint : colors[3];
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        this.history.forEach((entry, i) => {
          const x = p.x(1 - (this.history.length - i - 1) / 74);
          ctx.lineTo(x, p.y(clamp(1 + entry[ch] / (slot === "gate" ? 90 : 60), 0, 1)));
        });
        ctx.stroke();
      }
    }
  }
}
