//! A client for Karakeep's REST API, and the bookmarks turned into feed items the way the
//! original's `normalize_page` and `normalize_bookmark` did it.

use std::time::Duration;

use serde_json::{Map, Value};

use crate::text::{MAX_CONTENT, MAX_SUMMARY, TITLE_EXCERPT, clean_text, excerpt, first_text, html_to_text};
use crate::time::{Micros, parse_time};
use crate::urlenc::{path_escape, query_escape};

/// A bookmark as shown in the catalog and turned into an EPUB.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedItem {
    pub id: String,
    /// "link" or "text".
    pub kind: String,
    pub title: String,
    pub updated: Micros,
    pub summary: String,
    pub url: String,
    /// Shortened text for the catalog.
    pub content: String,
    /// The text note's original text, with line breaks.
    pub text: String,
    pub author: String,
    pub html_content: String,
    pub content_asset_id: String,
    pub image_asset_id: String,
    pub image_url: String,
}

/// One page of bookmarks from Karakeep.
#[derive(Debug, Default)]
pub struct BookmarkPage {
    pub items: Vec<FeedItem>,
    pub next_cursor: String,
}

#[derive(Debug)]
pub enum Error {
    /// Karakeep answered 404.
    NotFound,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("karakeep: not found"),
            Error::Other(s) => f.write_str(s),
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Error {
        // reqwest's Display hides the cause ("error sending request"); the log needs it.
        let mut text = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            text.push_str(": ");
            text.push_str(&s.to_string());
            source = s.source();
        }
        Error::Other(text)
    }
}

/// The client. `origin` is for example http://karakeep:3000/api/v1.
pub struct Karakeep {
    pub origin: String,
    pub token: String,
    pub page_size: usize,
    pub http: reqwest::Client,
}

pub fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .tls_backend_preconfigured(crate::images::tls())
        .build()
        .expect("HTTP client")
}

impl Karakeep {
    pub async fn list_bookmarks(&self, cursor: &[u8], now: Micros) -> Result<BookmarkPage, Error> {
        let payload = self.get_json("/bookmarks", &[("cursor", cursor)], true).await?;
        Ok(normalize_page(&payload, now))
    }

    pub async fn search_bookmarks(&self, q: &[u8], cursor: &[u8], now: Micros) -> Result<BookmarkPage, Error> {
        let payload = self.get_json("/bookmarks/search", &[("cursor", cursor), ("q", q)], true).await?;
        Ok(normalize_page(&payload, now))
    }

    /// `None` if the bookmark is not a link or a text.
    pub async fn get_bookmark(&self, id: &[u8], now: Micros) -> Result<Option<FeedItem>, Error> {
        let payload = self.get_json(&format!("/bookmarks/{}", path_escape(id)), &[], false).await?;
        Ok(payload.as_object().and_then(|m| normalize_bookmark(m, now)))
    }

    /// Fetches an asset. Only the media type is returned, without parameters.
    pub async fn get_asset(&self, id: &str, max_bytes: usize) -> Result<(Vec<u8>, String), Error> {
        let resp = self.get(&format!("/assets/{}", path_escape(id.as_bytes())), "").await?;
        let resp = status_error(resp)?;
        let mt = crate::mime::media_type(header(&resp, "content-type"), "application/octet-stream");
        match read_limited(resp, max_bytes).await? {
            Some(data) => Ok((data, mt)),
            None => Err(Error::Other(format!("karakeep: asset {id} is larger than {max_bytes} bytes"))),
        }
    }

    async fn get_json(&self, path: &str, params: &[(&str, &[u8])], with_limit: bool) -> Result<Value, Error> {
        // url.Values.Encode: sorted by key, empty values left out.
        let mut q: Vec<(&str, String)> =
            params.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (*k, query_escape(v))).collect();
        if with_limit {
            q.push(("limit", self.page_size.to_string()));
        }
        q.sort_by_key(|(k, _)| *k);
        let query = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        let resp = status_error(self.get(path, &query).await?)?;
        let body = read_limited(resp, 64 << 20).await?.unwrap_or_default();
        crate::json::parse(&body).map_err(|e| Error::Other(format!("karakeep: invalid JSON from {path}: {e}")))
    }

    pub async fn get(&self, path: &str, query: &str) -> Result<reqwest::Response, Error> {
        let mut url = format!("{}{}", self.origin, path);
        if !query.is_empty() {
            url.push('?');
            url.push_str(query);
        }
        Ok(self
            .http
            .get(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json")
            .send()
            .await?)
    }
}

pub fn header<'a>(resp: &'a reqwest::Response, name: &str) -> &'a str {
    resp.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn status_error(resp: reqwest::Response) -> Result<reqwest::Response, Error> {
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound);
    }
    if !status.is_success() {
        return Err(Error::Other(format!("karakeep: {} answered {}", resp.url().path(), status)));
    }
    Ok(resp)
}

/// The body, or `None` if it is larger than `max` bytes. A declared length over the limit is
/// refused before anything is read.
pub async fn read_limited(mut resp: reqwest::Response, max: usize) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let declared = resp.content_length().map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
    if declared > max {
        return Ok(None);
    }
    let mut data = Vec::with_capacity(declared);
    while let Some(chunk) = resp.chunk().await? {
        if data.len() + chunk.len() > max {
            return Ok(None);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(Some(data))
}

/// `normalize_page`.
pub fn normalize_page(payload: &Value, now: Micros) -> BookmarkPage {
    let empty = Map::new();
    let m = payload.as_object().unwrap_or(&empty);
    let raw = match m.get("bookmarks") {
        None | Some(Value::Null) => m.get("data"),
        v => v,
    };
    let items = raw
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|b| b.as_object().and_then(|b| normalize_bookmark(b, now))).collect())
        .unwrap_or_default();
    BookmarkPage { items, next_cursor: s(m.get("nextCursor")).to_string() }
}

/// The value if it is a string, otherwise "".
fn s(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

/// `str(v or "")`: strings and numbers become text, everything else empty.
fn py_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => {
            let t = n.to_string();
            if t == "0" { String::new() } else { t }
        }
        _ => String::new(),
    }
}

/// `a or b or c` in Python.
fn first_truthy<'a>(values: &[Option<&'a Value>]) -> Option<&'a Value> {
    values.iter().flatten().copied().find(|v| match v {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    })
}

fn first_non_empty(values: [String; 4]) -> String {
    values.into_iter().find(|v| !v.is_empty()).unwrap_or_default()
}

fn asset_id(assets: Option<&Vec<Value>>, asset_type: &str) -> String {
    for a in assets.into_iter().flatten().filter_map(Value::as_object) {
        if a.get("assetType").and_then(Value::as_str) == Some(asset_type) {
            let id = py_str(a.get("id"));
            if !id.is_empty() {
                return id;
            }
        }
    }
    String::new()
}

/// `normalize_bookmark`: `None` for types other than link and text, and for bookmarks without
/// an id.
pub fn normalize_bookmark(b: &Map<String, Value>, now: Micros) -> Option<FeedItem> {
    let empty = Map::new();
    let content = b.get("content").and_then(Value::as_object).unwrap_or(&empty);
    let c = |k: &str| content.get(k);
    let kind = s(c("type"));
    if kind != "link" && kind != "text" {
        return None;
    }
    let id = py_str(b.get("id"));
    if id.is_empty() {
        return None;
    }
    let assets = b.get("assets").and_then(Value::as_array);
    let html_content = s(c("htmlContent")).to_string();
    let updated = first_truthy(&[b.get("modifiedAt"), b.get("updatedAt"), c("dateModified"), b.get("createdAt")]);
    let summary = {
        let from_html = html_to_text(&html_content);
        excerpt(
            first_text(&[s(b.get("summary")), s(b.get("note")), s(c("description")), s(c("text")), &from_html]),
            MAX_SUMMARY,
        )
    };
    let mut item = FeedItem {
        kind: kind.to_string(),
        updated: parse_time(updated.and_then(Value::as_str), now),
        summary,
        content_asset_id: first_non_empty([
            py_str(c("contentAssetId")),
            asset_id(assets, "linkHtmlContent"),
            String::new(),
            String::new(),
        ]),
        image_asset_id: first_non_empty([
            py_str(c("imageAssetId")),
            asset_id(assets, "bannerImage"),
            py_str(c("screenshotAssetId")),
            asset_id(assets, "screenshot"),
        ]),
        image_url: s(c("imageUrl")).to_string(),
        ..FeedItem::default()
    };
    if kind == "link" {
        item.url = s(c("url")).to_string();
        item.title = first_text(&[s(b.get("title")), s(c("title")), s(c("url")), &id]).to_string();
        item.content = excerpt(&clean_text(&html_to_text(&html_content)), MAX_CONTENT);
        item.author = first_text(&[s(c("author")), s(c("publisher"))]).to_string();
    } else {
        item.url = s(c("sourceUrl")).to_string();
        item.text = s(c("text")).to_string();
        item.content = excerpt(&clean_text(&item.text), MAX_CONTENT);
        item.title = first_text(&[s(b.get("title")), &excerpt(&item.content, TITLE_EXCERPT), &id]).to_string();
    }
    if item.title.is_empty() {
        item.title = id.clone();
    }
    item.html_content = html_content;
    item.id = id;
    Some(item)
}
