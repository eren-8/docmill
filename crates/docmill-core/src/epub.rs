//! EPUB books: HTML chapters in a zip file.

use crate::archive::{Archive, resolve};
use crate::model::*;
use crate::{Error, Options};

pub fn parse(data: Vec<u8>, options: &Options) -> Result<Document, Error> {
    let mut zip = Archive::open(&data)?;
    let container = zip.xml("META-INF/container.xml")?;
    let opf_path = container
        .find("rootfile")
        .and_then(|r| r.attr("full-path"))
        .ok_or_else(|| Error::Corrupt("the book has no contents file".into()))?
        .to_string();
    let opf = zip.xml(&opf_path)?;
    let mut doc = Document::default();
    if let Some(meta) = opf.child("metadata") {
        doc.metadata.title = meta.child("title").map(|t| t.text());
        doc.metadata.author = meta.child("creator").map(|t| t.text());
    }
    let items: Vec<(&str, &str, &str)> = opf
        .child("manifest")
        .map(|m| m.named("item").filter_map(|i| Some((i.attr("id")?, i.attr("href")?, i.attr("properties").unwrap_or("")))).collect())
        .unwrap_or_default();
    for itemref in opf.child("spine").into_iter().flat_map(|s| s.named("itemref")) {
        let Some((_, href, props)) = items.iter().find(|i| Some(i.0) == itemref.attr("idref")) else {
            continue;
        };
        if !options.keep_boilerplate && props.split(' ').any(|p| p == "nav") {
            continue;
        }
        let path = resolve(&opf_path, &percent_decode(href));
        match zip.read(&path) {
            Ok(bytes) => {
                let chapter = crate::html::parse(&crate::text::decode_html(&bytes), options.keep_boilerplate);
                doc.blocks.extend(chapter.blocks);
            }
            Err(e @ Error::TooLarge(_)) => return Err(e),
            Err(e) => doc.warnings.push(format!("A chapter was skipped: {e}")),
        }
    }
    Ok(doc)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b[i] == b'%' => {
                out.push(v);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
