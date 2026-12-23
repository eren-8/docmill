//! Turns documents into clean, structured text.
//!
//! ```
//! let html = b"<h1>Hello</h1><p>A <b>small</b> page.</p>".to_vec();
//! let doc = docmill_core::parse(html, Some("page.html"), &Default::default()).unwrap();
//! assert_eq!(docmill_core::render::markdown(&doc), "# Hello\n\nA **small** page.\n");
//! ```
#![forbid(unsafe_code)]

mod archive;
pub mod chunk;
mod detect;
mod epub;
mod html;
pub mod model;
#[cfg(feature = "ocr")]
pub mod ocr;
mod office;
mod pdf;
pub mod render;
mod text;
mod xml;

pub use detect::Format;
pub use model::Document;

/// Deeply nested input needs more stack than a default thread has.
const STACK_BYTES: usize = 64 << 20;

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Skips detection when the format is already known.
    pub format: Option<Format>,
    /// Password for encrypted PDFs.
    pub password: Option<String>,
    /// Keeps repeated page headers and footers, web navigation and tables of contents.
    pub keep_boilerplate: bool,
    /// Threads for one large PDF. 0 uses every core.
    pub threads: usize,
    /// Reads pages that have no text, such as scans.
    #[cfg(feature = "ocr")]
    pub ocr: Option<std::sync::Arc<ocr::Ocr>>,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum Error {
    #[error("unsupported file: {0}")]
    Unsupported(String),
    #[error("the file is password protected; give the right password to open it")]
    Password,
    #[error("the file is damaged or not valid: {0}")]
    Corrupt(String),
    #[error("the file is too large to process safely: {0}")]
    TooLarge(String),
    #[error("text recognition is not ready: {0}")]
    Ocr(String),
    #[error("internal error while reading the file: {0}")]
    Internal(String),
}

/// Parses a document. `name` is only used to help recognise plain-text formats such as CSV.
///
/// A bug triggered by a damaged file is reported as [`Error::Internal`] instead of a panic.
pub fn parse(data: Vec<u8>, name: Option<&str>, options: &Options) -> Result<Document, Error> {
    let format = match options.format {
        Some(f) => f,
        None => detect::detect(&data, name)?,
    };
    let result = std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("docmill-parse".into())
            .stack_size(STACK_BYTES)
            .spawn_scoped(s, || parse_as(format, data, options))
            .map_err(|e| Error::Internal(e.to_string()))?
            .join()
            .unwrap_or_else(|panic| {
                let msg = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()));
                Err(Error::Internal(msg.unwrap_or_else(|| "unknown".into())))
            })
    });
    let mut doc = result?;
    doc.metadata.format = format.name().to_string();
    let clean = |s: Option<String>| s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    doc.metadata.title = clean(doc.metadata.title.take());
    doc.metadata.author = clean(doc.metadata.author.take());
    Ok(doc)
}

fn parse_as(format: Format, data: Vec<u8>, options: &Options) -> Result<Document, Error> {
    match format {
        Format::Pdf => pdf::parse(data, options),
        Format::Html => Ok(html::parse(&text::decode_html(&data), options.keep_boilerplate)),
        Format::Docx => office::docx::parse(data, options),
        Format::Pptx => office::pptx::parse(data),
        Format::Xlsx | Format::Xls | Format::Ods => office::sheet::parse(data, format),
        Format::Epub => epub::parse(data, options),
        Format::Csv => text::parse_csv(&data),
        Format::Text => Ok(text::parse_text(&data)),
    }
}
