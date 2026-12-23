//! A small XML tree. Names are stored without their namespace prefix.

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

const MAX_DEPTH: usize = 400;

#[derive(Debug, Default, Clone)]
pub struct El {
    pub name: String,
    attrs: Vec<(String, String)>,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone)]
pub enum Node {
    El(El),
    Text(String),
}

impl El {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }
    /// Every value of attributes that share a local name, such as `id` and `r:id`.
    pub fn attrs_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.attrs.iter().filter(move |a| a.0 == name).map(|a| a.1.as_str())
    }
    pub fn children(&self) -> impl Iterator<Item = &El> {
        self.nodes.iter().filter_map(|n| match n {
            Node::El(e) => Some(e),
            Node::Text(_) => None,
        })
    }
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a El> {
        self.children().filter(move |e| e.name == name)
    }
    pub fn child(&self, name: &str) -> Option<&El> {
        self.children().find(|e| e.name == name)
    }
    /// Follows a path of child names.
    pub fn at(&self, path: &[&str]) -> Option<&El> {
        path.iter().try_fold(self, |e, n| e.child(n))
    }
    /// The first descendant with this name.
    pub fn find(&self, name: &str) -> Option<&El> {
        self.children().find_map(|e| if e.name == name { Some(e) } else { e.find(name) })
    }
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        out
    }
    fn collect_text(&self, out: &mut String) {
        for n in &self.nodes {
            match n {
                Node::Text(t) => out.push_str(t),
                Node::El(e) => e.collect_text(out),
            }
        }
    }
}

fn element(e: &BytesStart) -> El {
    let attrs = e
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|a| {
            let value = a.normalized_value(XmlVersion::Implicit1_0).map(|v| v.into_owned()).unwrap_or_default();
            (a.key.local_name().as_ref().to_string(), value)
        })
        .collect();
    El { name: e.local_name().as_ref().to_string(), attrs, nodes: Vec::new() }
}

pub fn parse(src: &str) -> Result<El, String> {
    let mut reader = quick_xml::Reader::from_str(src);
    let mut stack = vec![El::default()];
    let push_text = |stack: &mut Vec<El>, t: &str| {
        if let Some(top) = stack.last_mut() {
            match top.nodes.last_mut() {
                Some(Node::Text(prev)) => prev.push_str(t),
                _ => top.nodes.push(Node::Text(t.to_string())),
            }
        }
    };
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                if stack.len() > MAX_DEPTH {
                    return Err("nested too deeply".into());
                }
                stack.push(element(&e));
            }
            Event::Empty(e) => {
                let el = element(&e);
                if let Some(top) = stack.last_mut() {
                    top.nodes.push(Node::El(el));
                }
            }
            Event::End(_) => {
                if stack.len() > 1 {
                    let el = stack.pop().unwrap_or_default();
                    if let Some(top) = stack.last_mut() {
                        top.nodes.push(Node::El(el));
                    }
                }
            }
            Event::Text(t) => push_text(&mut stack, &t.xml_content(XmlVersion::Implicit1_0)),
            Event::CData(t) => push_text(&mut stack, &t.xml_content(XmlVersion::Implicit1_0)),
            Event::GeneralRef(r) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    push_text(&mut stack, c.encode_utf8(&mut [0; 4]));
                } else if let Some(t) = quick_xml::escape::resolve_predefined_entity(&r.xml_content(XmlVersion::Implicit1_0)) {
                    push_text(&mut stack, t);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 {
        return Err("the file ends too early".into());
    }
    let root = stack.pop().unwrap_or_default();
    root.children().next().cloned().ok_or_else(|| "no content".into())
}
