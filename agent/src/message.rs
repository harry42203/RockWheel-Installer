//! The catalogs' message format, as i18n.js reads it: `{name}`,
//! `{n, plural, =0 {…} one {…} other {…}}` with `#` for the number, and
//! `{x, select, a {…} other {…}}`. Apostrophes are plain text. A message
//! that doesn't parse is shown as written, never as an error.

use crate::plural;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(u64),
    Text(String),
}

impl From<u64> for Value {
    fn from(n: u64) -> Self {
        Value::Num(n)
    }
}

impl From<usize> for Value {
    fn from(n: usize) -> Self {
        Value::Num(n as u64)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Text(s)
    }
}

pub type Values = HashMap<&'static str, Value>;

#[derive(Debug)]
enum Part {
    Text(String),
    Hash,
    Arg(String),
    Choice { arg: String, plural: bool, cases: Vec<(String, Vec<Part>)> },
}

/// Nesting deeper than the catalogs ever do is refused
const MAX_DEPTH: usize = 8;

fn parse(chars: &[char], pos: &mut usize, depth: usize, in_plural: bool) -> Option<Vec<Part>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut parts = Vec::new();
    let mut buf = String::new();
    while *pos < chars.len() {
        match chars[*pos] {
            '{' => {
                if !buf.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut buf)));
                }
                *pos += 1;
                parts.push(parse_arg(chars, pos, depth, in_plural)?);
            }
            '}' => break,
            '#' if in_plural => {
                if !buf.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut buf)));
                }
                parts.push(Part::Hash);
                *pos += 1;
            }
            c => {
                buf.push(c);
                *pos += 1;
            }
        }
    }
    if !buf.is_empty() {
        parts.push(Part::Text(buf));
    }
    Some(parts)
}

fn word(chars: &[char], pos: &mut usize) -> String {
    while *pos < chars.len() && chars[*pos].is_whitespace() {
        *pos += 1;
    }
    let start = *pos;
    while *pos < chars.len() && (chars[*pos].is_alphanumeric() || matches!(chars[*pos], '_' | '-' | '=')) {
        *pos += 1;
    }
    let w: String = chars[start..*pos].iter().collect();
    while *pos < chars.len() && chars[*pos].is_whitespace() {
        *pos += 1;
    }
    w
}

/// After a `{`: an argument, up to its `}`. A select's cases inside a
/// plural keep its `#`.
fn parse_arg(chars: &[char], pos: &mut usize, depth: usize, in_plural: bool) -> Option<Part> {
    let name = word(chars, pos);
    if name.is_empty() {
        return None;
    }
    match chars.get(*pos)? {
        '}' => {
            *pos += 1;
            Some(Part::Arg(name))
        }
        ',' => {
            *pos += 1;
            let kind = word(chars, pos);
            let plural = match kind.as_str() {
                "plural" => true,
                "select" => false,
                _ => return None,
            };
            if chars.get(*pos) != Some(&',') {
                return None;
            }
            *pos += 1;
            let mut cases = Vec::new();
            loop {
                let sel = word(chars, pos);
                if sel.is_empty() {
                    break;
                }
                if chars.get(*pos) != Some(&'{') {
                    return None;
                }
                *pos += 1;
                let body = parse(chars, pos, depth + 1, plural || in_plural)?;
                if chars.get(*pos) != Some(&'}') {
                    return None;
                }
                *pos += 1;
                cases.push((sel, body));
            }
            if chars.get(*pos) != Some(&'}') || !cases.iter().any(|(s, _)| s == "other") {
                return None;
            }
            *pos += 1;
            Some(Part::Choice { arg: name, plural, cases })
        }
        _ => None,
    }
}

fn render(parts: &[Part], values: &Values, tag: &str, hash: Option<u64>, out: &mut String) {
    for p in parts {
        match p {
            Part::Text(t) => out.push_str(t),
            Part::Hash => {
                if let Some(n) = hash {
                    out.push_str(&n.to_string());
                }
            }
            Part::Arg(name) => match values.get(name.as_str()) {
                Some(Value::Num(n)) => out.push_str(&n.to_string()),
                Some(Value::Text(t)) => out.push_str(t),
                None => {}
            },
            Part::Choice { arg, plural, cases } => {
                let v = values.get(arg.as_str());
                let pick = |sel: &str| cases.iter().find(|(s, _)| s == sel).map(|(_, b)| b);
                let (body, hash) = if *plural {
                    let n = match v {
                        Some(Value::Num(n)) => Some(*n),
                        _ => None,
                    };
                    let exact = n.and_then(|n| pick(&format!("={n}")));
                    let body = exact
                        .or_else(|| n.and_then(|n| pick(plural::category(tag, n))))
                        .or_else(|| pick("other"));
                    (body, n)
                } else {
                    let s = match v {
                        Some(Value::Text(t)) => t.clone(),
                        Some(Value::Num(n)) => n.to_string(),
                        None => String::new(),
                    };
                    // "other" is a case only by its own name; a value that
                    // happens to be called that takes it too
                    (pick(&s).or_else(|| pick("other")), hash)
                };
                if let Some(b) = body {
                    render(b, values, tag, hash, out);
                }
            }
        }
    }
}

/// `text` with `values`, in `tag`'s language
pub fn format(text: &str, values: &Values, tag: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut pos = 0;
    match parse(&chars, &mut pos, 0, false) {
        Some(parts) if pos == chars.len() => {
            let mut out = String::new();
            render(&parts, values, tag, None, &mut out);
            out
        }
        _ => text.to_string(),
    }
}

/// Whether `text` parses as a message
pub fn valid(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut pos = 0;
    parse(&chars, &mut pos, 0, false).is_some() && pos == chars.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(pairs: &[(&'static str, Value)]) -> Values {
        pairs.iter().cloned().collect()
    }

    #[test]
    fn formats_as_i18n_js_does() {
        let sent = "{n, plural, one {Sent # play} other {Sent # plays}} · {when}";
        assert_eq!(format(sent, &v(&[("n", 1u64.into()), ("when", "today".into())]), "en-GB"), "Sent 1 play · today");
        assert_eq!(format(sent, &v(&[("n", 12u64.into()), ("when", "today".into())]), "en-GB"), "Sent 12 plays · today");
        let ru = "{n, plural, one {# песня} few {# песни} many {# песен} other {# песни}}";
        assert_eq!(format(ru, &v(&[("n", 21u64.into())]), "ru"), "21 песня");
        assert_eq!(format(ru, &v(&[("n", 23u64.into())]), "ru"), "23 песни");
        assert_eq!(format(ru, &v(&[("n", 11u64.into())]), "ru"), "11 песен");
        // exact cases first, then the category, then other
        let z = "{n, plural, =0 {none} one {# one} other {# more}}";
        assert_eq!(format(z, &v(&[("n", 0u64.into())]), "en-GB"), "none");
        assert_eq!(format(z, &v(&[("n", 5u64.into())]), "ar"), "5 more");
        let day = "{day, select, today {today at {time}} yesterday {yesterday at {time}} other {{date}, {time}}}";
        let at = |d: &str| v(&[("day", d.into()), ("time", "15:40".into()), ("date", "14 Nov".into())]);
        assert_eq!(format(day, &at("today"), "en-GB"), "today at 15:40");
        assert_eq!(format(day, &at("someday"), "en-GB"), "14 Nov, 15:40");
        // apostrophes are text; a missing value is empty
        assert_eq!(format("RockWheel’s {x} isn't", &Values::new(), "en-GB"), "RockWheel’s  isn't");
        // # outside a plural is text
        assert_eq!(format("# {n}", &v(&[("n", 3u64.into())]), "en-GB"), "# 3");
    }

    #[test]
    fn a_broken_message_is_shown_as_written() {
        for bad in ["{n, plural, one {x}}", "{n, plural, one {x} other {y}", "{n, ordinal, other {x}}", "{", "a } b", "{}"] {
            assert!(!valid(bad), "{bad}");
            assert_eq!(format(bad, &Values::new(), "en-GB"), bad);
        }
        let deep = "{a, select, other {".repeat(20) + &"}}".repeat(20);
        assert!(!valid(&deep));
        assert!(valid("{a, select, x {{b, plural, one {#} other {# s}}} other {}}"));
        let inner = "{n, plural, other {{w, select, a {# a} other {# b}}}}";
        assert_eq!(format(inner, &v(&[("n", 4u64.into()), ("w", "a".into())]), "en-GB"), "4 a");
    }
}
