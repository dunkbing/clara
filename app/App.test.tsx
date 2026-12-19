// `nsh test` runs this headless with the Rust crate built in: a real
// transcription of a short synthesized two-hand piece (../testdata), from a
// file dropped on the window to the engraved sheet.
import { expect, open, test } from "nsh/test";

const DESKTOP = { platform: "linux", width: 1180, height: 860 } as const;
const FIXTURE = "file://" + new URL("../testdata/simple.wav", import.meta.url).pathname;

test("shows the empty state", async () => {
  const app = await open("./App.tsx", DESKTOP);
  expect(app.texts()).toContain("Turn a recording into piano sheet music");
  expect(app.shows("id:model-piano")).toBe(true);
  expect(app.shows("id:open")).toBe(true);
});

test("transcribes a dropped file into a score", async () => {
  const app = await open("./App.tsx", DESKTOP);
  await app.dropFiles("text:Turn a recording into piano sheet music", [FIXTURE]);
  await app.waitFor("id:summary", { timeout: 120000 });
  const summary = app.texts().find((t) => t.includes(" bars · ")) ?? "";
  expect(summary).toContain("C major · 4/4 · ♩ 100");
  expect(app.shows("id:paper")).toBe(true);
  expect(app.shows("id:play")).toBe(true);

  // Re-notating in 3/4 updates the summary.
  await app.press("text:3/4");
  await app.waitUntil(() => app.texts().some((t) => t.includes(" · 3/4 · ")), { timeout: 20000 });
  await app.press("text:Auto");
  await app.waitUntil(() => app.texts().some((t) => t.includes(" · 4/4 · ")), { timeout: 20000 });

  await app.screenshot("e2e-sheet.png").catch(() => {});

  // The accompaniment: chords recognized from the notes, for both hands.
  await app.press("id:arrange-pop");
  await app.waitUntil(() => app.texts().some((t) => t.includes(" chords from ")), { timeout: 20000 });
  expect(app.texts().find((t) => t.includes(" chords from "))).toContain("C major · 4/4 · ♩ 100 · 7 bars · 5 chords from");
  await app.screenshot("e2e-accompaniment.png").catch(() => {});

  // The piano cover: the melody (heard again by Basic Pitch) over the chords.
  await app.press("id:arrange-cover");
  await app.waitUntil(() => app.texts().some((t) => t.includes(" melody and ")) && !app.shows("id:stage"), { timeout: 60000 });
  expect(app.texts().find((t) => t.includes(" melody and "))).toContain("C major · 4/4 · ♩ 100 · 7 bars · melody and 5 chords from");
  await app.screenshot("e2e-cover.png").catch(() => {});
  await app.press("id:arrange-notes");
  await app.waitUntil(() => app.texts().some((t) => t.includes(" bars · ") && !t.includes(" chords from ")), { timeout: 20000 });

  // Hearing it again with the general model (Basic Pitch) finds its overtone
  // ghosts too: more notes heard, the same key and meter.
  const notesHeard = () => Number(/(\d+) notes heard/.exec(app.texts().find((t) => t.includes("notes heard")) ?? "")?.[1] ?? 0);
  const pianoNotes = notesHeard();
  await app.press("id:model-general");
  await app.waitUntil(() => notesHeard() > 0 && notesHeard() !== pianoNotes && !app.shows("id:stage"), { timeout: 60000 });
  expect(app.texts().find((t) => t.includes("notes heard"))).toContain("C major · 4/4 · ♩ 100");
  await app.press("id:model-piano");
  await app.waitUntil(() => notesHeard() === pianoNotes && !app.shows("id:stage"), { timeout: 60000 });
}, 180000);

// Dropped rather than picked: a test's fake picker answers headless runs
// only, and `nsh test --target linux` would wait on the real dialog.
test("a file that is not audio shows an error", async () => {
  const app = await open("./App.tsx", DESKTOP);
  const notAudio = "file://" + new URL("./App.test.tsx", import.meta.url).pathname;
  await app.dropFiles("text:Turn a recording into piano sheet music", [notAudio]);
  await app.waitFor("id:error", { timeout: 20000 });
  expect(app.texts().some((t) => t.startsWith("could not read the audio"))).toBe(true);
});
