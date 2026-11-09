//! Typing what was said into the focused window: `wtype` through the
//! virtual-keyboard protocol, and when that fails, the clipboard and a
//! paste chord, with the clipboard put back afterwards. Runs on its own
//! thread; nothing here waits on the UI thread.

use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Route {
    /// the launcher is open: into its search field
    Launcher,
    /// the window that had the keyboard before the hold
    Window,
}

pub fn route(launcher_open: bool) -> Route {
    if launcher_open { Route::Launcher } else { Route::Window }
}

/// `wtype` arguments for the paste chord: terminals paste on
/// Ctrl+Shift+V, everything else on Ctrl+V.
pub fn paste_keys(app_id: Option<&str>) -> &'static [&'static str] {
    const TERMINALS: &[&str] = &["alacritty", "foot", "kitty", "wezterm", "org.wezfurlong.wezterm", "ghostty", "com.mitchellh.ghostty",
        "xterm", "org.gnome.terminal", "org.gnome.console", "konsole", "org.kde.konsole"];
    let terminal = app_id.is_some_and(|id| TERMINALS.contains(&id.to_lowercase().as_str()));
    if terminal {
        &["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"]
    } else {
        &["-M", "ctrl", "-k", "v", "-m", "ctrl"]
    }
}

/// `wl-copy -- text` in its own scope, waited for (it forks to serve).
fn copy(text: &str) -> bool {
    let mut command = Command::new("wl-copy");
    command.arg("--").arg(text);
    crate::launch::spawn(&command).and_then(|mut c| c.wait()).is_ok_and(|s| s.success())
}

/// After the paste chord: whether to put the old clipboard back, and what
/// to report. A paste that failed leaves the dictation on the clipboard,
/// so nothing said is lost.
pub fn after_paste(pasted: bool) -> (bool, Result<(), String>) {
    if pasted { (true, Ok(())) } else { (false, Err("Текст в буфере обмена: вставьте его".into())) }
}

fn run(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().is_ok_and(|s| s.success())
}

/// Type `text` into the focused window after `delay` (the keyboard has to
/// get back to it first); `app_id` picks the paste chord should `wtype`
/// fail. Reports the result through `done` from its own thread.
pub fn type_text(text: String, app_id: Option<String>, delay: Duration, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    std::thread::Builder::new().name("voice-type".into()).spawn(move || {
        std::thread::sleep(delay);
        if run("wtype", &["--", &text]) {
            return done(Ok(()));
        }
        // the clipboard, put back after the paste (text only: wl-copy serves
        // it from its own scope, so it outlives an island restart)
        let saved = Command::new("wl-paste").args(["--no-newline", "--type", "text/plain;charset=utf-8"])
            .stderr(Stdio::null()).output().ok()
            .filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok());
        if !copy(&text) {
            return done(Err("wtype и wl-copy недоступны".into()));
        }
        std::thread::sleep(Duration::from_millis(60));
        let pasted = run("wtype", paste_keys(app_id.as_deref()));
        let (restore, result) = after_paste(pasted);
        if restore {
            std::thread::sleep(Duration::from_millis(500));
            if let Some(previous) = saved {
                copy(&previous);
            }
        }
        done(result)
    }).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_paste_leaves_the_text_on_the_clipboard() {
        // pasted: the old clipboard comes back
        assert_eq!(after_paste(true), (true, Ok(())));
        // not pasted: the dictation stays where the user can paste it
        assert_eq!(after_paste(false), (false, Err("Текст в буфере обмена: вставьте его".into())));
    }

    #[test]
    fn the_launcher_takes_the_text_when_open() {
        assert_eq!(route(true), Route::Launcher);
        assert_eq!(route(false), Route::Window);
    }

    #[test]
    fn typing_falls_back_to_clipboard_with_the_right_chord() {
        assert_eq!(paste_keys(Some("Alacritty")), &["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"]);
        assert_eq!(paste_keys(Some("foot")), paste_keys(Some("kitty")));
        assert_eq!(paste_keys(Some("firefox")), &["-M", "ctrl", "-k", "v", "-m", "ctrl"]);
        assert_eq!(paste_keys(None), paste_keys(Some("firefox")));
    }
}
