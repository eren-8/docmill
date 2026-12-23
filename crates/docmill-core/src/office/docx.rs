//! Word documents.

use super::{Rels, by_type, metadata, rels};
use crate::archive::Archive;
use crate::html::flatten;
use crate::model::*;
use crate::render::safe_link;
use crate::text::shift_script;
use crate::xml::El;
use crate::{Error, Options};
use std::collections::HashMap;

pub fn parse(data: Vec<u8>, options: &Options) -> Result<Document, Error> {
    let mut zip = Archive::open(&data)?;
    let root = rels(&mut zip, "");
    let main = by_type(&root, "officeDocument").unwrap_or_else(|| "word/document.xml".into());
    let links = rels(&mut zip, &main);
    let part = |zip: &mut Archive, kind: &str| by_type(&links, kind).and_then(|p| zip.xml(&p).ok());
    let styles = part(&mut zip, "styles").map(|x| read_styles(&x)).unwrap_or_default();
    let numbering = part(&mut zip, "numbering").map(|x| read_numbering(&x)).unwrap_or_default();
    let notes = [part(&mut zip, "footnotes"), part(&mut zip, "endnotes")];
    let document = zip.xml(&main)?;
    let body = document.child("body").ok_or_else(|| Error::Corrupt("the document has no body".into()))?;

    let mut r = Reader {
        styles: &styles,
        numbering: &numbering,
        rels: &links,
        keep_boilerplate: options.keep_boilerplate,
        counters: HashMap::new(),
        notes: Vec::new(),
        has_headings: false,
    };
    let mut blocks = Vec::new();
    r.blocks(body, &mut blocks);
    if !r.has_headings {
        promote_bold_lines(&mut blocks);
    }
    // Notes are listed at the end, in the order they are mentioned.
    for (n, (end, id)) in std::mem::take(&mut r.notes).into_iter().enumerate() {
        let note = notes[end as usize].as_ref().and_then(|x| x.children().find(|f| f.attr("id") == Some(&id)));
        if let Some(note) = note {
            let mut inner = Vec::new();
            r.blocks(note, &mut inner);
            let mut spans = vec![Span::plain(format!("[{}] ", n + 1))];
            spans.extend(flatten(inner));
            blocks.push(Block::new(None, BlockKind::Paragraph { spans: normalize(spans) }));
        }
    }
    Ok(Document { metadata: metadata(&mut zip), blocks, warnings: Vec::new() })
}

#[derive(Debug, Default, Clone)]
struct Style {
    name: String,
    heading: Option<u8>,
    bold: Option<bool>,
    italic: Option<bool>,
    num: Option<(String, usize)>,
}

fn on(el: Option<&El>) -> Option<bool> {
    el.map(|e| !matches!(e.attr("val"), Some("0" | "false" | "off")))
}

fn read_num(ppr: Option<&El>) -> Option<(String, usize)> {
    let n = ppr?.child("numPr")?;
    let id = n.child("numId").and_then(|i| i.attr("val")).unwrap_or("").to_string();
    let level = n.child("ilvl").and_then(|i| i.attr("val")).and_then(|v| v.parse().ok()).unwrap_or(0);
    Some((id, level))
}

fn read_styles(root: &El) -> HashMap<String, Style> {
    let raw: HashMap<&str, &El> = root.named("style").filter_map(|s| Some((s.attr("styleId")?, s))).collect();
    let mut out = HashMap::new();
    for id in raw.keys() {
        // Walk from the style to its ancestors; the nearest setting wins.
        let mut style = Style::default();
        let mut cur = Some(*id);
        for _ in 0..20 {
            let Some(s) = cur.and_then(|c| raw.get(c)) else { break };
            let name = s.child("name").and_then(|n| n.attr("val")).unwrap_or("").to_ascii_lowercase();
            let ppr = s.child("pPr");
            let outline = ppr.and_then(|p| p.child("outlineLvl")).and_then(|o| o.attr("val")).and_then(|v| v.parse::<u8>().ok());
            let by_name = match name.strip_prefix("heading ") {
                Some(n) => n.trim().parse::<u8>().ok(),
                None => (name == "title").then_some(1),
            };
            style.heading = style.heading.or(by_name).or(outline.filter(|o| *o < 9).map(|o| o + 1));
            style.bold = style.bold.or_else(|| on(s.at(&["rPr", "b"])));
            style.italic = style.italic.or_else(|| on(s.at(&["rPr", "i"])));
            style.num = style.num.or_else(|| read_num(ppr));
            if style.name.is_empty() {
                style.name = name;
            }
            cur = s.child("basedOn").and_then(|b| b.attr("val"));
        }
        style.heading = style.heading.map(|h| h.clamp(1, 6));
        out.insert(id.to_string(), style);
    }
    out
}

/// List id to levels: (is a bullet, first number).
type Numbering = HashMap<String, Vec<(bool, u32)>>;

fn read_numbering(root: &El) -> Numbering {
    let levels = |a: &El| -> Vec<(bool, u32)> {
        a.named("lvl")
            .map(|l| {
                let fmt = l.child("numFmt").and_then(|f| f.attr("val")).unwrap_or("decimal");
                let start = l.child("start").and_then(|s| s.attr("val")).and_then(|v| v.parse().ok()).unwrap_or(1);
                (matches!(fmt, "bullet" | "none"), start)
            })
            .collect()
    };
    let abstracts: HashMap<&str, Vec<(bool, u32)>> = root.named("abstractNum").filter_map(|a| Some((a.attr("abstractNumId")?, levels(a)))).collect();
    root.named("num")
        .filter_map(|n| {
            let mut lv = abstracts.get(n.child("abstractNumId")?.attr("val")?)?.clone();
            for o in n.named("lvlOverride") {
                let i = o.attr("ilvl").and_then(|v| v.parse::<usize>().ok());
                let start = o.child("startOverride").and_then(|s| s.attr("val")).and_then(|v| v.parse().ok());
                if let (Some(l), Some(s)) = (i.and_then(|i| lv.get_mut(i)), start) {
                    l.1 = s;
                }
            }
            Some((n.attr("numId")?.to_string(), lv))
        })
        .collect()
}

struct Reader<'a> {
    styles: &'a HashMap<String, Style>,
    numbering: &'a Numbering,
    rels: &'a Rels,
    keep_boilerplate: bool,
    counters: HashMap<String, Vec<Option<u32>>>,
    /// Mentioned notes: (is an endnote, id).
    notes: Vec<(bool, String)>,
    has_headings: bool,
}

impl Reader<'_> {
    fn blocks(&mut self, parent: &El, out: &mut Vec<Block>) {
        for el in parent.children() {
            match el.name.as_str() {
                "p" => self.paragraph(el, out),
                "tbl" => self.table(el, out),
                "sdt" => {
                    let gallery = el.at(&["sdtPr", "docPartObj", "docPartGallery"]).and_then(|g| g.attr("val"));
                    if (self.keep_boilerplate || gallery != Some("Table of Contents"))
                        && let Some(c) = el.child("sdtContent")
                    {
                        self.blocks(c, out);
                    }
                }
                "ins" | "customXml" | "smartTag" => self.blocks(el, out),
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, p: &El, out: &mut Vec<Block>) {
        let ppr = p.child("pPr");
        let style = ppr.and_then(|x| x.child("pStyle")).and_then(|s| s.attr("val")).and_then(|id| self.styles.get(id));
        let name = style.map_or("", |s| s.name.as_str());
        if !self.keep_boilerplate && name.starts_with("toc ") {
            return;
        }
        let outline = ppr
            .and_then(|x| x.child("outlineLvl"))
            .and_then(|o| o.attr("val"))
            .and_then(|v| v.parse::<u8>().ok())
            .filter(|v| *v < 9)
            .map(|v| (v + 1).min(6));
        let heading = outline.or(style.and_then(|s| s.heading));
        let base = Span {
            bold: heading.is_none() && style.and_then(|s| s.bold).unwrap_or(false),
            italic: heading.is_none() && style.and_then(|s| s.italic).unwrap_or(false),
            ..Span::default()
        };
        let mut spans = Vec::new();
        let mut boxes = Vec::new();
        self.runs(p, &base, &mut spans, &mut boxes);

        let num = read_num(ppr).or_else(|| style.and_then(|s| s.num.clone())).filter(|n| n.0 != "0" && !n.0.is_empty());
        let item = num.map(|(id, level)| (level, self.next_number(&id, level)));
        let code = name.contains("code") || name.contains("preformatted");
        let text = plain_text(&spans);
        let spans = normalize(spans);
        if !spans.is_empty() {
            let kind = if let Some(level) = heading {
                self.has_headings = true;
                BlockKind::Heading { level, spans }
            } else if let Some((level, number)) = item {
                BlockKind::ListItem { level: level.min(8) as u8, number, spans }
            } else if code {
                // Consecutive code lines form one block.
                if let Some(Block { kind: BlockKind::Code { text: prev, .. }, .. }) = out.last_mut() {
                    prev.push('\n');
                    prev.push_str(&text);
                    return;
                }
                BlockKind::Code { language: None, text }
            } else if name.contains("quote") {
                BlockKind::Quote { spans }
            } else {
                BlockKind::Paragraph { spans }
            };
            out.push(Block::new(None, kind));
        }
        for b in boxes {
            self.blocks(b, out);
        }
    }

    fn next_number(&mut self, id: &str, level: usize) -> Option<u32> {
        let (bullet, start) = self.numbering.get(id).and_then(|l| l.get(level)).copied().unwrap_or((true, 1));
        let counters = self.counters.entry(id.to_string()).or_default();
        let level = level.min(20);
        // A new item restarts the numbering of everything nested below it.
        counters.resize(level + 1, None);
        let n = counters[level].map_or(start, |n| n.saturating_add(1));
        counters[level] = Some(n);
        (!bullet).then_some(n)
    }

    fn runs<'e>(&mut self, parent: &'e El, base: &Span, out: &mut Vec<Span>, boxes: &mut Vec<&'e El>) {
        for el in parent.children() {
            match el.name.as_str() {
                "r" => self.run(el, base, out, boxes),
                "hyperlink" => {
                    let link = el.attr("id").and_then(|id| self.rels.get(id)).and_then(|r| safe_link(&r.1));
                    self.runs(el, &Span { link, ..base.clone() }, out, boxes);
                }
                "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" | "sdtContent" | "sdt" | "dir" | "bdo" => {
                    self.runs(el, base, out, boxes);
                }
                "oMath" | "oMathPara" => {
                    let text = el.text();
                    out.push(Span { text: format!(" {} ", text.trim()), ..Span::default() });
                }
                _ => {}
            }
        }
    }

    fn run<'e>(&mut self, r: &'e El, base: &Span, out: &mut Vec<Span>, boxes: &mut Vec<&'e El>) {
        let rpr = r.child("rPr");
        let prop = |n: &str| on(rpr.and_then(|p| p.child(n)));
        if prop("vanish") == Some(true) {
            return;
        }
        let char_style = rpr.and_then(|p| p.child("rStyle")).and_then(|s| s.attr("val")).and_then(|s| self.styles.get(s));
        let style = Span {
            text: String::new(),
            bold: prop("b").or(char_style.and_then(|s| s.bold)).unwrap_or(base.bold),
            italic: prop("i").or(char_style.and_then(|s| s.italic)).unwrap_or(base.italic),
            code: char_style.is_some_and(|s| s.name.contains("code") || s.name.contains("verbatim")),
            link: base.link.clone(),
        };
        let shift = rpr.and_then(|p| p.child("vertAlign")).and_then(|v| v.attr("val")).unwrap_or("");
        let mut push = |text: &str| out.push(Span { text: text.to_string(), ..style.clone() });
        for el in r.children() {
            match el.name.as_str() {
                "t" => match shift {
                    "superscript" => push(&shift_script(&el.text(), true)),
                    "subscript" => push(&shift_script(&el.text(), false)),
                    _ => push(&el.text()),
                },
                "tab" => push(" "),
                "br" | "cr" if el.attr("type").is_none_or(|t| t == "textWrapping") => push("\n"),
                "noBreakHyphen" => push("-"),
                "footnoteReference" | "endnoteReference" => {
                    if let Some(id) = el.attr("id") {
                        self.notes.push((el.name == "endnoteReference", id.to_string()));
                        push(&format!("[{}]", self.notes.len()));
                    }
                }
                "drawing" | "pict" | "AlternateContent" => {
                    // `Fallback` repeats the same content for old versions of Word.
                    let el = el.child("Choice").unwrap_or(el);
                    if let Some(text) = el.find("txbxContent") {
                        boxes.push(text);
                    } else if let Some(alt) = el.find("docPr").and_then(|d| d.attr("descr")).filter(|d| !d.trim().is_empty()) {
                        push(&format!("[Image: {}]", alt.trim()));
                    }
                }
                _ => {}
            }
        }
    }

    fn table(&mut self, tbl: &El, out: &mut Vec<Block>) {
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        // For each grid column, the cell that a vertical merge would extend.
        let mut above: HashMap<u32, (usize, usize)> = HashMap::new();
        let mut header = false;
        for tr in tbl.children().flat_map(|c| if c.name == "sdt" { c.child("sdtContent").unwrap_or(c).named("tr").collect() } else { vec![c] }) {
            if tr.name != "tr" {
                continue;
            }
            let trpr = tr.child("trPr");
            let skip = |n: &str| trpr.and_then(|p| p.child(n)).and_then(|g| g.attr("val")).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            if trpr.is_some_and(|p| p.child("del").is_some()) {
                continue;
            }
            header |= rows.is_empty() && trpr.is_some_and(|p| on(p.child("tblHeader")) == Some(true));
            let mut row = Vec::new();
            let mut col = skip("gridBefore").min(100);
            if col > 0 {
                row.push(Cell { spans: vec![], colspan: col, rowspan: 1 });
            }
            for tc in tr.children().flat_map(|c| if c.name == "sdt" { c.child("sdtContent").unwrap_or(c).named("tc").collect() } else { vec![c] }) {
                if tc.name != "tc" {
                    continue;
                }
                let tcpr = tc.child("tcPr");
                let colspan = tcpr
                    .and_then(|p| p.child("gridSpan"))
                    .and_then(|g| g.attr("val"))
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(1)
                    .clamp(1, 1000);
                let merge = tcpr.and_then(|p| p.child("vMerge"));
                if merge.is_some_and(|m| m.attr("val") != Some("restart"))
                    && let Some((r, c)) = above.get(&col).copied()
                {
                    rows[r][c].rowspan += 1;
                    col += colspan;
                    continue;
                }
                let mut inner = Vec::new();
                self.blocks(tc, &mut inner);
                if merge.is_some() {
                    above.insert(col, (rows.len(), row.len()));
                } else {
                    above.remove(&col);
                }
                row.push(Cell { spans: flatten(inner), colspan, rowspan: 1 });
                col += colspan;
            }
            rows.push(row);
        }
        if rows.iter().flatten().all(|c| c.spans.is_empty()) {
            return;
        }
        if rows.iter().all(|r| r.len() < 2) && rows.iter().flatten().all(|c| c.colspan == 1) {
            // One column is a box around text rather than a table.
            for c in rows.into_iter().flatten().filter(|c| !c.spans.is_empty()) {
                out.push(Block::new(None, BlockKind::Paragraph { spans: c.spans }));
            }
            return;
        }
        // Word rarely marks the header, but the first row nearly always is one.
        let header = header || rows.len() > 1;
        out.push(Block::new(None, BlockKind::Table { header, rows }));
    }
}

/// Some documents use bold lines instead of heading styles.
fn promote_bold_lines(blocks: &mut [Block]) {
    for b in blocks {
        if let BlockKind::Paragraph { spans } = &mut b.kind {
            let text = plain_text(spans);
            let bold = spans.iter().all(|s| s.bold || s.text.trim().is_empty());
            if bold && !spans.is_empty() && text.chars().count() <= 90 && !text.contains('\n') && !text.ends_with(['.', ',', ';', ':']) {
                b.kind = BlockKind::Heading { level: 2, spans: std::mem::take(spans) };
            }
        }
    }
}
