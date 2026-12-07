//! OPDS 1.2 (Atom) and OPDS 2 (JSON). Both are written by hand so that the output is byte for
//! byte the same as the Python original's (ElementTree and json.dumps), which the golden tests
//! check.

use crate::json::{Obj, array, string};
use crate::karakeep::BookmarkPage;
use crate::text::{MAX_SUMMARY, excerpt, xml_attr, xml_text};
use crate::time::{Micros, iso_time};
use crate::urlenc::query_escape;

pub const TYPE_ATOM: &str = "application/atom+xml";
pub const TYPE_ATOM_CATALOG: &str = "application/atom+xml;profile=opds-catalog";
pub const TYPE_OPDS2: &str = "application/opds+json";
pub const TYPE_EPUB: &str = "application/epub+zip";
const REL_ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";

struct Atom(String);

impl Atom {
    fn open(feed_id: &str, title: &str, updated: Micros) -> Atom {
        let mut a = Atom(String::with_capacity(8192));
        a.0.push_str("<?xml version='1.0' encoding='utf-8'?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\">");
        a.elem("id", feed_id);
        a.elem("title", title);
        a.elem("updated", &iso_time(updated));
        a
    }

    fn elem(&mut self, name: &str, text: &str) {
        self.0.push_str(&format!("<{name}>{}</{name}>", xml_text(text)));
    }

    fn link(&mut self, rel: &str, href: &str, typ: &str) {
        self.0.push_str(&format!(
            "<link rel=\"{}\" href=\"{}\" type=\"{}\" />",
            xml_attr(rel),
            xml_attr(href),
            xml_attr(typ)
        ));
    }

    fn close(mut self) -> String {
        self.0.push_str("</feed>");
        self.0
    }
}

pub fn opds1_catalog(base: &str, now: Micros) -> String {
    let mut a = Atom::open("karakeep-opds", "Karakeep OPDS", now);
    a.link("self", &format!("{base}/opds"), TYPE_ATOM);
    nav_entry(&mut a, "recent", "Recent bookmarks", &format!("{base}/opds/recent"), now);
    nav_entry(&mut a, "search", "Search bookmarks", &format!("{base}/opds/search?q="), now);
    a.close()
}

fn nav_entry(a: &mut Atom, id: &str, title: &str, href: &str, now: Micros) {
    a.0.push_str("<entry>");
    a.elem("id", &format!("karakeep-opds:{id}"));
    a.elem("title", title);
    a.elem("updated", &iso_time(now));
    a.link("subsection", href, TYPE_ATOM_CATALOG);
    a.0.push_str("</entry>");
}

/// A feed's search term: the raw bytes (for the URL) and as text. `None` for feeds without a
/// search.
pub struct Query<'a> {
    pub raw: &'a [u8],
    pub text: &'a str,
}

pub fn opds1_feed(
    title: &str,
    page: &BookmarkPage,
    base: &str,
    self_path: &str,
    query: Option<&Query>,
    now: Micros,
) -> String {
    let updated = page.items.first().map_or(now, |it| it.updated);
    let q = query.map_or("", |q| q.text);
    let mut a = Atom::open(&format!("karakeep-opds:{self_path}:{q}"), title, updated);
    a.link("self", &feed_url(base, self_path, query, ""), TYPE_ATOM);
    if !page.next_cursor.is_empty() {
        a.link("next", &feed_url(base, self_path, query, &page.next_cursor), TYPE_ATOM);
    }
    for it in &page.items {
        a.0.push_str("<entry>");
        a.elem("id", &format!("karakeep:bookmark:{}", it.id));
        a.elem("title", &it.title);
        a.elem("updated", &iso_time(it.updated));
        if !it.author.is_empty() {
            a.0.push_str("<author>");
            a.elem("name", &it.author);
            a.0.push_str("</author>");
        }
        if !it.summary.is_empty() {
            a.elem("summary", &it.summary);
        }
        if !it.url.is_empty() {
            a.link("alternate", &it.url, "text/html");
        }
        a.link(REL_ACQUISITION, &epub_url(base, &it.id), TYPE_EPUB);
        if !it.content.is_empty() {
            a.0.push_str(&format!("<content type=\"text\">{}</content>", xml_text(&it.content)));
        }
        a.0.push_str("</entry>");
    }
    a.close()
}

fn epub_url(base: &str, id: &str) -> String {
    format!("{base}/opds/bookmarks/{id}.epub")
}

/// `_feed_url`: q is included when present (even if empty), cursor only when not empty. The
/// encoding is urlencode (spaces become +).
fn feed_url(base: &str, path: &str, query: Option<&Query>, cursor: &str) -> String {
    let mut params = Vec::new();
    if let Some(q) = query {
        params.push(format!("q={}", query_escape(q.raw)));
    }
    if !cursor.is_empty() {
        params.push(format!("cursor={}", query_escape(cursor.as_bytes())));
    }
    if params.is_empty() { format!("{base}{path}") } else { format!("{base}{path}?{}", params.join("&")) }
}

fn link(rel: &str, href: &str, typ: &str) -> String {
    Obj::new().str("rel", rel).str("href", href).str("type", typ).end()
}

fn title_meta(title: &str) -> String {
    Obj::new().str("title", title).end()
}

pub fn opds2_catalog(base: &str) -> String {
    let nav = |title: &str, href: String, rel: &str| {
        Obj::new().str("title", title).str("href", &href).str("type", TYPE_OPDS2).str("rel", rel).end()
    };
    Obj::new()
        .raw("metadata", &title_meta("Karakeep OPDS"))
        .raw("links", &array([link("self", &format!("{base}/opds2"), TYPE_OPDS2)]))
        .raw(
            "navigation",
            &array([
                nav("Recent bookmarks", format!("{base}/opds2/recent"), "current"),
                nav("Search bookmarks", format!("{base}/opds2/search?q="), "search"),
            ]),
        )
        .end()
}

pub fn opds2_feed(title: &str, page: &BookmarkPage, base: &str, self_path: &str, query: Option<&Query>) -> String {
    let mut links = vec![link("self", &feed_url(base, self_path, query, ""), TYPE_OPDS2)];
    if !page.next_cursor.is_empty() {
        links.push(link("next", &feed_url(base, self_path, query, &page.next_cursor), TYPE_OPDS2));
    }
    let pubs = page.items.iter().map(|it| {
        let mut meta = Obj::new()
            .str("identifier", &format!("karakeep:bookmark:{}", it.id))
            .str("title", &it.title)
            .str("modified", &iso_time(it.updated));
        if !it.author.is_empty() {
            meta = meta.raw("author", &array([Obj::new().str("name", &it.author).end()]));
        }
        let description = if it.summary.is_empty() && !it.content.is_empty() {
            excerpt(&it.content, MAX_SUMMARY)
        } else {
            it.summary.clone()
        };
        if !description.is_empty() {
            meta = meta.str("description", &description);
        }
        let mut links = Vec::new();
        if !it.url.is_empty() {
            links.push(link("alternate", &it.url, "text/html"));
        }
        links.push(link(REL_ACQUISITION, &epub_url(base, &it.id), TYPE_EPUB));
        Obj::new().raw("metadata", &meta.end()).raw("links", &array(links)).end()
    });
    Obj::new().raw("metadata", &title_meta(title)).raw("links", &array(links)).raw("publications", &array(pubs)).end()
}

/// `{"detail": "..."}`, like FastAPI's HTTPException.
pub fn detail(msg: &str) -> String {
    format!("{{\"detail\":{}}}", string(msg))
}
