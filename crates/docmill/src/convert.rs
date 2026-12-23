//! The `convert` command.

use crate::{ConvertArgs, Job, models};
use anyhow::{Context, Result, bail};
use docmill_core::Format;
use docmill_core::ocr::Ocr;
use rayon::prelude::*;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn run(args: ConvertArgs) -> Result<ExitCode> {
    let job = Job {
        name: None,
        from: args.from,
        output: args.to,
        chunk_size: args.chunk_size,
        keep_boilerplate: args.keep_boilerplate,
        password: args.password.clone(),
        ocr: args.ocr.ocr,
    };
    let ocr = if job.ocr { Some(models::load(args.ocr.folder.ocr_models.as_deref())?) } else { None };
    let single = args.inputs.len() == 1 && !args.inputs[0].is_dir();
    if single {
        return one(&args, &job, ocr);
    }
    let Some(dir) = &args.output else {
        bail!("several files need an output folder; add --output <folder>");
    };
    if dir.is_file() {
        bail!("{} is a file, but several inputs need a folder", dir.display());
    }
    let files = plan(&args.inputs, dir, args.to.extension())?;
    if files.is_empty() {
        bail!("no supported files found");
    }
    let start = std::time::Instant::now();
    let failed = AtomicUsize::new(0);
    // Each file uses one thread, so many files keep every core busy.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(args.jobs).build()?;
    pool.install(|| {
        files.par_iter().for_each(|(src, dst)| {
            let result = std::fs::read(src).map_err(anyhow::Error::from).and_then(|data| {
                let text = render(data, src, &job, 1, ocr.clone())?;
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(dst, text).with_context(|| format!("cannot write {}", dst.display()))
            });
            if let Err(e) = result {
                failed.fetch_add(1, Ordering::Relaxed);
                eprintln!("{}: {e:#}", src.display());
            }
        });
    });
    let failed = failed.into_inner();
    eprintln!("Converted {} of {} files in {:.2?}.", files.len() - failed, files.len(), start.elapsed());
    Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn one(args: &ConvertArgs, job: &Job, ocr: Option<Arc<Ocr>>) -> Result<ExitCode> {
    let src = &args.inputs[0];
    let data = if src.as_os_str() == "-" {
        let mut buf = Vec::new();
        std::io::stdin().lock().read_to_end(&mut buf)?;
        buf
    } else {
        std::fs::read(src).with_context(|| format!("cannot read {}", src.display()))?
    };
    let text = render(data, src, job, args.jobs, ocr)?;
    match &args.output {
        Some(out) => {
            let out = if out.is_dir() { out.join(src.file_stem().unwrap_or_default()).with_extension(args.to.extension()) } else { out.clone() };
            std::fs::write(&out, text).with_context(|| format!("cannot write {}", out.display()))?;
        }
        None => match std::io::stdout().lock().write_all(text.as_bytes()) {
            // Closing the pipe early, as `head` does, is fine.
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => return Err(e.into()),
            _ => {}
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn render(data: Vec<u8>, src: &Path, job: &Job, threads: usize, ocr: Option<Arc<Ocr>>) -> Result<String> {
    let doc = docmill_core::parse(data, src.to_str(), &job.options(threads, ocr))?;
    for w in &doc.warnings {
        eprintln!("{}: warning: {w}", src.display());
    }
    Ok(job.output.render(&doc, job.chunk_size))
}

/// Pairs every input with an output path, keeping the folder structure.
fn plan(inputs: &[PathBuf], dir: &Path, ext: &str) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    for input in inputs {
        if input.is_dir() {
            for entry in walkdir::WalkDir::new(input).sort_by_file_name() {
                let entry = entry?;
                let known = entry.path().extension().and_then(|e| e.to_str()).and_then(Format::from_extension).is_some();
                if entry.file_type().is_file() && known && !entry.path().starts_with(dir) {
                    let rel = entry.path().strip_prefix(input).unwrap_or(entry.path()).to_path_buf();
                    found.push((entry.into_path(), rel));
                }
            }
        } else if input.exists() {
            found.push((input.clone(), input.file_name().map(PathBuf::from).unwrap_or_default()));
        } else {
            bail!("{} does not exist", input.display());
        }
    }
    let mut used = HashSet::new();
    Ok(found
        .into_iter()
        .map(|(src, rel)| {
            // report.pdf and report.docx must not overwrite each other.
            let full = rel.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let mut dst = rel.with_extension(ext);
            let mut n = 1;
            while !used.insert(dst.to_string_lossy().to_lowercase()) {
                let suffix = if n == 1 { String::new() } else { format!("-{n}") };
                dst = rel.with_file_name(format!("{full}{suffix}.{ext}"));
                n += 1;
            }
            (src, dir.join(dst))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_names_never_collide() {
        let dir = std::env::temp_dir().join(format!("docmill-plan-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).unwrap();
            for f in ["r.pdf", "r.docx", "skip.xyz"] {
                std::fs::write(d.join(f), "x").unwrap();
            }
        }
        let files = plan(&[a, b], Path::new("out"), "md").unwrap();
        let names: HashSet<_> = files.iter().map(|f| f.1.clone()).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((files.len(), names.len()), (4, 4));
    }
}
