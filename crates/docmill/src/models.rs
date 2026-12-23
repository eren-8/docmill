//! The text recognition models: where they are, and how to get them.

use anyhow::{Context, Result, bail};
use docmill_core::ocr::{DETECT_FILE, ENGLISH_LETTERS, LETTERS_FILE, Ocr, READ_FILE};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// Name, address and SHA-256 of each file. The addresses name an exact version.
const FILES: [(&str, &str, &str); 2] = [
    (
        DETECT_FILE,
        "https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.onnx",
        "a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d",
    ),
    (
        READ_FILE,
        "https://huggingface.co/PaddlePaddle/en_PP-OCRv5_mobile_rec_onnx/resolve/3fafbc3b5dcf93dd72add9f48368be8a3a2cd33b/inference.onnx",
        "b5f833dfc5d0eb71da397b4efa06ebeee9b431b690a47d6af40d77d8eabc557f",
    ),
];

pub fn folder(given: Option<&Path>) -> Result<PathBuf> {
    match given {
        Some(dir) => Ok(dir.to_path_buf()),
        None => Ok(std::env::home_dir().context("no home folder found; use --ocr-models")?.join(".docmill").join("models")),
    }
}

pub fn load(given: Option<&Path>) -> Result<Arc<Ocr>> {
    let dir = folder(given)?;
    if !dir.join(READ_FILE).exists() {
        bail!("the text recognition models are not in {}; run `docmill ocr-setup` once to download them (13 MB)", dir.display());
    }
    Ok(Arc::new(Ocr::load(&dir)?))
}

/// Downloads the models with the system's `curl`, and checks that they are the expected files.
pub fn setup(given: Option<&Path>) -> Result<()> {
    let dir = folder(given)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let is_right = |path: &Path, want: &str| std::fs::read(path).is_ok_and(|d| hex(&Sha256::digest(d)) == want);
    for (name, url, hash) in FILES {
        let path = dir.join(name);
        if is_right(&path, hash) {
            println!("{name} is already there.");
            continue;
        }
        if path.exists() {
            bail!("{} is a different model; move it away first, or use --ocr-models with another folder", path.display());
        }
        println!("Downloading {url}");
        let part = dir.join(format!("{name}.part"));
        let done = Command::new("curl")
            .args(["--fail", "--location", "--silent", "--show-error", "--proto", "=https", "--output"])
            .arg(&part)
            .arg(url)
            .status();
        if !done.context("cannot run curl")?.success() {
            let _ = std::fs::remove_file(&part);
            bail!("the download failed; you can save {url} as {} yourself", path.display());
        }
        if !is_right(&part, hash) {
            let _ = std::fs::remove_file(&part);
            bail!("the downloaded {name} is not the expected file");
        }
        std::fs::rename(&part, &path)?;
    }
    std::fs::write(dir.join(LETTERS_FILE), ENGLISH_LETTERS)?;
    Ocr::load(&dir)?;
    println!("Ready. Use `docmill convert --ocr` or `docmill serve --ocr`. The models are in {}.", dir.display());
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
