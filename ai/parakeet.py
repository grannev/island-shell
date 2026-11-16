"""Parakeet TDT 0.6B v3 (FluidInference's OpenVINO IR) as one callable.

Four models: a mel spectrogram, the FastConformer encoder (the heavy part,
on the NPU), and the TDT decoder + joint network, which are tiny and run a
token at a time, so they stay on the CPU (a round trip to the NPU per token
costs more than it computes). The encoder's shapes are static: one 15 s
window; longer audio goes through overlapping windows.
"""
import json
import os
import numpy as np

SR = 16000
WINDOW = 15 * SR
OVERLAP = 3 * SR
DURATIONS = [0, 1, 2, 3, 4]
# samples per encoder frame: 10 ms mel hops, subsampled 8 times
FRAME = 8 * SR // 100


def windows(n):
    """(start, end) sample ranges covering n samples: 15 s windows, 3 s overlap."""
    if n <= WINDOW:
        return [(0, n)]
    out, start = [], 0
    while True:
        end = min(start + WINDOW, n)
        out.append((start, end))
        if end == n:
            return out
        start += WINDOW - OVERLAP


def owned(spans, n):
    """The stretch of audio each window speaks for: up to the middle of its
    overlaps with its neighbours (a word cut at a window's edge is heard
    whole by the other window)."""
    out = []
    for i, (start, end) in enumerate(spans):
        lo = 0 if i == 0 else (start + spans[i - 1][1]) // 2
        hi = n if i == len(spans) - 1 else (spans[i + 1][0] + end) // 2
        out.append((lo, hi))
    return out


def fit(feats, frames):
    """Mel features [1, bands, n] as the encoder's fixed [1, bands, frames]."""
    n = feats.shape[2]
    if n == frames:
        return feats
    out = np.zeros((feats.shape[0], feats.shape[1], frames), np.float32)
    out[:, :, :min(n, frames)] = feats[:, :, :frames]
    return out


class Parakeet:
    def __init__(self, device, models, cache, vocab="parakeet_v3_vocab.json"):
        import openvino as ov

        core = ov.Core()
        core.set_property({"CACHE_DIR": cache})
        self.device = device
        self.mel = core.compile_model(os.path.join(models, "parakeet_melspectogram.xml"), "CPU")
        self.enc = core.compile_model(os.path.join(models, "parakeet_encoder.xml"), device)
        self.dec = core.compile_model(os.path.join(models, "parakeet_decoder.xml"), "CPU")
        self.joint = core.compile_model(os.path.join(models, "parakeet_joint.xml"), "CPU")
        with open(os.path.join(models, vocab), encoding="utf-8") as f:
            vocab = json.load(f)
        self.vocab = [vocab[str(i)] for i in range(len(vocab))]
        # the joint's output is the tokens, the blank and the durations (the
        # English model's vocabulary file lists more entries than it has tokens)
        self.blank = self.joint.output(0).shape[-1] - len(DURATIONS) - 1
        # a mel model of any length (the English one) normalises over all it
        # is given, silence too: it gets the audio alone, and its features
        # are padded; the fixed one takes the padded window and its length
        self.mel_fixed = self.mel.input(0).partial_shape.is_static
        self.frames = self.enc.input(0).shape[2]

    def __call__(self, audio):
        spans = windows(len(audio))
        tokens = []
        for (start, end), (lo, hi) in zip(spans, owned(spans, len(audio))):
            for tok, frame in self.window(audio[start:end]):
                at = start + frame * FRAME
                if lo <= at < hi:
                    tokens.append(tok)
        return "".join(self.vocab[i] for i in tokens).replace("\u2581", " ").strip()

    def window(self, audio):
        """(token, encoder frame) pairs for up to one window of audio."""
        n = len(audio)
        if self.mel_fixed:
            sig = np.zeros((1, WINDOW), np.float32)
            sig[0, :n] = audio
        else:
            sig = np.ascontiguousarray(audio[None, :], np.float32)
        mel = self.mel([sig, np.array([n], np.int64)])
        enc = self.enc([fit(mel[0], self.frames), mel[1].astype(np.int32)])
        frames = enc[0][0].T
        valid = int(enc[1][0])
        h = np.zeros((2, 1, 640), np.float32)
        c = np.zeros((2, 1, 640), np.float32)
        g, h, c = self.dec([np.array([[self.blank]], np.int64), h, c]).to_tuple()
        tokens, t, emitted = [], 0, 0
        while t < valid:
            logits = self.joint([frames[t][None, None, :], g])[0].reshape(-1)
            tok = int(np.argmax(logits[: self.blank + 1]))
            dur = DURATIONS[int(np.argmax(logits[self.blank + 1:]))]
            if tok != self.blank:
                tokens.append((tok, t))
                g, h, c = self.dec([np.array([[tok]], np.int64), h, c]).to_tuple()
                emitted += 1
            # a blank always moves on; so does a frame that emitted too much
            if dur == 0 and (tok == self.blank or emitted >= 10):
                dur = 1
            if dur > 0:
                emitted = 0
            t += dur
        return tokens
