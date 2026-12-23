//! The HTTP server. It holds no state between requests, so any number can run side by side.

use crate::cache::Cache;
use crate::worker::{Outcome, Pool, Reply};
use crate::{Job, Output, ServeArgs, models};
use anyhow::{Context, Result};
use axum::body::{Body, Bytes, HttpBody, to_bytes};
use axum::extract::{FromRequest, Multipart, Query, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use docmill_core::Format;
use http_body::Frame;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

const PASSWORD: HeaderName = HeaderName::from_static("x-document-password");
const WARNINGS: HeaderName = HeaderName::from_static("x-docmill-warnings");
const CACHE: HeaderName = HeaderName::from_static("x-docmill-cache");
const UPLOAD_TIME: Duration = Duration::from_secs(120);
const DRAIN_TIME: Duration = Duration::from_secs(5);

struct App {
    pool: Pool,
    cache: Option<Arc<Cache>>,
    /// One permit per request being handled or waiting.
    admission: Semaphore,
    capacity: usize,
    max_bytes: usize,
    key: Option<[u8; 32]>,
    /// Scanned pages are read, unless a request turns it off.
    ocr: bool,
    stats: Stats,
}

#[derive(Default)]
struct Stats {
    ok: AtomicU64,
    failed: AtomicU64,
    refused: AtomicU64,
    cached: AtomicU64,
    bytes: AtomicU64,
    micros: AtomicU64,
}

pub fn run(args: ServeArgs) -> Result<()> {
    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve(args))
}

async fn serve(args: ServeArgs) -> Result<()> {
    let workers = if args.workers == 0 { std::thread::available_parallelism()?.get() } else { args.workers };
    let cache = match &args.cache_dir {
        Some(dir) => Some(Arc::new(Cache::new(dir.clone(), args.cache_max_mb << 20).with_context(|| format!("cannot use {}", dir.display()))?)),
        None => None,
    };
    let key = args.api_key.as_deref().filter(|k| !k.is_empty()).map(|k| Sha256::digest(k).into());
    let models = if args.ocr.ocr {
        let dir = models::folder(args.ocr.folder.ocr_models.as_deref())?;
        // Problems with the models should show at launch.
        models::load(Some(&dir))?;
        Some(dir)
    } else {
        None
    };
    let timeout = Duration::from_secs(args.timeout.unwrap_or(if args.ocr.ocr { 300 } else { 60 }));
    let app = Arc::new(App {
        pool: Pool::new(workers, timeout, models),
        ocr: args.ocr.ocr,
        cache,
        admission: Semaphore::new(workers + args.queue),
        capacity: workers + args.queue,
        max_bytes: args.max_size_mb << 20,
        key,
        stats: Stats::default(),
    });
    app.pool.warm_up().context("cannot start a worker process")?;
    let router = Router::new()
        .route("/", get(page))
        .route("/healthz", get(|| async { "ok" }))
        .route("/metrics", get(metrics))
        .route("/v1/convert", post(convert))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind(args.listen).await.with_context(|| format!("cannot listen on {}", args.listen))?;
    let addr = listener.local_addr()?;
    println!("Docmill is ready at http://{addr} with {workers} workers.");
    if app.key.is_none() && !addr.ip().is_loopback() {
        eprintln!("warning: anyone who can reach {addr} can use this server; set DOCMILL_API_KEY to require a key.");
    }
    axum::serve(listener, router).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            tokio::select! {
                () = ctrl_c => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    ctrl_c.await;
}

struct Failure(StatusCode, String, String);

impl Failure {
    fn new(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        Self(status, code.into(), message.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = Json(serde_json::json!({ "error": { "code": self.1, "message": self.2 } }));
        let mut r = (self.0, body).into_response();
        if self.0 == StatusCode::SERVICE_UNAVAILABLE {
            r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        if self.0 == StatusCode::UNAUTHORIZED {
            r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        r
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Params {
    to: Option<Output>,
    from: Option<Format>,
    chunk_size: Option<usize>,
    keep_boilerplate: Option<bool>,
    ocr: Option<bool>,
}

async fn convert(State(app): State<Arc<App>>, query: Result<Query<Params>, axum::extract::rejection::QueryRejection>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let rest = SharedBody(Arc::new(Mutex::new(body)));
    let waits = parts.headers.contains_key(header::EXPECT);
    let request = Request::from_parts(parts, Body::new(rest.clone()));
    let result = async {
        check_key(&app, request.headers())?;
        let Query(params) = query.map_err(|e| Failure::new(StatusCode::BAD_REQUEST, "bad_request", e.body_text()))?;
        handle(&app, params, request).await
    }
    .await;
    match result {
        Ok(r) => {
            app.stats.ok.fetch_add(1, Relaxed);
            r
        }
        Err(e) => {
            let counter = if e.0 == StatusCode::SERVICE_UNAVAILABLE { &app.stats.refused } else { &app.stats.failed };
            counter.fetch_add(1, Relaxed);
            // Clients only see the answer once their upload is read. One that asked first
            // with "Expect: 100-continue" has not sent anything yet.
            if !waits {
                let limit = app.max_bytes.saturating_mul(2);
                let _ = tokio::time::timeout(DRAIN_TIME, rest.drain(limit)).await;
            }
            e.into_response()
        }
    }
}

/// A request body that can still be read after a handler gave up on it.
#[derive(Clone)]
struct SharedBody(Arc<Mutex<Body>>);

impl HttpBody for SharedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let mut body = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Pin::new(&mut *body).poll_frame(cx)
    }
}

impl SharedBody {
    /// Reads and drops what is left, up to a limit.
    async fn drain(mut self, limit: usize) {
        let mut seen = 0;
        while seen <= limit {
            match std::future::poll_fn(|cx| Pin::new(&mut self).poll_frame(cx)).await {
                Some(Ok(frame)) => seen += frame.data_ref().map_or(0, Bytes::len),
                _ => return,
            }
        }
    }
}

fn check_key(app: &App, headers: &HeaderMap) -> Result<(), Failure> {
    let Some(key) = &app.key else { return Ok(()) };
    let given = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    // Comparing hashes gives no hint about how much of the key was right.
    if <[u8; 32]>::from(Sha256::digest(given)) == *key {
        return Ok(());
    }
    Err(Failure::new(StatusCode::UNAUTHORIZED, "unauthorized", "send the API key as 'Authorization: Bearer <key>'"))
}

async fn handle(app: &App, params: Params, request: Request) -> Result<Response, Failure> {
    // Ask before reading the upload, so a flood of large files cannot fill the memory.
    let _permit =
        app.admission.try_acquire().map_err(|_| Failure::new(StatusCode::SERVICE_UNAVAILABLE, "busy", "the server is busy; try again shortly"))?;
    let started = Instant::now();
    if params.ocr == Some(true) && !app.ocr {
        return Err(Failure::new(StatusCode::BAD_REQUEST, "bad_request", "text recognition is off; start the server with --ocr"));
    }
    let mut job = Job {
        ocr: params.ocr.unwrap_or(app.ocr),
        name: None,
        from: params.from,
        output: params.to.unwrap_or_default(),
        chunk_size: params.chunk_size.unwrap_or(2000),
        keep_boilerplate: params.keep_boilerplate.unwrap_or(false),
        password: request.headers().get(PASSWORD).and_then(|v| std::str::from_utf8(v.as_bytes()).ok()).map(str::to_string),
    };
    let data = tokio::time::timeout(UPLOAD_TIME, read_upload(app, request, &mut job))
        .await
        .map_err(|_| Failure::new(StatusCode::REQUEST_TIMEOUT, "upload_timeout", "the upload took too long"))??;
    if data.is_empty() {
        return Err(Failure::new(StatusCode::BAD_REQUEST, "bad_request", "the request has no file"));
    }
    app.stats.bytes.fetch_add(data.len() as u64, Relaxed);

    // Results of protected files are never stored.
    let cache = app.cache.clone().filter(|_| job.password.is_none());
    let mut key = None;
    if let Some(cache) = &cache {
        let (c, j, d) = (cache.clone(), job.clone(), data.clone());
        let (k, hit) = blocking(move || {
            let k = Cache::key(&j, &d);
            let hit = c.get(&k);
            (k, hit)
        })
        .await?;
        if let Some((warnings, body)) = hit.and_then(unpack) {
            app.stats.cached.fetch_add(1, Relaxed);
            return Ok(respond(&job, &warnings, body, "hit"));
        }
        key = Some(k);
    }

    let outcome = app.pool.run(&job, &data).await.map_err(|e| {
        eprintln!("error: worker could not start: {e:#}");
        Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "the document could not be processed")
    })?;
    app.stats.micros.fetch_add(started.elapsed().as_micros() as u64, Relaxed);
    match outcome {
        Outcome::Reply(Reply::Done { warnings }, body) => {
            let mut state = "off";
            if let (Some(cache), Some(key)) = (cache, key) {
                state = "miss";
                let packed = pack(&warnings, &body);
                blocking(move || cache.put(&key, &packed)).await?;
            }
            Ok(respond(&job, &warnings, body, state))
        }
        Outcome::Reply(Reply::Failed { code, message }, _) => {
            let status = match code.as_str() {
                "unsupported" => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            Err(Failure::new(status, &code, message))
        }
        Outcome::Timeout => Err(Failure::new(StatusCode::UNPROCESSABLE_ENTITY, "timeout", "the document took too long to process")),
        Outcome::Crashed => Err(Failure::new(StatusCode::UNPROCESSABLE_ENTITY, "crashed", "the document could not be processed safely")),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Failure> {
    tokio::task::spawn_blocking(f).await.map_err(|_| Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "unexpected error"))
}

/// Accepts the file as the whole body, or as the `file` field of a form.
async fn read_upload(app: &App, request: Request, job: &mut Job) -> Result<Bytes, Failure> {
    let too_large = || Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("files may be at most {} MB", app.max_bytes >> 20));
    let bad = |m: String| Failure::new(StatusCode::BAD_REQUEST, "bad_request", m);
    let declared = request.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > app.max_bytes + 4096) {
        return Err(too_large());
    }
    let kind = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !kind.starts_with("multipart/form-data") {
        return to_bytes(request.into_body(), app.max_bytes).await.map_err(|_| too_large());
    }
    // The size is enforced below, piece by piece.
    let request = {
        let (parts, body) = request.into_parts();
        let mut r = Request::from_parts(parts, body);
        axum::extract::DefaultBodyLimit::disable().apply(&mut r);
        r
    };
    let mut form = Multipart::from_request(request, &()).await.map_err(|e| bad(e.body_text()))?;
    while let Some(mut field) = form.next_field().await.map_err(|e| bad(e.body_text()))? {
        if field.name() != Some("file") {
            continue;
        }
        job.name = field.file_name().map(str::to_string);
        let mut data = Vec::new();
        while let Some(piece) = field.chunk().await.map_err(|e| bad(e.body_text()))? {
            if data.len() + piece.len() > app.max_bytes {
                return Err(too_large());
            }
            data.extend_from_slice(&piece);
        }
        return Ok(data.into());
    }
    Err(bad("the form has no 'file' field".into()))
}

fn pack(warnings: &[String], body: &[u8]) -> Vec<u8> {
    let mut out = serde_json::to_vec(warnings).unwrap_or_else(|_| b"[]".to_vec());
    out.push(b'\n');
    out.extend_from_slice(body);
    out
}

fn unpack(mut data: Vec<u8>) -> Option<(Vec<String>, Vec<u8>)> {
    let end = data.iter().position(|b| *b == b'\n')?;
    let warnings = serde_json::from_slice(&data[..end]).ok()?;
    data.drain(..=end);
    Some((warnings, data))
}

fn respond(job: &Job, warnings: &[String], body: Vec<u8>, cache: &'static str) -> Response {
    let mut r = Response::new(Body::from(body));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(job.output.content_type()));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Converted HTML must never run anything on this server's address.
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"));
    h.insert(CACHE, HeaderValue::from_static(cache));
    if !warnings.is_empty() {
        // JSON with escapes keeps the header plain ASCII.
        let text: String = serde_json::to_string(warnings)
            .unwrap_or_default()
            .chars()
            .take(4000)
            .flat_map(|c| {
                if c.is_ascii() {
                    vec![c]
                } else {
                    c.encode_utf16(&mut [0; 2]).iter().flat_map(|u| format!("\\u{u:04x}").chars().collect::<Vec<_>>()).collect()
                }
            })
            .collect();
        if let Ok(v) = HeaderValue::from_str(&text) {
            h.insert(WARNINGS, v);
        }
    }
    r
}

async fn page() -> Response {
    let mut r = Response::new(Body::from(include_str!("ui.html")));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    r
}

async fn metrics(State(app): State<Arc<App>>) -> String {
    let s = &app.stats;
    let busy = app.capacity - app.admission.available_permits();
    let mut out = String::new();
    for (name, kind, help, value) in [
        ("documents_converted_total", "counter", "Documents converted, including cached ones.", s.ok.load(Relaxed) as f64),
        ("documents_failed_total", "counter", "Requests that ended with an error.", s.failed.load(Relaxed) as f64),
        ("requests_refused_total", "counter", "Requests refused because the queue was full.", s.refused.load(Relaxed) as f64),
        ("cache_hits_total", "counter", "Documents answered from the cache.", s.cached.load(Relaxed) as f64),
        ("bytes_received_total", "counter", "Bytes uploaded.", s.bytes.load(Relaxed) as f64),
        ("processing_seconds_total", "counter", "Time spent on documents that were not cached.", s.micros.load(Relaxed) as f64 / 1e6),
        ("requests_in_progress", "gauge", "Requests being handled or waiting.", busy as f64),
        ("requests_capacity", "gauge", "Most requests handled or waiting at once.", app.capacity as f64),
    ] {
        out += &format!("# HELP docmill_{name} {help}\n# TYPE docmill_{name} {kind}\ndocmill_{name} {value}\n");
    }
    out
}
