//! Zip reading with limits, so a small file cannot expand to fill the memory.

use crate::Error;
use std::io::{Cursor, Read};

const MAX_ENTRY: u64 = 256 << 20;
const MAX_TOTAL: u64 = 512 << 20;

pub struct Archive<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    budget: u64,
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, Error> {
        let zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| Error::Corrupt(e.to_string()))?;
        Ok(Self { zip, budget: MAX_TOTAL })
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>, Error> {
        let name = name.trim_start_matches('/');
        let file = self.zip.by_name(name).map_err(|_| Error::Corrupt(format!("{name} is missing")))?;
        let limit = MAX_ENTRY.min(self.budget);
        let mut out = Vec::new();
        file.take(limit + 1).read_to_end(&mut out).map_err(|e| Error::Corrupt(format!("{name}: {e}")))?;
        if out.len() as u64 > limit {
            return Err(Error::TooLarge(format!("{name} expands to more than {} MB", limit >> 20)));
        }
        self.budget -= out.len() as u64;
        Ok(out)
    }

    /// Unpacks everything once, without keeping it, to prove that it fits the limits.
    pub fn check_sizes(&mut self) -> Result<(), Error> {
        for i in 0..self.zip.len() {
            let Ok(file) = self.zip.by_index(i) else { continue };
            // A damaged entry is reported later by whoever needs it.
            let n = std::io::copy(&mut file.take(self.budget + 1), &mut std::io::sink()).unwrap_or(0);
            if n > self.budget {
                return Err(Error::TooLarge(format!("the contents expand to more than {} MB", MAX_TOTAL >> 20)));
            }
            self.budget -= n;
        }
        Ok(())
    }

    pub fn read_text(&mut self, name: &str) -> Result<String, Error> {
        Ok(crate::text::decode(&self.read(name)?))
    }

    /// Reads and parses an XML part.
    pub fn xml(&mut self, name: &str) -> Result<crate::xml::El, Error> {
        crate::xml::parse(&self.read_text(name)?).map_err(|e| Error::Corrupt(format!("{name}: {e}")))
    }
}

/// Resolves a link target relative to the part that contains it.
pub fn resolve(base: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base.split('/').collect();
    parts.pop();
    for p in target.split('/') {
        match p {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            p => parts.push(p),
        }
    }
    parts.join("/")
}
