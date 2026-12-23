//! Plain text, CSV and character encodings.

use crate::Error;
use crate::model::*;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use std::borrow::Cow;

const MAX_CELLS: usize = 5_000_000;

/// Decodes text by byte-order mark, then UTF-8, then the usual Windows encoding.
pub fn decode(data: &[u8]) -> String {
    if let Some((enc, skip)) = Encoding::for_bom(data) {
        return enc.decode_without_bom_handling(&data[skip..]).0.into_owned();
    }
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(data).0.into_owned(),
    }
}

/// Like [`decode`], but honours a `<meta charset>` declaration.
pub fn decode_html(data: &[u8]) -> String {
    let head = String::from_utf8_lossy(&data[..data.len().min(2048)]).to_ascii_lowercase();
    let declared = head.split_once("charset=").and_then(|(_, rest)| {
        let label: String =
            rest.trim_start_matches(['"', '\'', ' ']).chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        Encoding::for_label(label.as_bytes())
    });
    match declared {
        Some(enc) if enc != UTF_8 && enc.is_ascii_compatible() && Encoding::for_bom(data).is_none() => {
            enc.decode_without_bom_handling(data).0.into_owned()
        }
        _ => decode(data),
    }
}

pub fn parse_text(data: &[u8]) -> Document {
    let text = decode(data).replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    let mut para = String::new();
    for line in text.lines().chain([""]) {
        if !line.trim().is_empty() {
            para.push_str(line);
            para.push('\n');
        } else if !para.is_empty() {
            let spans = normalize(vec![Span::plain(std::mem::take(&mut para))]);
            blocks.push(Block::new(None, BlockKind::Paragraph { spans }));
        }
    }
    Document { blocks, ..Document::default() }
}

pub fn parse_csv(data: &[u8]) -> Result<Document, Error> {
    let text = decode(data);
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(delimiter(&text)).from_reader(text.as_bytes());
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut warnings = Vec::new();
    let mut cells = 0;
    for record in reader.records() {
        let record = record.map_err(|e| Error::Corrupt(e.to_string()))?;
        cells += record.len();
        if cells > MAX_CELLS {
            warnings.push(format!("Only the first {} rows were read.", rows.len()));
            break;
        }
        if record.iter().any(|f| !f.trim().is_empty()) {
            rows.push(record.iter().map(|f| Cell::new(normalize(vec![Span::plain(f)]))).collect());
        }
    }
    let blocks = if rows.is_empty() { vec![] } else { vec![Block::new(None, BlockKind::Table { header: true, rows })] };
    Ok(Document { blocks, warnings, ..Document::default() })
}

/// Picks the separator that splits the first lines most consistently.
fn delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(10).collect();
    let score = |d: char| {
        let counts: Vec<usize> = lines.iter().map(|l| l.matches(d).count()).collect();
        let first = counts.first().copied().unwrap_or(0);
        let same = counts.iter().filter(|c| **c == first && first > 0).count();
        (same, first)
    };
    [',', '\t', ';', '|'].into_iter().rev().max_by_key(|d| score(*d)).map_or(b',', |d| d as u8)
}

/// Writes simple superscripts and subscripts with Unicode, so `10²` does not become `102`.
pub fn shift_script<'a>(text: &'a str, up: bool) -> Cow<'a, str> {
    const PLAIN: &str = "0123456789+-=()n";
    const SUP: &str = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿ";
    const SUB: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₙ";
    let table = if up { SUP } else { SUB };
    let mapped: Option<String> = text.trim().chars().map(|c| PLAIN.chars().position(|p| p == c).and_then(|i| table.chars().nth(i))).collect();
    match mapped {
        Some(m) if !m.is_empty() => Cow::Owned(m),
        _ => Cow::Borrowed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_delimiter_and_decodes_windows_text() {
        assert_eq!(delimiter("a;b,c;d\n1;2;3\n"), b';');
        assert_eq!(delimiter("a,b\n1,2\n"), b',');
        assert_eq!(delimiter("a\tb\n1\t2\n"), b'\t');
        assert_eq!(decode(b"caf\xe9"), "café");
        assert_eq!(decode_html(b"<meta charset=\"shift_jis\">\x93\xfa"), "<meta charset=\"shift_jis\">日");
    }

    #[test]
    fn scripts() {
        assert_eq!(shift_script("2", true), "²");
        assert_eq!(shift_script("th", true), "th");
    }
}
