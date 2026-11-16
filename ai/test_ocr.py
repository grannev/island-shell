"""Tests for reading text off the screen, without the models.

Run: ~/.local/share/island-shell/ai/venv/bin/python -I -m unittest discover -s ai -v
"""
import os
import sys
import tempfile
import unittest

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import island_ai  # noqa: E402
import ocr  # noqa: E402


def words(widths, gap, height=48, letter=9, letter_gap=3):
    """A light line of dark words `widths` px wide, `gap` px apart, each
    made of letters with a narrow gap between them. Returns the picture
    and the columns that are gaps between words."""
    total = sum(widths) + gap * (len(widths) - 1)
    line = np.full((height, total, 3), 235, np.uint8)
    spaces, x = [], 0
    for n, w in enumerate(widths):
        for lx in range(x, x + w, letter + letter_gap):
            line[10:38, lx:min(lx + letter, x + w)] = 30
        x += w
        if n + 1 < len(widths):
            spaces.append((x, x + gap))
            x += gap
    return line, spaces


class Geometry(unittest.TestCase):
    def test_boxes_come_from_the_probability_map_in_image_pixels(self):
        prob = np.zeros((100, 100), np.float32)
        prob[20:30, 10:60] = 0.9   # a line of text
        prob[50:52, 50:52] = 0.9   # a speck
        prob[70:80, 10:40] = 0.4   # too faint to be text
        boxes = ocr.boxes_of(prob, scale=0.5, width=200, height=200)
        self.assertEqual(len(boxes), 1)
        x0, y0, x1, y1 = boxes[0]
        # the map's box, grown a little (the detector marks a shrunk core)
        self.assertTrue(0 <= x0 < 20 and 120 < x1 <= 140, boxes)
        self.assertTrue(25 <= y0 < 40 and 60 < y1 <= 75, boxes)

    def test_boxes_stay_inside_the_picture(self):
        prob = np.zeros((50, 50), np.float32)
        prob[0:10, 0:50] = 0.9
        (x0, y0, x1, y1), = ocr.boxes_of(prob, scale=1.0, width=50, height=50)
        self.assertEqual((x0, y0, x1), (0, 0, 50))

    def test_lines_read_top_to_bottom_and_left_to_right(self):
        boxes = [(300, 102, 400, 130), (10, 200, 90, 230), (10, 100, 200, 130), (220, 98, 290, 128)]
        self.assertEqual(ocr.lines_of(boxes), [
            [(10, 100, 200, 130), (220, 98, 290, 128), (300, 102, 400, 130)],
            [(10, 200, 90, 230)],
        ])

    def test_a_small_box_beside_a_tall_one_is_on_its_line(self):
        boxes = [(10, 100, 200, 160), (220, 120, 260, 140)]
        self.assertEqual(len(ocr.lines_of(boxes)), 1)


class Pieces(unittest.TestCase):
    def test_a_short_line_is_one_piece(self):
        line, _ = words([200, 150], 24)
        parts = ocr.pieces(line, 640)
        self.assertEqual(len(parts), 1)
        self.assertEqual(parts[0].shape[:2], (48, line.shape[1]))

    def test_a_long_line_is_cut_between_words_never_inside_one(self):
        line, spaces = words([230, 190, 260, 140, 250, 210, 170], 24)
        parts = ocr.pieces(line, 640)
        self.assertGreater(len(parts), 1)
        self.assertEqual(sum(p.shape[1] for p in parts), line.shape[1])
        at = 0
        for p in parts[:-1]:
            self.assertLessEqual(p.shape[1], 640)
            at += p.shape[1]
            self.assertTrue(any(a <= at <= b for a, b in spaces), f"cut at {at}, gaps {spaces}")

    def test_a_long_line_is_cut_into_as_few_pieces_as_fit(self):
        line, _ = words([200, 200, 150, 200, 200, 150, 200, 200], 24)
        parts = ocr.pieces(line, 640)
        self.assertEqual(len(parts), 3, [p.shape[1] for p in parts])

    def test_a_line_is_scaled_to_the_recognisers_height(self):
        line, _ = words([200, 150], 24, height=96, letter=18, letter_gap=6)
        (part,) = ocr.pieces(line, 640)
        self.assertEqual(part.shape[:2], (48, line.shape[1] // 2))

    def test_a_line_without_gaps_is_still_cut(self):
        line = np.random.default_rng(1).integers(0, 255, (48, 1500, 3), dtype=np.uint8)
        parts = ocr.pieces(line, 640)
        self.assertTrue(all(p.shape[1] <= 640 for p in parts))
        self.assertEqual(sum(p.shape[1] for p in parts), 1500)


class Decode(unittest.TestCase):
    def test_ctc_drops_blanks_and_repeats(self):
        chars = ["", "a", "b", " "]
        self.assertEqual(ocr.decode([0, 1, 1, 0, 1, 2, 2, 3, 3, 0, 2], chars), "aab b")


    def test_a_row_is_read_with_its_confidence(self):
        chars = ["", "a", "b", " "]
        row = np.array([[0.9, 0.1, 0, 0], [0.1, 0.8, 0.1, 0], [0.2, 0.7, 0.1, 0], [0.9, 0.1, 0, 0], [0, 0.1, 0.6, 0.3]])
        text, sure = ocr.read_row(row, chars)
        self.assertEqual(text, "ab")
        self.assertAlmostEqual(sure, 0.7)   # the mean of 0.8 and 0.6, the first of each letter
        self.assertEqual(ocr.read_row(np.array([[1.0, 0, 0, 0]]), chars), ("", 0.0))


class Scripts(unittest.TestCase):
    def test_a_latin_word_loses_its_cyrillic_lookalikes(self):
        self.assertEqual(ocr.unmix("llm_b\u0435nch.p\u0443"), "llm_bench.py")       # е, у
        self.assertEqual(ocr.unmix("G\u0435\u0442\u0442\u0430"), "Gemma")           # етта
        self.assertEqual(ocr.unmix("P\u0420-\u041e\u0421Rv5"), "PP-OCRv5")          # Р, О, С

    def test_a_word_russian_cannot_spell_is_latin(self):
        # «таіп» with the Ukrainian і is "main" misread
        self.assertEqual(ocr.unmix("сборке из \u0442\u0430\u0456\u043f."), "сборке из main.")
        # a word with a letter that has no twin stays as read
        self.assertEqual(ocr.unmix("\u0434\u0456\u043c"), "\u0434\u0456\u043c")

    def test_a_russian_word_loses_its_latin_lookalikes(self):
        self.assertEqual(ocr.unmix("\u0441\u0431o\u0440\u043a\u0430 a\u0434\u0440\u0435\u0441\u043e\u0432"), "сборка адресов")

    def test_words_of_one_script_are_left_alone(self):
        for text in ("Привет, мир", "cargo test --release", "РОСТ и POCT", "обновить README для Wayland"):
            self.assertEqual(ocr.unmix(text), text)


class FakeReader:
    def __init__(self, lines, crash=False):
        self.lines, self.crash, self.seen = lines, crash, []

    def __call__(self, path):
        self.seen.append(path)
        if self.crash:
            raise RuntimeError("NPU hang-up")
        return self.lines


class Reading(unittest.TestCase):
    def helper(self, reader, fail_on=(), missing=()):
        self.events, self.loads = [], []

        def factory(device):
            self.loads.append(device)
            if device in fail_on:
                raise RuntimeError(f"{device} broken")
            return reader

        return island_ai.Helper(lambda device: None, lambda on_level: None, self.events.append, threaded=False,
                                cache_empty=lambda: False, clock=lambda: 100.0,
                                reader_factory=factory, reader_missing=list(missing))

    def of(self, kind):
        return [e for e in self.events if e["ev"] == kind]

    def test_a_picture_is_read(self):
        reader = FakeReader(["Привет, мир", "second line"])
        helper = self.helper(reader)
        helper.handle({"cmd": "ocr", "id": 7, "path": "/tmp/x.ppm"})
        self.assertEqual(reader.seen, ["/tmp/x.ppm"])
        (read,) = self.of("read")
        self.assertEqual((read["id"], read["text"], read["lines"], read["device"]), (7, "Привет, мир\nsecond line", 2, "NPU"))
        self.assertEqual([e["state"] for e in self.of("state")], ["loading", "ready"])

    def test_the_reader_loads_once(self):
        helper = self.helper(FakeReader(["a"]))
        helper.handle({"cmd": "ocr", "id": 1, "path": "a"})
        helper.handle({"cmd": "ocr", "id": 2, "path": "b"})
        self.assertEqual(self.loads, ["NPU"])
        self.assertEqual([e["id"] for e in self.of("read")], [1, 2])

    def test_no_text_is_an_error_for_that_request(self):
        helper = self.helper(FakeReader([]))
        helper.handle({"cmd": "ocr", "id": 3, "path": "a"})
        self.assertEqual(self.of("error"), [{"ev": "error", "id": 3, "reason": "empty"}])

    def test_the_npu_failing_falls_back_to_the_cpu(self):
        helper = self.helper(FakeReader(["a"]), fail_on=("NPU",))
        helper.handle({"cmd": "ocr", "id": 1, "path": "a"})
        self.assertEqual(self.loads, ["NPU", "CPU"])
        self.assertEqual(self.of("read")[0]["device"], "CPU")

    def test_a_crash_fails_its_own_request(self):
        helper = self.helper(FakeReader([], crash=True))
        helper.handle({"cmd": "ocr", "id": 5, "path": "a"})
        self.assertEqual(self.of("error"), [{"ev": "error", "id": 5, "reason": "NPU hang-up"}])

    def test_what_is_not_installed_is_named(self):
        helper = self.helper(FakeReader(["a"]), missing=["opencv", "ocr-model"])
        helper.handle({"cmd": "ocr", "id": 2, "path": "a"})
        self.assertEqual(self.of("error"), [{"ev": "error", "id": 2, "reason": "setup:opencv,ocr-model"}])
        self.assertEqual(self.loads, [])

    def test_a_temporary_picture_is_removed(self):
        helper = self.helper(FakeReader(["a"]))
        with tempfile.NamedTemporaryFile(delete=False) as f:
            path = f.name
        helper.handle({"cmd": "ocr", "id": 1, "path": path, "remove": True})
        self.assertFalse(os.path.exists(path))

    def test_the_reader_is_dropped_when_idle(self):
        now = [100.0]
        helper = self.helper(FakeReader(["a"]))
        helper.clock = lambda: now[0]
        helper.handle({"cmd": "ocr", "id": 1, "path": "a"})
        now[0] += helper.idle_unload + 1
        helper.tick()
        self.assertIsNone(helper.reader)
        helper.handle({"cmd": "ocr", "id": 2, "path": "a"})
        self.assertEqual(self.loads, ["NPU", "NPU"])

    def test_preflight_names_what_reading_lacks(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("ocr-model", ocr.missing(models=d))
            for name in ("det.onnx", "rec.onnx", "rec.yml"):
                open(os.path.join(d, name), "w").close()
            self.assertNotIn("ocr-model", ocr.missing(models=d))


if __name__ == "__main__":
    unittest.main()
