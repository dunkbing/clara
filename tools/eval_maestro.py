"""Score Clara on MAESTRO excerpts (see tools/maestro_fetch.py).

    .venv/bin/python tools/eval_maestro.py [--model piano|general] DATADIR NAME:KEY:METER ...

KEY is the piece's key as a number of fifths with m for minor (-3 = E-flat
major, -3m = C minor), METER its beats per measure in quarter-note beats as
the app counts them, | between equivalent readings (4 for 4/4 and 12/8;
4|2 for 2/4; 3|2 for 6/8).
Runs the release CLI on DATADIR/NAME.wav, writes into DATADIR/out/NAME, and
prints note-level precision, recall and F1 (mir_eval, onsets within 50 ms,
pitch exact; with offsets as a second figure) for the model's raw notes and
the cleaned notes the score is built from, and the detected key, meter and
tempo against the expected ones.
"""

import json
import os
import subprocess
import sys
import time

import mir_eval
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLI = os.path.join(ROOT, "target", "release", "clara")
KEYS = ["C", "G", "D", "A", "E", "B", "F#", "C#", "Ab", "Eb", "Bb", "F"]


def key_name(fifths, minor):
    i = fifths % 12
    if minor:
        return ["A", "E", "B", "F#", "C#", "G#", "D#", "A#", "F", "C", "G", "D"][i] + "m"
    return KEYS[i]


def arrays(notes):
    iv = np.array([[n["start"], max(n["end"], n["start"] + 0.01)] for n in notes]).reshape(-1, 2)
    hz = np.array([440.0 * 2 ** ((n["pitch"] - 69) / 12) for n in notes])
    return iv, hz


def prf(ref, est, offsets=False):
    ri, rp = arrays(ref)
    ei, ep = arrays(est)
    p, r, f, _ = mir_eval.transcription.precision_recall_f1_overlap(
        ri, rp, ei, ep, onset_tolerance=0.05, offset_ratio=0.2 if offsets else None
    )
    return p, r, f


def main():
    args = sys.argv[1:]
    model = "piano"
    if "--model" in args:
        i = args.index("--model")
        model = args[i + 1]
        del args[i : i + 2]
    data = args[0]
    print(f"model: {model}")
    rows = []
    for spec in args[1:]:
        name, key, meter = spec.split(":")
        minor = key.endswith("m")
        fifths = int(key.rstrip("m"))
        out = os.path.join(data, "out", model, name)
        t0 = time.time()
        subprocess.run([CLI, os.path.join(data, name + ".wav"), out, "--model", model], check=True, capture_output=True)
        secs = time.time() - t0
        truth = json.load(open(os.path.join(data, name + ".truth.json")))
        ref = truth["notes"]
        raw = json.load(open(os.path.join(out, "notes.json")))
        cleaned = json.load(open(os.path.join(out, "cleaned.json")))
        score = json.load(open(os.path.join(out, "score.json")))
        rows.append(
            dict(
                name=name,
                title=truth["title"],
                ref=len(ref),
                raw=prf(ref, raw),
                raw_off=prf(ref, raw, True),
                clean=prf(ref, cleaned),
                key_ok=(score["key_fifths"], score["minor"]) == (fifths, minor),
                key=key_name(score["key_fifths"], score["minor"]),
                want_key=key_name(fifths, minor),
                meter=score["beats_per_measure"],
                want_meter=[int(m) for m in meter.split('|')],
                tempo=round(score["tempo_bpm"]),
                bars=len(score["measures"]),
                secs=secs,
            )
        )
    print(f"{'piece':16} {'notes':>5}  {'raw P/R/F1':>17}  {'+offset F1':>10}  {'cleaned P/R/F1':>17}  {'key':>9}  {'meter':>5}  tempo  bars   time")
    for r in rows:
        f3 = lambda t: f"{t[0]:.2f}/{t[1]:.2f}/{t[2]:.2f}"
        key = f"{r['key']}{'' if r['key_ok'] else ' ✗' + r['want_key']}"
        meter = f"{r['meter']}{'' if r['meter'] in r['want_meter'] else ' ✗'}"
        print(
            f"{r['name']:16} {r['ref']:5}  {f3(r['raw']):>17}  {r['raw_off'][2]:10.2f}  {f3(r['clean']):>17}  {key:>9}  {meter:>5}  {r['tempo']:5}  {r['bars']:4}  {r['secs']:4.1f}s"
        )
    mean = lambda k, i: np.mean([r[k][i] for r in rows])
    print(
        f"{'mean':16} {'':5}  {mean('raw',0):.2f}/{mean('raw',1):.2f}/{mean('raw',2):.2f}  {mean('raw_off',2):10.2f}  "
        f"{mean('clean',0):.2f}/{mean('clean',1):.2f}/{mean('clean',2):.2f}  "
        f"keys {sum(r['key_ok'] for r in rows)}/{len(rows)}  meters {sum(r['meter'] in r['want_meter'] for r in rows)}/{len(rows)}"
    )


if __name__ == "__main__":
    main()
