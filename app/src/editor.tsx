// The score editor: select notes on the sheet and change them (pitch,
// length, place, hand), type or click new ones in, edit chord symbols, the
// key, meter, tempo and measures, with undo. The editing itself is Rust's
// (`clara_core::edit`, through `Scribe.edit`); this draws the tools, turns
// presses and keys into commands and shows what is selected.
import { keymap, linkedSignal, signal, Text, View, type Accessor, type PressEvent } from "nsh";
import { Input } from "nsh/base";
import { Scribe } from "clara-native";

import { keyName, lengthName, placeAt, noteAt, chordAt, type EditState, type Prepared, type Summary } from "./sheet";
import { busy, play, playing, stop, summary } from "./state";

/** The editor is open. */
export const editing = signal(false);
/** The editor's state: read again with each new score (a file, an
 * arrangement, a tempo), and set by each command. */
export const editState = linkedSignal<EditState | null>(() => {
  summary();
  return editing() ? readState() : null;
});
/** Clicks on the staff put notes down (else they place the caret). */
export const addMode = signal(false);
/** Selected and changed notes are heard. */
const hearNotes = signal(true);
/** What the last command could not do. */
const hint = signal("");
/** The pointer over the sheet, for the ghost note while adding. */
export const hover = signal<{ x: number; y: number } | null>(null);

// The fields show the chord, key and tempo where the editor is, until typed in.
const chordText = linkedSignal(() => editState()?.chord?.text ?? "");
const keyText = linkedSignal(() => {
  const s = summary();
  return s ? keyName(s.keyFifths, s.minor).replace("♯", "#").replace("♭", "b") : "";
});
const tempoText = linkedSignal(() => String(summary()?.tempo ?? ""));

type Command = { op: string; [k: string]: unknown };

function message(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

function readState(): EditState | null {
  try {
    return JSON.parse(Scribe.editState()).state;
  } catch {
    return null;
  }
}

/** Run an editor command; `hear` plays the selection after it. */
export function edit(cmd: Command, hear = false) {
  if (busy()) return;
  try {
    const r = JSON.parse(Scribe.edit(JSON.stringify(cmd))) as { state: EditState; changed: boolean; summary: Summary };
    editState.set(r.state);
    hint.set("");
    if (r.changed) {
      if (playing()) stop();
      summary.set(r.summary);
    }
    if (hear && hearNotes() && !playing() && r.state.selection.length) Scribe.audition().catch(() => {});
  } catch (e) {
    hint.set(message(e));
  }
}

/** The length grid new notes snap to on a click. */
function snapOf(ticks: number) {
  return ticks >= 2 ? 2 : 1;
}

/** Where a click would put a note down while adding notes. */
export function ghost(p: Prepared) {
  const h = hover();
  if (!h || !addMode()) return null;
  return placeAt(p, h.x, h.y, snapOf(editState()?.duration ?? 4)) ?? null;
}

/** A press on the sheet while editing: select a note (Shift or Cmd/Ctrl
 * adds to the selection), choose a chord symbol, put the caret down, or
 * (adding notes, or a double click) put a note down. */
export function pressSheet(p: Prepared, e: PressEvent) {
  const { x, y } = e.position;
  const extend = e.modifiers.shift || e.modifiers.platform || e.modifiers.control;
  if (!addMode()) {
    const id = noteAt(p, x, y);
    if (id !== undefined && e.clickCount < 2) {
      edit({ op: "select", ids: [id], extend }, true);
      return;
    }
    const chord = chordAt(p, x, y);
    if (chord !== undefined) {
      edit({ op: "caret", staff: 0, tick: chord });
      return;
    }
  }
  const place = placeAt(p, x, y, snapOf(editState()?.duration ?? 4));
  if (!place) return;
  if (addMode() || e.clickCount >= 2) edit({ op: "add", staff: place.staff, tick: place.tick, diatonic: place.diatonic }, true);
  else edit({ op: "caret", staff: place.staff, tick: place.tick });
}

const LENGTHS: [number, string, string][] = [
  [16, "Whole", "7"],
  [8, "Half", "6"],
  [4, "Quarter", "5"],
  [2, "Eighth", "4"],
  [1, "16th", "3"],
];

/** The plain length of a dotted one. */
function undotted(ticks: number) {
  return [3, 6, 12, 24].includes(ticks) ? (ticks * 2) / 3 : ticks;
}

/** The editor's keyboard shortcuts, bound while it is open (MuseScore's
 * where they have one). */
function bindKeys() {
  const sel = () => (editState()?.selection.length ?? 0) > 0;
  const keys: Record<string, () => void> = {
    "mod+up": () => edit({ op: "pitch", by: 12 }, true),
    "mod+down": () => edit({ op: "pitch", by: -12 }, true),
    "alt+up": () => edit({ op: "step", by: 1 }, true),
    "alt+down": () => edit({ op: "step", by: -1 }, true),
    "alt+shift+up": () => edit({ op: "navigate", to: "up" }, true),
    "alt+shift+down": () => edit({ op: "navigate", to: "down" }, true),
    "mod+shift+up": () => edit({ op: "staff", to: 0 }),
    "mod+shift+down": () => edit({ op: "staff", to: 1 }),
    "mod+left": () => edit({ op: "navigate", to: "prev_measure" }, true),
    "mod+right": () => edit({ op: "navigate", to: "next_measure" }, true),
    ".": () => edit({ op: "dot" }),
    "0": () => edit({ op: "rest" }),
    j: () => edit({ op: "respell" }),
    plus: () => edit({ op: "velocity", by: 10 }, true),
    minus: () => edit({ op: "velocity", by: -10 }, true),
    delete: () => edit({ op: "delete" }),
    backspace: () => edit({ op: "delete" }),
    "mod+z": () => edit({ op: "undo" }),
    "mod+shift+z": () => edit({ op: "redo" }),
    "mod+y": () => edit({ op: "redo" }),
    "mod+c": () => edit({ op: "copy" }),
    "mod+x": () => edit({ op: "cut" }),
    "mod+v": () => edit({ op: "paste" }),
    "mod+a": () => edit({ op: "select_all" }),
    n: () => addMode.set(!addMode()),
    escape: () => {
      if (addMode()) addMode.set(false);
      else edit({ op: "clear_selection" });
    },
  };
  for (const [ticks, , key] of LENGTHS) keys[key] = () => edit({ op: "duration", ticks });
  for (const letter of "abcdefg") {
    keys[letter] = () => edit({ op: "letter", letter }, true);
    keys[`shift+${letter}`] = () => edit({ op: "letter", letter, chord: true }, true);
  }
  keymap.bind(keys, { when: "notEditing" });
  keymap.bind("space", () => (playing() ? stop() : play()), { when: "notEditing", overFocused: "pointer" });
  // Held arrows repeat.
  keymap.bind(
    {
      up: () => edit({ op: "pitch", by: 1 }, true),
      down: () => edit({ op: "pitch", by: -1 }, true),
      left: () => edit({ op: "navigate", to: "prev" }, true),
      right: () => edit({ op: "navigate", to: "next" }, true),
      "shift+left": () => (sel() ? edit({ op: "shift", by: -1 }) : undefined),
      "shift+right": () => (sel() ? edit({ op: "shift", by: 1 }) : undefined),
    },
    { when: "notEditing", repeat: true },
  );
}

function Tool(props: { label: string; onPress: () => void; disabled?: boolean; selected?: boolean; testID?: string; tooltip?: string; wide?: boolean }) {
  return (
    <View
      role="button"
      testID={props.testID}
      tooltip={props.tooltip}
      accessibilityLabel={props.tooltip ?? props.label}
      accessibilityState={{ disabled: !!props.disabled, selected: !!props.selected }}
      class={`h-8 flex-row items-center justify-center rounded-md px-2.5 ${props.disabled ? "opacity-35" : "active:opacity-70"} ${
        props.selected ? "border border-primary bg-primary/15" : "border border-border bg-background"
      } ${props.wide ? "min-w-16" : "min-w-8"}`}
      onPress={() => !props.disabled && props.onPress()}
    >
      <Text class="text-xs font-medium text-foreground">{props.label}</Text>
    </View>
  );
}

function Group(props: { label: string; children: unknown }) {
  return (
    <View class="flex-row items-center gap-1">
      <Text class="mr-0.5 text-xs text-muted-foreground">{props.label}</Text>
      {props.children as never}
    </View>
  );
}

function Field(props: { testID: string; value: Accessor<string>; set: (v: string) => void; placeholder: string; width: number; onSubmit: () => void }) {
  return (
    <Input
      testID={props.testID}
      class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground"
      style={{ width: props.width }}
      value={props.value()}
      placeholder={props.placeholder}
      autoCapitalize="none"
      autoCorrect={false}
      submitBehavior="submit"
      onChange={(e) => props.set(e.value)}
      onSubmit={() => props.onSubmit()}
    />
  );
}

/** Bar and beat of a place, 1-based: "bar 3, beat 2". */
function place(measure: number, beat: number) {
  const b = Number.isInteger(beat) ? String(beat) : beat.toFixed(2).replace(/0+$/, "");
  return `bar ${measure + 1}, beat ${b}`;
}

const HAND = ["right hand", "left hand"];

function Inspector() {
  const st = () => editState();
  const text = () => {
    const s = st();
    if (!s) return "";
    if (s.selected) {
      const sel = s.selected;
      const where =
        sel.last_measure !== sel.measure ? `bars ${sel.measure + 1}–${sel.last_measure + 1}` : place(sel.measure, sel.beat);
      return `${sel.text} · ${where} · ${lengthName(sel.duration)} · ${HAND[sel.staff]} · loudness ${sel.velocity}`;
    }
    if (s.caret) {
      return `Caret at ${place(s.caret.measure, s.caret.beat)}, ${HAND[s.caret.staff]} · type A–G to write ${lengthName(s.duration)} notes there, 0 for a rest`;
    }
    return addMode()
      ? `Click a staff to put down a ${lengthName(s.duration)} note; click a chord to add to it.`
      : "Click a note to select it (Shift-click for more), or a staff to put the caret there. Double-click a staff to add a note.";
  };
  return (
    <View class="min-h-5 flex-row flex-wrap items-center gap-x-3">
      <Text testID="inspector" class="text-xs text-foreground">{text()}</Text>
      <If when={hint()}>
        <Text testID="edit-hint" class="text-xs text-destructive">{hint()}</Text>
      </If>
    </View>
  );
}

export function EditorPanel(props: { busy: Accessor<boolean> }) {
  bindKeys();
  const st = () => editState();
  const has = () => (st()?.selection.length ?? 0) > 0;
  const length = () => st()?.selected?.duration ?? st()?.duration ?? 4;
  const measure = () => st()?.selected?.measure ?? st()?.caret?.measure;
  const off = () => props.busy();

  const setChord = () => {
    const c = st()?.chord;
    if (!c) {
      edit({ op: "chord_symbol", tick: -1, text: "" });
      hint.set("Select a note or click the staff where the chord goes.");
      return;
    }
    edit({ op: "chord_symbol", tick: c.tick, text: chordText() });
  };

  return (
    <View testID="editor" class="gap-2 border-b border-border bg-muted/30 px-4 py-2">
      <View class="flex-row flex-wrap items-center gap-x-3 gap-y-1.5">
        <Group label="">
          <Tool testID="undo" label="Undo" tooltip={st()?.undo ? `Undo ${st()!.undo!.toLowerCase()} (${keymap.label("mod+z")})` : "Undo"} disabled={off() || !st()?.undo} onPress={() => edit({ op: "undo" })} />
          <Tool testID="redo" label="Redo" tooltip={st()?.redo ? `Redo ${st()!.redo!.toLowerCase()}` : "Redo"} disabled={off() || !st()?.redo} onPress={() => edit({ op: "redo" })} />
        </Group>
        <Group label="Add">
          <Tool testID="add-mode" label="Notes" tooltip="Click the staff to add notes (N)" selected={addMode()} disabled={off()} onPress={() => addMode.set(!addMode())} />
          <Tool testID="rest" label="Rest" tooltip="A rest at the caret (0)" disabled={off() || !st()?.caret} onPress={() => edit({ op: "rest" })} />
        </Group>
        <Group label="Length">
          {LENGTHS.map(([ticks, label, key]) => (
            <Tool testID={`len-${ticks}`} label={label} tooltip={`${label} (${key})`} selected={undotted(length()) === ticks} disabled={off()} onPress={() => edit({ op: "duration", ticks })} />
          ))}
          <Tool testID="dot" label="Dot" tooltip="Dotted (.)" selected={undotted(length()) !== length()} disabled={off()} onPress={() => edit({ op: "dot" })} />
        </Group>
        <Group label="Pitch">
          <Tool testID="pitch-down" label="−1" tooltip="Down a semitone (↓)" disabled={off() || !has()} onPress={() => edit({ op: "pitch", by: -1 }, true)} />
          <Tool testID="pitch-up" label="+1" tooltip="Up a semitone (↑)" disabled={off() || !has()} onPress={() => edit({ op: "pitch", by: 1 }, true)} />
          <Tool testID="octave-down" label="8vb" tooltip={`Down an octave (${keymap.label("mod+down")})`} disabled={off() || !has()} onPress={() => edit({ op: "pitch", by: -12 }, true)} />
          <Tool testID="octave-up" label="8va" tooltip={`Up an octave (${keymap.label("mod+up")})`} disabled={off() || !has()} onPress={() => edit({ op: "pitch", by: 12 }, true)} />
          <Tool testID="respell" label="♯/♭" tooltip="Spell it the other way (J)" disabled={off() || !has()} onPress={() => edit({ op: "respell" })} />
        </Group>
        <Group label="Move">
          <Tool testID="earlier" label="◀" tooltip="A sixteenth earlier (Shift+←)" disabled={off() || !has()} onPress={() => edit({ op: "shift", by: -1 })} />
          <Tool testID="later" label="▶" tooltip="A sixteenth later (Shift+→)" disabled={off() || !has()} onPress={() => edit({ op: "shift", by: 1 })} />
          <Tool testID="hand" label="Other hand" tooltip={`To the other staff (${keymap.label("mod+shift+up")} / ${keymap.label("mod+shift+down")})`} disabled={off() || !has()} onPress={() => edit({ op: "staff" })} />
          <Tool testID="softer" label="pp" tooltip="Softer (−)" disabled={off() || !has()} onPress={() => edit({ op: "velocity", by: -10 }, true)} />
          <Tool testID="louder" label="ff" tooltip="Louder (+)" disabled={off() || !has()} onPress={() => edit({ op: "velocity", by: 10 }, true)} />
          <Tool testID="delete" label="Delete" tooltip="Delete (⌫)" disabled={off() || !has()} onPress={() => edit({ op: "delete" })} />
        </Group>
        <Group label="">
          <Tool testID="copy" label="Copy" tooltip={keymap.label("mod+c")} disabled={off() || !has()} onPress={() => edit({ op: "copy" })} />
          <Tool testID="paste" label="Paste" tooltip={keymap.label("mod+v")} disabled={off() || !st()?.clipboard || (!has() && !st()?.caret)} onPress={() => edit({ op: "paste" })} />
          <Tool testID="hear" label="Hear" tooltip="Hear notes as you select and change them" selected={hearNotes()} onPress={() => hearNotes.set(!hearNotes())} />
        </Group>
      </View>
      <View class="flex-row flex-wrap items-center gap-x-3 gap-y-1.5">
        <Group label={st()?.chord ? `Chord at ${place(Math.floor(st()!.chord!.start / ((summary()?.meter ?? 4) * 4)), ((st()!.chord!.start % ((summary()?.meter ?? 4) * 4)) / 4) + 1)}` : "Chord"}>
          <Field testID="chord-input" value={chordText} set={chordText.set} placeholder="Am7" width={72} onSubmit={setChord} />
          <Tool testID="chord-set" label="Set" tooltip="Set the chord symbol here (empty removes it)" disabled={off() || !st()?.chord} onPress={setChord} />
        </Group>
        <Group label="Key">
          <Field testID="key-input" value={keyText} set={keyText.set} placeholder="G major" width={96} onSubmit={() => edit({ op: "key", text: keyText() })} />
          <Tool testID="key-set" label="Set" tooltip="Change the key signature, keeping the notes" disabled={off()} onPress={() => edit({ op: "key", text: keyText() })} />
          <Tool testID="key-move" label="Move to key" tooltip="Transpose the notes into the key" disabled={off()} onPress={() => edit({ op: "key", text: keyText(), transpose: true })} />
        </Group>
        <Group label="Transpose">
          <Tool testID="transpose-down" label="−1" tooltip="The whole score down a semitone" disabled={off()} onPress={() => edit({ op: "transpose", by: -1 })} />
          <Tool testID="transpose-up" label="+1" tooltip="The whole score up a semitone" disabled={off()} onPress={() => edit({ op: "transpose", by: 1 })} />
        </Group>
        <Group label={`Beats ${summary()?.meter ?? 4}`}>
          <Tool testID="meter-down" label="−" tooltip="One beat fewer a measure" disabled={off() || (summary()?.meter ?? 4) <= 1} onPress={() => edit({ op: "meter", beats: (summary()?.meter ?? 4) - 1 })} />
          <Tool testID="meter-up" label="+" tooltip="One beat more a measure" disabled={off() || (summary()?.meter ?? 4) >= 12} onPress={() => edit({ op: "meter", beats: (summary()?.meter ?? 4) + 1 })} />
        </Group>
        <Group label="Tempo">
          <Field testID="tempo-input" value={tempoText} set={tempoText.set} placeholder="100" width={56} onSubmit={() => edit({ op: "tempo", bpm: Number(tempoText()) })} />
          <Tool testID="tempo-set" label="Set" disabled={off()} onPress={() => edit({ op: "tempo", bpm: Number(tempoText()) })} />
        </Group>
        <Group label={measure() !== undefined ? `Bar ${measure()! + 1}` : "Bar"}>
          <Tool testID="bar-insert" label="Insert" tooltip="An empty measure before this one" disabled={off() || measure() === undefined} onPress={() => edit({ op: "insert_measure", measure: measure() })} />
          <Tool testID="bar-delete" label="Delete" tooltip="Delete this measure" disabled={off() || measure() === undefined} onPress={() => edit({ op: "delete_measure", measure: measure() })} />
          <Tool testID="bar-select" label="Select" tooltip="Select this measure's notes" disabled={off() || measure() === undefined} onPress={() => edit({ op: "select_measure", measure: measure() })} />
        </Group>
        <Group label="Barlines">
          <Tool testID="barlines-earlier" label="◀ beat" tooltip="Everything a beat earlier against the barlines (a misplaced downbeat)" disabled={off()} onPress={() => edit({ op: "offset", by: -4 })} />
          <Tool testID="barlines-later" label="beat ▶" tooltip="Everything a beat later against the barlines" disabled={off()} onPress={() => edit({ op: "offset", by: 4 })} />
        </Group>
      </View>
      <Inspector />
    </View>
  );
}
