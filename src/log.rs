//! Log lines in the format of Go's log/slog text handler, which the Go version wrote:
//! `time=2026-01-02T03:04:05.678Z level=INFO msg=request method=GET path=/opds status=200 ms=3`.

use std::io::Write;

use crate::time::{log_time, now};

#[derive(Clone, Copy)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// A value in a log line.
pub enum V<'a> {
    S(&'a str),
    I(i64),
}

#[derive(Clone, Copy)]
pub struct Logger {
    pub enabled: bool,
}

impl Logger {
    pub fn log(&self, level: Level, msg: &str, attrs: &[(&str, V)]) {
        if !self.enabled {
            return;
        }
        let level = match level {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        };
        let mut line = format!("time={} level={level} msg={}", log_time(now()), quote(msg));
        for (k, v) in attrs {
            line.push(' ');
            line.push_str(k);
            line.push('=');
            match v {
                V::S(s) => line.push_str(&quote(s)),
                V::I(i) => line.push_str(&i.to_string()),
            }
        }
        line.push('\n');
        let _ = std::io::stdout().lock().write_all(line.as_bytes());
    }
}

/// slog quotes a value that is empty or holds a space, '=', '"' or a character that isn't
/// printable.
fn quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c != ' ' && c != '=' && c != '"' && !c.is_whitespace() && !c.is_control() && c != '\u{FFFD}');
    if plain {
        return s.to_string();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn quoting() {
        assert_eq!(super::quote("/opds"), "/opds");
        assert_eq!(super::quote("karakeep-opds starting"), "\"karakeep-opds starting\"");
        assert_eq!(super::quote(""), "\"\"");
        assert_eq!(super::quote("a\"b\n"), "\"a\\\"b\\n\"");
    }
}
