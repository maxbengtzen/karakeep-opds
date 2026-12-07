//! The media type of a Content-Type header, like the Go version: `mime.ParseMediaType`, and
//! when that fails the part before ';' as it is.

fn is_tspecial(c: u8) -> bool {
    b"()<>@,;:\\\"/[]?=".contains(&c)
}

fn is_token_char(c: u8) -> bool {
    c > 0x20 && c < 0x7f && !is_tspecial(c)
}

fn consume_token(v: &str) -> (&str, &str) {
    let n = v.bytes().position(|c| !is_token_char(c)).unwrap_or(v.len());
    (&v[..n], &v[n..])
}

fn consume_value(v: &str) -> Option<(String, &str)> {
    if !v.starts_with('"') {
        let (t, rest) = consume_token(v);
        return Some((t.to_string(), rest));
    }
    let b = v.as_bytes();
    let mut out = Vec::new();
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'"' => return Some((String::from_utf8_lossy(&out).into_owned(), &v[i + 1..])),
            b'\\' if i + 1 < b.len() && is_tspecial(b[i + 1]) => {
                out.push(b[i + 1]);
                i += 1;
            }
            b'\r' | b'\n' => return None,
            c => out.push(c),
        }
        i += 1;
    }
    None
}

fn trim_left(v: &str) -> &str {
    v.trim_start_matches(char::is_whitespace)
}

/// One `; key=value`. `None` if there is none.
fn consume_param(v: &str) -> Option<(String, String, &str)> {
    let rest = trim_left(trim_left(v).strip_prefix(';')?);
    let (param, rest) = consume_token(rest);
    if param.is_empty() {
        return None;
    }
    let rest = trim_left(trim_left(rest).strip_prefix('=')?);
    let (value, rest2) = consume_value(rest)?;
    if value.is_empty() && rest2.len() == rest.len() {
        return None;
    }
    Some((param.to_ascii_lowercase(), value, rest2))
}

fn parse_media_type(v: &str) -> Option<String> {
    let base = v.split(';').next().unwrap_or("");
    let mediatype: String = base.chars().map(crate::text::go_lower).collect::<String>().trim().to_string();
    let (typ, rest) = consume_token(&mediatype);
    if typ.is_empty() {
        return None;
    }
    if !rest.is_empty() {
        let (sub, rest) = consume_token(rest.strip_prefix('/')?);
        if sub.is_empty() || !rest.is_empty() {
            return None;
        }
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut v = &v[base.len()..];
    loop {
        v = trim_left(v);
        if v.is_empty() {
            break;
        }
        match consume_param(v) {
            Some((key, value, rest)) => {
                if seen.iter().any(|(k, val)| *k == key && *val != value) {
                    return None;
                }
                seen.push((key, value));
                v = rest;
            }
            None if v.trim() == ";" => break,
            None => return None,
        }
    }
    Some(mediatype)
}

/// The media type without parameters, or `fallback` for an empty header.
pub fn media_type(header: &str, fallback: &str) -> String {
    if header.is_empty() {
        return fallback.to_string();
    }
    parse_media_type(header).unwrap_or_else(|| header.split(';').next().unwrap_or("").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::media_type;

    #[test]
    fn media_types() {
        for (h, want) in [
            ("", "fb"),
            ("image/png", "image/png"),
            ("IMAGE/PNG; charset=binary", "image/png"),
            ("text/html;charset=\"utf-8\";", "text/html"),
            ("IMAGE/PNG; =bad", "IMAGE/PNG"),
            ("Text/HTML; a=1; A=2", "Text/HTML"),
            ("text/html; a=1; a=1", "text/html"),
            ("image/png x", "image/png x"),
        ] {
            assert_eq!(media_type(h, "fb"), want, "{h:?}");
        }
    }
}
