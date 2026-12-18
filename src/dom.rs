//! A small arena DOM for html5ever, shaped like golang.org/x/net/html's tree: a template's
//! contents are its children, and adjacent text is merged. Only the attributes the EPUB uses are
//! kept, and the tree owns its strings, so it can move between threads.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use html5ever::interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{Attribute, LocalName, Namespace, ParseOpts, QualName, ns, parse_document};

pub type Id = usize;

pub enum Data {
    Document,
    Text(String),
    Element {
        name: QualName,
        /// Local name and value of the attributes in [`KEPT_ATTRS`].
        attrs: Vec<(LocalName, String)>,
    },
    /// Comments, processing instructions and doctypes: ignored.
    Other,
}

pub struct Node {
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub data: Data,
    /// The depth when the node was inserted (the document is 0); only used while parsing.
    depth: u32,
}

pub struct Dom {
    pub nodes: Vec<Node>,
}

/// The parser stops when the tree gets deeper than this, and what follows is left out. For every
/// tag the HTML parsing algorithm walks the stack of open elements, so the time grows with the
/// square of the depth: tens of thousands of nested elements would keep a thread busy for
/// minutes. Browsers cap the depth at 512; no real article comes close.
const MAX_PARSE_DEPTH: u32 = 512;

/// The parser is fed this much at a time, and the depth is checked in between.
const PARSE_CHUNK: usize = 8 << 10;

/// The attributes that are read (links and images); everything else is dropped while parsing.
const KEPT_ATTRS: [&str; 4] = ["alt", "href", "src", "srcset"];

fn kept_attrs(attrs: Vec<Attribute>) -> impl Iterator<Item = (LocalName, String)> {
    attrs
        .into_iter()
        .filter(|a| a.name.ns == ns!() && KEPT_ATTRS.contains(&&*a.name.local))
        .map(|a| (a.name.local, a.value.to_string()))
}

impl Dom {
    pub const DOCUMENT: Id = 0;

    /// Parses with scripting disabled, so <noscript> is parsed as HTML. That is often where the
    /// real image is when the page loads images with JavaScript.
    pub fn parse(html: &str) -> Dom {
        let opts = ParseOpts {
            tree_builder: TreeBuilderOpts { scripting_enabled: false, ..Default::default() },
            ..Default::default()
        };
        let too_deep = Rc::new(Cell::new(false));
        let mut parser = parse_document(Sink::new(too_deep.clone()), opts);
        let mut rest = html;
        while !rest.is_empty() && !too_deep.get() {
            let (chunk, tail) = rest.split_at(rest.floor_char_boundary(PARSE_CHUNK));
            parser.process(StrTendril::from(chunk));
            rest = tail;
        }
        parser.finish()
    }

    /// The element's local name if it is an HTML element.
    pub fn html_tag(&self, id: Id) -> Option<&str> {
        match &self.nodes[id].data {
            Data::Element { name, .. } if name.ns == ns!(html) => Some(&name.local),
            _ => None,
        }
    }

    pub fn attr(&self, id: Id, key: &str) -> &str {
        match &self.nodes[id].data {
            Data::Element { attrs, .. } => attrs.iter().find(|(name, _)| &**name == key).map_or("", |(_, v)| v),
            _ => "",
        }
    }
}

struct Sink {
    nodes: RefCell<Vec<Node>>,
    /// Set when a node is inserted deeper than [`MAX_PARSE_DEPTH`].
    too_deep: Rc<Cell<bool>>,
}

#[derive(Debug)]
struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

/// The index of `id` among `children`. Searched from the end, since the parser works at the end
/// of the tree: a long run of misplaced nodes must not cost a scan of all siblings each.
fn position(children: &[Id], id: Id) -> Option<usize> {
    children.iter().rposition(|&c| c == id)
}

impl Sink {
    fn new(too_deep: Rc<Cell<bool>>) -> Sink {
        let document = Node { parent: None, children: vec![], data: Data::Document, depth: 0 };
        Sink { nodes: RefCell::new(vec![document]), too_deep }
    }

    fn new_node(&self, data: Data) -> Id {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(Node { parent: None, children: vec![], data, depth: 0 });
        nodes.len() - 1
    }

    fn detach(nodes: &mut [Node], id: Id) {
        if let Some(p) = nodes[id].parent.take()
            && let Some(i) = position(&nodes[p].children, id)
        {
            nodes[p].children.remove(i);
        }
    }

    /// Inserts at `index` in `parent`'s children, merging text with the node before it.
    fn insert(&self, parent: Id, index: usize, child: NodeOrText<Id>) {
        let mut nodes = self.nodes.borrow_mut();
        match child {
            NodeOrText::AppendText(text) => {
                if index > 0 {
                    let prev = nodes[parent].children[index - 1];
                    if let Data::Text(t) = &mut nodes[prev].data {
                        t.push_str(&text);
                        return;
                    }
                }
                let (data, depth) = (Data::Text(text.to_string()), nodes[parent].depth + 1);
                nodes.push(Node { parent: Some(parent), children: vec![], data, depth });
                let id = nodes.len() - 1;
                nodes[parent].children.insert(index, id);
            }
            NodeOrText::AppendNode(id) => {
                Self::detach(&mut nodes, id);
                let index = index.min(nodes[parent].children.len());
                nodes[id].parent = Some(parent);
                nodes[id].depth = nodes[parent].depth + 1;
                if nodes[id].depth > MAX_PARSE_DEPTH {
                    self.too_deep.set(true);
                }
                nodes[parent].children.insert(index, id);
            }
        }
    }
}

impl TreeSink for Sink {
    type Handle = Id;
    type Output = Dom;
    type ElemName<'a> = Name;

    fn finish(self) -> Dom {
        Dom { nodes: self.nodes.into_inner() }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Id {
        Dom::DOCUMENT
    }

    fn elem_name<'a>(&'a self, target: &'a Id) -> Name {
        match &self.nodes.borrow()[*target].data {
            Data::Element { name, .. } => Name(name.clone()),
            _ => panic!("not an element"),
        }
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _flags: ElementFlags) -> Id {
        self.new_node(Data::Element { name, attrs: kept_attrs(attrs).collect() })
    }

    fn create_comment(&self, _text: StrTendril) -> Id {
        self.new_node(Data::Other)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Id {
        self.new_node(Data::Other)
    }

    fn append(&self, parent: &Id, child: NodeOrText<Id>) {
        let len = self.nodes.borrow()[*parent].children.len();
        self.insert(*parent, len, child);
    }

    fn append_based_on_parent_node(&self, element: &Id, prev_element: &Id, child: NodeOrText<Id>) {
        if self.nodes.borrow()[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {}

    /// Like x/net/html: the template's contents are its children.
    fn get_template_contents(&self, target: &Id) -> Id {
        *target
    }

    fn same_node(&self, x: &Id, y: &Id) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Id, new_node: NodeOrText<Id>) {
        let (parent, index) = {
            let nodes = self.nodes.borrow();
            let Some(parent) = nodes[*sibling].parent else { return };
            let index = position(&nodes[parent].children, *sibling).unwrap_or(0);
            (parent, index)
        };
        // A node that is moved from earlier in the same parent shifts the index by one.
        if let NodeOrText::AppendNode(id) = &new_node {
            let nodes = self.nodes.borrow();
            if nodes[*id].parent == Some(parent) {
                let old = position(&nodes[parent].children, *id).unwrap_or(usize::MAX);
                if old < index {
                    drop(nodes);
                    self.insert(parent, index - 1, new_node);
                    return;
                }
            }
        }
        self.insert(parent, index, new_node);
    }

    fn add_attrs_if_missing(&self, target: &Id, attrs: Vec<Attribute>) {
        if let Data::Element { attrs: existing, .. } = &mut self.nodes.borrow_mut()[*target].data {
            for (name, value) in kept_attrs(attrs) {
                if !existing.iter().any(|(e, _)| *e == name) {
                    existing.push((name, value));
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &Id) {
        Self::detach(&mut self.nodes.borrow_mut(), *target);
    }

    fn reparent_children(&self, node: &Id, new_parent: &Id) {
        let mut nodes = self.nodes.borrow_mut();
        let children = std::mem::take(&mut nodes[*node].children);
        for &c in &children {
            nodes[c].parent = Some(*new_parent);
        }
        nodes[*new_parent].children.extend(children);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(dom: &Dom, id: Id, out: &mut String) {
        match &dom.nodes[id].data {
            Data::Text(t) => out.push_str(t),
            Data::Element { name, .. } => {
                out.push_str(&format!("<{}>", name.local));
                for &c in &dom.nodes[id].children {
                    dump(dom, c, out);
                }
                out.push_str(&format!("</{}>", name.local));
            }
            _ => {
                for &c in &dom.nodes[id].children {
                    dump(dom, c, out);
                }
            }
        }
    }

    #[test]
    fn tree_like_x_net_html() {
        let mut out = String::new();
        let dom = Dom::parse("<p>a<b>b<i>c</b>d</i>e<table>x<tr><td>y</table><template><img></template>");
        dump(&dom, Dom::DOCUMENT, &mut out);
        assert_eq!(
            out,
            "<html><head></head><body><p>a<b>b<i>c</i></b><i>d</i>ex<table><tbody><tr><td>y</td></tr></tbody></table><template><img></img></template></p></body></html>"
        );
    }

    /// A tree deeper than the limit is cut off there, in time that doesn't grow with the square
    /// of the input, and a multi-byte character on a chunk boundary survives.
    #[test]
    fn depth_limit_and_chunks() {
        let dom = Dom::parse(&format!("<p>before</p>{}after", "<div>".repeat(200_000)));
        let mut out = String::new();
        dump(&dom, Dom::DOCUMENT, &mut out);
        assert!(out.contains("<p>before</p>") && !out.contains("after"));
        assert!(dom.nodes.len() < 20_000, "{} nodes", dom.nodes.len());

        let text = format!("{}åäö", "x".repeat(PARSE_CHUNK - 1)).repeat(3);
        let dom = Dom::parse(&text);
        let mut out = String::new();
        dump(&dom, Dom::DOCUMENT, &mut out);
        assert_eq!(out, format!("<html><head></head><body>{text}</body></html>"));
    }
}
