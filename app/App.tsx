// Clara: put in an audio or video file, get playable piano sheet music.
// Everything (decoding, transcription, notation, playback) runs on this
// device in Rust (`ext/clara-native`, `../core`); this file is the UI.
import { Canvas, computed, effect, ErrorBoundary, mount, platform, Scroll, signal, Text, View, type PressEvent, type ScrollRef } from "nsh";
import { Window } from "nsh/desktop";
import { Scribe } from "clara-native";

import { clock, drawCursor, drawEditing, drawSheet, keyName, prepare, stopAt, stopNear, type Prepared, type Summary } from "./src/sheet";
import { EditorPanel, editing, editState, pressSheet, ghost, hover } from "./src/editor";
import { busy, error, notice, play, playing, position, stop, summary } from "./src/state";

const INK = "#1b1b1f";
const ACCENT = "#c2410c";
const EDIT_COLOR = "#2563eb";

const stage = signal("");
const progress = signal(0);
const areaWidth = signal(0);
const dragOver = signal(false);

let scroll: ScrollRef | undefined;

function staffSpace(width: number) {
  return width < 520 ? 5.2 : width < 800 ? 6.2 : 7;
}

function sheetWidth(width: number) {
  return Math.max(320, Math.min(width - 24, 1100));
}

// Engrave again whenever the score or the room for it changes.
/** The engraved sheet, laid out again when the score or the window's width changes. */
const engraved = computed<{ prepared: Prepared | null; error: string }>(() => {
  const s = summary();
  const w = areaWidth();
  if (!s || w <= 0) return { prepared: null, error: "" };
  const width = sheetWidth(w);
  try {
    return { prepared: prepare(JSON.parse(Scribe.sheet(width, staffSpace(width)))), error: "" };
  } catch (e) {
    return { prepared: null, error: String(e) };
  }
});
const sheet = () => engraved().prepared;
/** A failed job's message, or else a failed engraving's. */
const failure = () => error() || engraved().error;

/** Run a transcription job, showing its progress. */
async function job(run: () => Promise<string>) {
  if (busy()) return;
  await stop();
  error.set("");
  notice.set("");
  stage.set("");
  progress.set(0);
  busy.set(true);
  const timer = setInterval(() => {
    progress.set(Scribe.progress());
    stage.set(Scribe.stage());
  }, 100);
  try {
    const json = await run();
    if (json) {
      position.set(0);
      summary.set(JSON.parse(json));
      scroll?.scrollTo({ y: 0, animated: false });
    }
  } catch (e) {
    error.set(e instanceof Error ? e.message : String(e));
  } finally {
    clearInterval(timer);
    busy.set(false);
  }
}

const openFile = () => job(() => Scribe.open());

async function onDrop(e: { uris: string[]; files: { file: File | null; name: string; status: string }[] }) {
  dragOver.set(false);
  const local = e.uris.find((u) => u.startsWith("file:"));
  if (local) return job(() => Scribe.transcribePath(local));
  const dropped = e.files.find((f) => f.file && f.status === "read");
  if (dropped?.file) {
    const bytes = new Uint8Array(await dropped.file.arrayBuffer());
    return job(() => Scribe.transcribeBytes(dropped.name, bytes));
  }
}

async function rescore(tempo: number, meter: number) {
  await stop();
  try {
    summary.set(JSON.parse(await Scribe.rescore(tempo, meter)));
    position.set(0);
  } catch (e) {
    error.set(String(e));
  }
}

type Arrangement = "notes" | "cover" | "block" | "pop" | "ballad";
type Model = "piano" | "general";

/** The model new files are heard with (and the open one was). */
const model = signal<Model>(Scribe.model() as Model);

/** Choose the model; with a file open, hear it again with that model. */
async function listenWith(m: Model) {
  if (busy() || model() === m) return;
  model.set(m);
  if (summary()) await job(() => Scribe.listenWith(m));
  else await Scribe.listenWith(m);
}

/** Switch the sheet between the transcription, a cover and a chord accompaniment. */
async function arrange(style: Arrangement) {
  if (busy() || summary()?.arrangement === style) return;
  // A cover may listen again for the melody: show its progress.
  if (style === "cover" && summary()) return job(() => Scribe.arrange(style));
  await stop();
  busy.set(true);
  try {
    const json = await Scribe.arrange(style);
    if (json) {
      summary.set(JSON.parse(json));
      position.set(0);
    }
  } catch (e) {
    error.set(String(e));
  } finally {
    busy.set(false);
  }
}

async function save(kind: "musicxml" | "midi" | "svg") {
  try {
    notice.set(`Saved ${await Scribe.export(kind)}`);
  } catch (e) {
    error.set(String(e));
  }
}

// Keep the playing line in view.
let lastSystem = -1;
effect(() => {
  const p = sheet();
  if (!p || !playing()) return;
  const i = stopAt(p.sheet.cursor, position());
  const system = i >= 0 ? p.sheet.cursor[i].system : 0;
  if (system !== lastSystem) {
    lastSystem = system;
    const box = p.sheet.systems[system];
    if (box) scroll?.scrollTo({ y: Math.max(0, box.y - 24), animated: true });
  }
});

function Pill(props: { label: string; onPress: () => void; primary?: boolean; disabled?: boolean; selected?: boolean; testID?: string }) {
  return (
    <View
      role="button"
      testID={props.testID}
      accessibilityState={{ disabled: !!props.disabled, selected: !!props.selected }}
      class={`h-9 flex-row items-center rounded-full px-4 ${props.disabled ? "opacity-40" : "active:opacity-75"} ${
        props.primary ? "bg-primary" : props.selected ? "border border-primary bg-primary/10" : "border border-border"
      }`}
      onPress={() => !props.disabled && props.onPress()}
    >
      <Text class={`text-sm font-medium ${props.primary ? "text-primary-foreground" : "text-foreground"}`}>{props.label}</Text>
    </View>
  );
}

function Toolbar() {
  const s = () => summary();
  return (
    <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-4 py-3">
      <Text class="mr-2 text-lg font-bold text-foreground">Clara</Text>
      <Pill testID="open" label={!busy() ? "Open audio or video" : stage() ? "Working…" : "Choosing a file…"} primary disabled={busy()} onPress={openFile} />
      <Text class="ml-2 text-sm text-muted-foreground">Listen for</Text>
      <Pill testID="model-piano" label="Piano" selected={model() === "piano"} disabled={busy()} onPress={() => listenWith("piano")} />
      <Pill testID="model-general" label="Any instrument" selected={model() === "general"} disabled={busy()} onPress={() => listenWith("general")} />
      <If when={s()}>
        {(sum) => (
          <>
            <Pill testID="play" label={playing() ? "Stop" : position() > 0.05 ? "Resume" : "Play"} disabled={busy()} onPress={() => (playing() ? stop() : play())} />
            <Pill label="⏮" disabled={busy()} onPress={() => { position.set(0); if (playing()) play(0); }} />
            <Text class="ml-2 text-sm text-muted-foreground">Tempo {sum().tempo}</Text>
            <Pill label="½×" disabled={busy()} onPress={() => rescore(sum().tempo / 2, sum().meter)} />
            <Pill label="2×" disabled={busy()} onPress={() => rescore(sum().tempo * 2, sum().meter)} />
            <Pill label="3/4" selected={sum().meter === 3} disabled={busy()} onPress={() => rescore(sum().tempo, 3)} />
            <Pill label="4/4" selected={sum().meter === 4} disabled={busy()} onPress={() => rescore(sum().tempo, 4)} />
            <Pill label="Auto" disabled={busy()} onPress={() => rescore(0, 0)} />
            <Text class="ml-2 text-sm text-muted-foreground">Save</Text>
            <Pill label="MusicXML" disabled={busy()} onPress={() => save("musicxml")} />
            <Pill label="MIDI" disabled={busy()} onPress={() => save("midi")} />
            <Pill label="SVG" disabled={busy()} onPress={() => save("svg")} />
            <Pill testID="edit" label={editing() ? "Done editing" : "Edit score"} selected={editing()} disabled={busy()} onPress={() => editing.set(!editing())} />
          </>
        )}
      </If>
    </View>
  );
}

/** The transcription, a piano cover (melody over chords), or an accompaniment for both hands from the chords. */
function ArrangementBar() {
  const current = () => summary()?.arrangement ?? "notes";
  const option = (style: Arrangement, label: string) => (
    <Pill testID={`arrange-${style}`} label={label} selected={current() === style} disabled={busy()} onPress={() => arrange(style)} />
  );
  return (
    <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-4 py-2">
      <Text class="text-sm text-muted-foreground">Sheet</Text>
      {option("notes", "Notes as played")}
      {option("cover", "Piano cover")}
      <Text class="ml-3 text-sm text-muted-foreground">Accompaniment</Text>
      {option("block", "Block chords")}
      {option("pop", "Pop")}
      {option("ballad", "Ballad")}
    </View>
  );
}

function StatusLine() {
  return (
    <View class="min-h-9 justify-center px-4 py-2">
      <If when={busy() && stage()}>
        <View class="gap-1.5">
          <Text testID="stage" class="text-sm text-foreground">{`${stage()}… ${Math.round(progress() * 100)}%`}</Text>
          <View class="h-1.5 overflow-hidden rounded-full bg-muted">
            <View class="h-full bg-primary" style={{ width: `${Math.round(progress() * 100)}%` }} />
          </View>
        </View>
      </If>
      <If when={!busy() && failure()}>
        <Text testID="error" class="text-sm text-destructive">{failure()}</Text>
      </If>
      <If when={!busy() && !failure() ? summary() : null}>
        {(s) => (
          <Text testID="summary" class="text-sm text-muted-foreground">
            {`${keyName(s().keyFifths, s().minor)} · ${s().meter}/4 · ♩ ${s().tempo} · ${s().measures} bars · ${s().arrangement === "notes" ? "" : `${s().arrangement === "cover" ? "melody and " : ""}${s().chords} chords from `}${s().notes} notes heard${s().edited ? " · edited" : ""} · ${clock(position())} / ${clock(s().seconds)}`}
          </Text>
        )}
      </If>
      <If when={!busy() && notice()}>
        <Text class="text-xs text-muted-foreground">{notice()}</Text>
      </If>
    </View>
  );
}

function EmptyState() {
  return (
    <View class="flex-1 items-center justify-center p-8">
      <View
        class={`w-full max-w-xl items-center gap-3 rounded-2xl border-2 border-dashed p-10 ${dragOver() ? "border-primary bg-primary/5" : "border-border"}`}
      >
        <Text class="text-center text-2xl font-bold text-foreground">Turn a recording into piano sheet music</Text>
        <Text class="text-center text-base text-muted-foreground">
          {platform.os === "ios" || platform.os === "android"
            ? "Pick an audio or video file of a piano. For songs and other instruments, listen for any instrument."
            : "Drop an audio or video file of a piano here, or open one. For songs and other instruments, listen for any instrument."}
        </Text>
        <Pill label="Open audio or video" primary disabled={busy()} onPress={openFile} />
        <Text class="text-center text-xs text-muted-foreground">MP3 · M4A · WAV · FLAC · OGG · MP4 · MOV · MKV · WebM — transcribed on this device, offline.</Text>
      </View>
    </View>
  );
}

function SheetView() {
  return (
    <Scroll ref={(r: ScrollRef) => (scroll = r)} style={{ flex: 1 }}>
      <If when={sheet()}>
        {(p) => (
          <View style={{ alignItems: "center", paddingVertical: 12 }}>
            <View
              testID="paper"
              style={{ width: p().sheet.width, height: p().sheet.height, backgroundColor: "#ffffff", borderRadius: 6 }}
              class="shadow-md"
            >
              <Canvas style={{ position: "absolute", left: 0, top: 0, width: p().sheet.width, height: p().sheet.height }} draw={(cx) => drawSheet(cx, p(), INK)} />
              <Canvas
                testID="cursor"
                style={{ position: "absolute", left: 0, top: 0, width: p().sheet.width, height: p().sheet.height }}
                draw={(cx) => {
                  const i = stopAt(p().sheet.cursor, position());
                  if (playing() || position() > 0) drawCursor(cx, p(), p().sheet.cursor[i], ACCENT);
                  const st = editState();
                  if (editing() && st) drawEditing(cx, p(), st.selection, st.selection.length ? null : st.caret, ghost(p()), EDIT_COLOR);
                }}
                onPress={(e: PressEvent) => {
                  const hit = stopNear(p(), e.position.x, e.position.y);
                  if (editing()) {
                    pressSheet(p(), e);
                    if (hit && !playing()) position.set(hit.time);
                    return;
                  }
                  if (!hit) return;
                  position.set(hit.time);
                  if (playing()) play(hit.time);
                }}
                onMouseMove={(e) => hover.set(editing() ? e.position : null)}
                onMouseLeave={() => hover.set(null)}
              />
            </View>
          </View>
        )}
      </If>
    </Scroll>
  );
}

function App() {
  return (
    <View
      testID="app"
      class="bg-background"
      style={{ flex: 1, paddingTop: "env(safe-area-inset-top)", paddingBottom: "env(safe-area-inset-bottom)" }}
      onLayout={(e) => areaWidth.set(e.bounds.size.width)}
      onFileDragEnter={() => dragOver.set(true)}
      onFileDragLeave={() => dragOver.set(false)}
      onFileDrop={onDrop}
    >
      <Toolbar />
      <If when={summary()}>
        <ArrangementBar />
      </If>
      <If when={summary() && editing()}>
        <EditorPanel busy={busy} />
      </If>
      <StatusLine />
      <If when={summary()} else={<EmptyState />}>
        <SheetView />
      </If>
    </View>
  );
}

mount(() => (
  <Window id="main" title="Clara" defaultSize={{ width: 1180, height: 860 }} minSize={{ width: 360, height: 560 }}>
    <ErrorBoundary
      fallback={(err, reset) => (
        <View role="button" class="flex-1 items-center justify-center p-8" onPress={reset}>
          <Text class="text-center text-base text-foreground">{`Something went wrong: ${String(err)}. Tap to try again.`}</Text>
        </View>
      )}
    >
      <App />
    </ErrorBoundary>
  </Window>
));
