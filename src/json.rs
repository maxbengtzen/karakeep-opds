//! JSON in and out the way the Go version did it.
//!
//! Output: compact like Python's `json.dumps(ensure_ascii=False, separators=(",", ":"))`, with
//! Go's escapes (U+2028 and U+2029 are escaped too). Values are written by hand with [`Obj`], in
//! the field order of the original.
//!
//! Input: Go's decoder turns invalid UTF-8 and lone surrogate escapes (which JavaScript's
//! `JSON.stringify` writes for a broken emoji) into U+FFFD, and ignores what follows the first
//! value. serde_json would reject all three, so the input is cleaned first.

use serde_json::Value;

/// Appends `s` as a JSON string.
pub fn push_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A JSON string.
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    push_str(&mut out, s);
    out
}

/// Builds an object field by field. Values are raw JSON.
pub struct Obj(String);

impl Obj {
    pub fn new() -> Obj {
        Obj(String::from("{"))
    }

    pub fn raw(mut self, key: &str, json: &str) -> Obj {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        push_str(&mut self.0, key);
        self.0.push(':');
        self.0.push_str(json);
        self
    }

    pub fn str(self, key: &str, value: &str) -> Obj {
        self.raw(key, &string(value))
    }

    pub fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

/// A JSON array of raw JSON values.
pub fn array<I: IntoIterator<Item = String>>(items: I) -> String {
    let mut out = String::from("[");
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&item);
    }
    out.push(']');
    out
}

/// Parses the first JSON value in `body` like Go's `json.Decoder` with `UseNumber`.
pub fn parse(body: &[u8]) -> Result<Value, serde_json::Error> {
    let lossy = crate::text::lossy_per_byte(body);
    let text = clean_surrogates(&lossy);
    let mut values = serde_json::Deserializer::from_str(&text).into_iter::<Value>();
    match values.next() {
        Some(v) => v,
        None => serde_json::from_str::<Value>(""), // the "EOF" error
    }
}

fn is_high(u: u32) -> bool {
    (0xD800..0xDC00).contains(&u)
}

fn is_low(u: u32) -> bool {
    (0xDC00..0xE000).contains(&u)
}

/// Replaces `\uXXXX` escapes of lone surrogates inside strings with `�`.
fn clean_surrogates(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("\\u") {
        return s.into();
    }
    let b = s.as_bytes();
    let hex4 = |i: usize| -> Option<u32> {
        let h = b.get(i..i + 4)?;
        u32::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()
    };
    let escape_at = |i: usize| -> Option<u32> {
        if b.get(i) == Some(&b'\\') && b.get(i + 1) == Some(&b'u') { hex4(i + 2) } else { None }
    };
    let mut out = String::with_capacity(s.len());
    let (mut i, mut last, mut in_string) = (0, 0, false);
    while i < b.len() {
        match b[i] {
            b'"' => {
                in_string = !in_string;
                i += 1;
            }
            b'\\' if in_string => match escape_at(i) {
                Some(u) if is_high(u) && escape_at(i + 6).is_some_and(is_low) => i += 12,
                Some(u) if is_high(u) || is_low(u) => {
                    out.push_str(&s[last..i]);
                    out.push_str("\\ufffd");
                    i += 6;
                    last = i;
                }
                _ => i += 2,
            },
            _ => i += 1,
        }
    }
    out.push_str(&s[last..]);
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_like_go() {
        let want = ["\"a\\\"\\\\\\n\\r\\t\\b\\f\\u0001<&>\\u2028å\""].concat();
        assert_eq!(string("a\"\\\n\r\t\u{8}\u{c}\u{1}<&>\u{2028}å"), want);
    }

    #[test]
    fn lenient_input() {
        let input = "{\"t\":\"a\\ud83d b\\ude00 \\ud83d\\ude00 \\\\ud800\",\"n\":1.0} trailing";
        let v = parse(input.as_bytes()).unwrap();
        assert_eq!(v["t"], "a\u{FFFD} b\u{FFFD} 😀 \\ud800");
        assert_eq!(v["n"].to_string(), "1.0");
        let v = parse(b"{\"t\":\"a\xffb\"}").unwrap();
        assert_eq!(v["t"], "a\u{FFFD}b");
        assert!(parse(b"").is_err());
        assert!(parse(b"{").is_err());
    }
}
