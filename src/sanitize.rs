//! The article HTML is turned into simple XHTML for the EPUB. The Python original went through
//! Markdown (markdownify and then markdown) to get rid of everything but the structure. Here the
//! same is done directly: an allowlist of semantic tags is kept without attributes (except links
//! and images), scripts and the like are removed with their content, and everything else (div,
//! span, section …) is unwrapped.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::dom::{Data, Dom, Id};
use crate::text::{collapse_space, go_lower, py_strip, same_text, xhtml_attr, xml_text};

const MAX_ARTICLE_IMAGES: usize = 5;

/// Elements nested deeper than this (counted from body) are flattened to their text. The passes
/// over the tree are recursive, and a stack overflow can't be caught: it would stop the service.
/// Browsers cap the depth of the tree as well (at 512).
const MAX_DEPTH: usize = 256;

/// `extract_image_urls`: at most five unique http(s) URLs in document order, with srcset as a
/// fallback when src is missing.
pub fn extract_image_urls(dom: &Dom) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    let mut stack = vec![Dom::DOCUMENT];
    while let Some(id) = stack.pop() {
        if is_img(dom, id) {
            let u = best_image_source(dom, id);
            if (u.starts_with("http://") || u.starts_with("https://")) && !urls.iter().any(|x| x == u) {
                urls.push(u.to_string());
                if urls.len() >= MAX_ARTICLE_IMAGES {
                    break;
                }
            }
        }
        stack.extend(dom.nodes[id].children.iter().rev());
    }
    urls
}

/// x/net/html matched images by tag name only, in any namespace.
fn is_img(dom: &Dom, id: Id) -> bool {
    matches!(&dom.nodes[id].data, Data::Element { name, .. } if &*name.local == "img")
}

fn best_image_source(dom: &Dom, id: Id) -> &str {
    let src = dom.attr(id, "src");
    if !src.is_empty() { src } else { best_srcset_url(dom.attr(id, "srcset")) }
}

// Go's RE2 classes are ASCII: \S is [^\t\n\f\r ] and \d is [0-9].
static SRCSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([^\t\n\f\r ]+)(?:[\t\n\f\r ]+([0-9]+)w)?").unwrap());

/// `_best_srcset_url`: the largest width wins, equal widths are decided by the URL (the
/// greatest wins).
pub fn best_srcset_url(srcset: &str) -> &str {
    srcset
        .split(',')
        .filter_map(|chunk| {
            let m = SRCSET.captures(chunk.trim())?;
            // strconv.Atoi gives the largest int when the number overflows.
            let w: i64 = m.get(2).map_or(0, |w| w.as_str().parse().unwrap_or(i64::MAX));
            Some((w, m.get(1)?.as_str()))
        })
        .max()
        .map_or("", |(_, url)| url)
}

/// A sanitized element (tag is one of the kept tags) or a text (tag is "").
#[derive(Debug)]
struct XNode {
    tag: &'static str,
    text: String,
    attrs: Vec<(&'static str, String)>,
    children: Vec<XNode>,
}

impl XNode {
    fn text(text: String) -> XNode {
        XNode { tag: "", text, attrs: vec![], children: vec![] }
    }
    fn elem(tag: &'static str, attrs: Vec<(&'static str, String)>, children: Vec<XNode>) -> XNode {
        XNode { tag, text: String::new(), attrs, children }
    }
}

/// Removed together with their content.
const DROP_TAGS: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "svg", "math", "head", "title", "template", "button", "input",
    "select", "textarea", "canvas", "video", "audio", "source", "track", "link", "meta",
];

/// Kept (without attributes). b and i become strong and em.
const KEEP_TAGS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "code",
    "em",
    "strong",
    "br",
    "hr",
    "sub",
    "sup",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "caption",
    "figure",
    "figcaption",
    "dl",
    "dt",
    "dd",
];

fn is_inline(tag: &str) -> bool {
    matches!(tag, "" | "a" | "em" | "strong" | "code" | "br" | "img" | "sub" | "sup")
}

/// Removed if they end up empty (no text and no image).
fn prune_empty(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "figure"
            | "figcaption"
            | "a"
            | "em"
            | "strong"
            | "code"
            | "sub"
            | "sup"
            | "pre"
            | "ul"
            | "ol"
            | "dl"
            | "caption"
    )
}

fn is_void(tag: &str) -> bool {
    matches!(tag, "br" | "hr" | "img")
}

fn is_block_container(tag: &str) -> bool {
    matches!(tag, "ul" | "ol" | "dl" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "blockquote" | "figure")
}

/// `_sanitize_article_html`. Returns XHTML (empty if nothing remains) and which image paths in
/// the EPUB are used. `images` maps an image's source URL to its path in the EPUB.
pub fn sanitize_article<'a>(dom: &Dom, images: &HashMap<&str, &'a str>, title: &str) -> (String, HashSet<&'a str>) {
    let mut used = HashSet::new();
    let Some(body) = find_body(dom) else {
        return (String::new(), used);
    };
    let mut out = Vec::new();
    for &c in &dom.nodes[body].children {
        convert(dom, c, 1, images, &mut used, &mut out);
    }
    let out = prune(out, "body");
    let out = wrap_inline(out);
    let out = remove_leading_title(out, title);
    let mut b = String::new();
    write_blocks(&mut b, &out, false);
    (b.trim().to_string(), used)
}

/// The parser always builds document → html → body (a frameset page has no body).
fn find_body(dom: &Dom) -> Option<Id> {
    let child =
        |parent: Id, tag: &str| dom.nodes[parent].children.iter().copied().find(|&c| dom.html_tag(c) == Some(tag));
    child(child(Dom::DOCUMENT, "html")?, "body")
}

/// The text below `id`, without the elements around it, for what is nested deeper than
/// [`MAX_DEPTH`]. Not recursive.
fn flatten(dom: &Dom, id: Id, out: &mut Vec<XNode>) {
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        match &dom.nodes[id].data {
            Data::Text(t) => out.push(XNode::text(t.clone())),
            Data::Element { .. } if dom.html_tag(id).is_none_or(|tag| DROP_TAGS.contains(&tag)) => {}
            _ => stack.extend(dom.nodes[id].children.iter().rev()),
        }
    }
}

fn convert<'a>(
    dom: &Dom,
    id: Id,
    depth: usize,
    images: &HashMap<&str, &'a str>,
    used: &mut HashSet<&'a str>,
    out: &mut Vec<XNode>,
) {
    if depth > MAX_DEPTH {
        return flatten(dom, id, out);
    }
    let tag = match &dom.nodes[id].data {
        Data::Text(t) => {
            out.push(XNode::text(t.clone()));
            return;
        }
        Data::Element { .. } => match dom.html_tag(id) {
            Some(tag) if !DROP_TAGS.contains(&tag) => tag,
            _ => return,
        },
        _ => return,
    };
    let children = |used: &mut HashSet<&'a str>| {
        let mut cs = Vec::new();
        for &c in &dom.nodes[id].children {
            convert(dom, c, depth + 1, images, used, &mut cs);
        }
        cs
    };
    let tag = match tag {
        "img" => {
            if let Some(&path) = images.get(best_image_source(dom, id)) {
                used.insert(path);
                out.push(XNode::elem(
                    "img",
                    vec![("src", path.to_string()), ("alt", dom.attr(id, "alt").to_string())],
                    vec![],
                ));
            }
            return;
        }
        "a" => {
            let href = dom.attr(id, "href").trim();
            let lower: String = href.chars().take(8).map(go_lower).collect();
            if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
                let cs = children(used);
                out.push(XNode::elem("a", vec![("href", href.to_string())], cs));
            } else {
                out.extend(children(used));
            }
            return;
        }
        "b" => "strong",
        "i" => "em",
        t => t,
    };
    match KEEP_TAGS.iter().find(|&&k| k == tag) {
        Some(&kept) => {
            let cs = children(used);
            out.push(XNode::elem(kept, vec![], cs));
        }
        None => out.extend(children(used)),
    }
}

/// True if the node has visible text or an image.
fn has_content(n: &XNode) -> bool {
    match n.tag {
        "" => !collapse_space(&n.text).is_empty(),
        "img" | "hr" => true,
        _ => n.children.iter().any(has_content),
    }
}

/// Removes empty elements, and whitespace between the elements of lists and tables.
fn prune(nodes: Vec<XNode>, parent: &str) -> Vec<XNode> {
    let mut out: Vec<XNode> = Vec::with_capacity(nodes.len());
    for mut n in nodes {
        if n.tag.is_empty() && is_block_container(parent) && collapse_space(&n.text).is_empty() {
            continue;
        }
        if !n.tag.is_empty() {
            n.children = prune(std::mem::take(&mut n.children), n.tag);
            if prune_empty(n.tag) && !has_content(&n) {
                continue;
            }
        }
        // Merge adjacent text (left over when elements between them were removed).
        if n.tag.is_empty()
            && let Some(last) = out.last_mut().filter(|l| l.tag.is_empty())
        {
            last.text.push_str(&n.text);
            continue;
        }
        out.push(n);
    }
    out
}

/// Wraps running text and inline elements at block level in <p>, as Markdown did in the
/// original. This applies to body and blockquote; other blocks (li, td …) may hold running text.
fn wrap_inline(nodes: Vec<XNode>) -> Vec<XNode> {
    let mut out = Vec::new();
    let mut run = Vec::new();
    for mut n in nodes {
        if is_inline(n.tag) {
            run.push(n);
            continue;
        }
        flush_run(&mut run, &mut out);
        if n.tag == "blockquote" || n.tag == "figure" {
            n.children = wrap_inline(std::mem::take(&mut n.children));
            if n.tag == "figure" {
                // figure may hold the image and figcaption directly, without a <p> around the image.
                unwrap_lone_images(&mut n.children);
            }
        }
        out.push(n);
    }
    flush_run(&mut run, &mut out);
    out
}

fn flush_run(run: &mut Vec<XNode>, out: &mut Vec<XNode>) {
    let p = XNode::elem("p", vec![], std::mem::take(run));
    if has_content(&p) {
        out.push(p);
    }
}

fn unwrap_lone_images(nodes: &mut [XNode]) {
    for n in nodes {
        if n.tag == "p" && n.children.len() == 1 && n.children[0].tag == "img" {
            *n = n.children.pop().unwrap();
        }
    }
}

/// `_remove_leading_duplicate_title`.
fn remove_leading_title(nodes: Vec<XNode>, title: &str) -> Vec<XNode> {
    let mut skip = 0;
    for n in &nodes {
        if n.tag.is_empty() {
            if !collapse_space(&n.text).is_empty() {
                break;
            }
        } else if !(matches!(n.tag, "h1" | "h2" | "p") && same_text(&joined_text(n), title)) {
            break;
        }
        skip += 1;
    }
    nodes.into_iter().skip(skip).collect()
}

/// `get_text(" ", strip=True)`.
fn joined_text(n: &XNode) -> String {
    fn walk<'a>(x: &'a XNode, parts: &mut Vec<&'a str>) {
        if x.tag.is_empty() {
            let t = py_strip(&x.text);
            if !t.is_empty() {
                parts.push(t);
            }
            return;
        }
        for c in &x.children {
            walk(c, parts);
        }
    }
    let mut parts = Vec::new();
    walk(n, &mut parts);
    parts.join(" ")
}

/// Writes the nodes with a newline between blocks.
fn write_blocks(b: &mut String, nodes: &[XNode], in_pre: bool) {
    for (i, n) in nodes.iter().enumerate() {
        if i > 0 && !is_inline(n.tag) {
            b.push('\n');
        }
        write_node(b, n, in_pre);
    }
}

fn write_node(b: &mut String, n: &XNode, in_pre: bool) {
    if n.tag.is_empty() {
        if in_pre {
            b.push_str(&xml_text(&n.text));
        } else {
            b.push_str(&xml_text(&collapse_runs(&n.text)));
        }
        return;
    }
    b.push('<');
    b.push_str(n.tag);
    for (k, v) in &n.attrs {
        b.push_str(&format!(" {k}=\"{}\"", xhtml_attr(v)));
    }
    if is_void(n.tag) {
        b.push_str("/>");
        return;
    }
    b.push('>');
    let pre = in_pre || n.tag == "pre";
    if is_block_container(n.tag) {
        b.push('\n');
        write_blocks(b, &n.children, pre);
        b.push('\n');
    } else {
        let mut inner = String::new();
        for c in &n.children {
            write_node(&mut inner, c, pre);
        }
        if pre || is_inline(n.tag) {
            b.push_str(&inner);
        } else {
            b.push_str(inner.trim());
        }
    }
    b.push_str("</");
    b.push_str(n.tag);
    b.push('>');
}

/// Replaces every run of whitespace with a single space (without trimming), the way a reader
/// displays the text anyway.
fn collapse_runs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if !space {
                out.push(' ');
            }
            space = true;
            continue;
        }
        space = false;
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srcset() {
        for (input, want) in [
            ("", ""),
            ("a.jpg", "a.jpg"),
            ("a.jpg 320w, b.jpg 1024w", "b.jpg"),
            ("b.jpg 1024w, a.jpg 320w", "b.jpg"),
            ("a.jpg 2x, b.jpg", "b.jpg"), // no width: 0, ties decided by the URL
            ("b.jpg 99999999999999999999999w, a.jpg 5w", "b.jpg"),
            (" c.jpg 100w , d.jpg 100w ", "d.jpg"),
        ] {
            assert_eq!(best_srcset_url(input), want, "{input:?}");
        }
    }

    #[test]
    fn image_urls() {
        let h = r#"<img src="https://a/1.png"><img src="/rel.png"><img src="https://a/1.png">
<noscript><img src="https://a/ns.png"></noscript><img srcset="https://a/s.gif 10w, https://a/l.gif 99w">
<img src="http://a/3.jpg"><img src="https://a/4.jpg"><img src="https://a/5.jpg">"#;
        assert_eq!(
            extract_image_urls(&Dom::parse(h)),
            ["https://a/1.png", "https://a/ns.png", "https://a/l.gif", "http://a/3.jpg", "https://a/4.jpg"]
        );
    }

    #[test]
    fn sanitize() {
        let images = HashMap::from([("https://a/x.png", "images/image-1.png")]);
        let (got, used) = sanitize_article(
            &Dom::parse(
                r#"<html><head><title>Do not leak</title></head><body>
<h1> The Title </h1><p>the title</p>
<div>Loose <span>text</span></div>
<p><a href="javascript:alert(1)">dangerous</a> <a href="mailto:a@b">mail</a> <a href="/rel">relative</a></p>
<noscript><img src="https://a/x.png" alt="ns"></noscript>
<p onclick="x" style="color:red">attributes</p><form><input value="gone"></form>
<p></p><p>   </p><strong></strong></body></html>"#,
            ),
            &images,
            "The Title",
        );
        assert_eq!(
            got,
            "<p>Loose text</p>\n<p>dangerous <a href=\"mailto:a@b\">mail</a> relative</p>\n<p><img src=\"images/image-1.png\" alt=\"ns\"/></p>\n<p>attributes</p>"
        );
        assert!(used.contains("images/image-1.png"));
    }

    /// Nesting deeper than MAX_DEPTH (but within the parser's limit) keeps its text, and
    /// nesting without end doesn't overflow the stack: the service would stop.
    #[test]
    fn deep_nesting() {
        for open in ["<div>", "<blockquote>", "<b>", "<ul><li>"] {
            let html = format!("{}deep text", open.repeat(MAX_DEPTH + 100));
            let (got, _) = sanitize_article(&Dom::parse(&html), &HashMap::new(), "title");
            assert!(got.contains("deep text"), "{open}: {}", &got[..got.len().min(200)]);

            let deep = open.repeat(100_000);
            let dom = Dom::parse(&format!("<p>kept</p>{deep}"));
            assert!(sanitize_article(&dom, &HashMap::new(), "title").0.contains("<p>kept</p>"), "{open}");
            let dom = Dom::parse(&format!("<head><template>{deep}</template></head>lost"));
            assert_eq!(sanitize_article(&dom, &HashMap::new(), "title").0, "", "{open}");
            assert!(extract_image_urls(&dom).is_empty());
        }
    }
}
