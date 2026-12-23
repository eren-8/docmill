//! PDF files. The steps are: read glyphs, rebuild lines, find tables and columns,
//! then compare all pages to recognise headings, repeated headers and paragraphs.

mod assemble;
pub(crate) mod extract;
mod layout;
mod table;

use crate::model::Metadata;
use crate::{Document, Error, Options};
use hayro_interpret::InterpreterCache;
use hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use rayon::prelude::*;

pub fn parse(data: Vec<u8>, options: &Options) -> Result<Document, Error> {
    let pdf = Pdf::new_with_password(data, options.password.as_deref().unwrap_or("")).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => Error::Password,
        LoadPdfError::Decryption(_) => Error::Unsupported("this kind of PDF encryption".into()),
        LoadPdfError::Invalid => Error::Corrupt("no readable PDF structure was found".into()),
    })?;
    let count = pdf.pages().len();
    let read = |range: std::ops::Range<usize>| -> Vec<layout::Page> {
        // Fonts are shared between the pages of one batch.
        let cache = InterpreterCache::new();
        range.map(|i| layout::analyse(extract::page(&pdf, i, &cache), i as u32 + 1)).collect()
    };
    let threads = if options.threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { options.threads };
    #[allow(unused_mut)]
    let mut pages: Vec<layout::Page> = if threads > 1 && count > 8 {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.min(count / 4))
            .stack_size(16 << 20)
            .build()
            .map_err(|e| Error::Internal(e.to_string()))?;
        let batch = (count / (threads * 3)).clamp(4, 64);
        let ranges: Vec<_> = (0..count).step_by(batch).map(|s| s..(s + batch).min(count)).collect();
        pool.install(|| ranges.into_par_iter().flat_map_iter(read).collect())
    } else {
        read(0..count)
    };

    #[cfg(feature = "ocr")]
    if let Some(ocr) = &options.ocr {
        recognise(&pdf, ocr, threads, &mut pages);
    }

    let mut doc = assemble::document(pages, options.keep_boilerplate);
    let info = pdf.metadata();
    doc.metadata = Metadata {
        title: info.title.as_deref().map(pdf_string),
        author: info.author.as_deref().map(pdf_string),
        pages: Some(count as u32),
        ..Metadata::default()
    };
    Ok(doc)
}

/// Reads the pages that have no usable text of their own.
#[cfg(feature = "ocr")]
fn recognise(pdf: &Pdf, ocr: &crate::ocr::Ocr, threads: usize, pages: &mut [layout::Page]) {
    use std::sync::Mutex;
    let todo: Vec<&mut layout::Page> = pages.iter_mut().filter(|p| p.scanned || p.hides_text()).collect();
    if todo.is_empty() {
        return;
    }
    // Finding lines does not speed up much beyond a few threads, so several pages go side by side.
    let side_by_side = (threads / 4).clamp(1, todo.len());
    let todo = Mutex::new(todo.into_iter());
    let next = || todo.lock().unwrap_or_else(|e| e.into_inner()).next();
    let work = || {
        let own = crate::ocr::Threads::new(threads / side_by_side);
        while let Some(page) = next() {
            let number = page.number;
            let read = || {
                let (image, scale) = picture(pdf, number as usize - 1)?;
                Some(layout::analyse(ocr.page(image, scale, &own).ok()?, number))
            };
            // A page that cannot be read keeps its warning, and the others their text.
            if let Ok(Some(done)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
                *page = done;
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..side_by_side {
            let _ = std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, work);
        }
    });
}

/// Draws a page. Also returns the pixels per point.
#[cfg(feature = "ocr")]
fn picture(pdf: &Pdf, index: usize) -> Option<(crate::ocr::Image, f32)> {
    /// About 200 dots per inch for A4 paper.
    const LONG_SIDE: f32 = 2340.0;
    let page = &pdf.pages()[index];
    let (w, h) = page.render_dimensions();
    let scale = LONG_SIDE / w.max(h).max(1.0);
    if w.min(h) * scale < 32.0 {
        return None;
    }
    let settings = hayro::PixmapSettings { x_scale: scale, y_scale: scale, bg_color: hayro::vello_cpu::color::palette::css::WHITE };
    let map = hayro::render(page, &hayro::RenderCache::new(), &Default::default(), &Default::default(), &settings);
    let rgb = map.data_as_u8_slice().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    Some((crate::ocr::Image { width: map.width() as usize, height: map.height() as usize, rgb }, scale))
}

/// PDF strings are UTF-16 or UTF-8 with a marker, or else close to Windows-1252.
fn pdf_string(b: &[u8]) -> String {
    match b {
        [0xFE, 0xFF, rest @ ..] => encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0.into_owned(),
        [0xFF, 0xFE, rest @ ..] => encoding_rs::UTF_16LE.decode_without_bom_handling(rest).0.into_owned(),
        _ => crate::text::decode(b),
    }
}
