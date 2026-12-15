//! Text functions that mimic the Python original (models.py) character for character, since
//! summaries and titles show up in the reader's catalog and are tested against the golden files.
//! Where the Go version had its own behaviour (regex classes, case folding, entity decoding), it
//! is kept, so the port gives exactly the same text.

use std::sync::LazyLock;

use regex::Regex;

use crate::fold::FOLD;

pub const MAX_SUMMARY: usize = 500;
pub const MAX_CONTENT: usize = 4000;
pub const TITLE_EXCERPT: usize = 80;

/// Python's `str.isspace()` and `\s` in str regexes: Unicode whitespace plus the control
/// characters 0x1c–0x1f, which Python counts as whitespace.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()`.
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `re.sub(r"\s+", " ", s).strip()`.
pub fn collapse_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split(is_space).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

// Go's RE2 classes are ASCII: `\b` is an ASCII word boundary and `\s` is [\t\n\f\r ].
static IMG_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<img(?-u:\b)[^>]*>").unwrap());
static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static MD_DATA_IMG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)!\[[^\]]*]\(data:[^)]+\)").unwrap());
static DATA_URI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"data:[^\t\n\f\r \p{Zs}\x{85}\x{2028}\x{2029}\x{1c}-\x{1f})>"]+"#).unwrap());

/// `html_to_text`: remove images and tags, decode entities, clean up.
pub fn html_to_text(v: &str) -> String {
    if py_strip(v).is_empty() {
        return String::new();
    }
    let v = IMG_TAG.replace_all(v, " ");
    let v = ANY_TAG.replace_all(&v, " ");
    clean_text(&unescape_html(&v))
}

/// `clean_text`: remove embedded data URIs and collapse whitespace.
pub fn clean_text(v: &str) -> String {
    if py_strip(v).is_empty() {
        return String::new();
    }
    let v = MD_DATA_IMG.replace_all(v, " ");
    let v = IMG_TAG.replace_all(&v, " ");
    let v = DATA_URI.replace_all(&v, " ");
    collapse_space(&v)
}

/// `excerpt`: collapse and shorten to `limit` characters (not bytes), with "...".
pub fn excerpt(v: &str, limit: usize) -> String {
    if v.is_empty() {
        return String::new();
    }
    let compact = collapse_space(v);
    match compact.char_indices().nth(limit) {
        None => compact,
        Some(_) => {
            let cut = compact.char_indices().nth(limit - 1).map_or(compact.len(), |(i, _)| i);
            format!("{}...", compact[..cut].trim_end_matches(is_space))
        }
    }
}

/// The first value that is non-empty after stripping, stripped.
pub fn first_text<'a>(values: &[&'a str]) -> &'a str {
    values.iter().map(|v| py_strip(v)).find(|v| !v.is_empty()).unwrap_or("")
}

/// Python's `_same_text`: whitespace collapsed, case folded.
pub fn same_text(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    equal_fold(&collapse_space(a), &collapse_space(b))
}

/// Go's `strings.EqualFold`: equal under Unicode simple case folding.
pub fn equal_fold(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (a.chars(), b.chars());
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(c), Some(d)) => {
                if c != d && fold(c) != fold(d) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn fold(c: char) -> char {
    match FOLD.binary_search_by_key(&c, |&(k, _)| k) {
        Ok(i) => FOLD[i].1,
        Err(_) => c,
    }
}

/// Go's `unicode.ToLower` for one character (always one character, unlike Rust's).
pub fn go_lower(c: char) -> char {
    if c == '\u{130}' {
        return 'i';
    }
    c.to_lowercase().next().unwrap_or(c)
}

// Windows-1252 for numeric references 0x80–0x9F, as in the HTML specification.
const REPLACEMENT_TABLE: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{02C6}',
    '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}',
    '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}',
    '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// All entities that do not end with ';' are 6 or fewer bytes long.
const LONGEST_ENTITY_WITHOUT_SEMICOLON: usize = 6;

/// Looks up a named character reference (without the '&') in the WHATWG table html5ever uses.
/// The second char is '\0' for single-character entities. Go's table lacks "nGt;" and "nLt;", so
/// they are left undecoded, as in the Go version. The table also maps every prefix of a name to
/// (0, 0) for the tokenizer; those are not entities.
fn entity(name: &[u8]) -> Option<(char, char)> {
    if matches!(name, b"nGt;" | b"nLt;") {
        return None;
    }
    let name = std::str::from_utf8(name).ok()?;
    match html5ever::data::NAMED_ENTITIES.get(name)? {
        (0, _) => None,
        &(c1, c2) => Some((char::from_u32(c1)?, char::from_u32(c2)?)),
    }
}

/// Go's `html.UnescapeString`.
pub fn unescape_html(s: &str) -> String {
    let Some(first) = s.find('&') else {
        return s.to_string();
    };
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    out.push_str(&s[..first]);
    let mut src = first;
    while src < b.len() {
        if b[src] != b'&' {
            let next = s[src..].find('&').map_or(b.len(), |i| src + i);
            out.push_str(&s[src..next]);
            src = next;
            continue;
        }
        src += unescape_entity(&s[src..], &mut out);
    }
    out
}

/// Reads an entity like "&lt;" at the start of `s` (which starts with '&'), appends what it
/// stands for and returns the number of bytes consumed.
fn unescape_entity(s: &str, out: &mut String) -> usize {
    let b = s.as_bytes();
    if b.len() <= 1 {
        out.push('&');
        return 1;
    }
    let mut i = 1;
    if b[i] == b'#' {
        if b.len() <= 3 {
            out.push('&');
            return 1;
        }
        i += 1;
        let hex = matches!(b[i], b'x' | b'X');
        if hex {
            i += 1;
        }
        let mut x: u32 = 0;
        while i < b.len() {
            let c = b[i];
            i += 1;
            let digit = if hex { (c as char).to_digit(16) } else { (c as char).to_digit(10) };
            if let Some(d) = digit {
                // Go's rune arithmetic wraps around in int32.
                x = x.wrapping_mul(if hex { 16 } else { 10 }).wrapping_add(d);
                continue;
            }
            if c != b';' {
                i -= 1;
            }
            break;
        }
        if i <= 3 {
            out.push('&');
            return 1;
        }
        let x = x as i32;
        let c = if (0x80..=0x9F).contains(&x) {
            REPLACEMENT_TABLE[(x - 0x80) as usize]
        } else if x <= 0 || (0xD800..=0xDFFF).contains(&x) || x > 0x10FFFF {
            '\u{FFFD}'
        } else {
            char::from_u32(x as u32).unwrap_or('\u{FFFD}')
        };
        out.push(c);
        return i;
    }

    while i < b.len() {
        let c = b[i];
        i += 1;
        if c.is_ascii_alphanumeric() {
            continue;
        }
        if c != b';' {
            i -= 1;
        }
        break;
    }
    let name = &b[1..i];
    if !name.is_empty() {
        if let Some((c1, c2)) = entity(name) {
            out.push(c1);
            if c2 != '\0' {
                out.push(c2);
            }
            return i;
        }
        let max = (name.len() - 1).min(LONGEST_ENTITY_WITHOUT_SEMICOLON);
        for j in (2..=max).rev() {
            if let Some((c1, '\0')) = entity(&name[..j]) {
                out.push(c1);
                return j + 1;
            }
        }
    }
    out.push_str(&s[..i]);
    i
}

/// Removes characters that are not allowed in XML 1.0. The Python original passed them through
/// and produced a broken feed.
fn xml_allowed(c: char) -> bool {
    !(c < '\u{20}' && !matches!(c, '\t' | '\n' | '\r')) && c != '\u{FFFE}' && c != '\u{FFFF}'
}

/// Text escaped the way ElementTree does.
pub fn xml_text(s: &str) -> String {
    escape(s, false, false)
}

/// Attribute values escaped the way ElementTree does.
pub fn xml_attr(s: &str) -> String {
    escape(s, true, true)
}

/// Attribute values in the EPUB's XHTML.
pub fn xhtml_attr(s: &str) -> String {
    escape(s, true, false)
}

fn escape(s: &str, quote: bool, whitespace: bool) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars().filter(|&c| xml_allowed(c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote => out.push_str("&quot;"),
            '\r' if whitespace => out.push_str("&#13;"),
            '\n' if whitespace => out.push_str("&#10;"),
            '\t' if whitespace => out.push_str("&#09;"),
            c => out.push(c),
        }
    }
    out
}

/// Go's `strings.ToValidUTF8(s, "\uFFFD")`: every run of invalid bytes becomes one U+FFFD.
pub fn to_valid_utf8(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    let mut invalid = false;
    for chunk in b.utf8_chunks() {
        if !chunk.valid().is_empty() {
            out.push_str(chunk.valid());
            invalid = false;
        }
        if !chunk.invalid().is_empty() && !invalid {
            out.push('\u{FFFD}');
            invalid = true;
        }
    }
    out
}

/// Go's conversion of bytes to runes (range over a string, strings.Map, encoding/json): every
/// invalid byte becomes its own U+FFFD.
pub fn lossy_per_byte(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    for chunk in b.utf8_chunks() {
        out.push_str(chunk.valid());
        for _ in chunk.invalid() {
            out.push('\u{FFFD}');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_cases() {
        for (input, limit, want) in [
            ("", 10, ""),
            ("  a \n\t b  ", 10, "a b"),
            ("åäöåäö", 6, "åäöåäö"),
            ("åäöåäöx", 6, "åäöåä..."),
            ("abc   defgh", 6, "abc d..."),
            ("abcd efgh", 6, "abcd..."), // rstrip before "..."
            ("a b c", 10, "a b c"),
            ("a\x1cb", 10, "a b"), // Python counts 0x1c as whitespace
        ] {
            assert_eq!(excerpt(input, limit), want, "excerpt({input:?}, {limit})");
        }
    }

    #[test]
    fn html_to_text_cases() {
        for (input, want) in [
            ("", ""),
            ("   ", ""),
            ("<p>a &amp; b</p><IMG\nsrc=x>c", "a & b c"),
            ("<p>x</p><img src='data:image/png;b'>y", "x y"),
            ("text data:image/png;base64,AAA) end", "text ) end"),
            ("![alt](data:image/png;base64,AAA) left", "left"),
            ("&eacute;&nbsp;&#x41;", "é A"),
        ] {
            assert_eq!(html_to_text(input), want, "html_to_text({input:?})");
        }
    }

    /// Every name in Go's table (generated into entities.rs) and every prefix of one decodes the
    /// same with html5ever's table.
    #[test]
    fn entities_match_go_table() {
        use crate::entities::ENTITIES;
        let go = |name: &[u8]| {
            ENTITIES.binary_search_by(|(k, _, _)| k.as_bytes().cmp(name)).ok().map(|i| (ENTITIES[i].1, ENTITIES[i].2))
        };
        let mut checked = 0;
        for (name, _, _) in ENTITIES.iter() {
            for n in 1..=name.len() {
                let key = &name.as_bytes()[..n];
                assert_eq!(entity(key), go(key), "{:?}", std::str::from_utf8(key));
                checked += 1;
            }
        }
        assert!(checked > 10_000);
        for (name, _) in html5ever::data::NAMED_ENTITIES.entries() {
            assert_eq!(entity(name.as_bytes()), go(name.as_bytes()), "{name:?}");
        }
    }

    #[test]
    fn unescape_like_go() {
        for (input, want) in [
            ("&amp;&lt;&GT;", "&<>"),
            ("&ampx &amp", "&x &"),
            ("&notit; &notin;", "¬it; ∉"),
            ("&#128; &#x80; &#0; &#xD800; &#1114112;", "€ € \u{FFFD} \u{FFFD} \u{FFFD}"),
            ("&#; &#x; &# &", "&#; \u{FFFD} &# &"),
            ("&NotEqualTilde; &bogus;", "\u{2242}\u{338} &bogus;"),
            ("&#65&#x42;C", "ABC"),
        ] {
            assert_eq!(unescape_html(input), want, "unescape({input:?})");
        }
    }

    #[test]
    fn equal_fold_like_go() {
        assert!(equal_fold("Straße", "STRAẞE"));
        assert!(equal_fold("ſ", "S"));
        assert!(equal_fold("Σς", "σΣ"));
        assert!(equal_fold("\u{212A}", "k"));
        assert!(!equal_fold("ab", "abc"));
        assert!(!equal_fold("İ", "i"));
    }

    #[test]
    fn invalid_utf8() {
        assert_eq!(to_valid_utf8(b"a\xff\xfeb\xe2\x82c"), "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(lossy_per_byte(b"a\xff\xfeb\xe2\x82c"), "a\u{FFFD}\u{FFFD}b\u{FFFD}\u{FFFD}c");
    }
}
