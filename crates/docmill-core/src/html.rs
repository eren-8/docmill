//! HTML pages. By default only the main content is kept, not menus and footers.

use crate::model::*;
use crate::render::safe_link;
use crate::text::shift_script;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

const MAX_DEPTH: usize = 600;

pub fn parse(src: &str, keep_boilerplate: bool) -> Document {
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(src);
    let mut metadata = Metadata::default();
    if let Some(t) = find(&dom.document, &|n| tag(n) == Some("title"), 0) {
        metadata.title = Some(raw_text(&t));
    }
    if let Some(m) = find(&dom.document, &|n| tag(n) == Some("meta") && attr(n, "name").is_some_and(|v| v.eq_ignore_ascii_case("author")), 0) {
        metadata.author = attr(&m, "content");
    }
    let mut blocks = Vec::new();
    if !keep_boilerplate {
        let is_main = |n: &Handle| tag(n) == Some("main") || attr(n, "role").as_deref() == Some("main");
        let main = find(&dom.document, &is_main, 0).or_else(|| {
            // One article is the content; several are a list of teasers.
            let mut found = Vec::new();
            find_all(&dom.document, "article", &mut found, 0);
            if found.len() == 1 { found.pop() } else { None }
        });
        blocks = match main {
            Some(m) => walk(&m, Walker { clean: true, in_main: true, ..Walker::default() }),
            None => Vec::new(),
        };
        if blocks.is_empty() {
            blocks = walk(&dom.document, Walker { clean: true, ..Walker::default() });
        }
    }
    if blocks.is_empty() {
        blocks = walk(&dom.document, Walker::default());
    }
    Document { metadata, blocks, warnings: Vec::new() }
}

fn walk(node: &Handle, mut w: Walker) -> Vec<Block> {
    w.node(node, 0);
    w.flush();
    w.blocks
}

pub(crate) fn tag(n: &Handle) -> Option<&str> {
    match &n.data {
        NodeData::Element { name, .. } => Some(&name.local),
        _ => None,
    }
}

fn attr(n: &Handle, key: &str) -> Option<String> {
    match &n.data {
        NodeData::Element { attrs, .. } => attrs.borrow().iter().find(|a| &*a.name.local == key).map(|a| a.value.to_string()),
        _ => None,
    }
}

fn find(n: &Handle, test: &dyn Fn(&Handle) -> bool, depth: usize) -> Option<Handle> {
    if test(n) {
        return Some(n.clone());
    }
    if depth > MAX_DEPTH {
        return None;
    }
    n.children.borrow().iter().find_map(|c| find(c, test, depth + 1))
}

fn find_all(n: &Handle, name: &str, out: &mut Vec<Handle>, depth: usize) {
    if tag(n) == Some(name) {
        out.push(n.clone());
    } else if depth <= MAX_DEPTH {
        n.children.borrow().iter().for_each(|c| find_all(c, name, out, depth + 1));
    }
}

fn raw_text(n: &Handle) -> String {
    fn go(n: &Handle, out: &mut String, depth: usize) {
        if let NodeData::Text { contents } = &n.data {
            out.push_str(&contents.borrow());
        }
        if tag(n) == Some("br") {
            out.push('\n');
        }
        if depth <= MAX_DEPTH {
            n.children.borrow().iter().for_each(|c| go(c, out, depth + 1));
        }
    }
    let mut out = String::new();
    go(n, &mut out, 0);
    out
}

#[derive(Default)]
struct Walker {
    clean: bool,
    in_main: bool,
    blocks: Vec<Block>,
    spans: Vec<Span>,
    images: Vec<String>,
    style: Span,
    quote: usize,
    /// Open lists: the next number for ordered ones.
    lists: Vec<Option<u32>>,
    /// Set while the next paragraph is the first of a list item.
    item: Option<Option<u32>>,
}

impl Walker {
    fn push(&mut self, kind: BlockKind) {
        self.blocks.push(Block::new(None, kind));
    }

    fn flush(&mut self) {
        let spans = normalize(std::mem::take(&mut self.spans));
        if !spans.is_empty() {
            let kind = if let Some(number) = self.item.take() {
                let level = (self.lists.len().max(1) - 1).min(20) as u8;
                BlockKind::ListItem { level, number, spans }
            } else if self.quote > 0 {
                BlockKind::Quote { spans }
            } else {
                BlockKind::Paragraph { spans }
            };
            self.push(kind);
        }
        for alt in std::mem::take(&mut self.images) {
            self.push(BlockKind::Image { alt });
        }
    }

    fn children(&mut self, n: &Handle, depth: usize) {
        for c in n.children.borrow().iter() {
            self.node(c, depth + 1);
        }
    }

    fn styled(&mut self, n: &Handle, depth: usize, change: impl FnOnce(&mut Span)) {
        let old = self.style.clone();
        change(&mut self.style);
        self.children(n, depth);
        self.style = old;
    }

    fn block(&mut self, n: &Handle, depth: usize) {
        self.flush();
        self.children(n, depth);
        self.flush();
    }

    fn node(&mut self, n: &Handle, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if let NodeData::Text { contents } = &n.data {
            // Line breaks in HTML source are only spaces.
            let text = contents.borrow().replace(['\n', '\r'], " ");
            self.spans.push(Span { text, ..self.style.clone() });
            return;
        }
        let Some(name) = tag(n) else {
            return self.children(n, depth);
        };
        if hidden(n) {
            return;
        }
        if self.clean {
            let role = attr(n, "role").unwrap_or_default();
            if matches!(name, "nav" | "aside" | "dialog") || matches!(role.as_str(), "navigation" | "search" | "dialog" | "contentinfo") {
                return;
            }
            if !self.in_main && matches!(name, "header" | "footer") {
                return;
            }
        }
        match name {
            "script" | "style" | "noscript" | "template" | "svg" | "iframe" | "head" | "button" | "select" | "input" | "textarea" | "canvas"
            | "audio" | "video" | "object" => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                let old = std::mem::take(&mut self.spans);
                self.children(n, depth);
                let spans = normalize(std::mem::replace(&mut self.spans, old));
                let level = name.as_bytes()[1] - b'0';
                if !spans.is_empty() {
                    self.push(BlockKind::Heading { level, spans });
                }
            }
            "br" => self.spans.push(Span::plain("\n")),
            "hr" => self.flush(),
            "b" | "strong" => self.styled(n, depth, |s| s.bold = true),
            "i" | "em" | "cite" | "dfn" | "var" => self.styled(n, depth, |s| s.italic = true),
            "code" | "kbd" | "samp" | "tt" => self.styled(n, depth, |s| s.code = true),
            "sup" | "sub" => {
                let text = raw_text(n);
                let text = shift_script(&text, name == "sup").replace('\n', " ");
                self.spans.push(Span { text, ..self.style.clone() });
            }
            // Permalink symbols next to headings are not part of the title.
            "a" if matches!(raw_text(n).trim(), "#" | "¶" | "§") => {}
            "a" => {
                let link = attr(n, "href").and_then(|h| safe_link(&h));
                self.styled(n, depth, |s| s.link = link);
            }
            "img" => {
                if let Some(alt) = attr(n, "alt").map(|a| a.trim().to_string()).filter(|a| !a.is_empty()) {
                    self.images.push(alt);
                }
            }
            "ul" | "ol" | "menu" => {
                self.flush();
                let start = attr(n, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
                self.lists.push((name == "ol").then_some(start));
                self.children(n, depth);
                self.flush();
                self.lists.pop();
            }
            "li" => {
                self.flush();
                let number = match self.lists.last_mut() {
                    Some(Some(next)) => {
                        *next = next.saturating_add(1);
                        Some(*next - 1)
                    }
                    _ => None,
                };
                self.item = Some(number);
                self.children(n, depth);
                self.flush();
                self.item = None;
            }
            "blockquote" => {
                self.flush();
                self.quote += 1;
                self.children(n, depth);
                self.flush();
                self.quote -= 1;
            }
            "pre" => {
                self.flush();
                let text = raw_text(n).trim_matches('\n').to_string();
                if !text.trim().is_empty() {
                    self.push(BlockKind::Code { language: language(n), text });
                }
            }
            "table" => {
                let mut inner = Vec::new();
                n.children.borrow().iter().for_each(|c| find_all(c, "table", &mut inner, depth));
                let layout = !inner.is_empty() || attr(n, "role").is_some_and(|r| matches!(r.as_str(), "presentation" | "none"));
                if layout {
                    return self.block(n, depth);
                }
                self.flush();
                self.table(n, depth);
            }
            "dt" => {
                self.flush();
                self.styled(n, depth, |s| s.bold = true);
                self.flush();
            }
            "address" | "article" | "body" | "center" | "dd" | "details" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer"
            | "form" | "header" | "html" | "main" | "p" | "section" | "summary" | "legend" | "td" | "th" | "tr" | "option" | "caption" => {
                self.block(n, depth)
            }
            _ => self.children(n, depth),
        }
    }

    fn table(&mut self, n: &Handle, depth: usize) {
        let mut captions = Vec::new();
        find_all(n, "caption", &mut captions, 0);
        for c in captions {
            self.block(&c, depth);
        }
        let mut trs = Vec::new();
        find_all(n, "tr", &mut trs, 0);
        let mut header = false;
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        for tr in &trs {
            let mut row = Vec::new();
            let mut all_th = true;
            for td in tr.children.borrow().iter().filter(|c| matches!(tag(c), Some("td" | "th"))) {
                all_th &= tag(td) == Some("th");
                let mut inner = Walker { clean: self.clean, in_main: self.in_main, ..Walker::default() };
                inner.children(td, depth + 1);
                inner.flush();
                let span = |k| attr(td, k).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 1000);
                row.push(Cell { spans: flatten(inner.blocks), colspan: span("colspan"), rowspan: span("rowspan") });
            }
            if row.iter().any(|c| !c.spans.is_empty()) {
                header |= rows.is_empty() && all_th;
                rows.push(row);
            }
        }
        let in_thead = trs.first().is_some_and(|tr| {
            let parent = tr.parent.take();
            let up = parent.as_ref().and_then(|p| p.upgrade());
            tr.parent.set(parent);
            up.is_some_and(|p| tag(&p) == Some("thead"))
        });
        if rows.iter().all(|r| r.len() < 2) {
            // A single column is a visual box, not a table.
            for c in rows.into_iter().flatten().filter(|c| !c.spans.is_empty()) {
                self.push(BlockKind::Paragraph { spans: c.spans });
            }
        } else {
            self.push(BlockKind::Table { header: header || in_thead, rows });
        }
    }
}

fn hidden(n: &Handle) -> bool {
    let style = attr(n, "style").unwrap_or_default().to_ascii_lowercase().replace(' ', "");
    attr(n, "hidden").is_some() || style.contains("display:none") || style.contains("visibility:hidden")
}

fn language(pre: &Handle) -> Option<String> {
    let code = find(pre, &|n| tag(n) == Some("code"), 0);
    [Some(pre.clone()), code].into_iter().flatten().find_map(|n| {
        attr(&n, "class")?.split_whitespace().find_map(|c| {
            let l = c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-"))?;
            l.chars().all(|c| c.is_ascii_alphanumeric() || "+-#_".contains(c)).then(|| l.to_string())
        })
    })
}

/// Turns the blocks inside a table cell into one run of text with line breaks.
pub(crate) fn flatten(blocks: Vec<Block>) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for b in blocks {
        if !out.is_empty() {
            out.push(Span::plain("\n"));
        }
        match b.kind {
            BlockKind::Heading { spans, .. } | BlockKind::Paragraph { spans } | BlockKind::Quote { spans } => out.extend(spans),
            BlockKind::ListItem { number, spans, .. } => {
                out.push(Span::plain(number.map_or("• ".to_string(), |n| format!("{n}. "))));
                out.extend(spans);
            }
            BlockKind::Code { text, .. } => {
                out.push(Span { text, code: true, ..Span::default() });
            }
            BlockKind::Image { alt } => out.push(Span::plain(format!("[Image: {alt}]"))),
            BlockKind::Table { rows, .. } => {
                for (i, row) in rows.into_iter().enumerate() {
                    if i > 0 {
                        out.push(Span::plain("\n"));
                    }
                    for (j, cell) in row.into_iter().enumerate() {
                        if j > 0 {
                            out.push(Span::plain("; "));
                        }
                        out.extend(cell.spans);
                    }
                }
            }
        }
    }
    normalize(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::markdown;

    fn md(src: &str) -> String {
        markdown(&parse(src, false))
    }

    #[test]
    fn keeps_only_the_main_content() {
        let src = "<body><nav>Menu</nav><header>Site</header><main><h1>T <a href='#t'>#</a></h1><p>Body</p></main><footer>F</footer>";
        assert_eq!(md(src), "# T\n\nBody\n");
        assert!(markdown(&parse(src, true)).contains("Menu"));
    }

    #[test]
    fn nested_lists_and_inline_styles() {
        let src = "<ol start=3><li>one <b>x</b><ul><li><p>in</p></li></ul></li><li>two</li></ol><p>H<sub>2</sub>O <code>a_b</code></p>";
        assert_eq!(md(src), "3. one **x**\n    - in\n4. two\n\nH₂O `a_b`\n");
    }

    #[test]
    fn layout_tables_become_text_and_scripts_vanish() {
        let src = "<table><tr><td><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table></td></tr></table><script>x</script>";
        assert_eq!(md(src), "| A | B |\n| --- | --- |\n| 1 | 2 |\n");
    }

    #[test]
    fn extreme_nesting_is_survivable() {
        let src = "<div>".repeat(5_000) + "deep";
        std::thread::Builder::new().stack_size(crate::STACK_BYTES).spawn(move || parse(&src, false)).unwrap().join().unwrap();
    }
}
