"""Export the note model of Kong et al.'s high-resolution piano transcription
(ByteDance; weights CC BY 4.0, code MIT; checkpoint "CRNN_note_F1=0.9677_pedal_F1=0.9186.pth"
from https://zenodo.org/record/4034264) to ONNX for clara-core.

    .venv/bin/python tools/export_kong.py CHECKPOINT.pth OUT_DIR [AUDIO.wav]

Writes OUT_DIR/kong_note.onnx: input "logmel" (1, 1001, 229), a 10 s segment's
log-mel spectrogram (computed in Rust: 16 kHz, hann 2048, hop 160, 229 mel
bands 30 Hz to 8 kHz, 10*log10(power)); outputs reg_onset, reg_offset, frame
and velocity, each (1, 1001, 88). The spectrogram is left out of the graph:
torchlibrosa computes the STFT as a 2048-tap convolution, ~8 GFLOP a segment.

Weights are stored as float16 (the graph casts them back to float32 on load),
halving the file. With AUDIO.wav, also writes reference tensors for the Rust
port's tests: ref_logmel.npy, ref_out_*.npy (first segment) and ref_notes.json
(the Python package's notes for the whole file).
"""

import json
import os
import sys

import numpy as np
import torch
import torch.nn as nn

from piano_transcription_inference import config
from piano_transcription_inference.models import Regress_onset_offset_frame_velocity_CRNN


class FromLogmel(nn.Module):
    def __init__(self, m):
        super().__init__()
        self.m = m

    def forward(self, logmel):
        m = self.m
        x = logmel[:, None, :, :]  # (1, 1, T, 229)
        x = x.transpose(1, 3)
        x = m.bn0(x)
        x = x.transpose(1, 3)
        frame = m.frame_model(x)
        onset = m.reg_onset_model(x)
        offset = m.reg_offset_model(x)
        velocity = m.velocity_model(x)
        y = torch.cat((onset, (onset**0.5) * velocity), dim=2)
        (y, _) = m.reg_onset_gru(y)
        onset = torch.sigmoid(m.reg_onset_fc(y))
        y = torch.cat((frame, onset, offset), dim=2)
        (y, _) = m.frame_gru(y)
        frame = torch.sigmoid(m.frame_fc(y))
        return onset, offset, frame, velocity


class _SafePickle:
    """A pickle module for torch.load that only rebuilds tensors: the
    checkpoint predates the zip format that `weights_only` loading reads, and
    plain unpickling would run whatever code a tampered file carried."""

    import pickle as _pickle

    ALLOWED = {
        ("collections", "OrderedDict"),
        ("torch._utils", "_rebuild_tensor_v2"),
        ("torch._utils", "_rebuild_parameter"),
        ("torch", "FloatStorage"),
        ("torch", "LongStorage"),
        ("torch", "IntStorage"),
        ("torch", "DoubleStorage"),
    }

    class Unpickler(_pickle.Unpickler):
        def find_class(self, module, name):
            if (module, name) not in _SafePickle.ALLOWED:
                raise _SafePickle._pickle.UnpicklingError(f"refusing {module}.{name} in the checkpoint")
            return super().find_class(module, name)

    load = _pickle.load
    __name__ = "safe_pickle"


def load(checkpoint):
    model = Regress_onset_offset_frame_velocity_CRNN(frames_per_second=100, classes_num=88)
    state = torch.load(checkpoint, map_location="cpu", weights_only=False, pickle_module=_SafePickle)["model"]
    note = state["note_model"]  # {"note_model": state_dict, "pedal_model": state_dict}
    missing, unexpected = model.load_state_dict(note, strict=False)
    missing = [k for k in missing if "extractor" not in k]
    assert not missing and not unexpected, (missing, unexpected)
    return model.eval()


def to_f16_weights(path):
    """Store large float32 initializers as float16 behind a Cast node."""
    import onnx
    from onnx import helper, numpy_helper

    g = onnx.load(path)
    graph = g.graph
    new_inits, casts = [], []
    for init in graph.initializer:
        arr = numpy_helper.to_array(init)
        if arr.dtype == np.float32 and arr.size >= 1024:
            half = numpy_helper.from_array(arr.astype(np.float16), init.name + "_f16")
            new_inits.append(half)
            casts.append(helper.make_node("Cast", [half.name], [init.name], to=onnx.TensorProto.FLOAT))
        else:
            new_inits.append(init)
    del graph.initializer[:]
    graph.initializer.extend(new_inits)
    nodes = list(graph.node)
    del graph.node[:]
    graph.node.extend(casts + nodes)
    onnx.checker.check_model(g)
    onnx.save(g, path)


def main():
    checkpoint, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    model = load(checkpoint)
    wrapper = FromLogmel(model).eval()
    frames = config.segment_seconds * config.frames_per_second + 1
    dummy = torch.zeros(1, int(frames), 229)
    path = os.path.join(out, "kong_note.onnx")
    torch.onnx.export(
        wrapper,
        (dummy,),
        path,
        input_names=["logmel"],
        output_names=["reg_onset", "reg_offset", "frame", "velocity"],
        opset_version=17,
        dynamo=False,
    )
    to_f16_weights(path)
    print(f"wrote {path}: {os.path.getsize(path) / 1e6:.1f} MB")

    if len(sys.argv) > 3:
        import librosa
        from piano_transcription_inference import PianoTranscription

        audio, _ = librosa.load(sys.argv[3], sr=16000, mono=True)
        seg = np.zeros(160000, dtype=np.float32)
        seg[: min(160000, len(audio))] = audio[:160000]
        with torch.no_grad():
            t = torch.from_numpy(seg)[None]
            logmel = model.logmel_extractor(model.spectrogram_extractor(t))[:, 0]
            outs = wrapper(logmel)
        np.save(os.path.join(out, "ref_logmel.npy"), logmel.numpy()[0])
        for name, o in zip(["reg_onset", "reg_offset", "frame", "velocity"], outs):
            np.save(os.path.join(out, f"ref_out_{name}.npy"), o.numpy()[0])
        # The package's own loader unpickles without restrictions: build it
        # around the safely loaded note model instead.
        pt = PianoTranscription.__new__(PianoTranscription)
        pt.segment_samples = 160000
        pt.frames_per_second = 100
        pt.classes_num = 88
        pt.onset_threshold, pt.offset_threshod, pt.frame_threshold, pt.pedal_offset_threshold = 0.3, 0.3, 0.1, 0.2
        pt.model = model
        result = pt.transcribe(audio, None)
        notes = [
            {"start": float(n["onset_time"]), "end": float(n["offset_time"]), "pitch": int(n["midi_note"]), "velocity": int(n["velocity"])}
            for n in result["est_note_events"]
        ]
        json.dump(notes, open(os.path.join(out, "ref_notes.json"), "w"))
        print(f"reference: {len(notes)} notes")


if __name__ == "__main__":
    main()
