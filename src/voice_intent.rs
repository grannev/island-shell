//! What a recognised utterance asks for: a command the island already
//! knows, or text to type. Rules, not a language model: a command must be
//! the whole utterance, so dictation that merely starts like one is typed.

use crate::apps::App;
use crate::dbus::PlayerCommand;
use crate::network::Kind;

#[derive(Clone, Debug, PartialEq)]
pub enum Level {
    /// an absolute level, 0..1
    Set(f64),
    /// a step up or down, ±0.1
    Step(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// an argument for `Island::timer_command`: seconds, "pomodoro",
    /// "stopwatch", "cancel", "pause", "resume"
    Timer(String),
    Volume(Level),
    Brightness(Level),
    Mute(bool),
    Player(PlayerCommand),
    /// an index into the apps passed in
    Open(usize),
    /// «открой дверь» with no such application: "дверь"
    NotFound(String),
    Radio(Kind, bool),
    Dnd(bool),
    Screenshot,
    Record(bool),
    /// `pad`: the pad named after «в»; `plain`: everything after «заметка»,
    /// for when no pad has that name
    Note { pad: Option<String>, text: String, plain: String },
    /// a query for `calc::answer`, e.g. "23*7"
    Calc(String),
    Lock,
    Sleep,
    Logout,
    Type(String),
}

/// What `text` asks for. `apps` is the launcher's catalogue.
pub fn interpret(text: &str, apps: &[App]) -> Intent {
    if let Some(rest) = after_head(text, &["напечатай"]) {
        return Intent::Type(rest.to_string());
    }
    if let Some(note) = note(text) {
        return note;
    }
    let owned = normalise(text);
    let w: Vec<&str> = owned.iter().map(String::as_str).collect();
    command(&w, apps).unwrap_or_else(|| Intent::Type(text.trim().to_string()))
}

fn command(w: &[&str], apps: &[App]) -> Option<Intent> {
    if w.is_empty() {
        return None;
    }
    if let Some(c) = calc(w) {
        return Some(c);
    }
    if let Some(t) = timer(w) {
        return Some(Intent::Timer(t));
    }
    if let Some(i) = level(w) {
        return Some(i);
    }
    let fixed: &[(&[&str], Intent)] = &[
        (&["пауза"], Intent::Player(PlayerCommand::Pause)),
        (&["поставь", "на", "паузу"], Intent::Player(PlayerCommand::Pause)),
        (&["pause"], Intent::Player(PlayerCommand::Pause)),
        (&["играй"], Intent::Player(PlayerCommand::PlayPause)),
        (&["продолжи"], Intent::Player(PlayerCommand::PlayPause)),
        (&["включи", "музыку"], Intent::Player(PlayerCommand::PlayPause)),
        (&["play"], Intent::Player(PlayerCommand::PlayPause)),
        (&["дальше"], Intent::Player(PlayerCommand::Next)),
        (&["следующий"], Intent::Player(PlayerCommand::Next)),
        (&["следующая"], Intent::Player(PlayerCommand::Next)),
        (&["следующий", "трек"], Intent::Player(PlayerCommand::Next)),
        (&["следующая", "песня"], Intent::Player(PlayerCommand::Next)),
        (&["next"], Intent::Player(PlayerCommand::Next)),
        (&["next", "track"], Intent::Player(PlayerCommand::Next)),
        (&["назад"], Intent::Player(PlayerCommand::Previous)),
        (&["предыдущий"], Intent::Player(PlayerCommand::Previous)),
        (&["предыдущая"], Intent::Player(PlayerCommand::Previous)),
        (&["предыдущий", "трек"], Intent::Player(PlayerCommand::Previous)),
        (&["previous"], Intent::Player(PlayerCommand::Previous)),
        (&["не", "беспокоить"], Intent::Dnd(true)),
        (&["режим", "не", "беспокоить"], Intent::Dnd(true)),
        (&["включи", "не", "беспокоить"], Intent::Dnd(true)),
        (&["выключи", "не", "беспокоить"], Intent::Dnd(false)),
        (&["отключи", "не", "беспокоить"], Intent::Dnd(false)),
        (&["do", "not", "disturb"], Intent::Dnd(true)),
        (&["скриншот"], Intent::Screenshot),
        (&["сделай", "скриншот"], Intent::Screenshot),
        (&["снимок", "экрана"], Intent::Screenshot),
        (&["screenshot"], Intent::Screenshot),
        (&["take", "a", "screenshot"], Intent::Screenshot),
        (&["запиши", "экран"], Intent::Record(true)),
        (&["запись", "экрана"], Intent::Record(true)),
        (&["начни", "запись"], Intent::Record(true)),
        (&["record", "the", "screen"], Intent::Record(true)),
        (&["останови", "запись"], Intent::Record(false)),
        (&["стоп", "запись"], Intent::Record(false)),
        (&["закончи", "запись"], Intent::Record(false)),
        (&["stop", "recording"], Intent::Record(false)),
        (&["заблокируй"], Intent::Lock),
        (&["заблокируй", "экран"], Intent::Lock),
        (&["заблокировать"], Intent::Lock),
        (&["блокировка"], Intent::Lock),
        (&["lock"], Intent::Lock),
        (&["lock", "the", "screen"], Intent::Lock),
        (&["сон"], Intent::Sleep),
        (&["спящий", "режим"], Intent::Sleep),
        (&["усни"], Intent::Sleep),
        (&["sleep"], Intent::Sleep),
        (&["выйти", "из", "сеанса"], Intent::Logout),
        (&["выйди", "из", "сеанса"], Intent::Logout),
        (&["выход", "из", "сеанса"], Intent::Logout),
        (&["выйти", "из", "системы"], Intent::Logout),
        (&["log", "out"], Intent::Logout),
        (&["logout"], Intent::Logout),
    ];
    if let Some((_, intent)) = fixed.iter().find(|(words, _)| *words == w) {
        return Some(intent.clone());
    }
    if let Some(r) = radio(w) {
        return Some(r);
    }
    if let ([verb], rest) = w.split_at(1) {
        if matches!(*verb, "открой" | "запусти" | "open" | "launch") && !rest.is_empty() {
            let name = rest.join(" ");
            return Some(match find_app(&name, apps) {
                Some(i) => Intent::Open(i),
                None => Intent::NotFound(name),
            });
        }
    }
    None
}

// ---- words -------------------------------------------------------------

const FILLERS: &[&str] = &["ну", "а", "так", "пожалуйста", "please", "окей", "ok", "okay"];

/// Lower-case words without punctuation; a decimal point between digits
/// and a percent sign stay, fillers at either end go.
fn normalise(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.to_lowercase().replace('ё', "е").chars().collect();
    let mut clean = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let digit_around = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(|c| c.is_ascii_digit());
        if c.is_alphanumeric() || c == '%' || c == '-' {
            clean.push(c);
        } else if (c == '.' || c == ',') && digit_around(i.checked_sub(1)) && digit_around(Some(i + 1)) {
            clean.push('.');
        } else {
            clean.push(' ');
        }
    }
    let mut words: Vec<String> = clean.split_whitespace().map(|w| w.trim_matches('-').to_string()).filter(|w| !w.is_empty()).collect();
    while words.first().is_some_and(|w| FILLERS.contains(&w.as_str())) {
        words.remove(0);
    }
    while words.last().is_some_and(|w| FILLERS.contains(&w.as_str())) {
        words.pop();
    }
    words
}

/// The original text after its first word when that word is one of
/// `heads` (case-insensitive), with the separators after it dropped.
fn after_head<'a>(text: &'a str, heads: &[&str]) -> Option<&'a str> {
    let t = text.trim_start();
    let end = t.find(|c: char| !c.is_alphanumeric()).unwrap_or(t.len());
    let first = t[..end].to_lowercase().replace('ё', "е");
    heads.contains(&first.as_str()).then(|| t[end..].trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '—' | '-')))
}

fn note(text: &str) -> Option<Intent> {
    let rest = after_head(text, &["заметка", "заметку"])?.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if rest.is_empty() {
        return None;
    }
    let plain = rest.to_string();
    let lower = rest.to_lowercase();
    let (pad, text) = match lower.strip_prefix("в ") {
        Some(_) => {
            let after = &rest["в ".len()..];
            match after.split_once(':').or_else(|| after.split_once(' ')) {
                Some((pad, text)) if !pad.trim().is_empty() && !text.trim().is_empty() =>
                    (Some(pad.trim().to_lowercase()), text.trim().to_string()),
                _ => (None, plain.clone()),
            }
        }
        None => (None, plain.clone()),
    };
    Some(Intent::Note { pad, text, plain })
}

// ---- numbers -----------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Order {
    Units,
    Teens,
    Tens,
    Hundreds,
    Thousands,
}

fn word_value(w: &str) -> Option<(f64, Order)> {
    use Order::*;
    let v = |n: f64, o| Some((n, o));
    match w {
        "ноль" | "zero" => v(0.0, Units),
        "один" | "одна" | "одну" | "одно" | "one" => v(1.0, Units),
        "два" | "две" | "two" => v(2.0, Units),
        "три" | "three" => v(3.0, Units),
        "четыре" | "four" => v(4.0, Units),
        "пять" | "five" => v(5.0, Units),
        "шесть" | "six" => v(6.0, Units),
        "семь" | "seven" => v(7.0, Units),
        "восемь" | "eight" => v(8.0, Units),
        "девять" | "nine" => v(9.0, Units),
        "десять" | "ten" => v(10.0, Teens),
        "одиннадцать" | "eleven" => v(11.0, Teens),
        "двенадцать" | "twelve" => v(12.0, Teens),
        "тринадцать" | "thirteen" => v(13.0, Teens),
        "четырнадцать" | "fourteen" => v(14.0, Teens),
        "пятнадцать" | "fifteen" => v(15.0, Teens),
        "шестнадцать" | "sixteen" => v(16.0, Teens),
        "семнадцать" | "seventeen" => v(17.0, Teens),
        "восемнадцать" | "eighteen" => v(18.0, Teens),
        "девятнадцать" | "nineteen" => v(19.0, Teens),
        "двадцать" | "twenty" => v(20.0, Tens),
        "тридцать" | "thirty" => v(30.0, Tens),
        "сорок" | "forty" => v(40.0, Tens),
        "пятьдесят" | "fifty" => v(50.0, Tens),
        "шестьдесят" | "sixty" => v(60.0, Tens),
        "семьдесят" | "seventy" => v(70.0, Tens),
        "восемьдесят" | "eighty" => v(80.0, Tens),
        "девяносто" | "ninety" => v(90.0, Tens),
        "сто" => v(100.0, Hundreds),
        "двести" => v(200.0, Hundreds),
        "триста" => v(300.0, Hundreds),
        "четыреста" => v(400.0, Hundreds),
        "пятьсот" => v(500.0, Hundreds),
        "шестьсот" => v(600.0, Hundreds),
        "семьсот" => v(700.0, Hundreds),
        "восемьсот" => v(800.0, Hundreds),
        "девятьсот" => v(900.0, Hundreds),
        "тысяча" | "тысячи" | "тысяч" | "тысячу" | "thousand" => v(1000.0, Thousands),
        _ => None,
    }
}

/// A number at the start of `words` (digits, or Russian / English words):
/// its value and how many words it took.
pub fn number(words: &[&str]) -> Option<(f64, usize)> {
    let first = *words.first()?;
    if let Ok(n) = first.trim_end_matches('%').parse::<f64>() {
        return n.is_finite().then_some((n, 1));
    }
    if matches!(first, "полтора" | "полторы") {
        return Some((1.5, 1));
    }
    let (mut total, mut current, mut last, mut used) = (0.0f64, 0.0f64, None::<Order>, 0);
    for &w in words {
        if w == "hundred" && last.is_some() {
            current *= 100.0;
            last = Some(Order::Hundreds);
            used += 1;
            continue;
        }
        let Some((value, order)) = word_value(w) else { break };
        // each order once, larger first: "сто двадцать три", not "три сто"
        let fits = match (last, order) {
            (None, _) => true,
            (Some(Order::Thousands), o) => o < Order::Thousands,
            (Some(Order::Hundreds), o) => o < Order::Hundreds,
            (Some(Order::Tens), Order::Units) => true,
            (Some(l), Order::Thousands) => l < Order::Thousands,
            _ => false,
        };
        if !fits || (value == 0.0 && last.is_some()) {
            break;
        }
        if order == Order::Thousands {
            total += current.max(1.0) * 1000.0;
            current = 0.0;
        } else {
            current += value;
        }
        last = Some(order);
        used += 1;
    }
    (used > 0).then_some((total + current, used))
}

/// "600" for 600 s, "1.5" for 1.5.
fn figure(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") }
}

// ---- timer -------------------------------------------------------------

fn unit_seconds(w: &str) -> Option<f64> {
    match w {
        "час" | "часа" | "часов" | "hour" | "hours" => Some(3600.0),
        "минута" | "минуту" | "минуты" | "минут" | "мин" | "minute" | "minutes" => Some(60.0),
        "секунда" | "секунду" | "секунды" | "секунд" | "сек" | "second" | "seconds" => Some(1.0),
        _ => None,
    }
}

/// "пять минут тридцать секунд" → 330; a bare number counts minutes.
fn duration(words: &[&str]) -> Option<f64> {
    let (mut total, mut i) = (0.0, 0);
    while i < words.len() {
        let w = words[i];
        if matches!(w, "и" | "and") {
            i += 1;
            continue;
        }
        if w == "полчаса" {
            total += 1800.0;
            i += 1;
            continue;
        }
        let (n, used) = number(&words[i..]).unwrap_or((1.0, 0));
        i += used;
        match words.get(i).and_then(|u| unit_seconds(u)) {
            Some(unit) => {
                total += n * unit;
                i += 1;
            }
            None if used > 0 && i == words.len() => total += n * 60.0,
            None => return None,
        }
    }
    (total > 0.0).then_some(total)
}

fn timer(w: &[&str]) -> Option<String> {
    if matches!(w, ["помодоро"] | ["pomodoro"] | ["запусти" | "включи" | "начни", "помодоро"]) {
        return Some("pomodoro".into());
    }
    if matches!(w, ["секундомер"] | ["stopwatch"] | ["запусти" | "включи", "секундомер"]) {
        return Some("stopwatch".into());
    }
    let at = w.iter().position(|x| matches!(*x, "таймер" | "timer" | "секундомер"))?;
    let (before, after) = (&w[..at], &w[at + 1..]);
    if after.is_empty() && matches!(before, ["стоп" | "останови" | "отмени" | "выключи" | "сбрось" | "stop" | "cancel"]) {
        return Some("cancel".into());
    }
    if matches!(before, ["продолжи" | "возобнови" | "resume"]) && after.is_empty() {
        return Some("resume".into());
    }
    if matches!(after, ["на", "паузу"] | ["пауза"]) || matches!(before, ["пауза" | "pause"]) && after.is_empty() {
        return Some("pause".into());
    }
    if w[at] == "секундомер" {
        return None;
    }
    if !before.iter().all(|x| matches!(*x, "поставь" | "заведи" | "запусти" | "включи" | "set" | "start" | "a")) {
        return None;
    }
    let after = match after {
        ["на" | "for", rest @ ..] => rest,
        rest => rest,
    };
    duration(after).map(figure)
}

// ---- levels ------------------------------------------------------------

fn level(w: &[&str]) -> Option<Intent> {
    let step = |up: bool| Level::Step(if up { 0.1 } else { -0.1 });
    match w {
        ["громче" | "погромче" | "louder"] | ["сделай", "громче"] | ["прибавь", "звук" | "громкость"] => return Some(Intent::Volume(step(true))),
        ["тише" | "потише" | "quieter"] | ["сделай", "тише"] | ["убавь", "звук" | "громкость"] => return Some(Intent::Volume(step(false))),
        ["выключи" | "отключи", "звук"] | ["без", "звука"] | ["mute"] => return Some(Intent::Mute(true)),
        ["включи", "звук"] | ["unmute"] => return Some(Intent::Mute(false)),
        ["ярче"] | ["сделай", "ярче"] | ["brighter"] => return Some(Intent::Brightness(step(true))),
        ["темнее"] | ["сделай", "темнее"] | ["dimmer"] => return Some(Intent::Brightness(step(false))),
        _ => {}
    }
    let (volume, rest) = match w {
        ["громкость" | "volume", rest @ ..] => (true, rest),
        ["яркость" | "brightness", rest @ ..] => (false, rest),
        _ => return None,
    };
    let rest = match rest {
        ["на" | "to", rest @ ..] => rest,
        rest => rest,
    };
    let value = match rest {
        ["максимум" | "максимальная" | "max" | "maximum"] => 1.0,
        ["минимум" | "минимальная" | "min" | "minimum"] => if volume { 0.0 } else { 0.05 },
        _ => {
            let (n, used) = number(rest)?;
            match &rest[used..] {
                [] | ["процентов" | "процента" | "процент" | "percent"] => (n / 100.0).clamp(0.0, 1.0),
                _ => return None,
            }
        }
    };
    Some(if volume { Intent::Volume(Level::Set(value)) } else { Intent::Brightness(Level::Set(value)) })
}

// ---- radios ------------------------------------------------------------

fn radio(w: &[&str]) -> Option<Intent> {
    let (on, rest) = match w {
        ["включи", rest @ ..] | ["turn", "on", rest @ ..] => (true, rest),
        ["выключи" | "отключи", rest @ ..] | ["turn", "off", rest @ ..] => (false, rest),
        _ => return None,
    };
    let kind = match rest.join(" ").as_str() {
        "вай-фай" | "вайфай" | "вай фай" | "wi-fi" | "wifi" | "wi fi" => Kind::Wifi,
        "блютуз" | "блютус" | "блю туз" | "bluetooth" => Kind::Bluetooth,
        _ => return None,
    };
    Some(Intent::Radio(kind, on))
}

// ---- applications ------------------------------------------------------

const ALIASES: &[(&str, &str)] = &[
    ("фаерфокс", "firefox"),
    ("файрфокс", "firefox"),
    ("телеграм", "telegram"),
    ("телеграмм", "telegram"),
    ("хром", "chrom"),
    ("дискорд", "discord"),
    ("терминал", "terminal"),
    ("алакритти", "alacritty"),
];

fn translit(s: &str) -> String {
    s.chars().map(|c| match c {
        'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' => "e", 'ж' => "zh", 'з' => "z",
        'и' => "i", 'й' => "y", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p",
        'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h", 'ц' => "ts", 'ч' => "ch",
        'ш' => "sh", 'щ' => "sch", 'ъ' | 'ь' => "", 'ы' => "y", 'э' => "e", 'ю' => "yu", 'я' => "ya",
        _ => return c.to_string(),
    }.to_string()).collect()
}

/// The application `name` means: a literal hit on a name, an alias or a
/// transliteration (no scattered fuzzy matches: a wrong app is worse than
/// «не нашёл»).
fn find_app(name: &str, apps: &[App]) -> Option<usize> {
    const LITERAL: i32 = 900;
    let mut tries = vec![name.to_string()];
    if let Some((_, alias)) = ALIASES.iter().find(|(k, _)| *k == name) {
        tries.push(alias.to_string());
    }
    tries.push(translit(name));
    tries.iter().find_map(|q| {
        apps.iter().enumerate()
            .filter_map(|(i, a)| crate::apps::score(a, q).filter(|s| *s >= LITERAL).map(|s| (s, i)))
            .max_by_key(|(s, _)| *s)
            .map(|(_, i)| i)
    })
}

// ---- calculations ------------------------------------------------------

fn calc(w: &[&str]) -> Option<Intent> {
    let rest = match w {
        ["сколько", "будет", rest @ ..] | ["посчитай" | "вычисли", rest @ ..] => rest,
        _ => return None,
    };
    let mut query = String::new();
    let mut i = 0;
    let mut has_op = false;
    while i < rest.len() {
        let op = match rest[i] {
            "плюс" | "+" | "plus" => Some(('+', 1)),
            "минус" | "-" | "minus" => Some(('-', 1)),
            "умножить" | "умножь" | "умноженное" | "x" | "х" | "times" =>
                Some(('*', if rest.get(i + 1) == Some(&"на") { 2 } else { 1 })),
            "разделить" | "делить" | "поделить" | "деленное" =>
                Some(('/', if rest.get(i + 1) == Some(&"на") { 2 } else { 1 })),
            "в" if rest.get(i + 1) == Some(&"степени") => Some(('^', 2)),
            _ => None,
        };
        if let Some((c, used)) = op {
            query.push(c);
            has_op = true;
            i += used;
            continue;
        }
        let (n, used) = number(&rest[i..])?;
        query.push_str(&figure(n));
        i += used;
    }
    (has_op && crate::calc::answer(&query).is_some()).then_some(Intent::Calc(query))
}

// ---- typed text --------------------------------------------------------

/// Terms Parakeet writes in Cyrillic, given back their own spelling.
const TERMS: &[(&str, &str)] = &[
    ("фаерфокс", "Firefox"),
    ("файрфокс", "Firefox"),
    ("вай-фай", "Wi-Fi"),
    ("вайфай", "Wi-Fi"),
    ("блютуз", "Bluetooth"),
    ("блютус", "Bluetooth"),
    ("гитхаб", "GitHub"),
    ("гетхаб", "GitHub"),
    ("гидхаб", "GitHub"),
    ("ридми", "README"),
    ("редми", "README"),
    ("телеграм", "Telegram"),
    ("телеграмм", "Telegram"),
    ("вейленд", "Wayland"),
    ("вэйленд", "Wayland"),
    ("вайланд", "Wayland"),
];

/// `text` with whole words from `extra` (the user's own, first) and the
/// built-in table replaced, case-insensitively.
pub fn polish_with(text: &str, extra: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let key = word.to_lowercase().replace('ё', "е");
        let hit = extra.iter().find(|(k, _)| k.to_lowercase() == key).map(|(_, v)| v.as_str())
            .or_else(|| TERMS.iter().find(|(k, _)| *k == key).map(|(_, v)| *v));
        out.push_str(hit.unwrap_or(word));
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() || (c == '-' && !word.is_empty()) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// `polish_with` and the built-in table only.
#[cfg(test)]
pub fn polish(text: &str) -> String {
    polish_with(text, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<App> {
        vec![App::fake("Firefox"), App::fake("Telegram")]
    }

    fn says(text: &str) -> Intent {
        interpret(text, &apps())
    }

    #[test]
    fn the_spike_phrases_are_commands() {
        assert_eq!(says("Таймер на десять минут."), Intent::Timer("600".into()));
        assert_eq!(says("Громкость тридцать процентов."), Intent::Volume(Level::Set(0.30)));
        assert_eq!(says("Открой Фаерфокс."), Intent::Open(0));
        assert_eq!(says("Включи вай-фай."), Intent::Radio(Kind::Wifi, true));
        assert_eq!(says("Заметка купить молоко и хлеб."),
            Intent::Note { pad: None, text: "купить молоко и хлеб".into(), plain: "купить молоко и хлеб".into() });
        assert_eq!(says("Сколько будет двадцать три умножить на семь?"), Intent::Calc("23*7".into()));
        assert_eq!(says("Выключи блютуз."), Intent::Radio(Kind::Bluetooth, false));
        assert_eq!(says("Дальше."), Intent::Player(PlayerCommand::Next));
        assert_eq!(says("Яркость на максимум."), Intent::Brightness(Level::Set(1.0)));
    }

    #[test]
    fn dictation_that_starts_like_a_command_is_typed() {
        assert_eq!(says("Пауза, я подумаю."), Intent::Type("Пауза, я подумаю.".into()));
        assert_eq!(says("Привет, я сегодня задержусь"), Intent::Type("Привет, я сегодня задержусь".into()));
        assert_eq!(says("Напечатай открой Firefox"), Intent::Type("открой Firefox".into()));
        assert_eq!(says("Напечатай: таймер на пять минут."), Intent::Type("таймер на пять минут.".into()));
    }

    #[test]
    fn an_unknown_application_is_not_typed() {
        assert_eq!(says("Открой дверь."), Intent::NotFound("дверь".into()));
    }

    #[test]
    fn timers() {
        assert_eq!(says("таймер на полтора часа"), Intent::Timer("5400".into()));
        assert_eq!(says("таймер на пять минут тридцать секунд"), Intent::Timer("330".into()));
        assert_eq!(says("Поставь таймер на 10 минут."), Intent::Timer("600".into()));
        assert_eq!(says("таймер на минуту"), Intent::Timer("60".into()));
        assert_eq!(says("таймер на полчаса"), Intent::Timer("1800".into()));
        assert_eq!(says("помодоро"), Intent::Timer("pomodoro".into()));
        assert_eq!(says("Запусти секундомер."), Intent::Timer("stopwatch".into()));
        assert_eq!(says("стоп таймер"), Intent::Timer("cancel".into()));
        assert_eq!(says("Останови таймер."), Intent::Timer("cancel".into()));
        assert_eq!(says("Поставь таймер на паузу."), Intent::Timer("pause".into()));
        assert_eq!(says("Продолжи таймер."), Intent::Timer("resume".into()));
        assert_eq!(says("Set a timer for five minutes."), Intent::Timer("300".into()));
    }

    #[test]
    fn sound_and_light() {
        assert_eq!(says("громче"), Intent::Volume(Level::Step(0.1)));
        assert_eq!(says("Тише, пожалуйста."), Intent::Volume(Level::Step(-0.1)));
        assert_eq!(says("Громкость 45%."), Intent::Volume(Level::Set(0.45)));
        assert_eq!(says("выключи звук"), Intent::Mute(true));
        assert_eq!(says("Включи звук."), Intent::Mute(false));
        assert_eq!(says("Яркость пятьдесят."), Intent::Brightness(Level::Set(0.5)));
        assert_eq!(says("Сделай ярче."), Intent::Brightness(Level::Step(0.1)));
        assert_eq!(says("Volume thirty."), Intent::Volume(Level::Set(0.3)));
    }

    #[test]
    fn music() {
        assert_eq!(says("Пауза."), Intent::Player(PlayerCommand::Pause));
        assert_eq!(says("Играй."), Intent::Player(PlayerCommand::PlayPause));
        assert_eq!(says("Следующий трек."), Intent::Player(PlayerCommand::Next));
        assert_eq!(says("Назад."), Intent::Player(PlayerCommand::Previous));
        assert_eq!(says("Next."), Intent::Player(PlayerCommand::Next));
    }

    #[test]
    fn applications() {
        assert_eq!(says("Open Telegram."), Intent::Open(1));
        assert_eq!(says("Запусти телеграм."), Intent::Open(1));
        assert_eq!(says("Открой Firefox."), Intent::Open(0));
    }

    #[test]
    fn switches_and_screen() {
        assert_eq!(says("Не беспокоить."), Intent::Dnd(true));
        assert_eq!(says("Выключи не беспокоить."), Intent::Dnd(false));
        assert_eq!(says("Включи Bluetooth."), Intent::Radio(Kind::Bluetooth, true));
        assert_eq!(says("Скриншот."), Intent::Screenshot);
        assert_eq!(says("Запиши экран."), Intent::Record(true));
        assert_eq!(says("Останови запись."), Intent::Record(false));
        assert_eq!(says("Заблокируй."), Intent::Lock);
        assert_eq!(says("Спящий режим."), Intent::Sleep);
        assert_eq!(says("Выйти из сеанса."), Intent::Logout);
    }

    #[test]
    fn notes() {
        assert_eq!(says("Заметка в покупки: хлеб."),
            Intent::Note { pad: Some("покупки".into()), text: "хлеб".into(), plain: "в покупки: хлеб".into() });
        assert_eq!(says("Заметка: позвонить маме"),
            Intent::Note { pad: None, text: "позвонить маме".into(), plain: "позвонить маме".into() });
        assert_eq!(says("Заметка в субботу купить цветы."),
            Intent::Note { pad: Some("субботу".into()), text: "купить цветы".into(), plain: "в субботу купить цветы".into() });
    }

    #[test]
    fn calculations() {
        assert_eq!(says("Сколько будет 23 умножить на 7?"), Intent::Calc("23*7".into()));
        assert_eq!(says("Сколько будет сто разделить на четыре"), Intent::Calc("100/4".into()));
        assert_eq!(says("Посчитай два плюс два."), Intent::Calc("2+2".into()));
        assert_eq!(says("Сколько будет сегодня дождь?"), Intent::Type("Сколько будет сегодня дождь?".into()));
    }

    #[test]
    fn russian_and_english_numbers() {
        assert_eq!(number(&["двадцать", "три"]), Some((23.0, 2)));
        assert_eq!(number(&["сто"]), Some((100.0, 1)));
        assert_eq!(number(&["тысяча", "двести"]), Some((1200.0, 2)));
        assert_eq!(number(&["полторы", "минуты"]), Some((1.5, 1)));
        assert_eq!(number(&["ноль"]), Some((0.0, 1)));
        assert_eq!(number(&["триста", "сорок", "пять", "минут"]), Some((345.0, 3)));
        assert_eq!(number(&["forty", "two"]), Some((42.0, 2)));
        assert_eq!(number(&["12"]), Some((12.0, 1)));
        assert_eq!(number(&["минут"]), None);
    }

    #[test]
    fn typed_text_gets_its_terms_back() {
        let out = polish("Скинь ссылку на Гетхаб, обнови людьми и включи вай-фай.");
        assert_eq!(out, "Скинь ссылку на GitHub, обнови людьми и включи Wi-Fi.");
        assert_eq!(polish("Открой фаерфокс и ридми"), "Открой Firefox и README");
        assert_eq!(polish_with("Это айленд", &[("айленд".into(), "island".into())]), "Это island");
    }
}
