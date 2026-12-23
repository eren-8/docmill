//! PowerPoint presentations. Each slide's title becomes a heading.

use super::{Rels, by_type, metadata, rels};
use crate::Error;
use crate::archive::Archive;
use crate::html::flatten;
use crate::model::*;
use crate::render::safe_link;
use crate::text::shift_script;
use crate::xml::El;

pub fn parse(data: Vec<u8>) -> Result<Document, Error> {
    let mut zip = Archive::open(&data)?;
    let root = rels(&mut zip, "");
    let main = by_type(&root, "officeDocument").unwrap_or_else(|| "ppt/presentation.xml".into());
    let links = rels(&mut zip, &main);
    let deck = zip.xml(&main)?;
    let mut doc = Document { metadata: metadata(&mut zip), ..Document::default() };
    let mut count = 0;
    for id in deck.child("sldIdLst").into_iter().flat_map(|l| l.named("sldId")) {
        // Both a plain `id` and a namespaced `r:id` exist; only the second is a relationship.
        let Some((_, path)) = id.attrs_named("id").find_map(|v| links.get(v)) else { continue };
        count += 1;
        let slide = match zip.xml(path) {
            Ok(s) => s,
            Err(e @ Error::TooLarge(_)) => return Err(e),
            Err(e) => {
                doc.warnings.push(format!("Slide {count} was skipped: {e}"));
                continue;
            }
        };
        if slide.attr("show") == Some("0") {
            continue;
        }
        let slide_rels = rels(&mut zip, path);
        let mut s = Slide { page: count, rels: &slide_rels, title: Vec::new(), blocks: Vec::new() };
        if let Some(tree) = slide.at(&["cSld", "spTree"]) {
            s.shapes(tree);
        }
        let title = if s.title.is_empty() { vec![Span::plain(format!("Slide {count}"))] } else { s.title };
        doc.blocks.push(Block::new(Some(count), BlockKind::Heading { level: 2, spans: title }));
        doc.blocks.append(&mut s.blocks);

        if let Some(notes) = by_type(&slide_rels, "notesSlide").and_then(|p| zip.xml(&p).ok()) {
            let mut n = Slide { page: count, rels: &slide_rels, title: Vec::new(), blocks: Vec::new() };
            if let Some(tree) = notes.at(&["cSld", "spTree"]) {
                for sp in tree.named("sp").filter(|sp| placeholder(sp) == Some("body")) {
                    n.shape(sp);
                }
            }
            let spans = flatten(n.blocks);
            if !spans.is_empty() {
                let mut all = vec![Span { text: "Speaker notes: ".into(), bold: true, ..Span::default() }];
                all.extend(spans);
                doc.blocks.push(Block::new(Some(count), BlockKind::Paragraph { spans: normalize(all) }));
            }
        }
    }
    doc.metadata.pages = Some(count);
    Ok(doc)
}

fn placeholder(sp: &El) -> Option<&str> {
    let ph = sp.at(&["nvSpPr", "nvPr", "ph"])?;
    Some(ph.attr("type").unwrap_or("obj"))
}

struct Slide<'a> {
    page: u32,
    rels: &'a Rels,
    title: Vec<Span>,
    blocks: Vec<Block>,
}

impl Slide<'_> {
    fn push(&mut self, kind: BlockKind) {
        self.blocks.push(Block::new(Some(self.page), kind));
    }

    fn shapes(&mut self, tree: &El) {
        for el in tree.children() {
            match el.name.as_str() {
                "sp" => self.shape(el),
                "grpSp" => self.shapes(el),
                "AlternateContent" => {
                    if let Some(c) = el.child("Choice") {
                        self.shapes(c);
                    }
                }
                "graphicFrame" => {
                    if let Some(tbl) = el.find("tbl") {
                        self.table(tbl);
                    }
                }
                "pic" => {
                    let alt = el.at(&["nvPicPr", "cNvPr"]).and_then(|c| c.attr("descr")).unwrap_or("").trim().to_string();
                    if !alt.is_empty() {
                        self.push(BlockKind::Image { alt });
                    }
                }
                _ => {}
            }
        }
    }

    fn shape(&mut self, sp: &El) {
        let Some(body) = sp.child("txBody") else { return };
        let ph = placeholder(sp);
        match ph {
            Some("sldNum" | "dt" | "ftr" | "hdr") => return,
            Some("title" | "ctrTitle") if self.title.is_empty() => {
                let spans: Vec<Span> = body.named("p").flat_map(|p| [self.spans(p), vec![Span::plain(" ")]].concat()).collect();
                self.title = normalize(spans);
                return;
            }
            _ => {}
        }
        // Content placeholders show bullets unless told otherwise; text boxes do not.
        let bullets = matches!(ph, Some("body" | "obj"));
        let mut number = 0;
        for p in body.named("p") {
            let ppr = p.child("pPr");
            let has = |n: &str| ppr.is_some_and(|x| x.child(n).is_some());
            let level = ppr.and_then(|x| x.attr("lvl")).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(8);
            let spans = normalize(self.spans(p));
            if spans.is_empty() {
                continue;
            }
            let ordered = has("buAutoNum");
            number = if ordered { number + 1 } else { 0 };
            if ordered || has("buChar") || (bullets && !has("buNone")) {
                self.push(BlockKind::ListItem { level, number: ordered.then_some(number), spans });
            } else {
                self.push(BlockKind::Paragraph { spans });
            }
        }
    }

    fn spans(&self, p: &El) -> Vec<Span> {
        let mut out = Vec::new();
        for el in p.children() {
            match el.name.as_str() {
                "r" | "fld" => {
                    let rpr = el.child("rPr");
                    let flag = |n: &str| rpr.and_then(|r| r.attr(n)).is_some_and(|v| v == "1" || v == "true");
                    let shift: i32 = rpr.and_then(|r| r.attr("baseline")).and_then(|v| v.parse().ok()).unwrap_or(0);
                    let text = el.child("t").map(|t| t.text()).unwrap_or_default();
                    let text = if shift == 0 { text } else { shift_script(&text, shift > 0).into_owned() };
                    let link = rpr
                        .and_then(|r| r.child("hlinkClick"))
                        .and_then(|h| h.attr("id"))
                        .and_then(|id| self.rels.get(id))
                        .filter(|r| r.0 == "hyperlink")
                        .and_then(|r| safe_link(&r.1));
                    out.push(Span { text, bold: flag("b"), italic: flag("i"), code: false, link });
                }
                "br" => out.push(Span::plain("\n")),
                _ => {}
            }
        }
        out
    }

    fn table(&mut self, tbl: &El) {
        let mut rows = Vec::new();
        for tr in tbl.named("tr") {
            let mut row = Vec::new();
            for tc in tr.named("tc") {
                let covered = |n| tc.attr(n).is_some_and(|v| v == "1" || v == "true");
                if covered("hMerge") || covered("vMerge") {
                    continue;
                }
                let span = |n| tc.attr(n).and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).clamp(1, 1000);
                let mut spans = Vec::new();
                for p in tc.child("txBody").into_iter().flat_map(|b| b.named("p")) {
                    spans.extend(self.spans(p));
                    spans.push(Span::plain("\n"));
                }
                row.push(Cell { spans: normalize(spans), colspan: span("gridSpan"), rowspan: span("rowSpan") });
            }
            rows.push(row);
        }
        if rows.iter().flatten().any(|c| !c.spans.is_empty()) {
            self.push(BlockKind::Table { header: true, rows });
        }
    }
}
