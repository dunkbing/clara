// The engraved sheet as the Rust side lays it out (`Scribe.sheet`), and how
// to draw it on a Canvas: glyphs are SVG paths (Bravura outlines) filled
// with Path2D, so no music font has to be loaded.
import { Path2D } from "nsh";

export type Item =
  | { t: "g"; n: string; x: number; y: number; s: number; sy?: number; id?: number }
  | { t: "l"; x1: number; y1: number; x2: number; y2: number; w: number }
  | { t: "p"; pts: number[] }
  | { t: "c"; d: string }
  | { t: "x"; x: number; y: number; text: string; size: number; bold: boolean; align: "left" | "center" | "right" };

export type CursorStop = { time: number; x: number; system: number; ids: number[] };
export type SystemBox = { y: number; height: number; first_measure: number };

export type Sheet = {
  width: number;
  height: number;
  staff_space: number;
  glyphs: Record<string, string>;
  items: Item[];
  systems: SystemBox[];
  cursor: CursorStop[];
};

export type Summary = {
  title: string;
  duration: number;
  notes: number;
  measures: number;
  tempo: number;
  meter: number;
  keyFifths: number;
  minor: boolean;
  seconds: number;
  /** "notes" for the transcription, else the accompaniment's style. */
  arrangement: "notes" | "cover" | "block" | "pop" | "ballad";
  /** Chord symbols in an accompaniment. */
  chords: number;
  /** The model that heard it. */
  model: "piano" | "general";
};

/** A sheet with its paths parsed once, and its glyphs indexed by event. */
export type Prepared = {
  sheet: Sheet;
  glyphs: Map<string, InstanceType<typeof Path2D>>;
  curves: Map<number, InstanceType<typeof Path2D>>;
  byEvent: Map<number, number[]>;
};

export function prepare(sheet: Sheet): Prepared {
  const glyphs = new Map<string, InstanceType<typeof Path2D>>();
  for (const [name, d] of Object.entries(sheet.glyphs)) glyphs.set(name, new Path2D(d));
  const curves = new Map<number, InstanceType<typeof Path2D>>();
  const byEvent = new Map<number, number[]>();
  sheet.items.forEach((item, i) => {
    if (item.t === "c") curves.set(i, new Path2D(item.d));
    if (item.t === "g" && item.id !== undefined) {
      const list = byEvent.get(item.id);
      if (list) list.push(i);
      else byEvent.set(item.id, [i]);
    }
  });
  return { sheet, glyphs, curves, byEvent };
}

type Ctx = Parameters<NonNullable<import("nsh").CanvasProps["draw"]>>[0];

function drawGlyph(cx: Ctx, p: Prepared, item: Extract<Item, { t: "g" }>) {
  const path = p.glyphs.get(item.n);
  if (!path) return;
  cx.save();
  cx.translate(item.x, item.y);
  cx.scale(item.s, item.sy ?? item.s);
  cx.fill(path);
  cx.restore();
}

/** Draw the whole sheet in `ink`. */
export function drawSheet(cx: Ctx, p: Prepared, ink: string) {
  cx.fillStyle = ink;
  cx.strokeStyle = ink;
  cx.lineCap = "butt";
  p.sheet.items.forEach((item, i) => {
    switch (item.t) {
      case "g":
        drawGlyph(cx, p, item);
        break;
      case "l":
        cx.lineWidth = item.w;
        cx.beginPath();
        cx.moveTo(item.x1, item.y1);
        cx.lineTo(item.x2, item.y2);
        cx.stroke();
        break;
      case "p": {
        cx.beginPath();
        cx.moveTo(item.pts[0], item.pts[1]);
        for (let k = 2; k < item.pts.length; k += 2) cx.lineTo(item.pts[k], item.pts[k + 1]);
        cx.closePath();
        cx.fill();
        break;
      }
      case "c": {
        const path = p.curves.get(i);
        if (path) cx.fill(path);
        break;
      }
      case "x":
        cx.font = `${item.bold ? "700 " : ""}${item.size}px serif`;
        cx.textAlign = item.align;
        cx.textBaseline = "alphabetic";
        cx.fillText(item.text, item.x, item.y);
        break;
    }
  });
}

/** Draw the playback cursor at `stop` and its notes in `color`. */
export function drawCursor(cx: Ctx, p: Prepared, stop: CursorStop | undefined, color: string) {
  if (!stop) return;
  const system = p.sheet.systems[stop.system];
  if (!system) return;
  const sp = p.sheet.staff_space;
  cx.globalAlpha = 0.16;
  cx.fillStyle = color;
  cx.beginPath();
  cx.roundRect(stop.x - sp * 0.7, system.y + sp, sp * 2.6, system.height - sp * 2, sp * 0.6);
  cx.fill();
  cx.globalAlpha = 1;
  for (const id of stop.ids) {
    for (const i of p.byEvent.get(id) ?? []) {
      const item = p.sheet.items[i];
      if (item.t === "g") drawGlyph(cx, p, item);
    }
  }
}

/** The cursor stop playing at `time` (the last one at or before it). */
export function stopAt(cursor: CursorStop[], time: number): number {
  let lo = 0;
  let hi = cursor.length - 1;
  if (hi < 0 || time < cursor[0].time - 0.01) return -1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (cursor[mid].time <= time + 0.01) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** The cursor stop nearest a point on the sheet (for tap-to-seek). */
export function stopNear(p: Prepared, x: number, y: number): CursorStop | undefined {
  const si = p.sheet.systems.findIndex((s) => y >= s.y && y <= s.y + s.height);
  if (si < 0) return undefined;
  let best: CursorStop | undefined;
  for (const stop of p.sheet.cursor) {
    if (stop.system !== si) continue;
    if (!best || Math.abs(stop.x - x) < Math.abs(best.x - x)) best = stop;
  }
  return best;
}

const KEYS_MAJOR = ["C", "G", "D", "A", "E", "B", "F♯", "C♯"];
const KEYS_MAJOR_FLAT = ["C", "F", "B♭", "E♭", "A♭", "D♭", "G♭", "C♭"];
const KEYS_MINOR = ["A", "E", "B", "F♯", "C♯", "G♯", "D♯", "A♯"];
const KEYS_MINOR_FLAT = ["A", "D", "G", "C", "F", "B♭", "E♭", "A♭"];

export function keyName(fifths: number, minor: boolean): string {
  const table = fifths >= 0 ? (minor ? KEYS_MINOR : KEYS_MAJOR) : minor ? KEYS_MINOR_FLAT : KEYS_MAJOR_FLAT;
  return `${table[Math.abs(fifths)] ?? "C"} ${minor ? "minor" : "major"}`;
}

export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
