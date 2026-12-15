//! URL escaping and query strings the way Go's net/url does them. Values are bytes, since Go
//! strings (and therefore a query or a path) may hold invalid UTF-8.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

/// What Go leaves unescaped everywhere: letters, digits and "-_.~".
const UNRESERVED: AsciiSet = NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// `url.QueryEscape` escapes everything else (space becomes '+', see below).
const QUERY: &AsciiSet = &UNRESERVED;

/// `url.PathEscape` also leaves "$&+:=@" alone ('/', ';', ',' and '?' are escaped).
const PATH: &AsciiSet = &UNRESERVED.remove(b'$').remove(b'&').remove(b'+').remove(b':').remove(b'=').remove(b'@');

/// `url.QueryEscape`: space becomes '+'. A '%' in the input is escaped, so "%20" in the output is
/// always a space.
pub fn query_escape(v: &[u8]) -> String {
    percent_encode(v, QUERY).to_string().replace("%20", "+")
}

/// `url.PathEscape`: a path segment.
pub fn path_escape(v: &[u8]) -> String {
    percent_encode(v, PATH).to_string()
}

/// `url.QueryUnescape` (`plus`) or `url.PathUnescape`. `None` for a bad % escape, which
/// percent-encoding would pass through.
pub fn unescape(s: &[u8], plus: bool) -> Option<Vec<u8>> {
    for (i, _) in s.iter().enumerate().filter(|&(_, &c)| c == b'%') {
        if !s.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) {
            return None;
        }
    }
    if plus && s.contains(&b'+') {
        let s: Vec<u8> = s.iter().map(|&c| if c == b'+' { b' ' } else { c }).collect();
        return Some(percent_decode(&s).collect());
    }
    Some(percent_decode(s).collect())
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
        assert_eq!(query_escape(b"%20*!'()\xff"), "%2520%2A%21%27%28%29%FF");
        assert_eq!(path_escape(b"%20*~\x00"), "%2520%2A~%00");
    }

    #[test]
    fn unescaping() {
        assert_eq!(unescape(b"a+b%2B%c3%A5", true).unwrap(), "a b+å".as_bytes());
        assert_eq!(unescape(b"a+b%2B", false).unwrap(), b"a+b+");
        assert_eq!(unescape(b"%FF", false).unwrap(), b"\xff");
        for bad in [&b"%"[..], b"%2", b"%zz", b"a%2g", b"%%41"] {
            assert_eq!(unescape(bad, true), None, "{bad:?}");
        }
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
