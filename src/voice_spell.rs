//! Typed text gets its spelling back: Parakeet writes English terms inside
//! Russian speech in Cyrillic («фаерфокс», «ютуб дот ком»). A table of terms
//! and the rules of a dictated address put them right; no model, so it costs
//! nothing and never rewrites what was said.

use crate::voice_intent::translit;

/// Terms Parakeet writes in Cyrillic (lower case, ё as е; a key may be two
/// words), given back their own spelling.
const TERMS: &[(&str, &str)] = &[
    // applications and sites
    ("фаерфокс", "Firefox"), ("файрфокс", "Firefox"),
    ("ютуб", "YouTube"), ("ютьюб", "YouTube"), ("ютюб", "YouTube"),
    ("гугл", "Google"), ("гугл хром", "Google Chrome"),
    ("джимейл", "Gmail"), ("гмейл", "Gmail"),
    ("гитхаб", "GitHub"), ("гетхаб", "GitHub"), ("гидхаб", "GitHub"), ("гит хаб", "GitHub"),
    ("гитлаб", "GitLab"),
    ("телеграм", "Telegram"), ("телеграмм", "Telegram"),
    ("дискорд", "Discord"), ("слак", "Slack"), ("спотифай", "Spotify"),
    ("ватсап", "WhatsApp"), ("вотсап", "WhatsApp"), ("твиттер", "Twitter"),
    ("инстаграм", "Instagram"), ("фейсбук", "Facebook"), ("реддит", "Reddit"),
    ("чат джипити", "ChatGPT"), ("клод", "Claude"),
    ("алакрити", "Alacritty"), ("алакритти", "Alacritty"),
    ("неовим", "Neovim"), ("вим", "Vim"),
    ("либреофис", "LibreOffice"),
    // the system
    ("вай-фай", "Wi-Fi"), ("вайфай", "Wi-Fi"), ("вай фай", "Wi-Fi"),
    ("блютуз", "Bluetooth"), ("блютус", "Bluetooth"),
    ("линукс", "Linux"), ("дебиан", "Debian"), ("убунту", "Ubuntu"),
    ("виндовс", "Windows"), ("виндоус", "Windows"), ("макос", "macOS"),
    ("вейленд", "Wayland"), ("вэйленд", "Wayland"), ("вайланд", "Wayland"),
    ("лайер шел", "layer shell"), ("лайер шелл", "layer shell"), ("лейер шелл", "layer shell"),
    ("нири", "niri"), ("системд", "systemd"), ("пайпвайр", "PipeWire"),
    ("опенвино", "OpenVINO"),
    // development
    ("ридми", "README"), ("гит", "git"), ("докер", "Docker"), ("карго", "cargo"),
    ("раст", "Rust"), ("питон", "Python"), ("пайтон", "Python"),
    ("джаваскрипт", "JavaScript"), ("тайпскрипт", "TypeScript"),
    ("нампай", "NumPy"), ("рипгреп", "ripgrep"), ("баш", "bash"),
    ("джейсон", "JSON"), ("ямл", "YAML"), ("томл", "TOML"), ("апи", "API"),
    ("пул реквест", "pull request"), ("пулл реквест", "pull request"),
];

/// Names that stay Russian in a sentence but are Latin inside an address.
const HOSTS: &[(&str, &str)] = &[
    ("яндекс", "yandex"), ("википедия", "wikipedia"), ("вк", "vk"), ("вконтакте", "vk"),
    ("мейл", "mail"), ("хабр", "habr"), ("озон", "ozon"), ("авито", "avito"),
    ("амазон", "amazon"), ("нетфликс", "netflix"), ("твич", "twitch"),
];

/// The word that says a dot, an at sign or a slash inside an address.
const DOTS: &[&str] = &["дот", "точка", "dot"];
const ATS: &[&str] = &["собака", "собачка", "эт"];
const SLASHES: &[&str] = &["слэш", "слеш", "slash"];

/// A top-level domain as it is said.
fn tld(word: &str) -> Option<&'static str> {
    Some(match word {
        "ком" | "com" => "com", "ру" | "ru" => "ru", "орг" | "org" => "org", "нет" | "net" => "net",
        "ио" | "айо" | "io" => "io", "дев" | "dev" => "dev", "ап" | "эпп" | "app" => "app",
        "ай" | "ai" => "ai", "ми" | "me" => "me", "тв" | "tv" => "tv", "инфо" | "info" => "info",
        "су" | "su" => "su", "юа" | "ua" => "ua", "бай" | "by" => "by", "кз" | "kz" => "kz",
        "еду" | "edu" => "edu", "ко" | "co" => "co",
        _ => return None,
    })
}

#[derive(Debug)]
struct Token {
    text: String,
    word: bool,
}

fn key(word: &str) -> String {
    word.to_lowercase().replace('ё', "е")
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    for c in text.chars() {
        let inner = c == '-' && out.last().is_some_and(|t| t.word);
        let word = c.is_alphanumeric() || inner;
        match out.last_mut() {
            Some(last) if last.word && word => last.text.push(c),
            _ => out.push(Token { text: c.to_string(), word }),
        }
    }
    out
}

/// A word as it stands inside an address: Latin, lower case.
fn latin(word: &str, extra: &[(String, String)]) -> String {
    let k = key(word);
    if !k.chars().any(|c| ('а'..='я').contains(&c)) {
        return k;
    }
    let known = extra.iter().find(|(e, _)| key(e) == k).map(|(_, v)| v.as_str())
        .or_else(|| HOSTS.iter().find(|(h, _)| *h == k).map(|(_, v)| *v))
        .or_else(|| TERMS.iter().find(|(t, _)| *t == k).map(|(_, v)| *v));
    match known {
        Some(v) => v.to_lowercase().replace([' ', '-'], ""),
        None => translit(&k),
    }
}

/// Dictated addresses in `toks` put together: «ютуб дот ком» becomes one
/// token. An address is a word, a said dot and a top-level domain; more
/// labels and a mailbox may stand before it, a path after it.
fn addresses(toks: Vec<Token>, extra: &[(String, String)]) -> Vec<Token> {
    let word = |i: usize| toks.get(i).filter(|t| t.word).map(|t| key(&t.text));
    let space = |i: usize| toks.get(i).is_some_and(|t| t.text == " ");
    let said = |i: usize, set: &[&str]| word(i).is_some_and(|w| set.contains(&w.as_str()));
    // (first token, last token, address)
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    let mut d = 2;
    while d + 2 < toks.len() {
        let free = found.last().is_none_or(|(_, end, _)| d - 2 > *end);
        let zone = word(d + 2).and_then(|w| tld(&w))
            // «точка, нет» is speech; only «дот нет» is .net
            .filter(|z| *z != "net" || word(d).as_deref() != Some("точка"));
        let host = word(d - 2).filter(|w| !DOTS.contains(&w.as_str()) && !ATS.contains(&w.as_str()));
        let (Some(zone), Some(host), true) = (zone, host, free && said(d, DOTS) && space(d - 1) && space(d + 1)) else {
            d += 1;
            continue;
        };
        let mut address = format!("{}.{zone}", latin(&host, extra));
        let (mut start, mut end) = (d - 2, d + 2);
        let floor = found.last().map_or(0, |(_, e, _)| e + 1);
        // labels and a mailbox before it
        while start >= floor + 4 && space(start - 1) && space(start - 3) && word(start - 4).is_some() {
            let mark = if said(start - 2, DOTS) { '.' } else if said(start - 2, ATS) { '@' } else { break };
            address = format!("{}{mark}{address}", latin(&toks[start - 4].text, extra));
            start -= 4;
            if mark == '@' {
                break;
            }
        }
        // a path after it
        while space(end + 1) && said(end + 2, SLASHES) && space(end + 3) && word(end + 4).is_some() {
            address.push('/');
            address.push_str(&latin(&toks[end + 4].text, extra));
            end += 4;
        }
        found.push((start, end, address));
        d = end + 3;
    }
    // an address said alone is not a sentence: no full stop after it
    let alone = matches!(found.as_slice(), [(0, end, _)] if toks[end + 1..].iter().all(|t| t.text == "."));
    let mut out = Vec::with_capacity(toks.len());
    let mut found = found.into_iter().peekable();
    let mut i = 0;
    for t in toks {
        match found.peek() {
            Some((start, end, _)) if i >= *start && i <= *end => {
                if i == *end {
                    let (_, _, address) = found.next().unwrap();
                    // not a word: the terms pass leaves it alone
                    out.push(Token { text: address, word: false });
                }
            }
            _ if alone => {}
            _ => out.push(t),
        }
        i += 1;
    }
    out
}

/// `text` with dictated addresses assembled and whole terms from `extra`
/// (the user's own, first) and the built-in table (one or two words)
/// replaced, case-insensitively.
pub fn polish_with(text: &str, extra: &[(String, String)]) -> String {
    let toks = addresses(tokens(text), extra);
    let term = |k: &str| -> Option<String> {
        extra.iter().find(|(e, _)| key(e) == k).map(|(_, v)| v.clone())
            .or_else(|| TERMS.iter().find(|(t, _)| *t == k).map(|(_, v)| v.to_string()))
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let pair = (t.word && toks.get(i + 1).is_some_and(|s| s.text == " ") && toks.get(i + 2).is_some_and(|n| n.word))
            .then(|| term(&format!("{} {}", key(&t.text), key(&toks[i + 2].text)))).flatten();
        if let Some(hit) = pair {
            out.push_str(&hit);
            i += 3;
            continue;
        }
        match term(&key(&t.text)).filter(|_| t.word) {
            Some(hit) => out.push_str(&hit),
            None => out.push_str(&t.text),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
fn polish(text: &str) -> String {
    polish_with(text, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_gets_its_terms_back() {
        let out = polish("Скинь ссылку на Гетхаб, обнови людьми и включи вай-фай.");
        assert_eq!(out, "Скинь ссылку на GitHub, обнови людьми и включи Wi-Fi.");
        assert_eq!(polish("Открой фаерфокс и ридми"), "Открой Firefox и README");
        assert_eq!(polish_with("Это айленд", &[("айленд".into(), "island".into())]), "Это island");
    }

    #[test]
    fn a_term_may_be_two_words() {
        assert_eq!(polish("Включи вай фай."), "Включи Wi-Fi.");
        assert_eq!(polish("фикс для Вейленд Лайер шел."), "фикс для Wayland layer shell.");
        assert_eq!(polish_with("мой гит лаб", &[("гит лаб".into(), "GitLab".into())]), "мой GitLab");
    }

    #[test]
    fn redmi_stays_a_phone() {
        assert_eq!(polish("Купил редми."), "Купил редми.");
    }

    #[test]
    fn a_dictated_address_is_assembled() {
        assert_eq!(polish("ютуб дот ком"), "youtube.com");
        assert_eq!(polish("Открой ютуб точка ком, пожалуйста."), "Открой youtube.com, пожалуйста.");
        assert_eq!(polish("гитхаб точка ком слэш торвальдс слэш линукс"), "github.com/torvalds/linux");
        assert_eq!(polish("мейл точка гугл точка ком"), "mail.google.com");
        assert_eq!(polish("зайди на пример точка ру"), "зайди на primer.ru");
        assert_eq!(polish("яндекс точка ру и Яндекс"), "yandex.ru и Яндекс");
        assert_eq!(polish("github dot com"), "github.com");
    }

    #[test]
    fn an_address_alone_loses_its_full_stop() {
        assert_eq!(polish("Ютуб дот ком."), "youtube.com");
        assert_eq!(polish("Смотри ютуб дот ком."), "Смотри youtube.com.");
    }

    #[test]
    fn a_dictated_mail_address() {
        assert_eq!(polish("напиши на иван собака джимейл точка ком"), "напиши на ivan@gmail.com");
    }

    #[test]
    fn ordinary_speech_is_not_an_address() {
        for said in [
            "У меня собака и кошка.",
            "Поставь точку. Нет, не надо.",
            "Я сказал точка нет",
            "Это болевая точка компании.",
            "Собака точка опоры",
            "слэш это косая черта",
        ] {
            assert_eq!(polish(said), said);
        }
    }
}
