//! Spreadsheets. Every sheet becomes a heading and a table.

use crate::model::*;
use crate::{Error, Format};
use calamine::{Data, DataRef, Reader, Xlsx};
use std::collections::BTreeMap;
use std::io::Cursor;

const MAX_CELLS: usize = 2_000_000;

pub fn parse(data: Vec<u8>, format: Format) -> Result<Document, Error> {
    let bad = |e: &dyn std::fmt::Display| Error::Corrupt(e.to_string());
    let mut doc = Document::default();
    let mut budget = MAX_CELLS;
    if format == Format::Xlsx {
        // Check the unpacked size first; the spreadsheet library has no limit of its own.
        let mut zip = crate::archive::Archive::open(&data)?;
        doc.metadata = super::metadata(&mut zip);
        zip.check_sizes()?;
        drop(zip);
        let mut book: Xlsx<_> = Xlsx::new(Cursor::new(data)).map_err(|e| bad(&e))?;
        let names = book.sheet_names();
        doc.metadata.pages = Some(names.len() as u32);
        for (i, name) in names.iter().enumerate() {
            // Reading cell by cell avoids allocating the empty space of sparse sheets.
            let mut cells = Cells::default();
            let Ok(mut reader) = book.worksheet_cells_reader(name) else {
                doc.warnings.push(format!("Sheet \"{name}\" was skipped because it has no cells to read."));
                continue;
            };
            loop {
                match reader.next_cell() {
                    Ok(Some(c)) => {
                        let (row, col) = c.get_position();
                        let value = match c.get_value() {
                            DataRef::SharedString(s) => s.to_string(),
                            other => show(&Data::from(other.clone())),
                        };
                        if !cells.add(row, col, value, &mut budget) {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        doc.warnings.push(format!("Sheet \"{name}\" was only partly read: {e}"));
                        break;
                    }
                }
            }
            cells.finish(name, i as u32 + 1, names.len(), &mut doc);
        }
    } else {
        let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(data)).map_err(|e| bad(&e))?;
        let names = book.sheet_names();
        doc.metadata.pages = Some(names.len() as u32);
        for (i, name) in names.iter().enumerate() {
            let range = match book.worksheet_range(name) {
                Ok(r) => r,
                Err(e) => {
                    doc.warnings.push(format!("Sheet \"{name}\" was skipped: {e}"));
                    continue;
                }
            };
            let mut cells = Cells::default();
            for (row, col, v) in range.used_cells() {
                if !cells.add(row as u32, col as u32, show(v), &mut budget) {
                    break;
                }
            }
            cells.finish(name, i as u32 + 1, names.len(), &mut doc);
        }
    }
    if budget == 0 {
        doc.warnings.push(format!("Only the first {MAX_CELLS} cells were read."));
    }
    Ok(doc)
}

fn show(v: &Data) -> String {
    match v {
        Data::Empty => String::new(),
        // Hide noise from binary arithmetic, such as 0.30000000000000004.
        Data::Float(f) => {
            let rounded: f64 = format!("{f:.12e}").parse().unwrap_or(*f);
            rounded.to_string()
        }
        Data::DateTime(d) if d.is_datetime() => {
            let (y, mo, da, h, mi, s, _) = d.to_ymd_hms_milli();
            if (h, mi, s) == (0, 0, 0) { format!("{y:04}-{mo:02}-{da:02}") } else { format!("{y:04}-{mo:02}-{da:02} {h:02}:{mi:02}:{s:02}") }
        }
        other => other.to_string(),
    }
}

#[derive(Default)]
struct Cells {
    rows: BTreeMap<u32, BTreeMap<u32, String>>,
}

impl Cells {
    /// Returns false once the cell budget is used up.
    fn add(&mut self, row: u32, col: u32, value: String, budget: &mut usize) -> bool {
        if value.trim().is_empty() {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        self.rows.entry(row).or_default().insert(col, value);
        true
    }

    fn finish(self, name: &str, page: u32, sheets: usize, doc: &mut Document) {
        if self.rows.is_empty() {
            return;
        }
        if sheets > 1 {
            doc.blocks.push(Block::new(Some(page), BlockKind::Heading { level: 2, spans: vec![Span::plain(name)] }));
        }
        // Columns that are empty everywhere are dropped.
        let mut cols: Vec<u32> = self.rows.values().flat_map(|r| r.keys().copied()).collect();
        cols.sort_unstable();
        cols.dedup();
        // An empty row separates two tables on the same sheet.
        let mut table: Vec<Vec<Cell>> = Vec::new();
        let mut last = None;
        let flush = |table: &mut Vec<Vec<Cell>>, doc: &mut Document| {
            if table.is_empty() {
                return;
            }
            let rows = std::mem::take(table);
            let filled = |r: &Vec<Cell>| r.iter().filter(|c| !c.spans.is_empty()).count();
            // A block with one value per row is a title or a note.
            if rows.iter().all(|r| filled(r) <= 1) {
                for cell in rows.into_iter().flatten().filter(|c| !c.spans.is_empty()) {
                    doc.blocks.push(Block::new(Some(page), BlockKind::Paragraph { spans: cell.spans }));
                }
            } else {
                doc.blocks.push(Block::new(Some(page), BlockKind::Table { header: true, rows: trim_columns(rows) }));
            }
        };
        for (n, mut row) in self.rows {
            if last.is_some_and(|l| n > l + 1) {
                flush(&mut table, doc);
            }
            last = Some(n);
            table.push(cols.iter().map(|c| Cell::new(normalize(vec![Span::plain(row.remove(c).unwrap_or_default())]))).collect());
        }
        flush(&mut table, doc);
    }
}

fn trim_columns(rows: Vec<Vec<Cell>>) -> Vec<Vec<Cell>> {
    let width = rows.first().map_or(0, Vec::len);
    let used: Vec<bool> = (0..width).map(|c| rows.iter().any(|r| !r[c].spans.is_empty())).collect();
    rows.into_iter().map(|r| r.into_iter().zip(&used).filter(|(_, u)| **u).map(|(c, _)| c).collect()).collect()
}
