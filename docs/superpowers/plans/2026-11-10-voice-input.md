# Voice Input and Voice Control Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Hold the Copilot key, speak, release: the island runs a recognised command or types the text, with speech recognised by Parakeet TDT v3 on the NPU.

**Architecture:** A Python helper `island-ai` (OpenVINO, its own venv) owns the microphone and the model and talks JSON lines over stdin/stdout to the island, which spawns it lazily as a child. The island owns everything else: the key hold (exclusive keyboard focus + modifier release), the pure command matcher, executing intents through existing code paths, the pill and the frame glow, and typing via `wtype`.

**Tech Stack:** Rust (smithay-client-toolkit, cairo/pango, calloop), Python 3.13 + `openvino` 2026.4 + numpy, `pw-record`, `wtype`, `wl-copy`/`wl-paste`.

**Spec:** `docs/superpowers/specs/2026-11-09-voice-input-design.md`

## Global Constraints

- Model: Parakeet TDT 0.6B v3 OpenVINO IR at `~/.cache/island-shell/models/parakeet-tdt-0.6b-v3-ov` (HF `FluidInference/parakeet-tdt-0.6b-v3-ov`); encoder on `voice_device` (default NPU), mel/decoder/joint on CPU; OpenVINO `CACHE_DIR` = `~/.cache/island-shell/ov`.
- Static 15 s window (240000 samples at 16 kHz); longer audio → 15 s windows with 3 s overlap, texts joined.
- Venv: `~/.local/share/island-shell/ai/venv`; helper code installed to `~/.local/share/island-shell/ai/`.
- Capture: `pw-record --rate 16000 --channels 1 --format s16 -P '{ application.name = "island-voice" }' -` (raw to stdout); the mic dot ignores `application.name == "island-voice"`.
- Tap threshold 0.3 s (shorter = cancel, nothing shown but a flicker); hold cap 60 s; idle unload default 300 s.
- Key: Copilot = Super_L + Shift_L + XF86TouchpadOff; niri `Mod+Shift+XF86TouchpadOff repeat=false { spawn "island-shell" "voice" "start"; }`.
- A command must be the whole utterance (fillers «пожалуйста», «ну», «а», trailing punctuation allowed); «напечатай …» forces typing; an unresolved «открой X» shows «Не нашёл «X»» and types nothing.
- «заметка: …» → `~/Documents/notes/Входящие.md`; «заметка в <pad>: …» → existing pad whose title matches.
- Logout needs confirmation (a second hold saying «да», or a click on the pill within 5 s).
- Copy in Russian, as in the spec («Не расслышал», «первая загрузка», «CPU»). Code, comments, commits in English. Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never block the UI thread: no process waits, file I/O or model work in paint/input handlers; worker replies wake the event loop.
- Python runs with `-I`.

## Review Focus

1. Releasing the key before the island gets keyboard focus (a very fast tap, or a slow compositor) — must cancel, not hang listening. Test in Task 3 (`tap_before_focus_cancels`) and Task 5 manual check.
2. The helper not installed / venv missing / model missing — a clear pill with the setup command, never a crash or a silent nothing. Test in Task 4 (`missing_helper_reports_setup`).
3. The helper dying mid-hold (OOM, NPU driver error) — pill fails with the reason, next press respawns it. Test in Task 4 (`helper_exit_fails_pending_and_respawns`).
4. Typing when focus has not come back yet / `wtype` failing — text must not be lost: clipboard fallback. Test in Task 5 (`typing_falls_back_to_clipboard`, unit test of the decision function).
5. Pressing again while still recognising the previous phrase — the new hold starts cleanly, the late result of the old one is dropped (request IDs). Test in Task 3 (`stale_result_is_ignored`).

---

### Task 1: `island-ai` helper and its setup

**Files:**
- Create: `ai/island_ai.py` (protocol loop, capture, idle unload)
- Create: `ai/parakeet.py` (the recogniser, from `~/.cache/island-shell/spike/bench.py`'s `Parakeet`, plus windowing)
- Create: `ai/test_island_ai.py` (unittest, no model, no microphone)
- Create: `scripts/voice-setup.sh` (non-root: venv, pip, model download, first compile)
- Modify: `scripts/install.sh` (install `ai/*.py` to `~/.local/share/island-shell/ai/`)

**Interfaces:**
- Produces (stdin, one JSON object per line): `{"cmd":"start","id":N}`, `{"cmd":"stop","id":N}`, `{"cmd":"cancel","id":N}`, `{"cmd":"config","device":"NPU|CPU|GPU|auto","idle_unload":300}`.
- Produces (stdout): `{"ev":"state","state":"loading|ready|unloaded","device":"NPU","first":bool}` (`first`: no compiled cache yet), `{"ev":"level","id":N,"rms":0..1}` at ~30 Hz while capturing, `{"ev":"text","id":N,"text":"…","device":"NPU","ms":int}`, `{"ev":"error","id":N|null,"reason":"…"}`.
- `parakeet.Parakeet(device: str, models: str, cache: str)` with `__call__(audio: np.ndarray[float32]) -> str`; `parakeet.windows(n: int) -> list[tuple[int,int]]` (start, end sample indices).
- `island_ai.Helper(recogniser_factory, capture_factory, out)` with `handle(msg: dict) -> None` and `tick(now: float) -> None` (idle unload), so tests drive it without threads.

- [ ] **Step 1: Write failing tests** in `ai/test_island_ai.py`:
  - `test_windows_short`: `windows(5*16000) == [(0, 80000)]`.
  - `test_windows_long`: `windows(30*16000) == [(0,240000),(192000,432000),(384000,480000)]` (15 s windows, 3 s overlap).
  - `test_start_stop_emits_text`: fake capture yields 1 s of samples, fake recogniser returns `"привет"`; `handle(start id=1)`, `handle(stop id=1)` → output contains `{"ev":"text","id":1,"text":"привет",...}`.
  - `test_cancel_emits_nothing`: start then cancel → no `text` event.
  - `test_stop_unknown_id_is_ignored`: stop id=2 after start id=1 → no text for 2.
  - `test_recogniser_loads_lazily_and_unloads`: no factory call before the first `start`; `state loading` then `ready`; `tick(now + idle_unload + 1)` → `state unloaded` and the recogniser dropped.
  - `test_empty_audio_is_error`: stop with < 0.2 s of audio → `{"ev":"error","reason":"empty"}`.
  - `test_npu_failure_falls_back_to_cpu`: factory raises for "NPU", succeeds for "CPU" → `state ready device CPU`, text still produced.
- [ ] **Step 2: Run** `~/.local/share/island-shell/ai/venv/bin/python -I -m unittest discover -s ai -v` — expect failures (modules missing).
- [ ] **Step 3: Implement** `ai/parakeet.py` (move the spike's `Parakeet`; join window texts, dropping a duplicated word at a seam) and `ai/island_ai.py`: main reads stdin lines on the main thread; capture runs `pw-record` (constraint above) on a reader thread that appends to a buffer and emits `level`; the model loads on a background thread at the first `start` (emitting `state`), and `stop` waits for it; recognition runs off the stdin thread so `cancel`/next `start` stay responsive; stdout writes are under a lock and flushed. `first` = `CACHE_DIR` has no `*.blob`.
- [ ] **Step 4: Run** the unittest command — all pass.
- [ ] **Step 5: Write `scripts/voice-setup.sh`** (sh, set -eu, idempotent): create venv if missing, `pip install openvino numpy huggingface_hub`, download the model with `huggingface_hub.snapshot_download` into the path above, copy `ai/*.py`, then run one silent recognition (`island_ai.py --selftest`) so the first compile happens now and prints its time. Add the `ai/*.py` install lines to `scripts/install.sh`.
- [ ] **Step 6: Verify end to end**: `sh scripts/voice-setup.sh`; then `printf '{"cmd":"start","id":1}\n' …` cannot be timed by hand, so run `python -I ai/island_ai.py --file ~/.cache/island-shell/spike/voice/01.wav` (a debug flag that feeds a WAV instead of `pw-record`) → prints «Таймер на десять минут.» with device NPU and ms < 400.
- [ ] **Step 7: Commit** `ai/ scripts/voice-setup.sh scripts/install.sh` — "Voice helper: Parakeet on the NPU behind a JSON-lines protocol".

### Task 2: The command matcher (`src/voice_intent.rs`)

**Files:**
- Create: `src/voice_intent.rs` (pure; registered in `main.rs`)

**Interfaces:**
- Produces:
```rust
pub enum Level { Set(f64), Step(f64) }            // Set: 0..1, Step: ±0.1
pub enum Intent {
    Timer(String),        // argument for Island::timer_command: "600" | "pomodoro" | "stopwatch" | "cancel" | "pause" | "resume"
    Volume(Level), Brightness(Level), Mute(bool),
    Player(crate::dbus::PlayerCommand),   // PlayPause | Pause | Next | Previous
    Open(usize),          // index into the apps slice passed in
    NotFound(String),     // «открой дверь» → "дверь"
    Radio(crate::network::Kind, bool),
    Dnd(bool), Screenshot, Record(bool),
    Note { pad: Option<String>, text: String },
    Calc(String),         // query for calc::answer, e.g. "23*7"
    Lock, Sleep, Logout,
    Type(String),
}
pub fn interpret(text: &str, apps: &[crate::apps::App]) -> Intent;
pub fn number(words: &[&str]) -> Option<(f64, usize)>;   // value, words consumed
pub fn polish(text: &str) -> String;                       // typed-text replacements
```

- [ ] **Step 1: Write failing tests** (module `tests`), each `assert_eq!` / `matches!` on `interpret` (apps slice built with two fake `App`s named "Firefox" and "Telegram"; add a `#[cfg(test)] App::fake(name)` constructor in `apps.rs` if none exists):
  - spike phrases verbatim: «Таймер на десять минут.» → `Timer("600")`; «Громкость тридцать процентов.» → `Volume(Set(0.30))`; «Открой Фаерфокс.» → `Open(0)`; «Включи вай-фай.» → `Radio(Wifi, true)`; «Заметка купить молоко и хлеб.» → `Note{pad:None,text:"купить молоко и хлеб"}`; «Сколько будет двадцать три умножить на семь?» → `Calc("23*7")`; «Выключи блютуз.» → `Radio(Bluetooth,false)`; «Дальше.» → `Player(Next)`; «Яркость на максимум.» → `Brightness(Set(1.0))`.
  - «Пауза, я подумаю.» → `Type(..)`; «Напечатай открой Firefox» → `Type("открой Firefox")`; «Открой дверь.» → `NotFound("дверь")`; «Привет, я сегодня задержусь» → `Type(..)`.
  - «таймер на полтора часа» → `Timer("5400")`; «таймер на пять минут тридцать секунд» → `Timer("330")`; «помодоро» → `Timer("pomodoro")`; «стоп таймер» → `Timer("cancel")`; «громче» → `Volume(Step(0.1))`; «тише, пожалуйста» → `Volume(Step(-0.1))`; «выключи звук» → `Mute(true)`; «не беспокоить» → `Dnd(true)`; «выключи не беспокоить» → `Dnd(false)`; «запиши экран» → `Record(true)`; «останови запись» → `Record(false)`; «скриншот» → `Screenshot`; «заблокируй» → `Lock`; «выйти из сеанса» → `Logout`; «заметка в покупки: хлеб» → `Note{pad:Some("покупки"),text:"хлеб"}`.
  - English: «open Telegram» → `Open(1)`; «volume thirty» → `Volume(Set(0.3))`; «next» → `Player(Next)`.
  - `number(&["двадцать","три"]) == Some((23.0, 2))`; «сто», «тысяча двести», «полторы», «ноль» covered.
  - `polish("Скинь ссылку на Гетхаб, обнови людьми и включи вай-фай") ` contains "GitHub" and "Wi-Fi" (README via «ридми»/«редми», not «людьми» — do not map ordinary words).
- [ ] **Step 2: Run** `cargo test voice_intent` — fails to compile.
- [ ] **Step 3: Implement**: normalise (lower-case, `ё`→`е`, strip punctuation, drop leading/trailing fillers), check «напечатай» first, then an ordered rule table of verb patterns; app names match through `apps::score` after transliterating the argument (a small Cyrillic→Latin map plus the alias table «фаерфокс/файрфокс»→firefox, «телеграм»→telegram) and trying both forms; Calc via the operator words «плюс/минус/умножить на/разделить на/в степени» into symbols, then require `calc::answer(&query).is_some()`. `polish` = a whole-word replacement table (Firefox, Wi-Fi, Bluetooth, GitHub, README, Telegram, Wayland) extendable from `~/.config/island-shell/voice-words.txt` (`слово = Replacement` lines, loaded by the caller and passed in — add a `polish_with(text, extra: &[(String,String)])` variant; `polish` uses the built-in table only).
- [ ] **Step 4: Run** `cargo test voice_intent` — pass.
- [ ] **Step 5: Commit** — "Voice: rule-based command matcher with Russian numbers".

### Task 3: The voice state machine and its pill (`src/voice.rs`)

**Files:**
- Create: `src/voice.rs` (registered in `main.rs`)

**Interfaces:**
- Consumes: `voice_intent::Intent`.
- Produces:
```rust
pub enum Phase { Idle, Listening, Recognising, Done, Failed }
pub enum Outcome { Ran { symbol: &'static str, text: String }, Typed(String), Confirm(String), Failed(String) }
pub struct Voice { /* id, phase, since, levels: ring of 24 eased bars, caption: Option<String>, outcome */ }
impl Voice {
    pub fn start(&mut self, now: Time) -> u64;            // new request id; Listening
    pub fn focus_seen(&mut self);                         // keyboard enter arrived
    pub fn released(&mut self, now: Time) -> Release;     // Release::Tap (cancel) | Release::Stop(id)
    pub fn holding(&self) -> bool;                        // Listening and focus seen
    pub fn level(&mut self, id: u64, rms: f64, now: Time);
    pub fn state(&mut self, loading: bool, first: bool, cpu: bool);  // caption: «первая загрузка» / «загрузка…» / «CPU»
    pub fn recognised(&mut self, id: u64, now: Time) -> bool;        // false: stale id
    pub fn finish(&mut self, outcome: Outcome, now: Time);           // Done / Failed
    pub fn cancel(&mut self, now: Time);
    pub fn wants_keyboard(&self) -> bool;                 // Listening
    pub fn size(&self, now: Time) -> (f64, f64);          // pill size (w 300..420, h 56; result/fail 92)
    pub fn deadline(&self, now: Time) -> Option<Time>;    // when Done/Failed should fold (0.8 s ran, 0.6 s typed, 1.4 s failed, 5 s confirm)
    pub fn over(&self, now: Time) -> bool;                // past the deadline: retire the pill
    pub fn glow(&self, now: Time) -> Option<crate::edge::Rgb>; // Listening/Recognising: hue cycling blue→purple→pink→orange, 4 s period
    pub fn draw(&self, cr: &Context, renderer: &Renderer, x0: f64, y0: f64, w: f64, h: f64, alpha: f64, now: Time);
}
pub const TAP: f64 = 0.3; pub const MAX_HOLD: f64 = 60.0;
```

- [ ] **Step 1: Write failing tests**: `tap_before_focus_cancels` (start at 0, `released(0.1)` before `focus_seen` → `Release::Tap`, phase Idle); `hold_then_release_stops` (start 0, focus_seen, released(1.2) → `Stop(id)`, phase Recognising); `stale_result_is_ignored` (id1 = start; released; id2 = start; `recognised(id1)` → false; phase stays Listening); `max_hold_stops_by_itself` (`deadline` while Listening = since + 60); `done_folds_after_deadline` (finish Ran at 5.0 → `over(5.79)` false, `over(5.81)` true); `failed_holds_longer` (Failed → over at +1.4); `levels_ease` (level 1.0 then bars approach 1 over ~90 ms, not instantly); `glow_only_while_active` (Some while Listening/Recognising, None when Idle/Done).
- [ ] **Step 2: Run** `cargo test voice::` — fails.
- [ ] **Step 3: Implement**; drawing per the spec's look: `crate::quick::mic` in an orange-tinted `menu_style::well` at left; 24 rounded bars (3 px, gap 3, cyan `#66D9FF` like the equaliser) from eased levels while Listening; a travelling shimmer over the bars while Recognising; result: symbol + the recognised phrase in `Font::Caption` via the pill's two-line style, typed text slides down and fades in its last 0.3 s; Failed: red text, the pill shakes (`menu_style::transformed` offset, 3 cycles, 0.4 s); caption under the bars in `Font::Small` at 0.6 alpha.
- [ ] **Step 4: Run** `cargo test voice::` — pass.
- [ ] **Step 5: Commit** — "Voice: hold state machine, pill drawing and glow colour".

### Task 4: The helper process from the island (`src/voice_worker.rs`)

**Files:**
- Create: `src/voice_worker.rs` (registered in `main.rs`)

**Interfaces:**
- Produces:
```rust
pub enum Event { State { loading: bool, first: bool, device: String }, Level { id: u64, rms: f64 },
                 Text { id: u64, text: String, device: String, ms: u64 }, Error { id: Option<u64>, reason: String },
                 Exited }
pub fn parse(line: &str) -> Option<Event>;
pub struct Worker { /* child, stdin, paths */ }
impl Worker {
    pub fn new(tx: calloop::channel::Sender<Event>) -> Worker;  // spawns nothing yet
    pub fn send(&mut self, cmd: Cmd) -> Result<(), String>;     // spawns on first use; Err("setup") when venv/helper missing
    pub fn configure(&mut self, device: &str, idle_unload: f64);
}
pub enum Cmd { Start(u64), Stop(u64), Cancel(u64) }
pub fn setup_hint() -> &'static str;   // "sh scripts/voice-setup.sh"
```

- [ ] **Step 1: Write failing tests**: `parse` of each event JSON from Task 1's protocol (and garbage → None); `missing_helper_reports_setup` (Worker with paths pointing into a temp dir without a venv → `send(Start)` is `Err("setup")`); `helper_exit_fails_pending_and_respawns` (point the worker at a tiny shell script `read l; exit 3` as the helper: after `send(Start(1))` the channel yields `Exited`; a second `send` spawns again — paths injectable through `Worker::with_command(tx, argv)`).
- [ ] **Step 2: Run** `cargo test voice_worker` — fails.
- [ ] **Step 3: Implement**: spawn `~/.local/share/island-shell/ai/venv/bin/python -I ~/.local/share/island-shell/ai/island_ai.py` with piped stdin/stdout (stderr inherited to the journal), a reader thread parsing lines into the calloop channel, `Exited` when stdout closes; writes to stdin are small and non-blocking enough (pipe buffer) — on `EPIPE` mark dead and respawn on the next send. Send `config` right after spawning.
- [ ] **Step 4: Run** `cargo test voice_worker` — pass.
- [ ] **Step 5: Commit** — "Voice: island-side helper process".

### Task 5: Wiring into the island

**Files:**
- Modify: `src/ctl.rs` (`Command::Voice(String)`, parse `voice start|stop|cancel`, USAGE)
- Modify: `src/activity.rs` (`Event::Voice` — sized by the island, hold ∞, no-op arm in `draw_pill`; `mic_users` skips `application.name == "island-voice"`)
- Modify: `src/island.rs` (field `pub voice: voice::Voice`; `Event::Voice` sizing from `voice.size`; drawing branch like `Event::Tasks` calling `voice.draw`; retire the activity when `voice.over(now)`; `voice.deadline` in the island's deadline; `draw_edges` breathes `voice.glow(now)` when Touch ID is not waiting; Config keys `voice` (bool, default on), `voice_device` (string, default "NPU"), `voice_idle_unload` (seconds, default 300) in `Config`, `KEYS`, `set`, `describe`)
- Modify: `src/app.rs` (worker channel source; `Command::Voice`; keyboard: `set_keyboard_focus` → Exclusive while `voice.wants_keyboard()`, `enter` → `voice.focus_seen()`, `update_modifiers` → release when Shift or Logo is no longer down, Escape in `press_key` → cancel; executing intents; typing)
- Create: `src/voice_type.rs` (typing job: `pub fn plan(launcher_open: bool) -> Route` and `pub fn type_text(text: String, done: Sender<Result<(), String>>)` on a thread)
- Modify: `src/notes.rs` (`Job::Append { pad: Option<String>, line: String }` on the notes worker; `Notes::append(&mut self, pad: Option<&str>, line: &str, now)` — into the in-memory pad when the page has pads loaded, else the job)
- Modify: `~/.config/niri/config.kdl` (binding; user config, not in the repo — show the diff to the user in the final report) and the repo's sway config example if one exists (`grep -rn "bindsym" sway/ config/` to find it)
- Modify: `README.md` ("Configuration" keys, a "Voice" section: setup, the key, the command list), `CLAUDE.md` (a short paragraph on voice, the NPU and `scripts/06-npu.sh` / `scripts/voice-setup.sh`)

**Interfaces:**
- Consumes: everything above. Intent execution (in `App::voice_run(&mut self, intent, now)`):
  - `Timer(arg)` → `island.timer_command(&arg, now)`; `Volume`/`Brightness` → `controls.send(Request::Volume|Brightness(v))`, Step from `island.controls` current value, clamp 0..1; `Mute(m)` → `Request::ToggleMute` only if the current mute differs; `Player(c)` → `dbus::control` on `island.song()` directly (not gated by `accepts_player_clicks`), `track_streak` for Next/Previous; `Open(i)` → `apps::launch(&catalog[i])`; `Radio(kind, on)` → `network::spawn(kind, Action::Power(on), job)` with a fresh job like `connections.rs` builds; `Dnd(b)` → same as `Command::Dnd`; `Screenshot` → `recorder::screenshot(Duration::from_millis(550))`; `Record(b)` → `island.toggle_recording` only when the state differs; `Note` → `island.notes.append`; `Calc(q)` → `calc::answer(&q)`, shown as `Outcome::Ran { text: answer.shown }` held 3 s; `Lock`/`Sleep` → the existing `Command::Lock`/`Sleep` paths; `Logout` → `Outcome::Confirm("Выйти из сеанса? Скажите «да»")`, a following utterance «да» (or a click on the pill) within 5 s sends `Request::Logout`; `NotFound(x)` → `Outcome::Failed(format!("Не нашёл «{x}»"))`; `Type(t)` → `voice_type` with `polish_with(t, extra)`.
- Typing route: launcher open → `Command::Type` path into its query; else drop keyboard interactivity to None, wait 120 ms (calloop Timer), run `wtype -- <text>` on a thread; non-zero exit → clipboard fallback: `wl-paste` saved, `wl-copy <text>`, `wtype -M ctrl -k v -m ctrl` (Ctrl+Shift+V when the focused app id is a terminal: alacritty, foot, kitty — from the compositor's focused window), restore the saved clipboard after 500 ms.

- [ ] **Step 1: Write failing tests**: in `ctl.rs` tests, `voice start|stop|cancel` parse; in `activity.rs`, `mic_users` ignores a stream with `application.name = "island-voice"`; in `voice_type.rs`, `typing_falls_back_to_clipboard` — a pure `fn fallback_keys(app_id: Option<&str>) -> &'static [&'static str]` returns the Ctrl+Shift+V args for "Alacritty" and Ctrl+V for "firefox", and `fn route(launcher_open: bool) -> Route` returns `Route::Launcher` / `Route::Window`; in `island.rs` tests, `voice_pill_opens_and_folds` (an offline island: `voice.start`, `live_activity(Event::Voice)`, advance 0.3 s → the box is at least 300×56; `finish(Ran)`, advance 1.2 s → the activity is gone) and `voice_glow_breathes_round_the_frame` (edge has a breath while Listening, none 1 s after Done); in `notes.rs`, `append_creates_inbox` (temp dir, `Job::Append{pad:None,...}` → `Входящие.md` ends with the line) and `append_to_named_pad` (title match, case-insensitive).
- [ ] **Step 2: Run** `cargo test` — the new tests fail.
- [ ] **Step 3: Implement** the files above. `voice start` when `config.voice` is off replies `error: voice is off`; while Touch ID is active, `voice start` is refused (pill would fight the auth pill). Starting voice closes open modal menus first except the launcher (its query receives the text).
- [ ] **Step 4: Run** `cargo test` and `cargo clippy --release` — all pass, no new warnings.
- [ ] **Step 5: Install and check by hand**: `sh scripts/install.sh`; add the niri binding; hold the key and say «таймер на одну минуту» (timer appears), «громкость двадцать» (side HUD), a sentence into a terminal and into Firefox (typed, Cyrillic intact), a quick tap (nothing happens), a 20 s monologue (two windows joined). Record anything off in the report.
- [ ] **Step 6: Commit** — "Voice: hold the Copilot key to speak a command or type".

### Task 6: Golden scenes

**Files:**
- Modify: `src/island.rs` tests (scene `voice` next to `halo`)
- Create: `tests/golden/voice.png` (via `UPDATE_GOLDEN=1`)

- [ ] **Step 1: Write the test** `the_voice_pill_looks_as_before`: rows at 1.5× like `halo_image`: Listening with levels `[0.2, 0.8, 0.5, …]` fed at fixed times plus the frame glow; Recognising; `Ran { symbol: "timer", text: "Таймер на десять минут" }`; `Failed("Не расслышал")`. Calls `crate::golden::check("voice", &voice_image())`.
- [ ] **Step 2: Run** `UPDATE_GOLDEN=1 cargo test the_voice_pill_looks_as_before`, look at `tests/golden/voice.png` (Read the PNG) and fix anything ugly (overlaps, clipped text, glyph off-pixel); then run without `UPDATE_GOLDEN` — pass.
- [ ] **Step 3: Commit** `tests/golden/voice.png src/island.rs` — "Golden scene for the voice pill".
