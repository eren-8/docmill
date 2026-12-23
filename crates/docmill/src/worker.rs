//! Runs parsers in separate processes, so a hostile file can only take down its own worker.

use crate::{Job, models};
use anyhow::{Result, bail};
use docmill_core::Error;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Semaphore;

/// Workers restart after this many documents to give memory back.
const MAX_USES: u32 = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Reply {
    Done { warnings: Vec<String> },
    Failed { code: String, message: String },
}

// Messages are a JSON header and a body, each with its length in front.

/// The worker side: answers requests on standard input until it closes.
pub fn serve_stdio() -> Result<()> {
    // Problems are reported as replies; the default panic text would only clutter the log.
    std::panic::set_hook(Box::new(|_| {}));
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut ocr = None;
    loop {
        let mut len = [0; 12];
        match input.read_exact(&mut len) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            r => r?,
        }
        let (h, b) = lengths(len);
        let mut header = vec![0; h];
        input.read_exact(&mut header)?;
        let mut data = vec![0; b];
        input.read_exact(&mut data)?;
        let job: Job = serde_json::from_slice(&header)?;
        if job.ocr && ocr.is_none() {
            let dir = std::env::var_os("DOCMILL_OCR_MODELS").map(PathBuf::from);
            ocr = Some(models::load(dir.as_deref())?);
        }
        let (reply, body) = match docmill_core::parse(data, job.name.as_deref(), &job.options(threads(&job), ocr.clone())) {
            Ok(doc) => (Reply::Done { warnings: doc.warnings.clone() }, job.output.render(&doc, job.chunk_size)),
            Err(e) => {
                let code = match e {
                    Error::Unsupported(_) => "unsupported",
                    Error::Password => "password_required",
                    Error::Corrupt(_) => "corrupt",
                    Error::TooLarge(_) => "too_large",
                    Error::Ocr(_) | Error::Internal(_) => "internal",
                };
                (Reply::Failed { code: code.into(), message: e.to_string() }, String::new())
            }
        };
        let header = serde_json::to_vec(&reply)?;
        output.write_all(&prefix(header.len(), body.len()))?;
        output.write_all(&header)?;
        output.write_all(body.as_bytes())?;
        output.flush()?;
    }
}

/// Other documents use the other cores, but recognising a page on a single one takes long.
fn threads(job: &Job) -> usize {
    if job.ocr { std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) } else { 1 }
}

fn prefix(header: usize, body: usize) -> [u8; 12] {
    let mut p = [0; 12];
    p[..4].copy_from_slice(&(header as u32).to_le_bytes());
    p[4..].copy_from_slice(&(body as u64).to_le_bytes());
    p
}

fn lengths(p: [u8; 12]) -> (usize, usize) {
    let mut h = [0; 4];
    let mut b = [0; 8];
    h.copy_from_slice(&p[..4]);
    b.copy_from_slice(&p[4..]);
    (u32::from_le_bytes(h) as usize, u64::from_le_bytes(b) as usize)
}

struct Worker {
    /// Dropping it stops the process.
    _child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    uses: u32,
}

impl Worker {
    fn start(models: Option<&Path>) -> Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        if let Some(dir) = models {
            command.env("DOCMILL_OCR_MODELS", dir);
        }
        let mut child = command
            .arg("worker")
            // Secrets of the server are none of the worker's business.
            .env_remove("DOCMILL_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            bail!("the worker has no pipes");
        };
        Ok(Self { _child: child, stdin, stdout, uses: 0 })
    }

    async fn run(&mut self, header: &[u8], data: &[u8]) -> Result<(Reply, Vec<u8>)> {
        self.uses += 1;
        self.stdin.write_all(&prefix(header.len(), data.len())).await?;
        self.stdin.write_all(header).await?;
        self.stdin.write_all(data).await?;
        self.stdin.flush().await?;
        let mut len = [0; 12];
        self.stdout.read_exact(&mut len).await?;
        let (h, b) = lengths(len);
        let mut header = vec![0; h];
        self.stdout.read_exact(&mut header).await?;
        let mut body = vec![0; b];
        self.stdout.read_exact(&mut body).await?;
        Ok((serde_json::from_slice(&header)?, body))
    }
}

pub enum Outcome {
    Reply(Reply, Vec<u8>),
    Timeout,
    /// The worker process died, usually from running out of memory or stack.
    Crashed,
}

pub struct Pool {
    idle: Mutex<Vec<Worker>>,
    slots: Semaphore,
    timeout: Duration,
    /// Folder of the text recognition models.
    models: Option<PathBuf>,
}

impl Pool {
    pub fn new(size: usize, timeout: Duration, models: Option<PathBuf>) -> Self {
        Self { idle: Mutex::new(Vec::new()), slots: Semaphore::new(size), timeout, models }
    }

    /// Starts one worker early, so a broken setup is noticed at launch.
    pub fn warm_up(&self) -> Result<()> {
        let w = Worker::start(self.models.as_deref())?;
        self.idle().push(w);
        Ok(())
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Worker>> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub async fn run(&self, job: &Job, data: &[u8]) -> Result<Outcome> {
        let header = serde_json::to_vec(job)?;
        let _slot = self.slots.acquire().await?;
        let reused = self.idle().pop();
        let mut worker = match reused {
            Some(w) => w,
            None => Worker::start(self.models.as_deref())?,
        };
        // On a timeout or crash, or when the client leaves, the worker is dropped and so stopped.
        match tokio::time::timeout(self.timeout, worker.run(&header, data)).await {
            Err(_) => Ok(Outcome::Timeout),
            Ok(Err(_)) => Ok(Outcome::Crashed),
            Ok(Ok((reply, body))) => {
                if worker.uses < MAX_USES {
                    self.idle().push(worker);
                }
                Ok(Outcome::Reply(reply, body))
            }
        }
    }
}
