//! The voice helper (`ai/island_ai.py`) seen from the island: a child
//! process spawned on first use, commands written to its stdin, its JSON
//! lines read on a thread and handed to the event loop through `sink`.
//! Nothing here waits on the child from the UI thread.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// the model: loading (`first`: compiling for the first time) or not
    State { loading: bool, first: bool, device: String },
    Level { id: u64, rms: f64 },
    Text { id: u64, text: String, device: String, ms: u64 },
    Error { id: Option<u64>, reason: String },
    /// helper `generation` is gone; the next command starts another
    Exited(u64),
    /// typing request `id`'s text into the window failed (from `voice_type`)
    TypeFailed { id: u64, reason: String },
    /// the text in request `id`'s picture
    Read { id: u64, text: String },
    /// a rectangle of the screen was asked for (from `screen_text`)
    Selected(crate::screen_text::Selection),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Start(u64),
    /// a hold for the English model
    StartEnglish(u64),
    Stop(u64),
    Cancel(u64),
    /// read the text in the picture at this path; true: then remove it
    Read(u64, PathBuf, bool),
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// One line from the helper; None for anything that is not an event.
pub fn parse(line: &str) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let id = || v.get("id").and_then(|x| x.as_u64());
    Some(match v.get("ev")?.as_str()? {
        "state" => Event::State {
            loading: text("state")? == "loading",
            first: v.get("first").and_then(|x| x.as_bool()).unwrap_or(false),
            device: text("device").unwrap_or_default(),
        },
        "level" => Event::Level { id: id()?, rms: v.get("rms")?.as_f64()? },
        "text" => Event::Text {
            id: id()?,
            text: text("text")?,
            device: text("device").unwrap_or_default(),
            ms: v.get("ms").and_then(|x| x.as_u64()).unwrap_or(0),
        },
        "read" => Event::Read { id: id()?, text: text("text")? },
        "error" => Event::Error { id: id(), reason: text("reason").unwrap_or_default() },
        _ => return None,
    })
}

/// What to run when voice input is not set up yet (with the repository
/// this island was built from).
pub fn setup_hint() -> String {
    let script = format!("{}/scripts/voice-setup.sh", env!("CARGO_MANIFEST_DIR"));
    let home = std::env::var("HOME").unwrap_or_default();
    match script.strip_prefix(&home).filter(|_| !home.is_empty()) {
        Some(rest) => format!("sh ~{rest}"),
        None => format!("sh {script}"),
    }
}

pub struct Worker {
    argv: Vec<OsString>,
    sink: Sink,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    device: String,
    idle_unload: f64,
    /// counts helpers started, so a late `Exited` names the one it was about
    generation: u64,
}

impl Worker {
    pub fn new(sink: Sink) -> Worker {
        let ai = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/share/island-shell/ai");
        Worker::with_command(sink, vec![ai.join("venv/bin/python").into(), "-I".into(), ai.join("island_ai.py").into()])
    }

    pub fn with_command(sink: Sink, argv: Vec<OsString>) -> Worker {
        Worker { argv, sink, child: None, stdin: None, device: "NPU".into(), idle_unload: 300.0, generation: 0 }
    }

    /// Write `cmd`, starting the helper first if it is not running.
    /// `Err("setup")`: the helper or its venv is not installed.
    pub fn send(&mut self, cmd: Cmd) -> Result<(), String> {
        self.ensure()?;
        let line = match cmd {
            Cmd::Start(id) => format!(r#"{{"cmd":"start","id":{id}}}"#),
            Cmd::StartEnglish(id) => format!(r#"{{"cmd":"start","id":{id},"lang":"en"}}"#),
            Cmd::Stop(id) => format!(r#"{{"cmd":"stop","id":{id}}}"#),
            Cmd::Cancel(id) => format!(r#"{{"cmd":"cancel","id":{id}}}"#),
            Cmd::Read(id, path, remove) => serde_json::json!({"cmd": "ocr", "id": id, "path": path, "remove": remove}).to_string(),
        };
        // a helper that has just died may not be reaped yet, so it still
        // looked alive: the write fails, and a new one takes the command
        self.write(&line).or_else(|_| {
            self.ensure()?;
            self.write(&line)
        })
    }

    /// The device and idle timeout, now and for every helper started later.
    pub fn configure(&mut self, device: &str, idle_unload: f64) {
        self.device = device.to_string();
        self.idle_unload = idle_unload;
        if self.alive() {
            let line = self.config_line();
            let _ = self.write(&line);
        }
    }

    /// The helper running now (or last).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Kill a helper that stopped answering; the next command starts a new one.
    pub fn restart(&mut self) {
        self.stdin = None;
        if let Some(child) = self.child.take() {
            reap(child);
        }
    }

    fn config_line(&self) -> String {
        serde_json::json!({"cmd": "config", "device": self.device, "idle_unload": self.idle_unload}).to_string()
    }

    fn alive(&mut self) -> bool {
        // (try_wait also reaps a helper that has exited)
        self.stdin.is_some() && self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn write(&mut self, line: &str) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("helper not running")?;
        if let Err(e) = stdin.write_all(line.as_bytes()).and_then(|_| stdin.write_all(b"\n")).and_then(|_| stdin.flush()) {
            // gone: the next command starts it again
            self.stdin = None;
            return Err(format!("helper: {e}"));
        }
        Ok(())
    }

    fn ensure(&mut self) -> Result<(), String> {
        if self.alive() {
            return Ok(());
        }
        if let Some(old) = self.child.take() {
            reap(old);
        }
        self.stdin = None;
        let installed = self.argv.iter().map(PathBuf::from).filter(|p| p.is_absolute()).all(|p| p.exists());
        let (program, args) = self.argv.split_first().ok_or("setup")?;
        if !installed {
            return Err("setup".into());
        }
        let mut child = Command::new(program).args(args)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().map_err(|e| format!("helper: {e}"))?;
        let stdout = child.stdout.take().ok_or("helper: no stdout")?;
        let sink = self.sink.clone();
        self.generation += 1;
        let generation = self.generation;
        std::thread::Builder::new().name("voice-helper".into()).spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(event) = parse(&line) {
                    sink(event);
                }
            }
            sink(Event::Exited(generation));
        }).map_err(|e| format!("helper: {e}"))?;
        self.stdin = child.stdin.take();
        self.child = Some(child);
        let config = self.config_line();
        self.write(&config)
    }
}

/// Kill `child` and wait for it on a thread (never on the UI's).
fn reap(mut child: Child) {
    let _ = child.kill();
    let _ = std::thread::Builder::new().name("voice-reap".into()).spawn(move || { let _ = child.wait(); });
}

impl Drop for Worker {
    fn drop(&mut self) {
        // closing stdin ends the helper's loop; kill in case it is stuck
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::time::Duration;

    fn channel() -> (Sink, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        (Arc::new(move |e| { let _ = tx.lock().unwrap().send(e); }), rx)
    }

    #[test]
    fn parses_the_helpers_lines() {
        assert_eq!(parse(r#"{"ev": "state", "state": "loading", "device": "NPU", "first": true}"#),
            Some(Event::State { loading: true, first: true, device: "NPU".into() }));
        assert_eq!(parse(r#"{"ev":"state","state":"ready","device":"CPU","first":false}"#),
            Some(Event::State { loading: false, first: false, device: "CPU".into() }));
        assert_eq!(parse(r#"{"ev":"level","id":3,"rms":0.42}"#), Some(Event::Level { id: 3, rms: 0.42 }));
        assert_eq!(parse(r#"{"ev":"text","id":3,"text":"Дальше.","device":"NPU","ms":201}"#),
            Some(Event::Text { id: 3, text: "Дальше.".into(), device: "NPU".into(), ms: 201 }));
        assert_eq!(parse(r#"{"ev":"error","id":null,"reason":"NPU: broken"}"#),
            Some(Event::Error { id: None, reason: "NPU: broken".into() }));
        assert_eq!(parse(r#"{"ev":"error","id":4,"reason":"empty"}"#), Some(Event::Error { id: Some(4), reason: "empty".into() }));
        assert_eq!(parse(r#"{"ev":"read","id":9,"text":"Привет\nмир","lines":2,"device":"NPU","ms":480}"#),
            Some(Event::Read { id: 9, text: "Привет\nмир".into() }));
        assert_eq!(parse("load 1.5 s on NPU"), None);
        assert_eq!(parse(r#"{"ev":"what"}"#), None);
    }

    #[test]
    fn missing_helper_reports_setup() {
        let (sink, _rx) = channel();
        let dir = std::env::temp_dir().join(format!("island-voice-missing-{}", std::process::id()));
        let mut worker = Worker::with_command(sink, vec![dir.join("venv/bin/python").into(), "-I".into(), dir.join("island_ai.py").into()]);
        assert_eq!(worker.send(Cmd::Start(1)), Err("setup".into()));
    }

    #[test]
    fn each_helper_has_its_own_generation() {
        let (sink, rx) = channel();
        let argv: Vec<OsString> = vec!["/bin/sh".into(), "-c".into(), "read a; read b; exit 3".into()];
        let mut worker = Worker::with_command(sink, argv);
        worker.send(Cmd::Start(1)).unwrap();
        let first = worker.generation();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Exited(first)));
        worker.send(Cmd::Start(2)).unwrap();
        assert_ne!(worker.generation(), first);
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Exited(worker.generation())));
    }

    #[test]
    fn a_hung_helper_is_killed_and_replaced() {
        let (sink, rx) = channel();
        let argv: Vec<OsString> = vec!["/bin/sh".into(), "-c".into(), "while read l; do :; done; sleep 30".into()];
        let mut worker = Worker::with_command(sink, argv);
        worker.send(Cmd::Start(1)).unwrap();
        let first = worker.generation();
        worker.restart();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Exited(first)));
        worker.send(Cmd::Start(2)).unwrap();
        assert_ne!(worker.generation(), first);
    }

    #[test]
    fn helper_exit_fails_pending_and_respawns() {
        let (sink, rx) = channel();
        // reads the config line and one command, then dies
        let argv: Vec<OsString> = vec!["/bin/sh".into(), "-c".into(), "read a; read b; exit 3".into()];
        let mut worker = Worker::with_command(sink, argv);
        assert_eq!(worker.send(Cmd::Start(1)), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Exited(worker.generation())));
        assert_eq!(worker.send(Cmd::Start(2)), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(Event::Exited(worker.generation())));
    }

    #[test]
    fn commands_are_json_lines() {
        let (sink, rx) = channel();
        // echo every line back as a helper error, so the test can read them
        let script = r#"while read l; do printf '{"ev":"error","id":null,"reason":%s}\n' "$(printf %s "$l" | sed 's/"/\\"/g; s/^/"/; s/$/"/')"; done"#;
        let mut worker = Worker::with_command(sink, vec!["/bin/sh".into(), "-c".into(), script.into()]);
        worker.configure("CPU", 120.0);
        worker.send(Cmd::Stop(9)).unwrap();
        let reasons: Vec<String> = (0..2).map(|_| match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Event::Error { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(reasons[0], r#"{"cmd":"config","device":"CPU","idle_unload":120.0}"#);
        assert_eq!(reasons[1], r#"{"cmd":"stop","id":9}"#);
        worker.send(Cmd::StartEnglish(11)).unwrap();
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Event::Error { reason, .. }) => assert_eq!(reason, r#"{"cmd":"start","id":11,"lang":"en"}"#),
            other => panic!("{other:?}"),
        }
        worker.send(Cmd::Read(10, "/run/user/1000/x.ppm".into(), true)).unwrap();
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Event::Error { reason, .. }) => assert_eq!(reason, r#"{"cmd":"ocr","id":10,"path":"/run/user/1000/x.ppm","remove":true}"#),
            other => panic!("{other:?}"),
        }
    }
}
