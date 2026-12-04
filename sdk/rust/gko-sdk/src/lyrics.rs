//! Lyrics (`lyrics.source`) and **gkl/1**, Gecko's lyrics format.
//!
//! The host calls `lyrics` with `{settings, title, artist, album,
//! duration_ms, uri, path?}` and shows what comes back: a [`Lyrics`] or
//! `null` when there are none. gkl/1 carries everything the lyrics view can
//! draw:
//!
//! * unsynced text, line-synced lines, or **word- and syllable-synced**
//!   lines, where the view fills each word letter by letter as it's sung;
//! * duets (`voice`: "v1", "v2", a singer's name) drawn on their own sides;
//! * background vocals (`background: true`) drawn smaller under the line.
//!
//! ```json
//! {"format": "gkl/1", "synced": true, "source": "LRCLIB",
//!  "lines": [{"start": 12000, "end": 14500, "text": "Hold on tight",
//!             "voice": "v1",
//!             "words": [{"start": 12000, "end": 12400, "text": "Hold "},
//!                       {"start": 12400, "end": 12900, "text": "on "},
//!                       {"start": 12900, "end": 14500, "text": "tight"}]}]}
//! ```
//!
//! Times are ms from the start of the track. Word texts include the spaces
//! after them, so joining a line's words gives its text; a syllable has no
//! space after it ("beau", "ti", "ful ").
//!
//! Parsers here turn the common formats into gkl/1: [`parse_lrc`] (plain
//! and enhanced word-timed LRC, `[offset:]`, duet and background marks),
//! [`parse_ttml`] (Apple-style syllable TTML with agents and `x-bg`), and
//! [`parse_any`], which picks one.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "gkl/1";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Word {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Line {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

impl Word {
    #[must_use]
    pub fn new(start: u64, end: u64, text: impl Into<String>) -> Word {
        Word {
            start,
            end,
            text: text.into(),
        }
    }
}

impl Line {
    /// An unsynced line.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Line {
        Line {
            text: text.into(),
            ..Line::default()
        }
    }

    /// A line that starts at `start` ms.
    #[must_use]
    pub fn at(start: u64, text: impl Into<String>) -> Line {
        Line {
            start: Some(start),
            ..Line::new(text)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Lyrics {
    pub format: String,
    pub synced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub lines: Vec<Line>,
}

impl Lyrics {
    #[must_use]
    pub fn new(lines: Vec<Line>) -> Lyrics {
        let synced = lines.iter().any(|l| l.start.is_some());
        let mut l = Lyrics {
            format: FORMAT.into(),
            synced,
            source: None,
            language: None,
            lines,
        };
        l.finish();
        l
    }

    /// Unsynced lyrics from plain text.
    #[must_use]
    pub fn plain(text: &str) -> Lyrics {
        Lyrics::new(
            text.trim()
                .lines()
                .map(|l| Line {
                    text: l.trim_end().to_string(),
                    ..Default::default()
                })
                .collect(),
        )
    }

    #[must_use]
    pub fn source(mut self, s: impl Into<String>) -> Lyrics {
        self.source = Some(s.into());
        self
    }

    /// Word-level timing on at least one line.
    #[must_use]
    pub fn word_synced(&self) -> bool {
        self.lines.iter().any(|l| !l.words.is_empty())
    }

    /// The gkl/1 JSON a lyrics call returns.
    ///
    /// # Errors
    /// If the lyrics can't be serialized.
    pub fn into_value(self) -> crate::CallResult {
        crate::to_value(self)
    }

    /// Sort, and fill missing line ends from the next line (or the last
    /// word).
    fn finish(&mut self) {
        if !self.synced {
            return;
        }
        self.lines
            .sort_by_key(|l| (l.start.unwrap_or(0), l.background));
        let starts: Vec<Option<u64>> = self
            .lines
            .iter()
            .map(|l| if l.background { None } else { l.start })
            .collect();
        for i in 0..self.lines.len() {
            let next = starts[i + 1..].iter().flatten().next().copied();
            let l = &mut self.lines[i];
            if l.end.is_none() {
                l.end = l
                    .words
                    .last()
                    .map(|w| w.end)
                    .or(next)
                    .or(l.start.map(|s| s + 5000));
            }
            if l.text.is_empty() && !l.words.is_empty() {
                l.text = l
                    .words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_string();
            }
        }
    }
}

/// `mm:ss.xx`, `mm:ss:xx`, `h:mm:ss.xxx` → ms.
#[must_use]
pub fn parse_clock(s: &str) -> Option<u64> {
    let s = s.trim();
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [m, s] => ("0", *m, s.to_string()),
        // mm:ss:xx (centiseconds) or h:mm:ss
        [a, b, c]
            if c.len() == 2
                && !c.contains('.')
                && a.len() <= 2
                && b.len() == 2
                && a.parse::<u64>().ok()? < 100
                && !s.contains('.') =>
        {
            ("0", *a, format!("{b}.{c}"))
        }
        [h, m, s] => (*h, *m, s.to_string()),
        _ => return None,
    };
    let h: u64 = h.parse().ok()?;
    let m: u64 = m.parse().ok()?;
    Some(h * 3_600_000 + m * 60_000 + decimal_ms(&sec, 1000)?)
}

/// `a - b` in milliseconds, saturating.
fn signed_ms(a: u64, b: u64) -> i64 {
    if a >= b {
        i64::try_from(a - b).unwrap_or(i64::MAX)
    } else {
        i64::try_from(b - a).map_or(i64::MIN, |d| -d)
    }
}

/// A non-negative decimal count of `unit_ms`-long units (`12.345` seconds,
/// `1.5` minutes) in whole milliseconds, rounded half up. Integer
/// arithmetic, so `12.345` s is exactly 12345 ms.
fn decimal_ms(s: &str, unit_ms: u64) -> Option<u64> {
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && frac.is_empty()) || !digits(whole) || !digits(frac) {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    // Nine digits are far finer than a millisecond.
    let frac = &frac[..frac.len().min(9)];
    let scale = 10u64.pow(u32::try_from(frac.len()).ok()?);
    let frac: u64 = if frac.is_empty() {
        0
    } else {
        frac.parse().ok()?
    };
    let frac_ms = (frac * unit_ms + scale / 2) / scale;
    whole.checked_mul(unit_ms)?.checked_add(frac_ms)
}

const VOICE_MARKS: [(&str, &str); 8] = [
    ("v1:", "v1"),
    ("v2:", "v2"),
    ("v3:", "v3"),
    ("F:", "v2"),
    ("M:", "v1"),
    ("D:", "v3"),
    ("v1 :", "v1"),
    ("v2 :", "v2"),
];

/// Plain or enhanced LRC.
///
/// * `[01:02.34]text`; several stamps on one line repeat it.
/// * Word timing: `[00:12.00]<00:12.00>Hold <00:12.40>on <00:12.90>tight<00:14.50>`.
/// * `[offset:+250]` moves everything 250 ms earlier (LRC's convention).
/// * Duets: lines starting `v1:`/`v2:` (or `M:`/`F:`/`D:`).
/// * Background vocals: `[bg: <…>words…]` after a line, or a whole line in
///   parentheses with word timing.
#[must_use]
pub fn parse_lrc(text: &str) -> Option<Lyrics> {
    let mut offset: i64 = 0;
    let mut lines: Vec<Line> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        if rest.is_empty() {
            continue;
        }
        if let Some(bg) = rest.strip_prefix("[bg:").and_then(|r| r.strip_suffix(']')) {
            let (words, text) = words_from(bg.trim());
            if let Some(first) = words.first() {
                let voice = lines.last().and_then(|l| l.voice.clone());
                lines.push(Line {
                    start: Some(first.start),
                    end: words.last().map(|w| w.end),
                    text,
                    words,
                    voice,
                    background: true,
                });
            }
            continue;
        }
        let mut stamps = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some(close) = r.find(']') else { break };
            let tag = &r[..close];
            if let Some(v) = tag.strip_prefix("offset:") {
                offset = v.trim().parse().unwrap_or(0);
            } else if let Some(t) = parse_clock(tag) {
                stamps.push(t);
            }
            rest = r[close + 1..].trim_start();
        }
        if stamps.is_empty() {
            if !raw.trim_start().starts_with('[') {
                plain.push(rest.to_string());
            }
            continue;
        }
        let mut voice = None;
        for (mark, v) in VOICE_MARKS {
            if let Some(r) = rest.strip_prefix(mark) {
                voice = Some(v.to_string());
                rest = r.trim_start();
                break;
            }
        }
        let (words, mut text) = words_from(rest);
        if words.is_empty() {
            text = rest.to_string();
        }
        let background = !words.is_empty() && text.starts_with('(') && text.ends_with(')');
        // Repeated stamps reuse the words, moved to that start.
        let base = words.first().map_or(stamps[0], |w| w.start);
        for &s in &stamps {
            let delta = signed_ms(s, base);
            let shift = |t: u64| t.saturating_add_signed(offset.saturating_neg());
            let mv = |t: u64| shift(t.saturating_add_signed(delta));
            let words: Vec<Word> = words
                .iter()
                .map(|w| Word {
                    start: mv(w.start),
                    end: mv(w.end),
                    text: w.text.clone(),
                })
                .collect();
            lines.push(Line {
                start: Some(shift(s)),
                end: None,
                text: text.clone(),
                words,
                voice: voice.clone(),
                background,
            });
        }
    }
    if lines.is_empty() {
        if plain.iter().any(|l| !l.is_empty()) {
            return Some(Lyrics::plain(&plain.join("\n")));
        }
        return None;
    }
    Some(Lyrics::new(lines))
}

/// `<00:12.00>Hold <00:12.40>on <00:12.90>tight<00:14.50>` → words and the
/// line's text. Without word stamps, no words.
fn words_from(s: &str) -> (Vec<Word>, String) {
    let mut words: Vec<Word> = Vec::new();
    let mut text = String::new();
    let mut rest = s;
    let mut pending: Option<u64> = None;
    let mut piece = String::new();
    loop {
        let next = rest.find('<');
        let (before, after) = match next {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        piece.push_str(before);
        let Some(after) = after else { break };
        let Some(close) = after.find('>') else {
            piece.push('<');
            rest = after;
            continue;
        };
        if let Some(t) = parse_clock(&after[..close]) {
            if let Some(start) = pending {
                if !piece.is_empty() {
                    words.push(Word {
                        start,
                        end: t.max(start),
                        text: std::mem::take(&mut piece),
                    });
                }
            } else if !piece.trim().is_empty() {
                // Text before the first stamp: not timed.
                text.push_str(&piece);
                piece.clear();
            } else {
                piece.clear();
            }
            pending = Some(t);
        } else {
            piece.push('<');
            piece.push_str(&after[..=close]);
        }
        rest = &after[close + 1..];
    }
    if let Some(start) = pending {
        if !piece.trim().is_empty() {
            // Last word without an end stamp: give it a beat.
            words.push(Word {
                start,
                end: start + 600,
                text: piece.clone(),
            });
        }
    }
    if words.is_empty() {
        return (Vec::new(), s.trim().to_string());
    }
    // Fill gaps: a word's end is at most the next word's start.
    for i in 0..words.len().saturating_sub(1) {
        let next = words[i + 1].start;
        if words[i].end > next || words[i].end == words[i].start {
            words[i].end = next.max(words[i].start);
        }
    }
    text.push_str(&words.iter().map(|w| w.text.as_str()).collect::<String>());
    (words, text.trim().to_string())
}

/// TTML time expressions: `12.3s`, `1500ms`, `1:02.345`, `00:01:02.345`,
/// `12.345`.
#[must_use]
pub fn parse_ttml_time(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(v) = s.strip_suffix("ms") {
        return decimal_ms(v, 1);
    }
    if let Some(v) = s.strip_suffix('s') {
        return decimal_ms(v, 1000);
    }
    if let Some(v) = s.strip_suffix('m') {
        return decimal_ms(v, 60_000);
    }
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        let (h, m, sec) = match parts.as_slice() {
            [m, s] => ("0", *m, *s),
            [h, m, s] => (*h, *m, *s),
            _ => return None,
        };
        return decimal_ms(h, 3_600_000)?
            .checked_add(decimal_ms(m, 60_000)?)?
            .checked_add(decimal_ms(sec, 1000)?);
    }
    decimal_ms(s, 1000)
}

/// Apple-style TTML: `<p begin end ttm:agent>` lines of `<span begin end>`
/// syllables, `ttm:role="x-bg"` spans for background vocals, agents of type
/// person/group/other for duets.
#[must_use]
pub fn parse_ttml(text: &str) -> Option<Lyrics> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let name = |n: &roxmltree::Node| n.tag_name().name().to_string();
    let attr = |n: &roxmltree::Node, k: &str| -> Option<String> {
        n.attributes()
            .find(|a| a.name() == k)
            .map(|a| a.value().to_string())
    };
    // Agents in order of appearance → v1, v2, v3.
    let mut agents: Vec<String> = Vec::new();
    for n in doc
        .descendants()
        .filter(|n| n.is_element() && name(n) == "agent")
    {
        if let Some(id) = attr(&n, "id") {
            agents.push(id);
        }
    }
    let voice_of = |a: Option<String>| -> Option<String> {
        let a = a?;
        match agents.iter().position(|x| *x == a) {
            Some(i) => Some(format!("v{}", i + 1)),
            None => Some(a),
        }
    };
    let timing = doc
        .root_element()
        .attributes()
        .find(|a| a.name() == "timing")
        .map(|a| a.value().to_string());
    let mut lines = Vec::new();
    let mut any_time = false;
    for p in doc
        .descendants()
        .filter(|n| n.is_element() && name(n) == "p")
    {
        let begin = attr(&p, "begin").and_then(|t| parse_ttml_time(&t));
        let end = attr(&p, "end").and_then(|t| parse_ttml_time(&t));
        any_time |= begin.is_some();
        let voice = voice_of(attr(&p, "agent"));
        let mut main = Vec::new();
        let mut bg = Vec::new();
        let mut text = String::new();
        collect_spans(p, false, &mut main, &mut bg, &mut text);
        let word_timed = timing.as_deref() != Some("Line") && main.iter().any(|w: &Word| w.end > 0);
        let line_text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        lines.push(Line {
            start: begin.or(main.first().map(|w| w.start)),
            end: end.or(main.last().map(|w| w.end)),
            text: if word_timed {
                String::new()
            } else {
                line_text.clone()
            },
            words: if word_timed {
                trim_words(main)
            } else {
                Vec::new()
            },
            voice: voice.clone(),
            background: false,
        });
        if let Some(last) = lines
            .last_mut()
            .filter(|l| l.text.is_empty() && l.words.is_empty())
        {
            last.text = line_text;
        }
        if !bg.is_empty() {
            let bg = trim_words(bg);
            lines.push(Line {
                start: bg.first().map(|w| w.start),
                end: bg.last().map(|w| w.end),
                text: String::new(),
                words: bg,
                voice,
                background: true,
            });
        }
    }
    if lines.is_empty() {
        return None;
    }
    if !any_time {
        for l in &mut lines {
            l.start = None;
            l.end = None;
        }
    }
    Some(Lyrics::new(lines))
}

fn collect_spans(
    n: roxmltree::Node,
    in_bg: bool,
    main: &mut Vec<Word>,
    bg: &mut Vec<Word>,
    text: &mut String,
) {
    for c in n.children() {
        if c.is_text() {
            let t = c.text().unwrap_or("");
            if !in_bg {
                text.push_str(t);
            }
            // Whitespace between spans belongs to the word before.
            if t.chars().any(char::is_whitespace) {
                let target = if in_bg { &mut *bg } else { &mut *main };
                if let Some(w) = target.last_mut() {
                    if !w.text.ends_with(' ') {
                        w.text.push(' ');
                    }
                }
            }
            continue;
        }
        if !c.is_element() {
            continue;
        }
        if c.tag_name().name() == "br" {
            text.push(' ');
            continue;
        }
        let role_bg = c
            .attributes()
            .any(|a| a.name() == "role" && a.value() == "x-bg");
        let bg_now = in_bg || role_bg;
        let begin = c
            .attributes()
            .find(|a| a.name() == "begin")
            .and_then(|a| parse_ttml_time(a.value()));
        let end = c
            .attributes()
            .find(|a| a.name() == "end")
            .and_then(|a| parse_ttml_time(a.value()));
        let has_child_spans = c
            .children()
            .any(|x| x.is_element() && x.tag_name().name() == "span");
        if let (Some(b), Some(e), false) = (begin, end, has_child_spans) {
            let t: String = c
                .descendants()
                .filter(roxmltree::Node::is_text)
                .map(|d| d.text().unwrap_or(""))
                .collect();
            if !bg_now {
                text.push_str(&t);
            }
            let w = Word {
                start: b,
                end: e.max(b),
                text: t,
            };
            if bg_now {
                bg.push(w);
            } else {
                main.push(w);
            }
        } else {
            collect_spans(c, bg_now, main, bg, text);
        }
    }
}

/// Background lines are often written "(ooh ah)": keep the words, drop
/// empty pieces, trim the last space.
fn trim_words(mut w: Vec<Word>) -> Vec<Word> {
    w.retain(|w| !w.text.trim().is_empty());
    if let Some(last) = w.last_mut() {
        last.text = last.text.trim_end().to_string();
    }
    w
}

/// Any lyrics text: gkl/1 JSON, TTML, LRC or plain text.
#[must_use]
pub fn parse_any(text: &str) -> Option<Lyrics> {
    let t = text.trim_start_matches('\u{feff}').trim();
    if t.is_empty() {
        return None;
    }
    if t.starts_with('{') {
        if let Ok(l) = serde_json::from_str::<Lyrics>(t) {
            return Some(l);
        }
    }
    if t.starts_with('<') && (t.contains("<tt") || t.contains(":tt")) {
        return parse_ttml(t);
    }
    parse_lrc(t)
}

/// Line-synced LRC from gkl/1 (for saving next to a file, say).
#[must_use]
pub fn to_lrc(l: &Lyrics) -> String {
    let mut out = String::new();
    for line in l.lines.iter().filter(|l| !l.background) {
        if let Some(s) = line.start {
            let _ = write!(
                out,
                "[{:02}:{:02}.{:02}]",
                s / 60_000,
                s / 1000 % 60,
                s % 1000 / 10
            );
        }
        out.push_str(&line.text);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(parse_clock("01:02.34"), Some(62_340));
        assert_eq!(parse_clock("1:02.345"), Some(62_345));
        assert_eq!(parse_clock("00:12:50"), Some(12_500));
        assert_eq!(parse_clock("1:00:00.5"), Some(3_600_500));
        assert_eq!(parse_clock("ar"), None);
        assert_eq!(parse_ttml_time("12.5s"), Some(12_500));
        assert_eq!(parse_ttml_time("1500ms"), Some(1500));
        assert_eq!(parse_ttml_time("00:01:02.5"), Some(62_500));
        assert_eq!(parse_ttml_time("3.25"), Some(3250));
    }

    #[test]
    fn plain_lrc() {
        let l =
            parse_lrc("[ar:Someone]\n[offset:+100]\n[00:01.00][00:10.00]Chorus\n[00:05.00]Verse\n")
                .unwrap();
        assert!(l.synced && !l.word_synced());
        let t: Vec<_> = l
            .lines
            .iter()
            .map(|l| (l.start.unwrap(), l.text.as_str()))
            .collect();
        assert_eq!(t, [(900, "Chorus"), (4900, "Verse"), (9900, "Chorus")]);
        assert_eq!(l.lines[0].end, Some(4900));
    }

    #[test]
    fn enhanced_lrc_words_duets_background() {
        let src = "[00:12.00]v1: <00:12.00>Hold <00:12.40>on <00:12.90>tight<00:14.50>\n\
                   [bg: <00:13.00>(hold <00:13.50>on)<00:14.00>]\n\
                   [00:15.00]v2: <00:15.00>beau<00:15.30>ti<00:15.50>ful <00:16.00>day<00:17.00>\n";
        let l = parse_lrc(src).unwrap();
        assert!(l.word_synced());
        assert_eq!(l.lines.len(), 3);
        let a = &l.lines[0];
        assert_eq!(a.text, "Hold on tight");
        assert_eq!(a.voice.as_deref(), Some("v1"));
        assert_eq!(a.words.len(), 3);
        assert_eq!(
            (a.words[1].start, a.words[1].end, a.words[1].text.as_str()),
            (12_400, 12_900, "on ")
        );
        assert_eq!(a.end, Some(14_500));
        let bg = &l.lines[1];
        assert!(bg.background);
        assert_eq!(bg.text, "(hold on)");
        assert_eq!(bg.voice.as_deref(), Some("v1"));
        let c = &l.lines[2];
        assert_eq!(c.voice.as_deref(), Some("v2"));
        let pieces: Vec<_> = c.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(pieces, ["beau", "ti", "ful ", "day"]);
    }

    #[test]
    fn plain_text_is_unsynced() {
        let l = parse_any("first line\nsecond line\n").unwrap();
        assert!(!l.synced);
        assert_eq!(l.lines.len(), 2);
        assert!(parse_any("   ").is_none());
    }

    #[test]
    fn ttml_syllables() {
        let src = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" itunes:timing="Word" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
          <head><metadata><ttm:agent type="person" xml:id="v1"/><ttm:agent type="person" xml:id="v2"/></metadata></head>
          <body><div>
            <p begin="00:12.000" end="00:14.500" ttm:agent="v1"><span begin="00:12.000" end="00:12.400">Hold</span> <span begin="00:12.400" end="00:12.900">on</span> <span begin="00:12.900" end="00:13.300">ti</span><span begin="00:13.300" end="00:14.500">ght</span><span ttm:role="x-bg"><span begin="00:13.000" end="00:13.600">(oh</span> <span begin="00:13.600" end="00:14.000">yeah)</span></span></p>
            <p begin="15s" end="17s" ttm:agent="v2"><span begin="15s" end="17s">Day</span></p>
          </div></body></tt>"#;
        let l = parse_any(src).unwrap();
        assert_eq!(l.lines.len(), 3);
        let a = &l.lines[0];
        assert_eq!(a.voice.as_deref(), Some("v1"));
        let pieces: Vec<_> = a.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(pieces, ["Hold ", "on ", "ti", "ght"]);
        assert_eq!(a.text, "Hold on tight");
        let bg = &l.lines[1];
        assert!(bg.background);
        assert_eq!(bg.text, "(oh yeah)");
        assert_eq!(l.lines[2].voice.as_deref(), Some("v2"));
        assert_eq!(l.lines[2].start, Some(15_000));
    }

    #[test]
    fn gkl_round_trip_and_lrc_out() {
        let l = parse_lrc("[00:01.50]a\n[01:02.00]b")
            .unwrap()
            .source("test");
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(parse_any(&json).unwrap(), l);
        assert_eq!(to_lrc(&l), "[00:01.50]a\n[01:02.00]b\n");
    }
}
