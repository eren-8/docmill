use clap::{Args, Parser, Subcommand, ValueEnum};
use docmill_core::ocr::Ocr;
use docmill_core::{Document, Format, Options, chunk, render};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

mod cache;
mod convert;
mod models;
mod server;
mod worker;

#[derive(Parser)]
#[command(version, about = "Turns documents into clean Markdown, text, HTML, JSON or search-ready chunks.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Convert files or whole folders.
    Convert(ConvertArgs),
    /// Run the HTTP server and web page.
    Serve(ServeArgs),
    /// Download the models for `--ocr` (13 MB, for English).
    OcrSetup(OcrFolder),
    /// Reads documents for the server in a separate process.
    #[command(hide = true)]
    Worker,
}

#[derive(Args, Clone)]
pub struct OcrFolder {
    /// Folder of the text recognition models. The default is `.docmill/models` in your home folder.
    #[arg(long, env = "DOCMILL_OCR_MODELS")]
    pub ocr_models: Option<PathBuf>,
}

#[derive(Args, Clone)]
pub struct OcrArgs {
    /// Read scanned PDF pages with text recognition. Run `docmill ocr-setup` once before.
    #[arg(long, env = "DOCMILL_OCR")]
    pub ocr: bool,
    #[command(flatten)]
    pub folder: OcrFolder,
}

#[derive(Args)]
pub struct ConvertArgs {
    /// Files or folders. Use - to read one document from standard input.
    #[arg(required = true)]
    pub inputs: Vec<PathBuf>,
    /// What to write.
    #[arg(short = 't', long, value_enum, default_value_t = Output::Markdown)]
    pub to: Output,
    /// Output file, or output folder when there are several inputs.
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Treat the input as this format instead of detecting it.
    #[arg(long, value_parser = parse_format)]
    pub from: Option<Format>,
    /// Password for encrypted PDFs. Prefer the variable, because other users can see arguments.
    #[arg(long, env = "DOCMILL_PASSWORD", hide_env_values = true)]
    pub password: Option<String>,
    /// Keep page headers, footers, menus and tables of contents.
    #[arg(long)]
    pub keep_boilerplate: bool,
    #[command(flatten)]
    pub ocr: OcrArgs,
    /// Largest chunk in characters, for `--to chunks`.
    #[arg(long, default_value_t = 2000)]
    pub chunk_size: usize,
    /// Threads to use. 0 means one per core.
    #[arg(short, long, default_value_t = 0)]
    pub jobs: usize,
}

#[derive(Args, Clone)]
pub struct ServeArgs {
    /// Address to listen on. Only this computer can connect by default.
    #[arg(long, env = "DOCMILL_LISTEN", default_value = "127.0.0.1:8080")]
    pub listen: std::net::SocketAddr,
    /// Documents to process at the same time. 0 means one per core.
    #[arg(long, env = "DOCMILL_WORKERS", default_value_t = 0)]
    pub workers: usize,
    /// Requests that may wait for a free worker before new ones are refused.
    #[arg(long, env = "DOCMILL_QUEUE", default_value_t = 64)]
    pub queue: usize,
    /// Largest accepted upload in megabytes.
    #[arg(long, env = "DOCMILL_MAX_SIZE_MB", default_value_t = 100)]
    pub max_size_mb: usize,
    /// Seconds before a document is given up. The default is 60, or 300 with --ocr.
    #[arg(long, env = "DOCMILL_TIMEOUT")]
    pub timeout: Option<u64>,
    #[command(flatten)]
    pub ocr: OcrArgs,
    /// Keep results in this folder. Several servers can share it.
    #[arg(long, env = "DOCMILL_CACHE_DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Size at which the oldest cached results are removed.
    #[arg(long, env = "DOCMILL_CACHE_MAX_MB", default_value_t = 1024)]
    pub cache_max_mb: u64,
    /// Require this key as `Authorization: Bearer <key>`.
    #[arg(long, env = "DOCMILL_API_KEY", hide_env_values = true)]
    pub api_key: Option<String>,
}

fn parse_format(s: &str) -> Result<Format, String> {
    Format::from_name(s).or_else(|| Format::from_extension(s)).ok_or_else(|| format!("use one of: {}", Format::ALL.map(Format::name).join(", ")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    #[default]
    Markdown,
    Text,
    Html,
    /// The full document structure.
    Json,
    /// One JSON object per line, sized for search and embedding.
    Chunks,
}

impl Output {
    pub fn render(self, doc: &Document, chunk_size: usize) -> String {
        match self {
            Self::Markdown => render::markdown(doc),
            Self::Text => render::text(doc),
            Self::Html => render::html(doc),
            Self::Json => serde_json::to_string(doc).unwrap_or_default() + "\n",
            Self::Chunks => chunk::chunks(doc, chunk_size).iter().map(|c| serde_json::to_string(c).unwrap_or_default() + "\n").collect(),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Text => "txt",
            Self::Html => "html",
            Self::Json => "json",
            Self::Chunks => "jsonl",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Markdown => "text/markdown; charset=utf-8",
            Self::Text => "text/plain; charset=utf-8",
            Self::Html => "text/html; charset=utf-8",
            Self::Json => "application/json",
            Self::Chunks => "application/x-ndjson",
        }
    }
}

/// Everything that decides the result for a given file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Job {
    pub name: Option<String>,
    pub from: Option<Format>,
    pub output: Output,
    pub chunk_size: usize,
    pub keep_boilerplate: bool,
    pub password: Option<String>,
    #[serde(default)]
    pub ocr: bool,
}

impl Job {
    pub fn options(&self, threads: usize, ocr: Option<Arc<Ocr>>) -> Options {
        Options {
            format: self.from,
            password: self.password.clone(),
            keep_boilerplate: self.keep_boilerplate,
            threads,
            ocr: ocr.filter(|_| self.ocr),
        }
    }
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Convert(args) => convert::run(args),
        Command::Serve(args) => server::run(args).map(|()| ExitCode::SUCCESS),
        Command::OcrSetup(args) => models::setup(args.ocr_models.as_deref()).map(|()| ExitCode::SUCCESS),
        Command::Worker => worker::serve_stdio().map(|()| ExitCode::SUCCESS),
    };
    result.unwrap_or_else(|e| {
        eprintln!("error: {e:#}");
        ExitCode::FAILURE
    })
}
