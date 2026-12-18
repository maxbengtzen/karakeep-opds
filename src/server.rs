//! The HTTP interface. One handler routes by itself, with the rules of Go's ServeMux that the Go
//! version had: unclean paths are redirected, every method but GET and HEAD gets 405, and the
//! path is matched segment by segment after unescaping.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header};
use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use crate::config::Config;
use crate::dashboard::{Stats, card};
use crate::dom::Dom;
use crate::epub::{SourceImage, image_ext, render_epub};
use crate::karakeep::{BookmarkPage, Error, Karakeep};
use crate::log::{Level, Logger, V};
use crate::opds::{Query, TYPE_EPUB, TYPE_OPDS2, detail, opds1_catalog, opds1_feed, opds2_catalog, opds2_feed};
use crate::sanitize::extract_image_urls;
use crate::text::{lossy_per_byte, to_valid_utf8};
use crate::time::Micros;
use crate::urlenc::{clean_path, query_get, unescape};

/// The largest asset (article HTML or cover image) fetched from Karakeep.
const MAX_ASSET_BYTES: usize = 32 << 20;

/// How many EPUBs are built at the same time; further requests wait. A build holds the article
/// and its images in memory, so this bounds the memory a burst of downloads can use.
pub const MAX_EPUB_BUILDS: usize = 4;

pub type ImageFuture = Pin<Box<dyn Future<Output = Option<SourceImage>> + Send>>;
pub type FetchImage = Arc<dyn Fn(String) -> ImageFuture + Send + Sync>;

/// Everything a request needs. `fetch_image` and `now` are replaced in tests.
pub struct App {
    pub cfg: Config,
    pub karakeep: Karakeep,
    pub fetch_image: FetchImage,
    pub now: Box<dyn Fn() -> Micros + Send + Sync>,
    pub log: Logger,
    pub stats: Stats,
    pub version: &'static str,
    /// [`MAX_EPUB_BUILDS`] permits.
    pub epub_slots: tokio::sync::Semaphore,
}

fn response(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response<Body> {
    let mut r = Response::new(body.into());
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    r
}

fn with_header(mut r: Response<Body>, name: header::HeaderName, value: &str) -> Response<Body> {
    if let Ok(v) = HeaderValue::from_str(value) {
        r.headers_mut().insert(name, v);
    }
    r
}

/// Responds like FastAPI's HTTPException: {"detail": "..."}.
fn detail_response(status: StatusCode, msg: &str) -> Response<Body> {
    response(status, "application/json", detail(msg))
}

fn not_found() -> Response<Body> {
    detail_response(StatusCode::NOT_FOUND, "Not Found")
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> &[u8] {
    headers.get(name).map_or(b"", |v| v.as_bytes())
}

/// Logs method, path, status and duration. The query string (search terms) and credentials
/// are not logged.
pub async fn handle(app: Arc<App>, req: Request<Body>) -> Response<Body> {
    let start = Instant::now();
    // The body is never read; the parts can be shared across awaits.
    let (req, _) = req.into_parts();
    let Some(path) = unescape(req.uri.path().as_bytes(), false) else {
        return response(StatusCode::BAD_REQUEST, "text/plain; charset=utf-8", "400 Bad Request");
    };
    let path = lossy_per_byte(&path);
    let mut resp = route(&app, &req).await;
    resp.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if path != "/healthz" && path != "/api/dashboard" {
        app.log.log(
            Level::Info,
            "request",
            &[
                ("method", V::S(req.method.as_str())),
                ("path", V::S(&path)),
                ("status", V::I(resp.status().as_u16() as i64)),
                ("ms", V::I(start.elapsed().as_millis() as i64)),
            ],
        );
    }
    resp
}

async fn route(app: &App, req: &Parts) -> Response<Body> {
    let raw = req.uri.path();
    let clean = clean_path(raw);
    if clean != raw {
        let location = match req.uri.query() {
            Some(q) => format!("{clean}?{q}"),
            None => clean.clone(),
        };
        let body = format!("<a href=\"{}\">Moved Permanently</a>.\n\n", crate::text::xhtml_attr(&location));
        let r = response(StatusCode::MOVED_PERMANENTLY, "text/html; charset=utf-8", body);
        return with_header(r, header::LOCATION, &location);
    }
    if req.method != Method::GET && req.method != Method::HEAD {
        let r = response(StatusCode::METHOD_NOT_ALLOWED, "text/plain; charset=utf-8", "Method Not Allowed\n");
        return with_header(r, header::ALLOW, "GET, HEAD");
    }
    let segments: Vec<Vec<u8>> =
        raw[1..].split('/').map(|s| unescape(s.as_bytes(), false).unwrap_or_default()).collect();
    let seg: Vec<&[u8]> = segments.iter().map(Vec::as_slice).collect();
    let query = req.uri.query().unwrap_or("");
    match seg.as_slice() {
        [b"healthz"] => response(StatusCode::OK, "application/json", r#"{"status":"ok"}"#),
        [b"api", b"dashboard"] if !app.cfg.dashboard_token.is_empty() => dashboard(app, &req.headers),
        _ => {
            if let Some(r) = auth(app, &req.headers) {
                return r;
            }
            match seg.as_slice() {
                [b"opds"] => response(
                    StatusCode::OK,
                    "application/atom+xml; charset=utf-8",
                    opds1_catalog(&base_url(app, req), (app.now)()),
                ),
                [b"opds2"] => response(StatusCode::OK, TYPE_OPDS2, opds2_catalog(&base_url(app, req))),
                [b"opds", b"recent"] => feed(app, req, query, 1, false).await,
                [b"opds", b"search"] => feed(app, req, query, 1, true).await,
                [b"opds2", b"recent"] => feed(app, req, query, 2, false).await,
                [b"opds2", b"search"] => feed(app, req, query, 2, true).await,
                [b"opds", b"bookmarks", file] => epub(app, file).await,
                _ => not_found(),
            }
        }
    }
}

/// Go's `ascii.EqualFold` on a prefix.
fn has_prefix_fold(s: &[u8], prefix: &str) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Compares two secrets by their SHA-256 digests, without stopping at the first difference: the
/// time it takes says nothing about the secret, not even its length.
fn secret_eq(a: &[u8], b: &[u8]) -> bool {
    let a = ring::digest::digest(&ring::digest::SHA256, a);
    let b = ring::digest::digest(&ring::digest::SHA256, b);
    a.as_ref().iter().zip(b.as_ref()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Go's `base64.StdEncoding`: padding required, bits after the last byte ignored.
const GO_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

/// Go's `base64.StdEncoding.DecodeString`, which ignores line breaks.
fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let s: Vec<u8> = input.iter().copied().filter(|&c| c != b'\r' && c != b'\n').collect();
    GO_BASE64.decode(s).ok()
}

/// Requires Basic authentication. The responses match FastAPI's HTTPBasic, except that a wrong
/// password also gets WWW-Authenticate, so the reader prompts again.
fn auth(app: &App, headers: &HeaderMap) -> Option<Response<Body>> {
    let challenge =
        |msg| with_header(detail_response(StatusCode::UNAUTHORIZED, msg), header::WWW_AUTHENTICATE, "Basic");
    let h = header_str(headers, header::AUTHORIZATION);
    let creds = if has_prefix_fold(h, "Basic ") { decode_base64(&h[6..]) } else { None };
    let Some(creds) = creds else {
        return Some(challenge("Not authenticated"));
    };
    let Some(colon) = creds.iter().position(|&c| c == b':') else {
        return Some(challenge("Not authenticated"));
    };
    // Both are always compared, so a wrong user name takes as long as a wrong password.
    let user_ok = secret_eq(&creds[..colon], app.cfg.username.as_bytes());
    let pass_ok = secret_eq(&creds[colon + 1..], app.cfg.password.as_bytes());
    if !user_ok || !pass_ok {
        return Some(challenge("Unauthorized"));
    }
    None
}

/// SERVICE_BASE_URL, otherwise the scheme and host of the request.
fn base_url(app: &App, req: &Parts) -> String {
    if !app.cfg.service_origin.is_empty() {
        return app.cfg.service_origin.clone();
    }
    let scheme = match header_str(&req.headers, header::HeaderName::from_static("x-forwarded-proto")) {
        b"https" => "https",
        _ => "http",
    };
    let host = match req.uri.authority() {
        Some(a) => a.as_str().to_string(),
        None => lossy_per_byte(header_str(&req.headers, header::HOST)),
    };
    format!("{scheme}://{host}")
}

async fn feed(app: &App, req: &Parts, query: &str, version: u8, search: bool) -> Response<Body> {
    let now = (app.now)();
    let cursor = query_get(query, "cursor");
    let q = query_get(query, "q");
    let q_text = lossy_per_byte(&q);
    let (title, result) = if search {
        let title = format!("Search: {q_text}");
        if q_text.trim().is_empty() {
            // Karakeep rejects an empty search (the original returned 502). The catalog's
            // search link points here with an empty q, so answer with an empty list.
            (title, Ok(BookmarkPage::default()))
        } else {
            (title, app.karakeep.search_bookmarks(&q, &cursor, now).await)
        }
    } else {
        ("Recent bookmarks".to_string(), app.karakeep.list_bookmarks(&cursor, now).await)
    };
    let page = match result {
        Ok(page) => page,
        Err(e) => {
            return bad_gateway(
                app,
                &lossy_per_byte(&unescape(req.uri.path().as_bytes(), false).unwrap_or_default()),
                &e,
            );
        }
    };
    app.stats.feeds.add((app.now)());
    let self_path = match (version, search) {
        (1, false) => "/opds/recent",
        (1, true) => "/opds/search",
        (_, false) => "/opds2/recent",
        (_, true) => "/opds2/search",
    };
    let query = Query { raw: &q, text: &q_text };
    let query = search.then_some(&query);
    let base = base_url(app, req);
    if version == 1 {
        response(
            StatusCode::OK,
            "application/atom+xml; charset=utf-8",
            opds1_feed(&title, &page, &base, self_path, query, now),
        )
    } else {
        response(StatusCode::OK, TYPE_OPDS2, opds2_feed(&title, &page, &base, self_path, query))
    }
}

async fn epub(app: &App, file: &[u8]) -> Response<Body> {
    let Some(id) = file.strip_suffix(b".epub").filter(|id| !id.is_empty()) else {
        return not_found();
    };
    let id_text = lossy_per_byte(id);
    let missing = || detail_response(StatusCode::NOT_FOUND, "Bookmark not available as EPUB");
    // A URL can't carry "." or ".." as a path segment to Karakeep.
    if id == b"." || id == b".." {
        return missing();
    }
    // Held until the response is built. The semaphore is never closed, so acquiring can't fail.
    let _slot = app.epub_slots.acquire().await;
    let now = (app.now)();
    let item = match app.karakeep.get_bookmark(id, now).await {
        Ok(Some(item)) => item,
        Ok(None) | Err(Error::NotFound) => return missing(),
        Err(e) => return bad_gateway(app, &format!("/opds/bookmarks/{id_text}.epub"), &e),
    };

    let mut article_html = item.html_content.clone();
    if !item.content_asset_id.is_empty() {
        match app.karakeep.get_asset(&item.content_asset_id, MAX_ASSET_BYTES).await {
            Ok((data, mt)) if mt == "text/html" => article_html = to_valid_utf8(&data),
            Ok(_) | Err(Error::NotFound) => {}
            Err(e) => app.log.log(
                Level::Warn,
                "could not fetch article HTML",
                &[("bookmark", V::S(&id_text)), ("err", V::S(&e.to_string()))],
            ),
        }
    }
    let mut images = Vec::new();
    if !item.image_asset_id.is_empty()
        && let Ok((data, mt)) = app.karakeep.get_asset(&item.image_asset_id, MAX_ASSET_BYTES).await
        && image_ext(&mt).is_some()
    {
        images.push(SourceImage { data, media_type: mt, source: item.image_url.clone() });
    }
    // Parsing and building the EPUB are CPU work, so they run beside the async thread. The HTML
    // is parsed once, for both the image URLs and the chapter. A panic there (a bug) fails this
    // request, not the service.
    let parsed = tokio::task::spawn_blocking(move || {
        let article = Dom::parse(&article_html);
        let urls = extract_image_urls(&article);
        (article, urls)
    })
    .await;
    let (article, urls) = match parsed {
        Ok(parsed) => parsed,
        Err(e) => return internal_error(app, &id_text, &e),
    };
    // The article's images are fetched concurrently but added in document order.
    let fetched = futures_util::future::join_all(urls.into_iter().map(|u| (app.fetch_image)(u))).await;
    images.extend(fetched.into_iter().flatten());

    let version = app.version;
    let book = match tokio::task::spawn_blocking(move || render_epub(&item, &article, &images, version, now)).await {
        Ok(book) => book,
        Err(e) => return internal_error(app, &id_text, &e),
    };
    app.stats.epubs.add((app.now)());
    let r = response(StatusCode::OK, TYPE_EPUB, book);
    with_header(r, header::CONTENT_DISPOSITION, &format!("attachment; filename=\"{}.epub\"", header_safe(id)))
}

fn bad_gateway(app: &App, path: &str, err: &Error) -> Response<Body> {
    app.stats.failures.add((app.now)());
    app.log.log(Level::Warn, "Karakeep request failed", &[("path", V::S(path)), ("err", V::S(&err.to_string()))]);
    detail_response(StatusCode::BAD_GATEWAY, "Karakeep API request failed")
}

fn internal_error(app: &App, bookmark: &str, err: &tokio::task::JoinError) -> Response<Body> {
    app.stats.failures.add((app.now)());
    app.log.log(Level::Error, "could not build EPUB", &[("bookmark", V::S(bookmark)), ("err", V::S(&err.to_string()))]);
    detail_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
}

/// Replaces characters that are not allowed in a Content-Disposition filename. An invalid
/// UTF-8 byte counts as one character.
pub(crate) fn header_safe(id: &[u8]) -> String {
    let mut out = String::with_capacity(id.len());
    for chunk in id.utf8_chunks() {
        for c in chunk.valid().chars() {
            out.push(if c < ' ' || c == '"' || c == '\\' || c >= '\u{7f}' { '_' } else { c });
        }
        out.extend(std::iter::repeat_n('_', chunk.invalid().len()));
    }
    out
}

/// Requires DASHBOARD_TOKEN as a bearer token.
fn dashboard(app: &App, headers: &HeaderMap) -> Response<Body> {
    let h = header_str(headers, header::AUTHORIZATION);
    let got: &[u8] = if h.len() > 7 && has_prefix_fold(h, "bearer ") { h[7..].trim_ascii() } else { b"" };
    let want = app.cfg.dashboard_token.as_bytes();
    if want.is_empty() || !secret_eq(got, want) {
        let r = detail_response(StatusCode::UNAUTHORIZED, "Unauthorized");
        return with_header(r, header::WWW_AUTHENTICATE, "Bearer realm=\"dashboard\"");
    }
    let r = response(StatusCode::OK, "application/json", card(&app.stats, (app.now)()));
    with_header(r, header::CACHE_CONTROL, "no-store")
}

/// Checks Karakeep by asking for one bookmark, which tests both the URL and the token.
pub async fn check_karakeep(app: &App, timeout: std::time::Duration) {
    let status = match tokio::time::timeout(timeout, app.karakeep.get("/bookmarks", "limit=1")).await {
        Ok(Ok(resp)) => resp.status().as_u16() as i32,
        _ => 0,
    };
    app.stats.karakeep.set(status);
}

#[cfg(test)]
mod tests {
    use super::decode_base64 as decode;

    #[test]
    fn base64_like_go() {
        assert_eq!(decode(b"cmVhZGVyOnNlY3JldA==").unwrap(), b"reader:secret");
        assert_eq!(decode(b"YWJj").unwrap(), b"abc");
        assert_eq!(decode(b"YQ==").unwrap(), b"a");
        assert_eq!(decode(b"YR==").unwrap(), b"a");
        assert_eq!(decode(b"YW\r\nJj").unwrap(), b"abc");
        assert_eq!(decode(b"").unwrap(), b"");
        assert!(decode(b"YQ=").is_none());
        assert!(decode(b"YQ").is_none());
        assert!(decode(b"Y===").is_none());
        assert!(decode(b"YQ==YWJj").is_none());
        assert!(decode(b"YW*j").is_none());
        assert!(decode(b"YW-_").is_none());
    }
}
