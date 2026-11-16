//! Text off the screen: the Copilot key with Ctrl asks for a rectangle
//! (`slurp`), `grim` takes its picture and the helper reads it on the NPU;
//! the text goes to the clipboard. Selecting and capturing wait on
//! processes, so they run on their own thread.

use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    /// the rectangle's picture, a temporary file for the helper to remove
    Captured(PathBuf),
    /// Escape, or a click without a drag
    Cancelled,
    /// a tool that is not installed
    Missing(&'static str),
    Failed(String),
}

/// `slurp` in the island's colours: the screen dims, the rectangle is
/// clear with the equaliser's cyan round it.
pub fn slurp_args() -> [&'static str; 8] {
    ["-b", "00000066", "-c", "66D9FFFF", "-s", "66D9FF1A", "-w", "2"]
}

/// What `slurp` printed and how it ended, as a geometry for `grim -g`.
pub fn geometry(status_ok: bool, stdout: &str) -> Option<String> {
    let geometry = stdout.trim();
    // "x,y wxh"; a click without a drag is a rectangle too small to read
    let (_, size) = geometry.split_once(' ')?;
    let (w, h) = size.split_once('x')?;
    let big = |s: &str| s.parse::<u32>().is_ok_and(|n| n >= 8);
    (status_ok && big(w) && big(h)).then(|| geometry.to_string())
}

/// Ask for a rectangle and take its picture; `done` hears the result on
/// this function's own thread.
pub fn select(id: u64, done: impl FnOnce(Selection) + Send + 'static) {
    let _ = std::thread::Builder::new().name("screen-text".into()).spawn(move || done(capture(id)));
}

fn capture(id: u64) -> Selection {
    let slurp = match Command::new("slurp").args(slurp_args()).stdin(Stdio::null()).stderr(Stdio::null()).output() {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Selection::Missing("slurp"),
        Err(e) => return Selection::Failed(format!("slurp: {e}")),
    };
    let Some(geometry) = geometry(slurp.status.success(), &String::from_utf8_lossy(&slurp.stdout)) else {
        return Selection::Cancelled;
    };
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("island-shell-text-{}-{id}.ppm", std::process::id()));
    // uncompressed: nothing to wait for, and it never leaves the machine's memory
    let grim = Command::new("grim").args(["-t", "ppm", "-g", &geometry]).arg(&path)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output();
    match grim {
        Ok(out) if out.status.success() => Selection::Captured(path),
        Ok(out) => Selection::Failed(format!("grim: {}", String::from_utf8_lossy(&out.stderr).trim())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Selection::Missing("grim"),
        Err(e) => Selection::Failed(format!("grim: {e}")),
    }
}

/// «N строк» with the right ending.
fn lines_word(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, r) if r != 11 => "строка",
        (2..=4, r) if !(12..=14).contains(&r) => "строки",
        _ => "строк",
    }
}

/// The pill's two lines for text that was read and copied: what happened,
/// and how the text begins.
pub fn summary(text: &str) -> (String, String) {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let title = format!("Текст скопирован · {} {}", lines.len(), lines_word(lines.len()));
    (title, lines.first().copied().unwrap_or_default().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_rectangle_is_a_geometry() {
        assert_eq!(geometry(true, "120,340 800x600\n"), Some("120,340 800x600".into()));
    }

    #[test]
    fn escape_or_a_bare_click_selects_nothing() {
        assert_eq!(geometry(false, ""), None);
        assert_eq!(geometry(false, "selection cancelled"), None);
        assert_eq!(geometry(true, "120,340 1x1"), None);
        assert_eq!(geometry(true, "120,340 400x3"), None);
        assert_eq!(geometry(true, "garbage"), None);
    }

    #[test]
    fn the_pill_says_how_much_was_copied_and_how_it_begins() {
        assert_eq!(summary("Привет, мир\n\nвторая строка\n"), ("Текст скопирован · 2 строки".into(), "Привет, мир".into()));
        assert_eq!(summary("one").0, "Текст скопирован · 1 строка");
        assert_eq!(summary("a\nb\nc\nd\ne").0, "Текст скопирован · 5 строк");
        assert_eq!(summary(&"x\n".repeat(11)).0, "Текст скопирован · 11 строк");
        assert_eq!(summary(&"x\n".repeat(21)).0, "Текст скопирован · 21 строка");
        assert_eq!(summary(&"x\n".repeat(112)).0, "Текст скопирован · 112 строк");
    }
}
