//! Works out what a file is from its contents, falling back to its name for text formats.

use crate::Error;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    Xls,
    Ods,
    Epub,
    Html,
    Csv,
    Text,
}

impl Format {
    pub const ALL: [Format; 10] =
        [Self::Pdf, Self::Docx, Self::Pptx, Self::Xlsx, Self::Xls, Self::Ods, Self::Epub, Self::Html, Self::Csv, Self::Text];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
            Self::Xls => "xls",
            Self::Ods => "ods",
            Self::Epub => "epub",
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Text => "text",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "pdf" => Self::Pdf,
            "docx" | "docm" | "dotx" => Self::Docx,
            "pptx" | "pptm" | "ppsx" | "potx" => Self::Pptx,
            "xlsx" | "xlsm" | "xltx" => Self::Xlsx,
            "xls" => Self::Xls,
            "ods" => Self::Ods,
            "epub" => Self::Epub,
            "html" | "htm" | "xhtml" => Self::Html,
            "csv" | "tsv" => Self::Csv,
            "txt" | "text" => Self::Text,
            _ => return None,
        })
    }
}

pub fn detect(data: &[u8], name: Option<&str>) -> Result<Format, Error> {
    let ext = name.and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    let by_ext = ext.as_deref().and_then(Format::from_extension);
    let head = &data[..data.len().min(1024)];
    if data.is_empty() {
        return Err(Error::Corrupt("the file is empty".into()));
    }
    if head.windows(5).any(|w| w == b"%PDF-") {
        return Ok(Format::Pdf);
    }
    if head.starts_with(b"PK") {
        return zip_format(data);
    }
    if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        // Old Office files and password-protected new ones share this container.
        let has = |s: &str| {
            let wide: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
            data.windows(wide.len()).any(|w| w == wide)
        };
        if has("EncryptedPackage") {
            return Err(Error::Unsupported("password-protected Office files".into()));
        }
        if has("Workbook") || has("Book") {
            return Ok(Format::Xls);
        }
        return Err(Error::Unsupported("old .doc and .ppt files; save them as .docx or .pptx first".into()));
    }
    if head.starts_with(b"{\\rtf") {
        return Err(Error::Unsupported("RTF; save it as .docx first".into()));
    }
    let utf16 = head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]);
    if head.contains(&0) && !utf16 {
        return Err(Error::Unsupported("this binary format is not recognised".into()));
    }
    if let Some(f @ (Format::Html | Format::Csv | Format::Text)) = by_ext {
        return Ok(f);
    }
    let start = String::from_utf8_lossy(head).trim_start_matches(['\u{feff}', ' ', '\n', '\r', '\t']).to_ascii_lowercase();
    if ["<!doctype html", "<html", "<head", "<body"].iter().any(|t| start.contains(t)) {
        return Ok(Format::Html);
    }
    Ok(Format::Text)
}

fn zip_format(data: &[u8]) -> Result<Format, Error> {
    let mut zip = crate::archive::Archive::open(data)?;
    if let Ok(kind) = zip.read_text("mimetype") {
        if kind.contains("epub") {
            return Ok(Format::Epub);
        }
        if kind.contains("spreadsheet") {
            return Ok(Format::Ods);
        }
    }
    // The main part can have any name, so follow the package's own relationship file.
    let rels = zip.read_text("_rels/.rels").unwrap_or_default();
    let has = |dir: &str| rels.contains(&format!("\"{dir}/")) || rels.contains(&format!("\"/{dir}/"));
    if has("word") {
        return Ok(Format::Docx);
    }
    if has("ppt") {
        return Ok(Format::Pptx);
    }
    if has("xl") {
        return Ok(Format::Xlsx);
    }
    Err(Error::Unsupported("a zip archive that is not a known document type".into()))
}
