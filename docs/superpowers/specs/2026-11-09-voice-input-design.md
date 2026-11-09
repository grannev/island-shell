# Voice input and voice control on the NPU — design

Date: 2026-11-09. Status: agreed in conversation, awaiting approval of this
document.

## Intent

The new laptop (Lenovo ThinkBook X, Intel Core Ultra 9 185H, NPU 3720 at
~11 TOPS, Arc iGPU, 32 GB) has an NPU that sits idle. Research showed the
Meteor Lake NPU is poor at language models but good at always-cheap speech
recognition (a few watts; Parakeet TDT v3 measured at ~25x real time on a
155H NPU). The user wants the island to gain push-to-talk voice: hold the
Copilot key, speak, release — the island either performs a command it
recognises or types the text into the focused window. Everything stays on
the machine.

## Decided with the user

- **Trigger:** hold the Copilot key (it replaces the right Ctrl on this
  keyboard). Measured with wev under niri: it sends **Super_L + Shift_L +
  XF86TouchpadOff** (xkb keycode 201, evdev F23) and the firmware holds the
  chord for as long as the key is held (a 6.6 s hold showed press/release
  6.6 s apart; a tap was 89 ms). No auto-repeat was seen.
- **One key, two outcomes:** recognisable command phrases are executed;
  anything else is typed. Saying «напечатай …» forces the rest to be typed.
- **Command set** — only what the island already does:
  - timer: «таймер на десять минут», «помодоро», «секундомер», «стоп таймер»
    (and pause/resume);
  - sound / brightness: «громкость тридцать», «громче» / «тише», «выключи
    звук» / «включи звук», «яркость на максимум» / «яркость пятьдесят»;
  - music: «пауза», «играй», «дальше» / «следующий», «назад» / «предыдущий»;
  - apps: «открой Firefox» (same desktop-entry search as the launcher);
  - connections: «включи / выключи Wi-Fi», «… Bluetooth», «не беспокоить»
    (on / off);
  - screen: «скриншот», «запиши экран» (and «останови запись»);
  - notes: «заметка: купить молоко» appends a line to a notes pad;
  - calculation: «сколько будет …» answers like the launcher's calculator;
  - session: «заблокируй», «сон»; «выйти из сеанса» asks for confirmation
    (a second hold saying «да», or a click on the pill), like the Control
    Center's confirming second press.
- **Matching is rule-based**, with Russian number words parsed; no language
  model in the command path. English equivalents of the same commands are
  accepted where natural («open Firefox», «volume thirty»).
- **Languages:** Russian and English, mixed allowed.
- **Where text goes:** typed into the window that had focus; if the
  launcher is open, the text goes into its search field instead.
- **Privacy:** recognition is local; nothing is sent anywhere.
- **The NPU is the target** (user, 2026-11-09: "let's try exactly the NPU for
  now"): the model is chosen as the best one *on the NPU*, even if a CPU/GPU
  run would be somewhat more accurate; the setup is built around the NPU
  stack.
- **Fallback:** if the NPU is unavailable (driver, first compilation), the
  recogniser runs on the CPU and the island says so.
- **Rules lifted by the user for this feature:** Python and other tools the
  brief normally forbids at runtime may be used where they give a better
  result.

## Builder's calls already made (by the assistant, not the user)

### Architecture

- **`island-ai`**, a separate Python program (venv under
  `~/.local/share/island-shell/ai/`), started by the island as its own child
  helper on the first voice press (stays in the island's service cgroup,
  default KillMode — it is a helper, not a user application, so it does not
  go through `launch.rs`). It speaks JSON lines over stdin/stdout; the
  island reads them on a worker thread and wakes the event loop (never on
  the paint/input path).
- `island-ai` owns the microphone and the models:
  - `{"cmd":"start"}` → begins capture at once (PipeWire via `pw-record`,
    16 kHz mono s16 from the default source) and emits
    `{"ev":"level","rms":…}` at ~30 Hz for the island's waveform;
  - `{"cmd":"stop"}` → ends capture, transcribes, emits
    `{"ev":"text","text":"…","device":"NPU","ms":…}` or
    `{"ev":"error","reason":"…"}`;
  - `{"cmd":"cancel"}` → drops the audio;
  - `{"ev":"state","state":"loading|ready|cpu-fallback"}` as the model
    loads.
  Capture starts before the model is ready, so a first press never loses
  speech; the model loads in parallel.
- The model is unloaded after `voice_idle_unload` seconds without use
  (default 300); the process then idles with no model in memory. OpenVINO's
  compiled-model cache lives in `~/.cache/island-shell/ov/`, so only the
  very first compilation is slow.
- **The command matcher lives in the island (Rust)**, as a pure function
  `voice::interpret(text, &apps) -> Outcome` (`Outcome::Command(ctl::Command
  | …)`, `Outcome::Type(String)`, `Outcome::Confirm(…)`), so it reuses
  `ctl::Command`, the launcher's app catalogue and `calc.rs`, and is covered
  by plain unit tests. New module `src/voice.rs` holds the state machine,
  matcher and drawing; `src/voice_worker.rs` (or similar) the child process.
- **Model: Parakeet TDT 0.6B v3** (FluidInference's OpenVINO IR,
  CC-BY-4.0), chosen by the spike below over Whisper small / large-v3-turbo.
  `island-ai` implements its 4-model pipeline (mel → encoder → TDT greedy
  decode with decoder + joint) itself; `openvino-genai` is not needed.

### Key handling

- niri: `Mod+Shift+XF86TouchpadOff repeat=false { spawn "island-shell"
  "voice" "start"; }` (exact keysym syntax verified when wiring); sway gets
  the equivalent `bindsym`. New ctl command `voice <start|stop|cancel>`.
- On `voice start` the island starts the helper's capture, takes
  **exclusive keyboard focus** on its layer surface and watches
  `wl_keyboard` modifiers: when Shift or Super is no longer depressed, the
  key was released → `stop`. niri swallows the release of the bound F23
  itself, but modifier state still reaches the focused surface. The
  `enter` event's modifier state covers a release that happened before
  focus arrived.
- A hold shorter than ~0.3 s is a tap: capture is cancelled, nothing shown
  beyond a brief flicker (taps stay free for a later use). Escape during the
  hold cancels. A hold is capped at 60 s.
- Typing: after `stop` the island returns keyboard interactivity to `None`,
  waits for the compositor to give focus back (~50–100 ms, or `leave` +
  a short delay) and runs **`wtype`** with the text (virtual-keyboard
  protocol, which niri supports — wvkbd already uses it; Cyrillic works).
  `wtype` is a short-lived helper child, never on the UI thread.
  If `wtype` exits non-zero (or a later per-app quirk list says it fails
  there), the fallback is the clipboard: save the current clipboard
  (`wl-paste`), `wl-copy` the text, send Ctrl+V (Ctrl+Shift+V for terminals)
  through `wtype -M ctrl …`, then restore the saved clipboard ~0.5 s later.
  *(assistant's call)*

### Matching policy (assistant's call)

- A command must be the **whole utterance** (allowing politeness/filler
  such as «пожалуйста», «ну», trailing punctuation). «пауза, я подумаю» is
  text.
- A phrase that is clearly a command verb with an argument that does not
  resolve («открой дверь» with no such app) is **not typed**: the pill says
  «Не нашёл «дверь»» and nothing goes to the window. «напечатай …» is the way
  to type such a phrase.
- «заметка: …» appends a line to `~/Documents/notes/Входящие.md` (created
  if missing) through the notes worker, so it never races the notes page's
  own 0.6 s save; «заметка в <pad>: …» appends to an existing pad whose
  name matches.

### Look (assistant's call, after Vorssaint / Apple)

- **Listening:** the closed line swells into a pill (min-jerk, ~0.25 s,
  like the Touch ID swell but lower, ~56 px tall): a mic symbol on the
  left, a live waveform of mic levels in the middle (rounded bars in the
  equaliser's family, eased ~90 ms), and the frame's edge light breathes in
  a slow multi-hue gradient round the whole outline (the Apple Intelligence
  glow, through `edge.rs`; a new wave kind). The orange mic LED / dot is
  suppressed for the island's own capture while the pill shows it.
- **Recognising:** the bars settle into a travelling shimmer; the glow
  narrows to the top edge.
- **Command done:** the recognised phrase appears in the pill for ~0.8 s
  with the action's symbol, then the pill folds into whatever the command
  produced (the timer beside the clock, the side HUD for volume, etc.);
  the frame flashes softly.
- **Text typed:** the text appears in the pill and drops out of its lower
  edge towards the window as the pill folds.
- **Not understood / empty / error:** the pill shudders red with «Не
  расслышал» (or the reason), `Wave::Shudder`.
- **CPU fallback / first load:** a small «CPU» or «загрузка…» caption under
  the waveform; nothing blocks.
- Golden scenes for listening, recognising, a command result and the error
  state.

### Setup

- Root step `scripts/06-npu.sh` (the user runs it): add the user to
  `render`, install `wtype` and `libze1`, install Intel's NPU user-space
  driver v1.38.0 from the `ubuntu2404` release tarball (built against glibc
  2.39; Debian 13 has 2.41 — the `ubuntu2604` build may need newer), and
  anything else the spike finds missing.
- Non-root `scripts/` step (or `island-ai setup`): create the venv, install
  `openvino`, `openvino-genai`, `huggingface_hub`, download the chosen model.
- Config keys (island::Config, README "Configuration"): `voice = on|off`
  (default on once set up), `voice_device = auto|NPU|CPU|GPU`,
  `voice_idle_unload = <seconds>`.

## Spike first (throwaway)

Before building the feature: install the stack, record a handful of the
user's Russian / English / mixed phrases (including command phrases), and
measure each candidate model on NPU, CPU and GPU — word error rate by eye,
latency from end of speech to text, first-compile and cached-load times,
package power (RAPL) during recognition. The result picks the model and
default device and is written into this document.

### Spike result (2026-11-10)

14 phrases of the user's voice (9 commands, 2 Russian sentences, 1 English,
2 Russian with English terms; 56 s in all), OpenVINO 2026.4.1, NPU driver
1.38.0, on battery (RAPL is root-only, so battery `power_now` instead).
Bench: `~/.cache/island-shell/spike/bench.py`.

| model | device | first load | cached load | per phrase | whole set | battery |
|---|---|---|---|---|---|---|
| **Parakeet TDT 0.6B v3** | **NPU** | 22 s | **1.4 s** | **170–250 ms** | 2.9 s (19x RT) | **~11 W** |
| Parakeet TDT 0.6B v3 | CPU | 2.8 s | — | ~770 ms | 10.7 s (5x RT) | ~16 W |
| Whisper small int8 | NPU | 25 s | — | 330–560 ms | 5.9 s (9.5x RT) | ~15 W |
| Whisper large-v3-turbo int8 | NPU | 152 s | — | 1.6–2.7 s | 28 s (2x RT) | ~14 W |
| Whisper turbo, FluidInference NPU build | NPU | fails to compile (stateful decoder without `beam_idx`) | | | | |

Quality: Parakeet got every command right and both Russian sentences with
one word wrong each («сдержусь», «сезон»), English perfectly, with
punctuation and capitals. English terms inside Russian come out
transliterated («Фаерфокс», «вай-фай», «блютуз», «Гетхаб», README →
«людьми»). Both Whispers mis-detected the language per utterance
(«Timer for 10 minutes», the English sentence translated into Russian) and
were slower; Whisper wins only on digits («23», «30%»).

**Decision: Parakeet TDT 0.6B v3 on the NPU** (mel, decoder and joint on
the CPU — they are tiny and sequential; the encoder on the NPU), CPU
fallback with the same model. Its window is a static 15 s, so the cost per
phrase is nearly constant; holds longer than 15 s are recognised in
overlapping 15 s windows. Consequences:
- the command matcher accepts the transliterated forms («фаерфокс»,
  «вай-фай», «блютуз») and Russian number words (Parakeet writes numbers
  as words);
- typed text gets a small replacement table for common terms (Firefox,
  Wi-Fi, Bluetooth, GitHub, README…), user-extensible in a config file;
- model on disk 1.2 GB plus a 1.2 GB compiled cache in
  `~/.cache/island-shell/ov`; the first ever press waits ~20 s for
  compilation (the island shows «первая загрузка»), later cold starts
  ~1.4 s, during which audio is already being captured.

## Goals

- Hold-to-talk from anywhere, under niri and sway, with no root at runtime.
- Text from release to typed: target < 1 s for a 5 s phrase once warm.
- Commands feel instant and predictable; the island shows what it did.
- Idle cost ~0: no model in memory after the idle timeout, no capture
  outside a hold, nothing on the paint path.

## Non-goals (for this version)

- Wake word / always-listening.
- Streaming partial text while speaking.
- A language model in the command path, free-form "assistant" questions,
  notification summaries.
- Voice editing of typed text («удали последнее слово»), voice at the lock
  screen.

## Anti-goals (failure even if it works)

- The microphone open outside a hold.
- Text typed into the wrong window, or lost because focus had not returned.
- The UI freezing while a model loads or compiles.
- A misheard phrase logging out or doing anything irreversible without
  confirmation.
- A model staying resident forever and eating memory/battery.

## Left to the builder

Exact pill geometry and timings within the look above; the mic symbol
(SF Symbols PUA code point from the installed fonts); the matcher's rule
format; how `island-ai` is packaged and installed; log/diagnostic output;
how the spike's recordings are made.
