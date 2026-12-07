//! URL escaping and query strings the way Go's net/url does them. Values are bytes, since Go
//! strings (and therefore a query or a path) may hold invalid UTF-8.

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~')
}

/// `url.QueryEscape`: space becomes '+'.
pub fn query_escape(v: &[u8]) -> String {
    let mut out = String::with_capacity(v.len());
    for &c in v {
        if unreserved(c) {
            out.push(c as char);
        } else if c == b' ' {
            out.push('+');
        } else {
            push_hex(&mut out, c);
        }
    }
    out
}

/// `url.PathEscape`: a path segment ('/' and ';' and ',' and '?' are escaped too).
pub fn path_escape(v: &[u8]) -> String {
    let mut out = String::with_capacity(v.len());
    for &c in v {
        if unreserved(c) || matches!(c, b'$' | b'&' | b'+' | b':' | b'=' | b'@') {
            out.push(c as char);
        } else {
            push_hex(&mut out, c);
        }
    }
    out
}

fn push_hex(out: &mut String, c: u8) {
    out.push('%');
    out.push(HEX[(c >> 4) as usize] as char);
    out.push(HEX[(c & 15) as usize] as char);
}

fn unhex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// `url.QueryUnescape` (`plus`) or `url.PathUnescape`. `None` for a bad % escape.
pub fn unescape(s: &[u8], plus: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                let hi = unhex(*s.get(i + 1)?)?;
                let lo = unhex(*s.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

/// `r.URL.Query().Get(key)`: the first value, after `url.ParseQuery`'s rules (pairs with ';' or a
/// bad escape are skipped).
pub fn query_get(raw: &str, key: &str) -> Vec<u8> {
    for pair in raw.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(k), Some(v)) = (unescape(k.as_bytes(), true), unescape(v.as_bytes(), true)) else {
            continue;
        };
        if k == key.as_bytes() {
            return v;
        }
    }
    Vec::new()
}

/// Go's `path.Clean`, keeping a trailing slash, as `http.ServeMux` uses it.
pub fn clean_path(p: &str) -> String {
    if p.is_empty() {
        return "/".into();
    }
    let p = if p.starts_with('/') { p.to_string() } else { format!("/{p}") };
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if p.ends_with('/') && out != "/" {
        out.push('/');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(query_escape("å & b+c/~".as_bytes()), "%C3%A5+%26+b%2Bc%2F~");
        assert_eq!(path_escape(b"a/b;c,d?e $&+:=@"), "a%2Fb%3Bc%2Cd%3Fe%20$&+:=@");
    }

    #[test]
    fn query() {
        assert_eq!(query_get("q=%C3%A5+%26+b&q=2", "q"), "å & b".as_bytes());
        assert_eq!(query_get("q=%zz&q=ok", "q"), b"ok");
        assert_eq!(query_get("a;b=1&q=x;y&q=z", "q"), b"z");
        assert_eq!(query_get("cursor", "cursor"), b"");
        assert_eq!(query_get("x=%FF", "x"), b"\xff");
    }

    #[test]
    fn clean() {
        for (input, want) in [
            ("/opds", "/opds"),
            ("//opds", "/opds"),
            ("/opds/", "/opds/"),
            ("/a/../opds/./recent", "/opds/recent"),
            ("/..", "/"),
        ] {
            assert_eq!(clean_path(input), want);
        }
    }
}
