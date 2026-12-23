pub mod docx;
pub mod pptx;
pub mod sheet;

use crate::archive::{Archive, resolve};
use crate::model::Metadata;
use std::collections::HashMap;

/// Relationship id to (type, target). Targets inside the package are full paths.
pub(crate) type Rels = HashMap<String, (String, String)>;

pub(crate) fn rels(zip: &mut Archive, part: &str) -> Rels {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let Ok(root) = zip.xml(&path) else {
        return Rels::new();
    };
    root.named("Relationship")
        .filter_map(|r| {
            let target = r.attr("Target")?;
            let external = r.attr("TargetMode") == Some("External");
            let target = if external { target.to_string() } else { resolve(part, target) };
            let kind = r.attr("Type")?.rsplit('/').next()?.to_string();
            Some((r.attr("Id")?.to_string(), (kind, target)))
        })
        .collect()
}

/// The path of the first part with this relationship type.
pub(crate) fn by_type(rels: &Rels, kind: &str) -> Option<String> {
    rels.values().find(|r| r.0 == kind).map(|r| r.1.clone())
}

pub(crate) fn metadata(zip: &mut Archive) -> Metadata {
    let mut m = Metadata::default();
    if let Ok(core) = zip.xml("docProps/core.xml") {
        m.title = core.child("title").map(|t| t.text());
        m.author = core.child("creator").map(|t| t.text());
    }
    m
}
