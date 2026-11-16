"""island-ai: the island's helper for speech and for text on the screen.

The island starts it as a child and talks JSON lines over stdin / stdout:

  in:  {"cmd":"start","id":N}  begin capturing from the microphone
       ("lang":"en": for the English model rather than the multilingual one)
       {"cmd":"stop","id":N}   end it and recognise what was said
       {"cmd":"cancel","id":N} end it and forget it
       {"cmd":"config","device":"NPU","idle_unload":300}
       {"cmd":"ocr","id":N,"path":"…","remove":bool}  read the text in a picture
  out: {"ev":"state","state":"loading|ready|unloaded","device":"NPU","first":bool}
       {"ev":"level","id":N,"rms":0..1}            ~30 times a second
       {"ev":"text","id":N,"text":"…","device":"NPU","ms":int}
       {"ev":"read","id":N,"text":"…","lines":int,"device":"NPU","ms":int}
       {"ev":"error","id":N|null,"reason":"…"}

The model loads on the first start (capture begins at once, so nothing said
while it loads is lost) and is dropped after idle_unload seconds unused.
Debugging: --file <wav> [device] [en] recognises a file; --selftest compiles the model
and recognises a second of silence; --ocr <picture> [device] reads one;
--ocr-selftest compiles the reader's models.
"""
import concurrent.futures
import glob
import importlib.util
import json
import math
import os
import queue
import shutil
import subprocess
import sys
import threading
import time

try:
    import numpy as np
except ImportError:  # reported by preflight(), not a crash
    np = None

SR = 16000
MIN_AUDIO = 0.2
MODELS = os.path.expanduser("~/.cache/island-shell/models/parakeet-tdt-0.6b-v3-ov")
# English only: for a hold that asks for it (the multilingual model writes
# English said with an accent in Cyrillic)
MODELS_EN = os.path.expanduser("~/.cache/island-shell/models/parakeet-tdt-0.6b-v2-ov")
CACHE = os.path.expanduser("~/.cache/island-shell/ov")
APP_NAME = "island-voice"
# a capture nobody stopped ends by itself (the island stops a hold at 60 s)
CAPTURE_LIMIT = 70.0


def preflight(models=MODELS, which=shutil.which):
    """What this helper cannot work without and does not have."""
    missing = []
    if np is None:
        missing.append("numpy")
    if importlib.util.find_spec("openvino") is None:
        missing.append("openvino")
    if not all(os.path.exists(os.path.join(models, f)) for f in ("parakeet_encoder.xml", "parakeet_encoder.bin")):
        missing.append("model")
    if which("pw-record") is None:
        missing.append("pw-record")
    return missing


def level_of(samples):
    """A 0..1 loudness for the waveform: -50 dBFS is silence, -10 is full."""
    if len(samples) == 0:
        return 0.0
    rms = math.sqrt(float(np.mean(samples * samples)))
    if rms <= 1e-6:
        return 0.0
    return min(1.0, max(0.0, (20 * math.log10(rms) + 50) / 40))


class PwCapture:
    """The default microphone through pw-record, raw s16 mono at 16 kHz."""

    CHUNK = 1066  # bytes: 533 samples, ~33 ms

    def __init__(self, on_level):
        self.chunks = []
        self.proc = subprocess.Popen(
            ["pw-record", "--rate", str(SR), "--channels", "1", "--format", "s16",
             "-P", "{ application.name = \"%s\" media.name = \"%s\" }" % (APP_NAME, APP_NAME), "-"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.reader = threading.Thread(target=self._read, args=(on_level,), daemon=True)
        self.reader.start()

    def _read(self, on_level):
        while True:
            data = self.proc.stdout.read(self.CHUNK)
            if not data:
                return
            samples = np.frombuffer(data[: len(data) // 2 * 2], np.int16).astype(np.float32) / 32768.0
            self.chunks.append(samples)
            on_level(level_of(samples))

    def _end(self):
        if self.proc.poll() is None:
            self.proc.terminate()
        try:
            self.proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.reader.join(timeout=1)

    def stop(self):
        self._end()
        return np.concatenate(self.chunks) if self.chunks else np.zeros(0, np.float32)

    def cancel(self):
        self._end()


class FileCapture:
    """A WAV file instead of the microphone (--file)."""

    def __init__(self, path):
        import wave

        with wave.open(path) as w:
            assert w.getframerate() == SR and w.getnchannels() == 1 and w.getsampwidth() == 2
            self.samples = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768.0

    def stop(self):
        return self.samples

    def cancel(self):
        pass


class Helper:
    def __init__(self, recogniser_factory, capture_factory, out, threaded=True,
                 cache_empty=None, clock=time.monotonic, missing=None,
                 reader_factory=None, reader_missing=None,
                 english_factory=None, english_missing=None):
        # a model for each language a hold may ask for, loaded on first use
        self.factories = {"multi": recogniser_factory, "en": english_factory}
        self.models = {}
        self.devices = {}
        self.lang = "multi"
        self.capture_factory = capture_factory
        self.out = out
        self.clock = clock
        self.cache_empty = cache_empty or (lambda: not glob.glob(os.path.join(CACHE, "*.blob")))
        self.device = "NPU"
        self.idle_unload = 300.0
        self.loading = set()
        self.load_errors = {}
        self.last_used = clock()
        self.current = None
        self.capture = None
        self.capture_started = 0.0
        self.missing = list(missing or [])
        self.english_missing = list(english_missing or [])
        # reading text off the screen: its own models, loaded on first use
        self.reader_factory = reader_factory
        self.reader_missing = list(reader_missing or [])
        self.reader = None
        self.reader_on = None
        # loading and recognising run one after another, off the stdin loop
        self.pool = concurrent.futures.ThreadPoolExecutor(max_workers=1) if threaded else None
        self.busy = 0

    def _run(self, fn, ident=None):
        """Run `fn` after the work before it; a failure is reported for
        request `ident` (the island waits on it)."""
        self.busy += 1

        def wrapped():
            try:
                fn()
            except Exception as e:  # a worker must never die silently
                self.out({"ev": "error", "id": ident, "reason": str(e) or type(e).__name__})
            finally:
                self.busy -= 1

        if self.pool is None:
            wrapped()
        else:
            self.pool.submit(wrapped)

    def handle(self, msg):
        cmd = msg.get("cmd")
        if cmd == "config":
            self.device = str(msg.get("device", self.device))
            self.idle_unload = float(msg.get("idle_unload", self.idle_unload))
        elif cmd == "start":
            if self.capture is not None:
                self.capture.cancel()
                self.capture = None
            lang = "en" if msg.get("lang") == "en" else "multi"
            missing = self.missing + (self.english_missing if lang == "en" else [])
            if lang == "en" and self.factories["en"] is None:
                missing = missing or ["model-en"]
            if missing:
                self.out({"ev": "error", "id": msg["id"], "reason": "setup:" + ",".join(missing)})
                return
            self.lang = lang
            self.current = msg["id"]
            ident = self.current
            self.capture_started = self.clock()
            self.capture = self.capture_factory(
                lambda rms: self.out({"ev": "level", "id": ident, "rms": round(rms, 3)}))
            self.last_used = self.clock()
            if lang not in self.models and lang not in self.loading:
                self.loading.add(lang)
                self._run(lambda: self._load(lang))
        elif cmd == "stop":
            if msg.get("id") != self.current or self.capture is None:
                return
            ident, capture, lang = self.current, self.capture, self.lang
            self.current, self.capture = None, None
            audio = capture.stop()
            self.last_used = self.clock()
            if len(audio) < MIN_AUDIO * SR:
                self.out({"ev": "error", "id": ident, "reason": "empty"})
                return
            self._run(lambda: self._recognise(ident, audio, lang), ident)
        elif cmd == "cancel":
            if msg.get("id") == self.current and self.capture is not None:
                self.capture.cancel()
                self.current, self.capture = None, None
        elif cmd == "ocr":
            ident, path, remove = msg["id"], msg["path"], bool(msg.get("remove"))
            self.last_used = self.clock()
            self._run(lambda: self._read(ident, path, remove), ident)

    def _read(self, ident, path, remove):
        try:
            if self.reader_missing or self.reader_factory is None:
                self.out({"ev": "error", "id": ident, "reason": "setup:" + ",".join(self.reader_missing or ["ocr"])})
                return
            if self.reader is None:
                wanted = "NPU" if self.device == "auto" else self.device
                self.out({"ev": "state", "state": "loading", "device": wanted, "first": False})
                error = None
                for device in dict.fromkeys([wanted, "CPU"]):
                    try:
                        self.reader, self.reader_on = self.reader_factory(device), device
                        break
                    except Exception as e:
                        error = f"{device}: {e}"
                if self.reader is None:
                    self.out({"ev": "error", "id": ident, "reason": error})
                    return
                self.out({"ev": "state", "state": "ready", "device": self.reader_on, "first": False})
            started = time.perf_counter()
            lines = self.reader(path)
            ms = int((time.perf_counter() - started) * 1000)
            self.last_used = self.clock()
            if not lines:
                self.out({"ev": "error", "id": ident, "reason": "empty"})
                return
            self.out({"ev": "read", "id": ident, "text": "\n".join(lines), "lines": len(lines),
                      "device": self.reader_on, "ms": ms})
        finally:
            if remove:
                try:
                    os.unlink(path)
                except OSError:
                    pass

    def _load(self, lang):
        first = self.cache_empty()
        wanted = "NPU" if self.device == "auto" else self.device
        self.out({"ev": "state", "state": "loading", "device": wanted, "first": first})
        error = None
        for device in dict.fromkeys([wanted, "CPU"]):
            try:
                self.models[lang] = self.factories[lang](device)
                self.devices[lang] = device
                break
            except Exception as e:
                error = f"{device}: {e}"
        self.loading.discard(lang)
        self.load_errors[lang] = error
        if lang not in self.models:
            self.out({"ev": "error", "id": None, "reason": error})
            return
        self.out({"ev": "state", "state": "ready", "device": self.devices[lang], "first": False})

    def _recognise(self, ident, audio, lang="multi"):
        if lang not in self.models:
            if lang not in self.loading:
                self.loading.add(lang)
                self._load(lang)
            if lang not in self.models:
                self.out({"ev": "error", "id": ident, "reason": self.load_errors.get(lang) or "no recogniser"})
                return
        started = time.perf_counter()
        text = self.models[lang](audio)
        ms = int((time.perf_counter() - started) * 1000)
        self.last_used = self.clock()
        self.out({"ev": "text", "id": ident, "text": text, "device": self.devices[lang], "ms": ms})

    def tick(self):
        """End a forgotten capture; drop the model after idle_unload
        seconds unused."""
        if self.capture is not None and self.clock() - self.capture_started > CAPTURE_LIMIT:
            self.capture.cancel()
            self.out({"ev": "error", "id": self.current, "reason": "timeout"})
            self.current, self.capture = None, None
        if (self.models and self.capture is None and self.busy == 0
                and self.clock() - self.last_used > self.idle_unload):
            device = next(iter(self.devices.values()), None)
            self.models.clear()
            self.out({"ev": "state", "state": "unloaded", "device": device, "first": False})
        if (self.reader is not None and self.busy == 0
                and self.clock() - self.last_used > self.idle_unload):
            self.reader = None


def parakeet_factory(device):
    # run with -I, which leaves the script's own directory off the path
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from parakeet import Parakeet

    rec = Parakeet(device, MODELS, CACHE)
    # the first inference pays for allocations; pay it while loading
    rec(np.zeros(SR, np.float32))
    return rec


def english_factory(device):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from parakeet import Parakeet

    rec = Parakeet(device, MODELS_EN, CACHE, vocab="parakeet_vocab.json")
    rec(np.zeros(SR, np.float32))
    return rec


def english_missing(models=MODELS_EN):
    found = all(os.path.exists(os.path.join(models, f)) for f in ("parakeet_encoder.xml", "parakeet_encoder.bin"))
    return [] if found else ["model-en"]


def ocr_factory(device):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from ocr import Ocr

    return Ocr(device, cache=CACHE)


def ocr_missing():
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import ocr

    return ocr.missing()


def main():
    lock = threading.Lock()

    def out(event):
        with lock:
            sys.stdout.write(json.dumps(event, ensure_ascii=False) + "\n")
            sys.stdout.flush()

    args = sys.argv[1:]
    if args and args[0] in ("--file", "--selftest"):  # (voice)
        rec_started = time.perf_counter()
        english = args[-1] == "en"
        args = args[:-1] if english else args
        rec = (english_factory if english else parakeet_factory)(args[2] if len(args) > 2 else "NPU")
        print(f"load {time.perf_counter() - rec_started:.2f} s on {rec.device}", flush=True)
        audio = FileCapture(args[1]).stop() if args[0] == "--file" else np.zeros(SR, np.float32)
        t = time.perf_counter()
        text = rec(audio)
        print(f"{(time.perf_counter() - t) * 1000:.0f} ms | {text}", flush=True)
        return

    if args and args[0] == "--ocr-selftest":
        started = time.perf_counter()
        reader = ocr_factory(args[1] if len(args) > 1 else "NPU")
        reader.compile_all()
        print(f"reader: load {time.perf_counter() - started:.2f} s on {reader.device}", flush=True)
        return
    if args and args[0] == "--ocr":
        started = time.perf_counter()
        reader = ocr_factory(args[2] if len(args) > 2 else "NPU")
        print(f"load {time.perf_counter() - started:.2f} s on {reader.device}", flush=True)
        for _ in range(2):
            t = time.perf_counter()
            lines = reader(args[1])
            print(f"{(time.perf_counter() - t) * 1000:.0f} ms, {len(lines)} lines", flush=True)
        print("\n".join(lines), flush=True)
        return

    serve(Helper(parakeet_factory, PwCapture, out, missing=preflight(),
                 reader_factory=ocr_factory, reader_missing=ocr_missing(),
                 english_factory=english_factory, english_missing=english_missing()), sys.stdin)


def serve(helper, stream):
    """Handle the commands on `stream` until it closes, ticking the idle
    timer every second. Lines are read on a thread: select() on a buffered
    stream misses a second line that arrived with the first."""
    lines = queue.Queue()

    def read():
        for line in stream:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=read, daemon=True).start()
    while True:
        try:
            line = lines.get(timeout=1.0)
        except queue.Empty:
            helper.tick()
            continue
        if line is None:
            break
        try:
            helper.handle(json.loads(line))
        except (ValueError, KeyError, TypeError) as e:
            helper.out({"ev": "error", "id": None, "reason": f"bad command: {e}"})
        except Exception as e:  # pw-record gone, a broken pipe…: keep serving
            helper.out({"ev": "error", "id": None, "reason": f"{type(e).__name__}: {e}"})
        helper.tick()
    if helper.capture is not None:
        helper.capture.cancel()


if __name__ == "__main__":
    main()
