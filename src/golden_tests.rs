//! The golden tests make the same requests that scripts/golden/record.py made against the Python
//! original, with the same fake Karakeep (testdata/fixtures/routes.json), and compare the
//! responses with testdata/golden/. Intentional differences are listed in `known_diffs` and in
//! testdata/README.md.
//!
//! The EPUB chapter (content.xhtml) is not compared with the original, since the original went
//! through Markdown. It is compared instead with a hand-reviewed snapshot in testdata/golden-go/.
//! Update it with: UPDATE_GOLDEN=1 cargo test golden
//!
//! The other tests of the HTTP interface are here too, since they use the same fake Karakeep.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, Response};
use regex::Regex;
use serde_json::{Value, json};

use crate::config::{self, Config};
use crate::dashboard::Stats;
use crate::epub::SourceImage;
use crate::images::{ImageClient, MAX_REMOTE_IMAGE_BYTES};
use crate::karakeep::Karakeep;
use crate::log::Logger;
use crate::server::{App, check_karakeep, handle};
use crate::time::{Micros, parse_time};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/");

fn fixed_now() -> Micros {
    parse_time(Some("2026-01-02T03:04:05.678901Z"), 0)
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}{path}")).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn read_json(path: &str) -> Value {
    serde_json::from_slice(&read(path)).unwrap()
}

type Log = Arc<Mutex<Vec<Value>>>;

/// Starts an HTTP server on 127.0.0.1 with `handler` and returns its address.
async fn serve<F, Fut>(handler: F) -> String
where
    F: Fn(Request<Body>) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Body>> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = axum::Router::new().fallback(handler);
    tokio::spawn(crate::http::serve(listener, router, crate::http::Limits::default(), std::future::pending()));
    format!("http://{addr}")
}

/// A fake Karakeep and an App that talks to it.
struct FakeEnv {
    app: Arc<App>,
    log: Log,
}

fn app(cfg: Config, karakeep_http: reqwest::Client, fetch: crate::server::FetchImage) -> App {
    App {
        karakeep: Karakeep {
            origin: cfg.karakeep_origin.clone(),
            token: cfg.token.clone(),
            page_size: cfg.page_size,
            http: karakeep_http,
        },
        fetch_image: fetch,
        now: Box::new(fixed_now),
        log: Logger { enabled: false },
        stats: Stats::default(),
        version: "test",
        epub_slots: tokio::sync::Semaphore::new(crate::server::MAX_EPUB_BUILDS),
        cfg,
    }
}

async fn fake_env(dashboard_token: &str) -> FakeEnv {
    let routes = Arc::new(read_json("fixtures/routes.json"));
    let log: Log = Arc::default();
    let (r, l) = (routes.clone(), log.clone());
    let url = serve(move |req: Request<Body>| {
        let (routes, log) = (r.clone(), l.clone());
        async move {
            let mut q = serde_json::Map::new();
            for (k, v) in url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes()) {
                q.insert(k.into_owned(), Value::String(v.into_owned()));
            }
            let auth = req.headers().get("authorization").map_or("", |v| v.to_str().unwrap());
            log.lock().unwrap().push(json!({"path": req.uri().path(), "query": q, "authorization": auth}));
            for route in routes["karakeep"].as_array().unwrap() {
                if route["path"] != req.uri().path() || route["query"] != Value::Object(q.clone()) {
                    continue;
                }
                let body = match route["file"].as_str() {
                    Some(f) => read(&format!("fixtures/karakeep/{f}")),
                    None => route["body"].as_str().unwrap_or("").as_bytes().to_vec(),
                };
                let mut resp = Response::new(Body::from(body));
                *resp.status_mut() = (route["status"].as_u64().unwrap_or(200) as u16).try_into().unwrap();
                let typ = route["type"].as_str().unwrap_or("application/json");
                resp.headers_mut().insert("content-type", typ.parse().unwrap());
                return resp;
            }
            let mut resp = Response::new(Body::from(r#"{"code":"NOT_FOUND"}"#));
            *resp.status_mut() = 404u16.try_into().unwrap();
            resp
        }
    })
    .await;

    let mut env = vec![
        ("KARAKEEP_BASE_URL", url),
        ("KARAKEEP_API_TOKEN", "test-token".into()),
        ("OPDS_USERNAME", "reader".into()),
        ("OPDS_PASSWORD", "secret".into()),
    ];
    if !dashboard_token.is_empty() {
        env.push(("DASHBOARD_TOKEN", dashboard_token.into()));
    }
    let cfg = config::load(&|k| env.iter().find(|(e, _)| *e == k).map(|(_, v)| v.clone())).unwrap();
    let (rl, ll) = (routes.clone(), log.clone());
    let fetch: crate::server::FetchImage = Arc::new(move |u: String| {
        let (routes, log) = (rl.clone(), ll.clone());
        Box::pin(async move {
            log.lock().unwrap().push(json!({ "remote": u }));
            let e = routes["remote"].get(&u)?;
            Some(SourceImage {
                data: read(&format!("fixtures/karakeep/{}", e["file"].as_str().unwrap())),
                media_type: e["type"].as_str().unwrap().into(),
                source: u,
            })
        })
    });
    FakeEnv { app: Arc::new(app(cfg, crate::karakeep::http_client(Duration::from_secs(5)), fetch)), log }
}

impl FakeEnv {
    /// The requests: Karakeep in order, image fetches sorted (they run concurrently).
    fn take_log(&self) -> Value {
        let log = std::mem::take(&mut *self.log.lock().unwrap());
        normalize_upstream(log)
    }

    async fn get(&self, path: &str, auth: Option<&str>) -> (Response<()>, Vec<u8>) {
        let mut req = Request::get(format!("http://testserver{path}"));
        if let Some(a) = auth {
            req = req.header("authorization", a);
        }
        let resp = handle(self.app.clone(), req.body(Body::empty()).unwrap()).await;
        let (parts, body) = resp.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec();
        (Response::from_parts(parts, ()), body)
    }
}

fn normalize_upstream(log: Vec<Value>) -> Value {
    let (mut remote, karakeep): (Vec<Value>, Vec<Value>) = log.into_iter().partition(|m| m.get("remote").is_some());
    remote.sort_by(|a, b| a["remote"].as_str().cmp(&b["remote"].as_str()));
    Value::Array(karakeep.into_iter().chain(remote).collect())
}

const OK: &str = "Basic cmVhZGVyOnNlY3JldA=="; // reader:secret
const BAD: &str = "Basic cmVhZGVyOndyb25n"; // reader:wrong

/// Intentional differences from the original: field → value in this version.
fn known_diffs(name: &str) -> Vec<(&'static str, Value)> {
    match name {
        // A wrong password asks the reader to log in again.
        "opds-badauth" => vec![("www_authenticate", json!("Basic"))],
        // A bookmark that does not exist gives 404, not 502.
        "epub-missing" => {
            vec![("status", json!(404)), ("body", json!(r#"{"detail":"Bookmark not available as EPUB"}"#))]
        }
        // An empty search does not ask Karakeep (which answers 400 to an empty q) but gives an
        // empty list.
        "opds-search-empty" | "opds2-search-empty" => vec![("upstream", json!([]))],
        _ => vec![],
    }
}

fn header(resp: &Response<()>, name: &str) -> Value {
    resp.headers().get(name).map_or(Value::Null, |v| json!(v.to_str().unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn golden() {
    let env = fake_env("").await;
    let cases = read_json("fixtures/cases.json");
    let mut failures = Vec::new();
    for c in cases.as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let auth = match c["auth"].as_str() {
            Some("none") => None,
            Some("bad") => Some(BAD),
            _ => Some(OK),
        };
        let (resp, body) = env.get(c["path"].as_str().unwrap(), auth).await;

        let mut want = read_json(&format!("golden/{name}.meta.json"));
        want["upstream"] = normalize_upstream(want["upstream"].as_array().cloned().unwrap_or_default());
        let mut want_body = std::fs::read(format!("{DIR}golden/{name}.body")).unwrap_or_default();
        for (k, v) in known_diffs(name) {
            if k == "body" {
                want_body = v.as_str().unwrap().as_bytes().to_vec();
            } else {
                want[k] = v;
            }
        }
        let got = json!({
            "status": resp.status().as_u16(),
            "content_type": header(&resp, "content-type"),
            "content_disposition": header(&resp, "content-disposition"),
            "www_authenticate": header(&resp, "www-authenticate"),
            "upstream": env.take_log(),
        });
        if got != want {
            failures.push(format!("{name}: meta differs\n--- got\n{got:#}\n--- want\n{want:#}"));
        }
        if c["epub"] == true && resp.status() == 200 {
            check_epub(name, &body, &mut failures);
        } else if body != want_body {
            failures.push(format!(
                "{name}: body differs\n--- got\n{}\n--- want\n{}",
                String::from_utf8_lossy(&body),
                String::from_utf8_lossy(&want_body)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn check_epub(name: &str, data: &[u8], failures: &mut Vec<String>) {
    let files = crate::epub::unzip(data);
    let list: String =
        files.iter().map(|(n, stored, _)| format!("{n} {}\n", if *stored { "stored" } else { "deflated" })).collect();
    let want_list = String::from_utf8(read(&format!("golden/{name}.epub.list"))).unwrap();
    if list != want_list {
        failures.push(format!("{name}: files in the EPUB differ\n--- got\n{list}--- want\n{want_list}"));
    }
    let volatile =
        Regex::new(r#"(?m)^    <meta (property="dcterms:modified">.*</meta>|name="generator" content=".*"/>)\n"#)
            .unwrap();
    let by_name: BTreeMap<&str, &[u8]> = files.iter().map(|(n, _, d)| (n.as_str(), d.as_slice())).collect();
    for (fname, got) in &by_name {
        let Ok(mut want) = std::fs::read(format!("{DIR}golden/{name}.epub.d/{fname}")) else {
            failures.push(format!("{name}: {fname} missing in golden"));
            continue;
        };
        let mut got = got.to_vec();
        match *fname {
            "EPUB/content.xhtml" => {
                check_chapter(name, &got, &by_name, failures);
                continue;
            }
            "EPUB/content.opf" => {
                got = volatile.replace_all(&String::from_utf8(got).unwrap(), "").into_owned().into_bytes();
                want = volatile.replace_all(&String::from_utf8(want).unwrap(), "").into_owned().into_bytes();
            }
            _ => {}
        }
        if got != want {
            failures.push(format!(
                "{name}: {fname} differs\n--- got\n{}\n--- want\n{}",
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&want)
            ));
        }
    }
    let opf = String::from_utf8_lossy(by_name["EPUB/content.opf"]);
    if !opf.contains(r#"<meta property="dcterms:modified">2026-01-02T03:04:05Z</meta>"#) {
        failures.push(format!("{name}: content.opf is missing dcterms:modified"));
    }
}

/// Every image must exist in the EPUB, nothing unsafe may remain, and the text must match the
/// snapshot.
fn check_chapter(name: &str, got: &[u8], files: &BTreeMap<&str, &[u8]>, failures: &mut Vec<String>) {
    let text = String::from_utf8_lossy(got);
    for m in Regex::new(r#"<img src="([^"]+)""#).unwrap().captures_iter(&text) {
        if !files.contains_key(format!("EPUB/{}", &m[1]).as_str()) {
            failures.push(format!("{name}: image {} is not in the EPUB", &m[1]));
        }
    }
    for bad in ["<script", "<iframe", "<style", "data:", "class=", "svg-text"] {
        if text.contains(bad) {
            failures.push(format!("{name}: content.xhtml contains {bad:?}"));
        }
    }
    let snap = format!("{DIR}golden-go/{name}.content.xhtml");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&snap, got).unwrap();
        return;
    }
    let want = std::fs::read(&snap).unwrap_or_default();
    if got != want.as_slice() {
        failures.push(format!(
            "{name}: content.xhtml differs from {snap}\n--- got\n{text}\n--- want\n{}",
            String::from_utf8_lossy(&want)
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn service_base_url_and_forwarded_proto() {
    let env = fake_env("").await;
    let req = Request::get("/opds2")
        .header("host", "opds.local")
        .header("authorization", OK)
        .header("x-forwarded-proto", "https")
        .body(Body::empty())
        .unwrap();
    let body = axum::body::to_bytes(handle(env.app.clone(), req).await.into_body(), usize::MAX).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains(r#""href":"https://opds.local/opds2""#), "{body:?}");

    let mut cfg = env.app.cfg.clone();
    cfg.service_origin = "https://karakeep-opds.example.org".into();
    let other = Arc::new(app(cfg, crate::karakeep::http_client(Duration::from_secs(5)), env.app.fetch_image.clone()));
    let req =
        Request::get("/opds2").header("host", "opds.local").header("authorization", OK).body(Body::empty()).unwrap();
    let body = axum::body::to_bytes(handle(other, req).await.into_body(), usize::MAX).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains(r#""href":"https://karakeep-opds.example.org/opds2/recent""#));
}

#[tokio::test(flavor = "multi_thread")]
async fn not_found_methods_and_redirects() {
    let env = fake_env("").await;
    for (method, path, status) in [
        ("GET", "/does-not-exist", 404),
        ("GET", "/opds/bookmarks/bm_text.pdf", 404),
        ("GET", "/opds/bookmarks/..epub", 404),
        ("POST", "/opds", 405),
        ("POST", "/does-not-exist", 405),
        ("HEAD", "/healthz", 200),
        ("GET", "//opds", 301),
        ("GET", "/opds%2Frecent", 404),
        ("GET", "/%6Fpds", 200),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(format!("http://testserver{path}"))
            .header("authorization", OK)
            .body(Body::empty())
            .unwrap();
        let resp = handle(env.app.clone(), req).await;
        assert_eq!(resp.status().as_u16(), status, "{method} {path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn epub_filename_is_header_safe() {
    let env = fake_env("").await;
    let (resp, _) = env.get("/opds/bookmarks/bm_text.epub", Some(OK)).await;
    assert_eq!(header(&resp, "content-disposition"), "attachment; filename=\"bm_text.epub\"");
    assert_eq!(crate::server::header_safe(b"a\"b\\c\x01\xffd\xc3\xa5"), "a_b_c__d_");
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_counts() {
    // Without DASHBOARD_TOKEN the route does not exist, not even with the OPDS login.
    let env = fake_env("").await;
    assert_eq!(env.get("/api/dashboard", Some(OK)).await.0.status(), 404);

    let env = fake_env("0123456789abcdef").await;
    for auth in [None, Some("Bearer wrong-token-0123456789"), Some(OK)] {
        assert_eq!(env.get("/api/dashboard", auth).await.0.status(), 401, "{auth:?}");
    }
    for p in [
        "/opds",
        "/opds/recent",
        "/opds2/search?q=%C3%A5+%26+b",
        "/opds/recent?cursor=boom",
        "/opds/bookmarks/bm_text.epub",
        "/opds/bookmarks/bm_missing.epub",
    ] {
        env.get(p, Some(OK)).await;
    }
    let (resp, body) = env.get("/api/dashboard", Some("Bearer 0123456789abcdef")).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "application/json");
    assert_eq!(header(&resp, "cache-control"), "no-store");
    assert_eq!(
        String::from_utf8(body).unwrap(),
        r#"{"metrics":[{"k":"epub 24 h","v":1},{"k":"feeds 24 h","v":2},{"k":"errors 24 h","v":1}]}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_karakeep_status() {
    let status = Arc::new(Mutex::new(200u16));
    let s = status.clone();
    let url = serve(move |req: Request<Body>| {
        let s = s.clone();
        async move {
            assert_eq!(req.uri().path(), "/api/v1/bookmarks");
            assert_eq!(req.uri().query(), Some("limit=1"));
            assert_eq!(req.headers()["authorization"], "Bearer kk");
            let mut r = Response::new(Body::empty());
            *r.status_mut() = (*s.lock().unwrap()).try_into().unwrap();
            r
        }
    })
    .await;
    let cfg = Config {
        dashboard_token: "0123456789abcdef".into(),
        karakeep_origin: format!("{url}/api/v1"),
        token: "kk".into(),
        ..Config::default()
    };
    let mut a = app(cfg, crate::karakeep::http_client(Duration::from_secs(5)), Arc::new(|_| Box::pin(async { None })));
    a.stats.started = fixed_now() - 3 * crate::time::HOUR;
    let a = Arc::new(a);
    let check = || async {
        check_karakeep(&a, Duration::from_secs(1)).await;
        let req = Request::get("/api/dashboard")
            .header("authorization", "bearer 0123456789abcdef ")
            .body(Body::empty())
            .unwrap();
        let body = axum::body::to_bytes(handle(a.clone(), req).await.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    let r = check().await;
    assert_eq!(
        (r["status"].as_str(), r.get("message"), r["foot"].as_str()),
        (Some("ok"), None, Some("counted since start 3 h ago"))
    );
    *status.lock().unwrap() = 401;
    assert_eq!(check().await["message"], "Karakeep rejects the API token");
    *status.lock().unwrap() = 503;
    let r = check().await;
    assert_eq!(
        (r["status"].as_str(), r["message"].as_str()),
        (Some("down"), Some("Karakeep returns an error (HTTP 503)"))
    );
    let mut cfg = a.cfg.clone();
    cfg.karakeep_origin = "http://127.0.0.1:9/api/v1".into();
    let down = Arc::new(app(cfg, crate::karakeep::http_client(Duration::from_secs(5)), a.fetch_image.clone()));
    check_karakeep(&down, Duration::from_secs(2)).await;
    assert!(crate::dashboard::card(&down.stats, fixed_now()).contains("Karakeep is not responding"));
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_remote_image_blocks_private() {
    let url = serve(|_req: Request<Body>| async {
        let mut r = Response::new(Body::from("png"));
        r.headers_mut().insert("content-type", "image/png".parse().unwrap());
        r
    })
    .await;
    // The server listens on 127.0.0.1, so the protected client must refuse to connect, also via
    // a name that resolves to it.
    let protected = ImageClient::new(Duration::from_secs(5), "test");
    assert!(protected.fetch(&format!("{url}/a.png")).await.is_none());
    let by_name = url.replace("127.0.0.1", "localhost");
    assert!(protected.fetch(&format!("{by_name}/a.png")).await.is_none());
    assert!(protected.fetch(&url.replace("127.0.0.1", "[::ffff:127.0.0.1]")).await.is_none());
    let open = ImageClient::unprotected();
    assert!(open.fetch(&format!("{url}/a.png")).await.is_some());
    for u in ["file:///etc/passwd", "ftp://x/a.png", "https:///a.png", "::"] {
        assert!(open.fetch(u).await.is_none(), "{u} was accepted");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_remote_image_rules() {
    let url = serve(|req: Request<Body>| async move {
        let big = vec![b'x'; MAX_REMOTE_IMAGE_BYTES + 1];
        let (status, location, typ, body): (u16, &str, &str, Vec<u8>) = match req.uri().path() {
            "/ok.png" => (200, "", "image/png; charset=binary", b"png".to_vec()),
            "/max.jpg" => (200, "", "image/jpeg", big[..MAX_REMOTE_IMAGE_BYTES].to_vec()),
            "/big.jpg" => (200, "", "image/jpeg", big),
            "/a.webp" => (200, "", "image/webp", b"webp".to_vec()),
            "/r1" => (302, "/r2", "", vec![]),
            "/r2" => (301, "/r3", "", vec![]),
            "/r3" => (307, "/ok.png", "", vec![]),
            "/r0" => (302, "/r1", "", vec![]),
            "/noloc" => (302, "", "", vec![]),
            _ => (404, "", "text/plain", vec![]),
        };
        let mut r = Response::new(Body::from(body));
        *r.status_mut() = status.try_into().unwrap();
        if !location.is_empty() {
            r.headers_mut().insert("location", location.parse().unwrap());
        }
        if !typ.is_empty() {
            r.headers_mut().insert("content-type", typ.parse().unwrap());
        }
        r
    })
    .await;
    let client = ImageClient::unprotected();
    let get = |p: &str| {
        let u = format!("{url}{p}");
        let client = &client;
        async move { client.fetch(&u).await }
    };
    let im = get("/ok.png").await.expect("ok.png");
    assert_eq!(
        (im.media_type.as_str(), im.data.as_slice(), im.source),
        ("image/png", &b"png"[..], format!("{url}/ok.png"))
    );
    assert!(get("/max.jpg").await.is_some(), "exactly 2 MB must be accepted");
    assert!(get("/big.jpg").await.is_none(), "over 2 MB must be rejected");
    assert!(get("/a.webp").await.is_none(), "webp must be rejected");
    assert!(get("/missing.png").await.is_none(), "404 must give None");
    assert_eq!(get("/r1").await.expect("three redirects must be followed").source, format!("{url}/r1"));
    assert!(get("/r0").await.is_none(), "four redirects must be rejected");
    assert!(get("/noloc").await.is_none(), "a redirect without Location must give None");
}
