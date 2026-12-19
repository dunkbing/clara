"""Synthesize a short two-hand test piece (with known notes) to WAV + JSON.

Usage: python -I tools/make_test_audio.py testdata/simple
"""
import json, sys
import numpy as np
from scipy.io import wavfile

SR = 44100
BPM = 100
beat = 60.0 / BPM
# (start_beat, length_beats, midi)
rh = [(0,1,64),(1,1,62),(2,1,60),(3,1,62),(4,1,64),(5,1,64),(6,2,64),
      (8,1,62),(9,1,62),(10,2,62),(12,1,64),(13,1,67),(14,2,67),
      (16,0.5,64),(16.5,0.5,62),(17,0.5,60),(17.5,0.5,62),(18,1,64),(19,1,64),
      (20,1,64),(21,1,64),(22,1,62),(23,1,62),(24,1,64),(25,1,62),(26,2,60)]
lh = []
for bar, chord in enumerate([(48,55,52),(43,50,55),(48,52,55),(48,55,52),(48,52,55),(43,50,53),(48,52,55)]):
    lh.append((bar*4, 2, chord[0])); lh.append((bar*4, 2, chord[1])); lh.append((bar*4, 2, chord[2]))
    lh.append((bar*4+2, 2, chord[0])); lh.append((bar*4+2, 2, chord[1])); lh.append((bar*4+2, 2, chord[2]))
notes = sorted(rh + lh)
lead = 0.5
total = lead + 30 * beat
y = np.zeros(int(total * SR) + SR)
for (sb, lb, m) in notes:
    f0 = 440.0 * 2 ** ((m - 69) / 12)
    t0 = lead + sb * beat
    dur = lb * beat * 0.95
    n = int((dur + 0.3) * SR)
    t = np.arange(n) / SR
    env = np.exp(-t * (1.5 + f0 / 600)) * np.minimum(1, t / 0.004)
    rel = np.clip(1 - (t - dur) / 0.3, 0, 1)
    sig = sum((1 / k ** 1.3) * np.sin(2 * np.pi * f0 * k * np.sqrt(1 + 0.0004 * k * k) * t) * np.exp(-t * k * 0.8) for k in range(1, 9))
    i0 = int(t0 * SR)
    y[i0:i0 + n] += 0.12 * sig * env * rel * (1.0 if m >= 60 else 0.8)
y = y / np.max(np.abs(y)) * 0.8
wavfile.write(sys.argv[1] + ".wav", SR, (y * 32767).astype(np.int16))
json.dump([{"start": lead + sb * beat, "end": lead + (sb + lb) * beat, "pitch": m} for sb, lb, m in notes],
          open(sys.argv[1] + ".truth.json", "w"))
print("notes", len(notes), "seconds", round(total, 2))
