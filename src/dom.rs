//! A small arena DOM for html5ever, shaped like golang.org/x/net/html's tree: a template's
//! contents are its children, and adjacent text is merged.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};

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
        attrs: Vec<Attribute>,
    },
    /// Comments, processing instructions and doctypes: ignored.
    Other,
}

pub struct Node {
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub data: Data,
}

pub struct Dom {
    pub nodes: Vec<Node>,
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
        parse_document(Sink::default(), opts).one(StrTendril::from(html))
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
            Data::Element { attrs, .. } => {
                attrs.iter().find(|a| a.name.ns == ns!() && &*a.name.local == key).map_or("", |a| &a.value)
            }
            _ => "",
        }
    }
}

struct Sink {
    nodes: RefCell<Vec<Node>>,
    quirks: Cell<QuirksMode>,
}

impl Default for Sink {
    fn default() -> Sink {
        Sink {
            nodes: RefCell::new(vec![Node { parent: None, children: vec![], data: Data::Document }]),
            quirks: Cell::new(QuirksMode::NoQuirks),
        }
    }
}

#[derive(Debug)]
pub struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

impl Sink {
    fn new_node(&self, data: Data) -> Id {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(Node { parent: None, children: vec![], data });
        nodes.len() - 1
    }

    fn detach(nodes: &mut [Node], id: Id) {
        if let Some(p) = nodes[id].parent.take() {
            nodes[p].children.retain(|&c| c != id);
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
                nodes.push(Node { parent: Some(parent), children: vec![], data: Data::Text(text.to_string()) });
                let id = nodes.len() - 1;
                nodes[parent].children.insert(index, id);
            }
            NodeOrText::AppendNode(id) => {
                Self::detach(&mut nodes, id);
                let index = index.min(nodes[parent].children.len());
                nodes[id].parent = Some(parent);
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
        self.new_node(Data::Element { name, attrs })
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

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.quirks.set(mode);
    }

    fn append_before_sibling(&self, sibling: &Id, new_node: NodeOrText<Id>) {
        let (parent, index) = {
            let nodes = self.nodes.borrow();
            let Some(parent) = nodes[*sibling].parent else { return };
            let index = nodes[parent].children.iter().position(|c| c == sibling).unwrap_or(0);
            (parent, index)
        };
        // A node that is moved from earlier in the same parent shifts the index by one.
        if let NodeOrText::AppendNode(id) = &new_node {
            let nodes = self.nodes.borrow();
            if nodes[*id].parent == Some(parent) {
                let old = nodes[parent].children.iter().position(|c| c == id).unwrap_or(usize::MAX);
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
            for a in attrs {
                if !existing.iter().any(|e| e.name == a.name) {
                    existing.push(a);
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
}
