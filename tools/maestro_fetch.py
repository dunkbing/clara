"""Fetch excerpts of MAESTRO v3 performances for evaluation, without
downloading the 101 GB archive: the zip is read over HTTP range requests and
only the start of each recording is inflated.

    .venv/bin/python tools/maestro_fetch.py OUTDIR SECONDS INDEX[:NAME] ...

For each INDEX (a row of maestro-v3.0.0.json) writes NAME.wav (mono 22.05 kHz,
the first SECONDS) and NAME.truth.json (the performance's notes in that
window, from the aligned MIDI: [{start, end, pitch, velocity}]).

MAESTRO is CC BY-NC-SA 4.0 (Google / International Piano-e-Competition):
use the excerpts for local evaluation only; do not commit or ship them.
"""

import io
import json
import os
import sys
import urllib.request
import wave
import zipfile

import numpy as np
import pretty_midi
import scipy.signal

BASE = "https://storage.googleapis.com/magentadata/datasets/maestro/v3.0.0/"
AUDIO_ZIP = BASE + "maestro-v3.0.0.zip"
MIDI_ZIP = BASE + "maestro-v3.0.0-midi.zip"


class HttpFile(io.RawIOBase):
    """A seekable, read-only file over HTTP range requests, read in blocks."""

    BLOCK = 1 << 20

    def __init__(self, url):
        self.url = url
        req = urllib.request.Request(url, method="HEAD")
        with urllib.request.urlopen(req) as r:
            self.size = int(r.headers["Content-Length"])
        self.pos = 0
        self.cache = {}
        self.fetched = 0

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, offset, whence=0):
        self.pos = {0: offset, 1: self.pos + offset, 2: self.size + offset}[whence]
        return self.pos

    def _block(self, i):
        if i not in self.cache:
            start = i * self.BLOCK
            end = min(self.size, start + self.BLOCK) - 1
            req = urllib.request.Request(self.url, headers={"Range": f"bytes={start}-{end}"})
            with urllib.request.urlopen(req) as r:
                self.cache[i] = r.read()
            self.fetched += len(self.cache[i])
            if len(self.cache) > 64:
                self.cache.pop(next(iter(self.cache)))
        return self.cache[i]

    def readinto(self, b):
        n = min(len(b), self.size - self.pos)
        if n <= 0:
            return 0
        out = bytearray()
        while len(out) < n:
            i, off = divmod(self.pos + len(out), self.BLOCK)
            out += self._block(i)[off : off + n - len(out)]
        b[:n] = out
        self.pos += n
        return n


def excerpt_wav(member_stream, seconds):
    """Reads the first `seconds` of a WAV stream: mono float at 22.05 kHz."""
    with wave.open(member_stream) as w:
        sr, ch, width = w.getframerate(), w.getnchannels(), w.getsampwidth()
        frames = w.readframes(int(sr * seconds))
    assert width == 2, width
    x = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
    x = x.reshape(-1, ch).mean(axis=1)
    from math import gcd

    g = gcd(22050, sr)
    return scipy.signal.resample_poly(x, 22050 // g, sr // g).astype(np.float32)


def write_wav(path, x, sr=22050):
    pcm = (np.clip(x, -1, 1) * 32767).astype("<i2")
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(sr)
        w.writeframes(pcm.tobytes())


def main():
    out, seconds = sys.argv[1], float(sys.argv[2])
    picks = [a.split(":") if ":" in a else (a, a) for a in sys.argv[3:]]
    os.makedirs(out, exist_ok=True)
    meta_path = os.path.join(out, "maestro-v3.0.0.json")
    if not os.path.exists(meta_path):
        urllib.request.urlretrieve(BASE + "maestro-v3.0.0.json", meta_path)
    meta = json.load(open(meta_path))
    audio = zipfile.ZipFile(HttpFile(AUDIO_ZIP))
    midi = zipfile.ZipFile(HttpFile(MIDI_ZIP))
    for index, name in picks:
        title = f"{meta['canonical_composer'][index]}: {meta['canonical_title'][index]}"
        print(f"{name}: {title}", flush=True)
        with audio.open("maestro-v3.0.0/" + meta["audio_filename"][index]) as f:
            x = excerpt_wav(io.BufferedReader(f, 1 << 20), seconds)
        write_wav(os.path.join(out, name + ".wav"), x)
        pm = pretty_midi.PrettyMIDI(io.BytesIO(midi.read("maestro-v3.0.0/" + meta["midi_filename"][index])))
        notes = [
            {"start": n.start, "end": min(n.end, seconds), "pitch": n.pitch, "velocity": n.velocity}
            for inst in pm.instruments
            for n in inst.notes
            if n.start < seconds - 0.05
        ]
        notes.sort(key=lambda n: (n["start"], n["pitch"]))
        json.dump({"title": title, "notes": notes}, open(os.path.join(out, name + ".truth.json"), "w"))
        print(f"  {len(x) / 22050:.0f} s, {len(notes)} notes", flush=True)
    print(f"fetched {audio.fp.fetched >> 20} MB of the audio archive")


if __name__ == "__main__":
    main()
