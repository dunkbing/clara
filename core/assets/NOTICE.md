# Bundled third-party assets

- `kong_note.onnx`: the note model of "High-resolution Piano Transcription with
  Pedals by Regressing Onset and Offset Times" (Kong, Li, Song, Wan, Wang;
  IEEE/ACM TASLP 2021). Weights from the checkpoint
  `CRNN_note_F1=0.9677_pedal_F1=0.9186.pth` by Qiuqiang Kong,
  https://zenodo.org/records/4034264, licensed under Creative Commons
  Attribution 4.0 International (https://creativecommons.org/licenses/by/4.0/).
  Changed: the note model alone, exported to ONNX from log-mel input, weights
  stored as f16 (`tools/export_kong.py`).
- `src/piano.rs` ports the log-mel front end and the regression post-processor
  of https://github.com/qiuqiangkong/piano_transcription_inference, Copyright (c)
  Qiuqiang Kong, licensed under the MIT License:

  > Permission is hereby granted, free of charge, to any person obtaining a copy
  > of this software and associated documentation files (the "Software"), to deal
  > in the Software without restriction, including without limitation the rights
  > to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  > copies of the Software, and to permit persons to whom the Software is
  > furnished to do so, subject to the following conditions:
  >
  > The above copyright notice and this permission notice shall be included in all
  > copies or substantial portions of the Software.
  >
  > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  > IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  > FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  > LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  > OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  > SOFTWARE.
- `basic_pitch_nmp.onnx`: the Basic Pitch model (ICASSP 2022), from
  https://github.com/spotify/basic-pitch, Copyright Spotify AB,
  licensed under the Apache License 2.0.
- `src/glyphs.rs` holds outlines from the Bravura font, Copyright Steinberg
  Media Technologies GmbH, licensed under the SIL Open Font License 1.1
  (see `../../assets/font/Bravura-OFL.txt`).
