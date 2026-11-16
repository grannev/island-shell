"""Reading text off a picture of the screen: PP-OCRv5 through OpenVINO.

A detector marks where text is, the picture is cut into lines, and a
recogniser (East Slavic: Russian, Ukrainian, Belarusian and English) reads
each. Both run with fixed shapes, which is what the NPU compiles: the
picture is fitted into a square for the detector, and a line longer than
the recogniser's input is cut between words.
"""
import importlib.util
import os

try:
    import cv2
    import numpy as np
except ImportError:  # reported by missing(), not a crash
    cv2 = None
    np = None

MODELS = os.path.expanduser("~/.cache/island-shell/models/ppocr-v5")
# the detector's squares: a selection up to SMALL_MAX px goes into the small one
DET_SIDES = (960, 1920)
SMALL_MAX = 1440
# one line a time: the NPU takes ~15 ms for each either way, and a batch
# is paid for in full when it is half empty
REC_HEIGHT, REC_WIDTH, REC_BATCH = 48, 640, 1
MEAN = (0.485, 0.456, 0.406)
STD = (0.229, 0.224, 0.225)
# DBNet's post-processing, as PaddleOCR ships it
THRESH, BOX_THRESH, UNCLIP = 0.3, 0.6, 1.5
# below this the recogniser is guessing (a line cut by the selection's edge
# reads as «лтлт»); what it reads properly scores over 0.9
SURE = 0.7


def missing(models=MODELS):
    """What reading needs and does not have."""
    out = []
    if importlib.util.find_spec("cv2") is None:
        out.append("opencv")
    if importlib.util.find_spec("yaml") is None:
        out.append("yaml")
    if not all(os.path.exists(os.path.join(models, f)) for f in ("det.onnx", "rec.onnx", "rec.yml")):
        out.append("ocr-model")
    return out


def boxes_of(prob, scale, width, height):
    """Text boxes (x0, y0, x1, y1) in the picture's pixels from the
    detector's probability map, which is the picture scaled by `scale`."""
    count, labels, stats, _ = cv2.connectedComponentsWithStats((prob > THRESH).astype(np.uint8), connectivity=8)
    boxes = []
    for i in range(1, count):
        x, y, w, h, _ = stats[i]
        if w < 3 or h < 3:
            continue
        inside = labels[y:y + h, x:x + w] == i
        if prob[y:y + h, x:x + w][inside].mean() < BOX_THRESH:
            continue
        # the detector marks a shrunk core of each line: grow it back
        pad = w * h * UNCLIP / (2 * (w + h))
        boxes.append((int(max((x - pad) / scale, 0)), int(max((y - pad) / scale, 0)),
                      int(min((x + w + pad) / scale, width)), int(min((y + h + pad) / scale, height))))
    return boxes


def lines_of(boxes):
    """Boxes grouped into lines, top to bottom, each left to right."""
    lines = []
    for box in sorted(boxes, key=lambda b: (b[1] + b[3]) / 2):
        mid = (box[1] + box[3]) / 2
        if lines:
            tall = max(lines[-1], key=lambda b: b[3] - b[1])
            if tall[1] <= mid <= tall[3] or box[1] <= (tall[1] + tall[3]) / 2 <= box[3]:
                lines[-1].append(box)
                continue
        lines.append([box])
    return [sorted(line) for line in lines]


def pieces(line, limit=REC_WIDTH):
    """A line scaled to the recogniser's height and cut between words into
    as few pieces no wider than `limit` as fit."""
    width = max(round(line.shape[1] * REC_HEIGHT / max(line.shape[0], 1)), 1)
    if line.shape[0] != REC_HEIGHT:
        line = cv2.resize(line, (width, REC_HEIGHT), interpolation=cv2.INTER_LINEAR)
    out = []
    while line.shape[1] > limit:
        # a column without ink is the same shade from top to bottom
        quiet = line[:, :limit].astype(np.float32).mean(axis=2).std(axis=0) < 6.0
        # runs of such columns: (middle, width); the wide ones part words,
        # the narrow ones letters
        runs, run = [], 0
        for x in range(limit // 3, limit):
            run = run + 1 if quiet[x] else 0
            if run and (x + 1 == limit or not quiet[x + 1]):
                runs.append((x - run // 2, run))
        widest = max((w for _, w in runs), default=0)
        cut = max((x for x, w in runs if w >= max(widest * 0.6, 4)), default=limit)
        out.append(line[:, :cut])
        line = line[:, cut:]
    out.append(line)
    return out


def decode(ids, chars):
    """CTC: repeats collapse, the blank (0) separates them."""
    return "".join(chars[i] for k, i in enumerate(ids) if i != 0 and (k == 0 or ids[k - 1] != i))


def read_row(row, chars):
    """One line from the recogniser's output (steps × characters): its text
    and how sure the recogniser was of it, 0..1."""
    ids = row.argmax(-1).tolist()
    kept = [k for k, i in enumerate(ids) if i != 0 and (k == 0 or ids[k - 1] != i)]
    if not kept:
        return "", 0.0
    return decode(ids, chars), float(row.max(-1)[kept].mean())


# Letters the recogniser takes for each other: it reads both scripts at
# once and «е» and "e" are one shape (its «т» for a Latin m is its own habit)
TO_LATIN = dict(zip("аеорсухіјѕктпмАВЕКМНОРСТХУІ", "aeopcyxijskmnmABEKMHOPCTXYI"))
TO_CYRILLIC = dict(zip("aeopcyxkABEKMHOPCTX", "аеорсухкАВЕКМНОРСТХ"))


def _one_script(word):
    latin = [c for c in word if c.isascii()]
    cyrillic = [c for c in word if not c.isascii()]
    if cyrillic and not latin and any(c in "іјѕІ" for c in word) and all(c in TO_LATIN for c in word):
        # letters Russian does not have, and every one has a Latin twin
        return "".join(TO_LATIN[c] for c in word)
    if not latin or not cyrillic:
        return word
    to_latin = all(c in TO_LATIN for c in cyrillic)
    to_cyrillic = all(c in TO_CYRILLIC for c in latin)
    if to_latin and (not to_cyrillic or len(latin) >= len(cyrillic)):
        return "".join(TO_LATIN.get(c, c) for c in word)
    if to_cyrillic:
        return "".join(TO_CYRILLIC.get(c, c) for c in word)
    return word


def unmix(text):
    """`text` with each word in one script: a word of Latin and Cyrillic
    letters is a misreading of lookalikes, put right where they all have a
    twin in the other script."""
    out, word = [], ""
    for c in text + "\0":
        if c.isalpha():
            word += c
            continue
        out.append(_one_script(word))
        word = ""
        out.append(c)
    return "".join(out)[:-1]


class Ocr:
    """`Ocr(device)(path)` is the lines of text in the picture at `path`."""

    def __init__(self, device, models=MODELS, cache=None):
        import openvino as ov
        import yaml

        self.device, self.models = device, models
        self.core = ov.Core()
        if cache:
            self.core.set_property({"CACHE_DIR": cache})
        self.det = {}
        self._detector(DET_SIDES[0])
        model = self.core.read_model(os.path.join(models, "rec.onnx"))
        model.reshape([REC_BATCH, 3, REC_HEIGHT, REC_WIDTH])
        self.rec = self.core.compile_model(model, device)
        with open(os.path.join(models, "rec.yml"), encoding="utf-8") as f:
            self.chars = ["", *yaml.safe_load(f)["PostProcess"]["character_dict"], " "]
        # the first inference pays for allocations; pay it while loading
        self.det[DET_SIDES[0]]([np.zeros((1, 3, DET_SIDES[0], DET_SIDES[0]), np.float32)])
        self.rec([np.zeros((REC_BATCH, 3, REC_HEIGHT, REC_WIDTH), np.float32)])

    def _detector(self, side):
        if side not in self.det:
            model = self.core.read_model(os.path.join(self.models, "det.onnx"))
            model.reshape([1, 3, side, side])
            self.det[side] = self.core.compile_model(model, self.device)
        return self.det[side]

    def compile_all(self):
        """Every detector size now, not on the first large selection."""
        for side in DET_SIDES:
            self._detector(side)

    def boxes(self, image):
        height, width = image.shape[:2]
        side = DET_SIDES[0] if max(width, height) <= SMALL_MAX else DET_SIDES[-1]
        scale = min(side / width, side / height, 1.0)
        w, h = max(int(width * scale), 1), max(int(height * scale), 1)
        canvas = np.zeros((side, side, 3), np.uint8)
        canvas[:h, :w] = image if scale == 1.0 else cv2.resize(image, (w, h), interpolation=cv2.INTER_AREA)
        x = canvas[:, :, ::-1].astype(np.float32)
        x *= np.float32(1 / 255)
        x -= np.array(MEAN, np.float32)
        x /= np.array(STD, np.float32)
        prob = self._detector(side)([np.ascontiguousarray(x.transpose(2, 0, 1)[None])])[0][0, 0]
        return boxes_of(prob, scale, width, height)

    def texts(self, image, boxes):
        """What each box says."""
        parts, owner = [], []
        for n, (x0, y0, x1, y1) in enumerate(boxes):
            for part in pieces(image[y0:y1, x0:x1]):
                parts.append(part)
                owner.append(n)
        out = [[] for _ in boxes]
        for at in range(0, len(parts), REC_BATCH):
            group = parts[at:at + REC_BATCH]
            batch = np.zeros((REC_BATCH, 3, REC_HEIGHT, REC_WIDTH), np.float32)
            for j, part in enumerate(group):
                batch[j, :, :, :part.shape[1]] = ((part.astype(np.float32) / 255.0 - 0.5) / 0.5).transpose(2, 0, 1)
            logits = self.rec([batch])[0]
            for j in range(len(group)):
                text, sure = read_row(logits[j], self.chars)
                if text.strip() and sure >= SURE:
                    out[owner[at + j]].append(text.strip())
        return [" ".join(t) for t in out]

    def __call__(self, path):
        image = cv2.imread(path, cv2.IMREAD_COLOR)
        if image is None:
            raise RuntimeError(f"cannot read {path}")
        lines = lines_of([b for b in self.boxes(image) if b[2] - b[0] >= 2 and b[3] - b[1] >= 2])
        texts = iter(self.texts(image, [b for line in lines for b in line]))
        out = []
        for line in lines:
            text = " ".join(t for t in (next(texts) for _ in line) if t)
            if text:
                out.append(unmix(text))
        return out
