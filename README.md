# Clara

Put in an audio or video file, get **playable piano sheet music**, fully
offline, on the device. It's a native [NSH](https://nsh.dev) app (TSX UI over Rust,
no WebView) for macOS, Windows, Linux, iOS and Android.

Three kinds of sheet:

- **Notes as played**: the transcription, notated for two hands, with chord symbols.
- **Piano cover**: for songs. The melody is picked out of the whole mix
  (`core/src/melody.rs`) and put in the right hand, harmonized with chord tones
  on its strong beats. Where the singer rests, the track's own figures (its top
  line, kept to chord and key tones) fill in, or else the chord and an eighth-note
  arpeggio. The left hand plays the song's bass rhythm with clean chord tones when
  the transcription shows a steady one, else a broken chord in eighths. Breaks of
  up to four bars (drum fills, risers) keep the chord going. The cover follows the
  recording's dynamics: its quietest passages get a held bass and fifth under a
  sparer melody, its loudest the bass in octaves with chords on the other beats
  under the melody in octaves, filled with chord tones (and they are played softer
  and louder). The melody always comes from Basic Pitch, which hears voices; with
  the piano model selected, the chords and bass rhythm come from both transcriptions.
- **Accompaniment**: the chords are recognized from what was played, and a new
  two-hand accompaniment without the melody is written from them, with chord
  symbols: *Block chords*, *Pop* (oom-pah bass, a waltz in 3/4) or *Ballad*
  (a broken-chord left hand under sustained chords).

**Edit score** opens the score editor for when the transcription got
something wrong, or you'd arrange it differently:

- Click a note to select it (Shift-click or Cmd/Ctrl-click for more, *Select*
  for a whole measure). Change its pitch (↑ ↓ semitones, Cmd/Ctrl+↑ ↓
  octaves, Alt+↑ ↓ steps of the key's scale, J for the other spelling),
  length (keys 3–7 for sixteenth to whole, `.` to dot), place (Shift+← →
  by a sixteenth), hand (Cmd/Ctrl+Shift+↑ ↓) or loudness (+ −), or delete it.
  Selected and changed notes are heard as you go.
- Add notes by clicking a staff with *Add notes* on (N), with a ghost
  note showing where a click goes, or by double-clicking. You can also type
  them, as in MuseScore: click to place the caret, then A–G writes the note
  nearest the last one (with the key's sharps or flats) at the current
  length and moves on; Shift+A–G adds the note above to the chord, 0 writes
  a rest. ← → walk the chords, Cmd/Ctrl+← → the measures, Space plays and stops.
- Copy, cut and paste (Cmd/Ctrl+C/X/V), undo and redo (Cmd/Ctrl+Z,
  Cmd/Ctrl+Shift+Z) for every change, including writing the score again at
  another tempo or meter.
- Chord symbols (type `Am7`, `F#m`, `Bb/D`; an empty field removes one). In
  a block, pop or ballad accompaniment the accompaniment under a changed chord
  is written again. Also the key (keep the notes, or move them to the new
  key), transposition, beats per measure, tempo, inserting and deleting
  measures, and moving everything a beat against the barlines when the
  downbeat was put in the wrong place.
- Edits work as in notation editors: a note put down where others sound
  replaces them, and lengthening a note takes the place of what followed it.
  Each arrangement keeps its edits while you look at another. Playback and
  exports are of the edited score.

```
file ─► decode ─► transcribe ─────► notate ─► engrave ─► Canvas (Path2D)
        Symphonia  Piano: Kong et al.  beats,    systems,     ├─► MusicXML / MIDI / SVG
                   on ONNX Runtime     meter,    beams, ties  └─► synth ─► cpal playback
                   Any instrument:     key, hands             (cursor follows the sheet)
                   Basic Pitch on tract
```

Two transcription models, chosen in the toolbar ("Listen for"):

- **Piano** (default): Kong et al.'s high-resolution piano transcription model
  (ByteDance research; weights CC BY 4.0), trained on MAESTRO. Note F1 0.98 on held-out MAESTRO
  performances. 40 MB, about 7 s per minute of audio on 4 desktop cores.
- **Any instrument**: Spotify's Basic Pitch, a small general-purpose model for
  songs, guitar, voice and so on. Note F1 0.71 on the same piano recordings, but
  3x faster and not limited to piano sounds.

## Layout

| Path | What |
|---|---|
| `core/` | `clara-core`, the whole pipeline in Rust, with no NSH dependency |
| `core/src/audio.rs` | Decodes MP3, AAC/M4A, WAV, FLAC, OGG/Vorbis, ALAC, AIFF, CAF and the audio of MP4/MOV/MKV/WebM files (Symphonia), plus a windowed-sinc resampler |
| `core/src/piano.rs` | Kong et al.'s piano transcription: a torchlibrosa-exact log-mel front end, 10 s segments with 1 s margins, the note model on ONNX Runtime (`ort`, feature `onnxruntime`, on by default) or on tract without it, and the regression post-processor (onset/offset peaks at sub-frame precision, velocities). The 40 MB f16 model is compiled in. |
| `core/src/transcribe.rs` | Port of Spotify's Basic Pitch (model + polyphonic note decoder) on `tract-onnx`. The 230 KB model is compiled in. |
| `core/src/score.rs` | Overtone clean-up, DP beat tracking, tempo octave choice, 3/4 vs 4/4 from bar-level repetition, downbeat from accents and harmonic change, Aarden–Essen key finding (weighed against the accidentals each key signature would need; major or relative minor told apart by the tonic chord), the loudness levels a cover follows, quantization, hand separation, pitch spelling, notatable durations with ties |
| `core/src/chords.rs` | Chord recognition (beat profiles against chord templates, with Viterbi smoothing that favours changes on downbeats), chord-symbol spelling by scale degree, the voice-led accompaniment styles, and the piano cover (melody harmonization, the song's bass groove) |
| `core/src/melody.rs` | Melody extraction from a song's transcription: frame salience, a Viterbi path through pitches and rests, fragment merging, a register check |
| `core/src/edit.rs` | The score editor: the draft (notes on the grid, chord symbols, key, meter, tempo), its commands, the selection and caret, the clipboard and undo |
| `core/src/engrave.rs` | Two-staff engraver that outputs a draw list: glyphs, staff and ledger lines, beams, ties, accidentals, dots, justified systems, playback cursor stops |
| `core/src/glyphs.rs` | Bravura (SMuFL) outlines as SVG path data, generated by `tools/gen_glyphs.py` |
| `core/src/export.rs` | MusicXML 4.0 (partwise, 2 staves, chord symbols as `<harmony>`) and Standard MIDI File export |
| `core/src/synth.rs` | Small additive piano synth used for playback (no samples) |
| `cli/` | `clara <input> <outdir>`, the desktop test harness (writes JSON, SVG, MusicXML, MIDI, WAV) |
| `app/` | The NSH app: `App.tsx`, `src/sheet.ts` (Canvas drawing and hit-testing), `src/editor.tsx` (the editor's tools and keys), `ext/clara-native` (Rust module: picker, jobs, editor, cpal player) |
| `tools/` | Glyph generator, test-audio synth, note comparison, SVG to PNG, MAESTRO benchmark (`maestro_fetch.py`, `eval_maestro.py`), `export_kong.py` (checkpoint to f16 ONNX) |
| `core/examples/` | Dev probes: Kong parity against the Python reference, threading, phase timing, segment margins, beat grids |

## Run

```bash
# the core and its tests
cargo test --release -p clara-core

# command line: transcribe a file into ./out
cargo run --release -p clara-cli -- song.mp3 out/
cargo run --release -p clara-cli -- song.mp3 out/ --accompaniment pop   # block | pop | ballad
cargo run --release -p clara-cli -- song.mp3 out/ --accompaniment cover # piano cover: melody over chords
cargo run --release -p clara-cli -- song.mp3 out/ --model general        # Basic Pitch instead of the piano model

# without ONNX Runtime (pure Rust; the piano model runs on tract, about 2.5x slower)
cargo build --release -p clara-cli --no-default-features

# the app (needs the nsh CLI: curl -fsSL https://nsh.dev/install.sh | sh)
cd app && nsh run            # --target macos | windows | linux | ios | android
cd app && nsh test           # headless end-to-end: a real transcription of a dropped file
```

## Accuracy so far

Benchmark: the first 60 s of 14 real performances from [MAESTRO v3](https://magenta.tensorflow.org/datasets/maestro)
(concert pianists on a Disklavier, so the MIDI is exact ground truth), scored with mir_eval (onset within 50 ms,
pitch exact). The piano model was trained on MAESTRO's train split, so the held-out (test and validation)
performances are the fair numbers; the four training-split ones are marked.

| Piece | Split | Piano model F1 | Basic Pitch F1 | Key | Meter |
|---|---|---|---|---|---|
| Beethoven, *Pathétique* I | test | 0.98 | 0.71 | ✓ Cm | ✓ |
| Chopin, Nocturne Op.9 No.2 | validation | 0.99 | 0.76 | ✓ E♭ | ✓ (12/8 as 4) |
| Chopin, *Revolutionary* Étude | test | 0.97 | 0.57 | ✓ Cm | 3 ✗ |
| Rachmaninoff, Prelude in C♯ minor | validation | 0.99 | 0.70 | ✓ C♯m | ✓ |
| Schubert, Impromptu Op.90 No.4 | test | 0.98 | 0.75 | G♯m ✗ (A♭) | ✓ 3 |
| Chopin, *Heroic* Polonaise | test | 0.96 | 0.68 | ✓ A♭ | ✓ 3 |
| Chopin, Nocturne Op.15 No.1 | test | 0.99 | 0.79 | ✓ F | ✓ 3 |
| Bach, Prelude & Fugue in E minor (WTC I) | test | 0.99 | 0.82 | ✓ Em | ✓ |
| Rachmaninoff, Prelude in G♯ minor | test | 0.98 | 0.70 | ✓ G♯m | 3 ✗ |
| Liszt, Transcendental Étude No.10 | test | 0.94 | 0.66 | ✓ Fm | 3 ✗ |
| **Held-out mean** | | **0.98** | **0.71** | | |
| Bach, Prelude & Fugue in C (WTC) | *train* | 1.00 | 0.74 | Dm ✗ (C) | 3 ✗ |
| Mozart, Sonata K.330 I | *train* | 1.00 | 0.80 | ✓ C | ✓ |
| Chopin, Ballade No.1 | *train* | 1.00 | 0.76 | ✓ Gm | ✓ |
| Liszt, *La Campanella* | *train* | 0.99 | 0.58 | ✓ G♯m | ✓ (6/8 as 3) |

Key and meter are with the piano model: keys 12/14, meters 10/14 (Basic Pitch's notes: 11/14 and 8/14).

Reproduce: `tools/maestro_fetch.py` range-reads just the excerpts (about 150 MB) from the 101 GB archive,
`tools/eval_maestro.py [--model piano|general]` runs and scores them. MAESTRO is CC BY-NC-SA: keep the excerpts local.

- The Rust piano transcription matches the reference Python implementation: model outputs within 2e-3 (f16 weights),
  359/359 notes on the *Pathétique* excerpt, mean onset difference 0.2 ms.
- Offsets score low on both models (the `+offset` column of `eval_maestro.py`): the piano model's note ends
  include the sustain pedal, the ground truth's are key releases.
- Melody (piano cover): on ten POP909 songs (MIT) rendered as full mixes with FluidSynth (melody on a voice
  or lead patch, sub-melody, accompaniment, bass, drums), the extracted melody scores note F1 0.72 against
  the true melody (onsets within 100 ms; precision 0.76, recall 0.69), against 0.48 for the top note at each
  onset. It was 0.63 before notes started where Basic Pitch struck them rather than where the path reached
  them, and before the piano model's strikes were limited to melodies it hears being struck (0.96 on the
  synthetic test tune, played on a piano). Basic Pitch hears 77–96% of those melodies; the piano model
  only 25–50% where the melody is a voice or flute. Most misses are repeated notes sung legato, which
  Basic Pitch hears as one note.
- Chords (piano cover): on the same POP909 mixes against their chord annotations (mir_eval, by duration),
  major/minor accuracy is 0.84 from both transcriptions, 0.79 from the piano model's alone, 0.80 from
  Basic Pitch's alone.
- Chords (notes as played): on the same ten POP909 songs rendered as solo piano (every track on a piano,
  first 85 s), major/minor accuracy by duration is 0.92.
- Against a pianist's own sheet: for a piano cover of BIGBANG's *Haru Haru* (3:13), notes as played matches
  the cover's published sheet in key (E♭ minor, six flats), meter, tempo (♩ 125 against 126) and length
  (101 bars), with the barlines in the same places; the chord symbols agree with the sheet's on 126 of the
  128 beats of bars 1–32 (C♭maj7 | D♭ | E♭m | E♭m), and the melody's low sixteenths stay in the right hand.
- Chords: the synthetic test's C | G | C | C | C | G7 | C comes out exactly. On real pieces the progressions are
  plausible (K.330 opens C F C/G G7 C; the Rachmaninoff motto A, G♯, C♯m). Very chromatic music gives noisy dim/sus chords.
- Speed, 60 s of audio on 4 desktop cores: piano model 7–10 s (ONNX Runtime; 18 s on tract), Basic Pitch 2.5 s.

## Known limits and next steps

- The piano model is 40 MB of the app's size (f16 weights; f32 would be 80 MB). Kong's separate pedal model is not used: no pedal marks.
- ONNX Runtime is linked statically from `ort`'s prebuilt binaries. Check those exist for each mobile target before an iOS/Android release; otherwise build with `--no-default-features` (tract) there.
- No source separation: a full band mix gives cluttered *notes as played*; the piano cover is the way to
  sheet music for a song. Separating the vocals first (a Demucs-style model) would give a cleaner melody and
  chords, at a large size and speed cost. Electronic sub-bass is barely heard, so such songs get the
  broken-chord left hand instead of their groove.
- Notation: no triplets or compound meters yet (the largest readability gap on real music); the meter
  detector only chooses 3 or 4 beats, and confuses busy 4/4 figuration with 3 (4 of 14 above).
- Notation: one voice per hand (held notes under moving lines are shortened), no triplets, no clef changes within a piece, no pedal marks.
- Exports go to the app's data folder; NSH has no save dialog yet.
- The editor writes one voice per hand too, edits are not saved between sessions (export MusicXML to keep
  them), and a changed chord rewrites the accompaniment only in the block, pop and ballad styles, not under a
  piano cover's melody.

## Licenses

Code: Apache-2.0. Piano model weights: CC BY 4.0 (Qiuqiang Kong; attribution in the app's about text is needed); its ported inference code: MIT. Basic Pitch model: Apache-2.0 (Spotify). Bravura glyph outlines: SIL OFL 1.1 (Steinberg).
See `core/assets/NOTICE.md` and `assets/font/Bravura-OFL.txt`.
