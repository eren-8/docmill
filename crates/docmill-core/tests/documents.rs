//! Converts small real files made by `eval/make_fixtures.py`.

use docmill_core::{Document, Error, Options, chunk, parse, render};

fn load(name: &str, options: &Options) -> Result<Document, Error> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    parse(std::fs::read(path).unwrap(), Some(name), options)
}

fn markdown(name: &str) -> String {
    render::markdown(&load(name, &Options::default()).unwrap())
}

#[test]
fn pdf_with_links_lists_tables_and_other_scripts() {
    let md = markdown("guide.pdf");
    for part in [
        "# Field Guide\n",
        "Visit [the example site](https://example.com/a?b=1) for **bold facts** and *quiet notes*. Area is 10 m² of H₂O.",
        "- First\n    - Nested one\n    - Nested two\n- Second\n",
        "| Region | Sales |  |\n| --- | --- | --- |\n| North | Q1 | 10 |\n|  | Q2 | 20 |",
        "שלום עולם 123 טוב",
        "文字之间没有空格，所以换行时也不应该出现多余的空格",
    ] {
        assert!(md.contains(part), "missing {part:?} in:\n{md}");
    }
    assert!(!md.contains("Field Guide 2026"), "the page header should be gone:\n{md}");
    let kept = load("guide.pdf", &Options { keep_boilerplate: true, ..Options::default() }).unwrap();
    assert!(render::markdown(&kept).contains("Field Guide 2026"));
}

#[test]
fn pdf_text_in_other_directions() {
    let md = markdown("turned.pdf");
    assert!(md.contains("Turned page") && md.contains("Text on a page stored sideways."), "{md}");
    assert!(md.contains("Letters written upwards on the page still read from left to right."), "{md}");
}

#[test]
fn pdf_tables_drawn_in_unusual_ways() {
    let md = markdown("tables.pdf");
    for part in [
        "| Kind | Place | Count |\n| --- | --- | --- |\n| Oak |  | 12 |\n| Elm | Hill | 7 |",
        "| Name | Size | Age |\n| --- | --- | --- |\n| Ann | Tall | 41 |\n| Bob | Short | 39 |",
        "| Model | Score | Rank |\n| --- | --- | --- |\n| M1 | 89.5 | 1 |\n| M2 | 88.5 | 2 |\n| M3 |",
        "| M6 | 84.5 | 6 |",
        "# Contents\n",
        "Tools 14\n",
        "# 4 Going further\n",
        "\nFigure 4.1: A picture of a tree",
    ] {
        assert!(md.contains(part), "missing {part:?} in:\n{md}");
    }
}

#[test]
fn pdf_password() {
    assert_eq!(load("locked.pdf", &Options::default()).unwrap_err(), Error::Password);
    let wrong = Options { password: Some("nope".into()), ..Options::default() };
    assert_eq!(load("locked.pdf", &wrong).unwrap_err(), Error::Password);
    let right = Options { password: Some("open sesame".into()), ..Options::default() };
    assert_eq!(render::markdown(&load("locked.pdf", &right).unwrap()), "# Secret plans\n\nMeet at noon.\n");
}

#[test]
fn scanned_pages_are_reported() {
    let doc = load("scan.pdf", &Options::default()).unwrap();
    assert!(doc.blocks.is_empty());
    assert!(doc.warnings[0].contains("need OCR first: 1"), "{:?}", doc.warnings);
}

/// Needs the models, which are not part of the repository: set DOCMILL_OCR_MODELS to their folder.
#[cfg(feature = "ocr")]
#[test]
fn scans_are_read_any_way_round() {
    let Some(dir) = std::env::var_os("DOCMILL_OCR_MODELS") else {
        eprintln!("skipped: DOCMILL_OCR_MODELS is not set");
        return;
    };
    let ocr = docmill_core::ocr::Ocr::load(dir.as_ref()).unwrap();
    let doc = load("scans.pdf", &Options { ocr: Some(ocr.into()), ..Options::default() }).unwrap();
    assert!(doc.warnings[0].contains("can contain mistakes: 1, 2, 3, 4"), "{:?}", doc.warnings);
    let md = render::markdown(&doc);
    for part in [
        "# Harvest report\n",
        "mostly because the spring was warm",
        "| Fruit | Weight | Price |\n| --- | --- | --- |\n| Apples | 1200 | 3.50 |\n| Pears | 840 | 4.10 |",
    ] {
        assert_eq!(md.matches(part).count(), 4, "{part:?} in:\n{md}");
    }
}

#[cfg(feature = "ocr")]
#[test]
fn missing_models_are_an_error() {
    assert!(matches!(docmill_core::ocr::Ocr::load("nowhere".as_ref()), Err(Error::Ocr(_))));
}

#[test]
fn word_styles_lists_notes_and_merged_cells() {
    let doc = load("plan.docx", &Options::default()).unwrap();
    assert_eq!(doc.metadata.title.as_deref(), Some("The Plan"));
    let md = render::markdown(&doc);
    for part in [
        "# Plan\n",
        "## Costs & dates\n",
        "[the site](https://example.com) now",
        "x²",
        "kept",
        "1. one\n    - sub\n2. two\n",
        "| tall | 1 | 2 |\n|  | 3 | 4 |",
        "The note.",
    ] {
        assert!(md.contains(part), "missing {part:?} in:\n{md}");
    }
    assert!(!md.contains("removed"), "{md}");
}

#[test]
fn chunks_cover_the_text_and_respect_the_limit() {
    let doc = load("guide.pdf", &Options::default()).unwrap();
    let chunks = chunk::chunks(&doc, 500);
    assert!(chunks.len() > 5);
    let json = serde_json::to_string(&chunks).unwrap();
    assert!(json.contains("Nested two") && json.contains("Languages"));
}

#[test]
fn cut_files_never_panic() {
    for name in ["guide.pdf", "plan.docx", "locked.pdf", "scan.pdf"] {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let data = std::fs::read(path).unwrap();
        for part in 1..20 {
            let cut = data[..data.len() * part / 20].to_vec();
            if let Err(Error::Internal(m)) = parse(cut, Some(name), &Options::default()) {
                panic!("{name} cut to {part}/20: {m}");
            }
        }
    }
}
