"""Tests for the voice helper's protocol, without a model or a microphone.

Run: ~/.local/share/island-shell/ai/venv/bin/python -I -m unittest discover -s ai -v
"""
import os
import sys
import unittest

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import island_ai  # noqa: E402
from parakeet import fit, owned, windows  # noqa: E402

SR = 16000


class FakeCapture:
    def __init__(self, seconds):
        self.samples = np.zeros(int(seconds * SR), np.float32)
        self.cancelled = False

    def stop(self):
        return self.samples

    def cancel(self):
        self.cancelled = True


class Harness:
    """A helper driven synchronously, recording what it prints."""

    def __init__(self, seconds=1.0, text="привет", fail_on=(), missing=(), crash=False):
        self.events = []
        self.loads = []
        self.seconds = seconds
        self.captures = []
        self.now = 100.0

        def recogniser(device):
            self.loads.append(device)
            if device in fail_on:
                raise RuntimeError(f"{device} broken")
            def recognise(audio):
                if crash:
                    raise RuntimeError("NPU hang-up")
                return text
            return recognise

        def capture(on_level):
            c = FakeCapture(self.seconds)
            self.captures.append(c)
            return c

        self.helper = island_ai.Helper(recogniser, capture, self.events.append,
                                       threaded=False, cache_empty=lambda: False, clock=lambda: self.now,
                                       missing=list(missing))

    def of(self, kind):
        return [e for e in self.events if e["ev"] == kind]


class English(unittest.TestCase):
    """A hold may ask for the English model («lang»: "en")."""

    def helper(self, missing=()):
        self.events, self.loads = [], []
        self.now = 100.0

        def make(tag, text):
            def factory(device):
                self.loads.append((tag, device))
                return lambda audio: text
            return factory

        return island_ai.Helper(make("multi", "привет"), lambda on_level: FakeCapture(1.0), self.events.append,
                                threaded=False, cache_empty=lambda: False, clock=lambda: self.now,
                                english_factory=make("en", "hello"), english_missing=list(missing))

    def texts(self):
        return [e["text"] for e in self.events if e["ev"] == "text"]

    def test_an_english_hold_uses_the_english_model(self):
        helper = self.helper()
        helper.handle({"cmd": "start", "id": 1, "lang": "en"})
        helper.handle({"cmd": "stop", "id": 1})
        self.assertEqual(self.loads, [("en", "NPU")])
        self.assertEqual(self.texts(), ["hello"])

    def test_each_language_keeps_its_model(self):
        helper = self.helper()
        for ident, lang in ((1, None), (2, "en"), (3, None), (4, "en")):
            helper.handle({"cmd": "start", "id": ident, **({"lang": lang} if lang else {})})
            helper.handle({"cmd": "stop", "id": ident})
        self.assertEqual(self.loads, [("multi", "NPU"), ("en", "NPU")])
        self.assertEqual(self.texts(), ["привет", "hello", "привет", "hello"])

    def test_a_missing_english_model_is_named(self):
        helper = self.helper(missing=["model-en"])
        helper.handle({"cmd": "start", "id": 1, "lang": "en"})
        self.assertEqual([e for e in self.events if e["ev"] == "error"], [{"ev": "error", "id": 1, "reason": "setup:model-en"}])
        self.assertEqual(self.loads, [])
        helper.handle({"cmd": "start", "id": 2})
        helper.handle({"cmd": "stop", "id": 2})
        self.assertEqual(self.texts(), ["привет"])

    def test_both_models_leave_when_idle(self):
        helper = self.helper()
        for ident, lang in ((1, None), (2, "en")):
            helper.handle({"cmd": "start", "id": ident, **({"lang": lang} if lang else {})})
            helper.handle({"cmd": "stop", "id": ident})
        self.now += helper.idle_unload + 1
        helper.tick()
        helper.handle({"cmd": "start", "id": 3, "lang": "en"})
        self.assertEqual(self.loads, [("multi", "NPU"), ("en", "NPU"), ("en", "NPU")])


class Features(unittest.TestCase):
    def test_features_are_padded_to_the_encoders_window(self):
        feats = np.ones((1, 128, 328), np.float32)
        out = fit(feats, 1501)
        self.assertEqual(out.shape, (1, 128, 1501))
        self.assertEqual(float(out[0, :, :328].min()), 1.0)
        self.assertEqual(float(np.abs(out[0, :, 328:]).max()), 0.0)

    def test_features_of_a_full_window_pass_through(self):
        feats = np.ones((1, 128, 1501), np.float32)
        self.assertIs(fit(feats, 1501), feats)
        self.assertEqual(fit(np.ones((1, 128, 1502), np.float32), 1501).shape, (1, 128, 1501))


class Windows(unittest.TestCase):
    def test_windows_short(self):
        self.assertEqual(windows(5 * SR), [(0, 80000)])

    def test_windows_long(self):
        self.assertEqual(windows(30 * SR), [(0, 240000), (192000, 432000), (384000, 480000)])

    def test_each_window_owns_up_to_the_middle_of_its_overlaps(self):
        self.assertEqual(owned(windows(30 * SR), 30 * SR), [(0, 216000), (216000, 408000), (408000, 480000)])
        self.assertEqual(owned(windows(5 * SR), 5 * SR), [(0, 80000)])


class Protocol(unittest.TestCase):
    def test_start_stop_emits_text(self):
        h = Harness()
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 1})
        texts = h.of("text")
        self.assertEqual(len(texts), 1)
        self.assertEqual(texts[0]["id"], 1)
        self.assertEqual(texts[0]["text"], "привет")
        self.assertEqual(texts[0]["device"], "NPU")

    def test_cancel_emits_nothing(self):
        h = Harness()
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "cancel", "id": 1})
        self.assertEqual(h.of("text"), [])
        self.assertTrue(h.captures[0].cancelled)

    def test_stop_unknown_id_is_ignored(self):
        h = Harness()
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 2})
        self.assertEqual(h.of("text"), [])

    def test_a_new_start_cancels_the_old_capture(self):
        h = Harness()
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "start", "id": 2})
        self.assertTrue(h.captures[0].cancelled)
        h.helper.handle({"cmd": "stop", "id": 2})
        self.assertEqual([t["id"] for t in h.of("text")], [2])

    def test_recogniser_loads_lazily_and_unloads(self):
        h = Harness()
        h.helper.handle({"cmd": "config", "device": "NPU", "idle_unload": 300})
        self.assertEqual(h.loads, [])
        h.helper.handle({"cmd": "start", "id": 1})
        self.assertEqual(h.loads, ["NPU"])
        self.assertEqual([s["state"] for s in h.of("state")], ["loading", "ready"])
        h.helper.handle({"cmd": "stop", "id": 1})
        h.now += 299
        h.helper.tick()
        self.assertEqual(h.of("state")[-1]["state"], "ready")
        h.now += 2
        h.helper.tick()
        self.assertEqual(h.of("state")[-1]["state"], "unloaded")
        h.helper.handle({"cmd": "start", "id": 2})
        self.assertEqual(h.loads, ["NPU", "NPU"])

    def test_empty_audio_is_error(self):
        h = Harness(seconds=0.1)
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 1})
        self.assertEqual(h.of("text"), [])
        self.assertEqual(h.of("error")[0]["reason"], "empty")
        self.assertEqual(h.of("error")[0]["id"], 1)

    def test_npu_failure_falls_back_to_cpu(self):
        h = Harness(fail_on=("NPU",))
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 1})
        self.assertEqual(h.loads, ["NPU", "CPU"])
        self.assertEqual(h.of("state")[-1], {"ev": "state", "state": "ready", "device": "CPU", "first": False})
        self.assertEqual(h.of("text")[0]["device"], "CPU")

    def test_no_device_at_all_is_an_error(self):
        h = Harness(fail_on=("NPU", "CPU"))
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 1})
        self.assertEqual(h.of("text"), [])
        self.assertIn("CPU broken", h.of("error")[-1]["reason"])

    def test_loading_reports_a_first_compile(self):
        h = Harness()
        h.helper.cache_empty = lambda: True
        h.helper.handle({"cmd": "start", "id": 1})
        self.assertTrue(h.of("state")[0]["first"])


class Failures(unittest.TestCase):
    def test_a_recogniser_crash_fails_its_own_request(self):
        h = Harness(crash=True)
        h.helper.handle({"cmd": "start", "id": 1})
        h.helper.handle({"cmd": "stop", "id": 1})
        errors = h.of("error")
        self.assertEqual(errors[-1]["id"], 1)
        self.assertIn("NPU hang-up", errors[-1]["reason"])

    def test_missing_setup_is_reported_per_start(self):
        h = Harness(missing=["model"])
        h.helper.handle({"cmd": "start", "id": 1})
        self.assertEqual(h.captures, [])
        self.assertEqual(h.of("error")[-1], {"ev": "error", "id": 1, "reason": "setup:model"})

    def test_a_forgotten_capture_ends_by_itself(self):
        h = Harness()
        h.helper.handle({"cmd": "start", "id": 1})
        h.now += 69
        h.helper.tick()
        self.assertFalse(h.captures[0].cancelled)
        h.now += 2
        h.helper.tick()
        self.assertTrue(h.captures[0].cancelled)
        self.assertEqual(h.of("error")[-1], {"ev": "error", "id": 1, "reason": "timeout"})
        h.helper.handle({"cmd": "stop", "id": 1})
        self.assertEqual(h.of("text"), [])

    def test_preflight_names_what_is_missing(self):
        missing = island_ai.preflight(models="/nonexistent/model", which=lambda name: None)
        self.assertIn("model", missing)
        self.assertIn("pw-record", missing)


class Serving(unittest.TestCase):
    def test_two_lines_written_at_once_are_both_handled_at_once(self):
        import io
        import threading
        import time

        r, w = os.pipe()
        h = Harness()
        stream = io.open(r, "r", encoding="utf-8")
        done = threading.Event()
        t = threading.Thread(target=lambda: (island_ai.serve(h.helper, stream), done.set()), daemon=True)
        t.start()
        os.write(w, b'{"cmd":"config","device":"NPU","idle_unload":300}\n{"cmd":"start","id":1}\n')
        deadline = time.monotonic() + 0.5
        while time.monotonic() < deadline and not h.captures:
            time.sleep(0.01)
        self.assertEqual(len(h.captures), 1, "the start line waited behind the config line")
        os.close(w)
        self.assertTrue(done.wait(2), "serve returns when stdin closes")

    def test_an_unexpected_exception_does_not_end_serving(self):
        import io
        import threading
        import time

        r, w = os.pipe()
        h = Harness()

        def boom(on_level):
            raise FileNotFoundError("pw-record")

        h.helper.capture_factory = boom
        stream = io.open(r, "r", encoding="utf-8")
        t = threading.Thread(target=lambda: island_ai.serve(h.helper, stream), daemon=True)
        t.start()
        os.write(w, b'{"cmd":"start","id":1}\n')
        time.sleep(0.2)
        self.assertTrue(t.is_alive())
        self.assertIn("pw-record", h.of("error")[-1]["reason"])
        os.close(w)


if __name__ == "__main__":
    unittest.main()
