// State the sheet, the toolbar and the editor share, and playback.
import { signal } from "nsh";
import { Scribe } from "clara-native";

import type { Summary } from "./sheet";

export const summary = signal<Summary | null>(null);
export const busy = signal(false);
export const error = signal("");
export const notice = signal("");
export const playing = signal(false);
export const position = signal(0);

let poll: ReturnType<typeof setInterval> | undefined;

export async function play(from = position()) {
  const total = summary()?.seconds ?? 0;
  if (from >= total - 0.05) from = 0;
  try {
    await Scribe.play(from);
  } catch (e) {
    error.set(e instanceof Error ? e.message : String(e));
    return;
  }
  playing.set(true);
  clearInterval(poll);
  poll = setInterval(() => {
    position.set(Scribe.position());
    if (!Scribe.playing()) {
      clearInterval(poll);
      playing.set(false);
    }
  }, 40);
}

export async function stop() {
  clearInterval(poll);
  Scribe.stop();
  playing.set(false);
}

