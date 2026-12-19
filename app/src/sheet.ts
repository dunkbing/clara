// The engraved sheet as the Rust side lays it out (`Scribe.sheet`), and how
// to draw it on a Canvas: glyphs are SVG paths (Bravura outlines) filled
// with Path2D, so no music font has to be loaded.
import { Path2D } from "nsh";

export type Item =
  | { t: "g"; n: string; x: number; y: number; s: number; sy?: number; id?: number; note?: number }
  | { t: "l"; x1: number; y1: number; x2: number; y2: number; w: number }
  | { t: "p"; pts: number[] }
  | { t: "c"; d: string }
  | { t: "x"; x: number; y: number; text: string; size: number; bold: boolean; align: "left" | "center" | "right" };

export type CursorStop = { time: number; x: number; system: number; ids: number[] };
export type SystemBox = { y: number; height: number; first_measure: number };
/** A staff of a system: the y of its top line and the diatonic step there (C4 = 28). */
export type StaffBox = { system: number; staff: number; top: number; step: number };
/** Where a tick is drawn on a system (each column of events, and each barline). */
export type Column = { system: number; x: number; tick: number };
export type ChordBox = { x: number; y: number; w: number; h: number; tick: number };

export type Sheet = {
  width: number;
  height: number;
  staff_space: number;
  glyphs: Record<string, string>;
  items: Item[];
  systems: SystemBox[];
  cursor: CursorStop[];
  staves: StaffBox[];
  columns: Column[];
  chords: ChordBox[];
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
  /** Changed in the editor since it was written. */
  edited: boolean;
};

/** The editor's state (`Scribe.edit`, `clara_core::edit::State`). */
export type EditState = {
  selection: number[];
  caret: { staff: number; tick: number; measure: number; beat: number } | null;
  /** The input length in ticks (a quarter is 4). */
  duration: number;
  undo: string | null;
  redo: string | null;
  edited: boolean;
  selected: {
    notes: number;
    text: string;
    measure: number;
    beat: number;
    last_measure: number;
    duration: number;
    staff: number;
    velocity: number;
  } | null;
  chord: { tick: number; start: number; text: string } | null;
  clipboard: number;
};

/** A length in ticks, as a name: "quarter", "dotted half". */
export function lengthName(ticks: number): string {
  const names: Record<number, string> = {
    1: "sixteenth",
    2: "eighth",
    3: "dotted eighth",
    4: "quarter",
    6: "dotted quarter",
    8: "half",
    12: "dotted half",
    16: "whole",
    24: "dotted whole",
  };
  return names[ticks] ?? `${ticks} sixteenths`;
}

/** A sheet with its paths parsed once, and its glyphs indexed by event. */
export type Prepared = {
  sheet: Sheet;
  glyphs: Map<string, InstanceType<typeof Path2D>>;
  curves: Map<number, InstanceType<typeof Path2D>>;
  byEvent: Map<number, number[]>;
  /** Noteheads by the editor's note id. */
  byNote: Map<number, number[]>;
};

export function prepare(sheet: Sheet): Prepared {
  const glyphs = new Map<string, InstanceType<typeof Path2D>>();
  for (const [name, d] of Object.entries(sheet.glyphs)) glyphs.set(name, new Path2D(d));
  const curves = new Map<number, InstanceType<typeof Path2D>>();
  const byEvent = new Map<number, number[]>();
  const byNote = new Map<number, number[]>();
  sheet.items.forEach((item, i) => {
    if (item.t === "g" && item.note !== undefined) {
      const list = byNote.get(item.note);
      if (list) list.push(i);
      else byNote.set(item.note, [i]);
    }
    if (item.t === "c") curves.set(i, new Path2D(item.d));
    if (item.t === "g" && item.id !== undefined) {
      const list = byEvent.get(item.id);
      if (list) list.push(i);
      else byEvent.set(item.id, [i]);
    }
  });
  return { sheet, glyphs, curves, byEvent, byNote };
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

// ------------------------------------------------------------------ editing

/** The notehead under a point: its note id, or undefined. */
export function noteAt(p: Prepared, x: number, y: number): number | undefined {
  const sp = p.sheet.staff_space;
  let best: { id: number; d: number } | undefined;
  for (const [id, list] of p.byNote) {
    for (const i of list) {
      const item = p.sheet.items[i];
      if (item.t !== "g") continue;
      const dx = (x - (item.x + sp * 0.59)) / (sp * 0.95);
      const dy = (y - item.y) / (sp * 0.7);
      const d = dx * dx + dy * dy;
      if (d <= 1 && (!best || d < best.d)) best = { id, d };
    }
  }
  return best?.id;
}

/** The chord symbol under a point: the tick it starts at. */
export function chordAt(p: Prepared, x: number, y: number): number | undefined {
  return p.sheet.chords.find((c) => x >= c.x && x <= c.x + c.w && y >= c.y && y <= c.y + c.h)?.tick;
}

/** Where on the sheet a point is, for putting a note down: the staff, the
 * tick (snapped to `snap` ticks, or to a column of notes it is near) and
 * the diatonic step. */
export function placeAt(p: Prepared, x: number, y: number, snap: number): { staff: number; tick: number; diatonic: number; system: number } | undefined {
  const sp = p.sheet.staff_space;
  const system = p.sheet.systems.findIndex((s) => y >= s.y && y <= s.y + s.height);
  if (system < 0) return undefined;
  const staves = p.sheet.staves.filter((s) => s.system === system);
  if (!staves.length) return undefined;
  const box = staves.reduce((a, b) => (Math.abs(y - (a.top + 2 * sp)) <= Math.abs(y - (b.top + 2 * sp)) ? a : b));
  const diatonic = box.step - Math.round((y - box.top) / (sp / 2));
  const cols = p.sheet.columns.filter((c) => c.system === system);
  if (!cols.length) return undefined;
  let tick = cols[0].tick;
  // A column of notes nearby: there.
  const near = cols.reduce((a, b) => (Math.abs(a.x - x) <= Math.abs(b.x - x) ? a : b));
  if (Math.abs(near.x - x) < sp * 0.9) {
    tick = near.tick;
  } else {
    for (let i = 0; i + 1 < cols.length; i++) {
      const [a, b] = [cols[i], cols[i + 1]];
      if (x >= a.x && x <= b.x && b.x > a.x) {
        const t = a.tick + ((x - a.x) / (b.x - a.x)) * (b.tick - a.tick);
        const g = Math.max(1, snap);
        tick = Math.min(b.tick, Math.max(a.tick, Math.round(t / g) * g));
        break;
      }
      if (x > b.x) tick = b.tick;
    }
  }
  return { staff: box.staff, tick, diatonic, system };
}

/** Where a tick is drawn: its system and x. */
export function xOfTick(p: Prepared, tick: number): { system: number; x: number } | undefined {
  const cols = p.sheet.columns;
  let exact: Column | undefined;
  for (const c of cols) if (c.tick === tick) exact = c;
  if (exact) return { system: exact.system, x: exact.x };
  for (let i = 0; i + 1 < cols.length; i++) {
    const [a, b] = [cols[i], cols[i + 1]];
    if (a.system === b.system && a.tick < tick && tick < b.tick) {
      return { system: a.system, x: a.x + ((tick - a.tick) / (b.tick - a.tick)) * (b.x - a.x) };
    }
  }
  return undefined;
}

/** Draw the selected notes' heads in `color`, the input caret and, while
 * adding notes, a ghost of the note a click would put down. */
export function drawEditing(
  cx: Ctx,
  p: Prepared,
  selection: readonly number[],
  caret: { staff: number; tick: number } | null,
  ghost: { staff: number; tick: number; diatonic: number; system: number } | null,
  color: string,
) {
  const sp = p.sheet.staff_space;
  cx.fillStyle = color;
  for (const id of selection) {
    for (const i of p.byNote.get(id) ?? []) {
      const item = p.sheet.items[i];
      if (item.t !== "g") continue;
      cx.globalAlpha = 0.18;
      cx.beginPath();
      cx.ellipse(item.x + sp * 0.59, item.y, sp * 1.05, sp * 0.8, 0, 0, Math.PI * 2);
      cx.fill();
      cx.globalAlpha = 1;
      drawGlyph(cx, p, item);
    }
  }
  if (caret) {
    const at = xOfTick(p, caret.tick);
    const staff = at && p.sheet.staves.find((s) => s.system === at.system && s.staff === caret.staff);
    if (at && staff) {
      cx.globalAlpha = 0.85;
      cx.fillRect(at.x - sp * 0.12, staff.top - sp * 1.5, sp * 0.24, sp * 7);
      cx.globalAlpha = 1;
    }
  }
  if (ghost) {
    const at = xOfTick(p, ghost.tick);
    const staff = p.sheet.staves.find((s) => s.system === ghost.system && s.staff === ghost.staff);
    if (at && staff && at.system === ghost.system) {
      const y = staff.top + ((staff.step - ghost.diatonic) * sp) / 2;
      cx.globalAlpha = 0.45;
      cx.beginPath();
      cx.ellipse(at.x, y, sp * 0.62, sp * 0.45, -0.35, 0, Math.PI * 2);
      cx.fill();
      // Ledger lines a note outside the staff needs.
      cx.fillStyle = color;
      for (let d = staff.step + 2; d <= ghost.diatonic; d += 2) cx.fillRect(at.x - sp, staff.top + ((staff.step - d) * sp) / 2 - 0.6, sp * 2, 1.2);
      for (let d = staff.step - 10; d >= ghost.diatonic; d -= 2) cx.fillRect(at.x - sp, staff.top + ((staff.step - d) * sp) / 2 - 0.6, sp * 2, 1.2);
      cx.globalAlpha = 1;
    }
  }
}
