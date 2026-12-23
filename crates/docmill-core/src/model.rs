//! The structured document every parser produces and every renderer consumes.

use serde::{Deserialize, Serialize};

fn is_false(v: &bool) -> bool {
    !*v
}
fn is_one(v: &u32) -> bool {
    *v == 1
}

/// A parsed document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub metadata: Metadata,
    pub blocks: Vec<Block>,
    /// Problems the reader should know about, such as pages that contain only a scan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Pages for PDF, slides for PowerPoint, sheets for spreadsheets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
}

/// One piece of content in reading order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// 1-based page, slide or sheet number, when the format has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(flatten)]
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph {
        spans: Vec<Span>,
    },
    ListItem {
        /// Nesting depth, starting at 0.
        level: u8,
        /// The number shown for ordered items; absent for bullets.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u32>,
        spans: Vec<Span>,
    },
    Quote {
        spans: Vec<Span>,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        text: String,
    },
    Table {
        header: bool,
        rows: Vec<Vec<Cell>>,
    },
    Image {
        alt: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub code: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub spans: Vec<Span>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub colspan: u32,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub rowspan: u32,
}

fn one() -> u32 {
    1
}

impl Cell {
    pub fn new(spans: Vec<Span>) -> Self {
        Self { spans, colspan: 1, rowspan: 1 }
    }
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(vec![Span::plain(text)])
    }
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }
    fn same_style(&self, o: &Self) -> bool {
        self.bold == o.bold && self.italic == o.italic && self.code == o.code && self.link == o.link
    }
}

impl Block {
    pub fn new(page: Option<u32>, kind: BlockKind) -> Self {
        Self { page, kind }
    }
}

/// The text of a list of spans without styling.
pub fn plain_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// Collapses runs of whitespace, trims the ends and joins neighbours that look the same.
/// A line break requested by the source survives as a single `\n`.
pub fn normalize(spans: Vec<Span>) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    // Whitespace is held back until something follows it.
    let mut pending: Option<char> = None;
    for span in spans {
        let mut text = String::with_capacity(span.text.len());
        for c in span.text.chars() {
            if c == '\n' {
                pending = Some('\n');
            } else if c.is_whitespace() {
                pending = pending.or(Some(' '));
            } else if !c.is_control() && c != '\u{200b}' && c != '\u{feff}' && c != '\u{ad}' {
                if let Some(ws) = pending.take() {
                    if !text.is_empty() {
                        text.push(ws);
                    } else if let Some(prev) = out.last_mut() {
                        // Keep spaces outside styled text unless both sides share the style.
                        if prev.same_style(&span) || !(prev.bold || prev.italic || prev.code || prev.link.is_some()) {
                            prev.text.push(ws);
                        } else {
                            out.push(Span::plain(ws));
                        }
                    }
                }
                text.push(c);
            }
        }
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(prev) if prev.same_style(&span) => prev.text.push_str(&text),
            _ => out.push(Span { text, ..span }),
        }
    }
    out
}

/// Places cells on a rectangular grid, so merged cells push later cells to the right column.
/// Covered positions are `None`.
pub fn table_grid(rows: &[Vec<Cell>]) -> Vec<Vec<Option<&Cell>>> {
    const MAX_SPAN: u32 = 1000;
    let mut grid: Vec<Vec<Option<&Cell>>> = Vec::with_capacity(rows.len());
    // Rows still covered by a cell from above, per column.
    let mut covered: Vec<u32> = Vec::new();
    for row in rows {
        let mut line = Vec::with_capacity(row.len());
        let mut cells = row.iter();
        let mut col = 0;
        loop {
            if covered.get(col).is_some_and(|c| *c > 0) {
                covered[col] -= 1;
                line.push(None);
                col += 1;
                continue;
            }
            let Some(cell) = cells.next() else {
                if covered[col.min(covered.len())..].iter().any(|c| *c > 0) {
                    line.push(None);
                    col += 1;
                    continue;
                }
                break;
            };
            for i in 0..cell.colspan.clamp(1, MAX_SPAN) as usize {
                if covered.len() <= col {
                    covered.resize(col + 1, 0);
                }
                covered[col] = cell.rowspan.clamp(1, MAX_SPAN) - 1;
                line.push((i == 0).then_some(cell));
                col += 1;
            }
        }
        grid.push(line);
    }
    let width = grid.iter().map(Vec::len).max().unwrap_or(0);
    for line in &mut grid {
        line.resize(width, None);
    }
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_space_and_keeps_it_outside_styles() {
        let bold = Span { text: " bold ".into(), bold: true, ..Span::default() };
        let got = normalize(vec![Span::plain("  a  b"), bold, Span::plain(" c\n ")]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].text, "a b ");
        assert_eq!(got[1].text, "bold");
        assert_eq!(plain_text(&got), "a b bold c");
    }

    #[test]
    fn grid_places_cells_around_merged_ones() {
        let mut tall = Cell::text("tall");
        tall.rowspan = 2;
        let mut wide = Cell::text("wide");
        wide.colspan = 2;
        let rows = vec![vec![tall, wide], vec![Cell::text("x"), Cell::text("y")]];
        let grid = table_grid(&rows);
        assert_eq!(grid[0].len(), 3);
        assert!(grid[1][0].is_none());
        assert_eq!(grid[1][1].unwrap().spans[0].text, "x");
        assert_eq!(grid[1][2].unwrap().spans[0].text, "y");
    }
}
