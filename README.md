# Docmill

Turns documents into clean Markdown, text, HTML, JSON or search-ready chunks. One small program, written in Rust, that works as a command line tool, an HTTP server with a web page, and a library.

Reads **PDF, Word (.docx), PowerPoint (.pptx), Excel (.xlsx, .xls), OpenDocument sheets (.ods), EPUB, HTML, CSV and text**. It keeps headings, nested lists, tables with merged cells, links, bold and italic, code, footnotes and reading order across columns, and drops repeated page headers and footers.

Files are never sent anywhere. No GPU is needed. Reading scanned pages is optional and needs a one-time download of 13 MB.

## Build

Needs Rust 1.95 or newer.

```sh
cargo build --release
```

The program is `target/release/docmill`.

## Command line

```sh
docmill convert report.pdf                       # Markdown on the screen
docmill convert report.pdf -o report.md
docmill convert contracts/ -o out/               # a whole folder, on all cores
docmill convert report.pdf -t chunks > chunks.jsonl
docmill convert - < page.html                    # from standard input
```

`docmill convert --help` lists all options. For protected PDFs, set `DOCMILL_PASSWORD`.

## Scanned pages

```sh
docmill ocr-setup                                # once: downloads two small models with curl
docmill convert scan.pdf --ocr
docmill serve --ocr
```

With `--ocr`, PDF pages that have no usable text are read with [PP-OCRv5](https://github.com/PaddlePaddle/PaddleOCR) (Apache-2.0), on this computer. Columns, headings and tables are then rebuilt as for other PDFs, and tilted, sideways and upside-down pages are put right. Pages with their own text are not slowed down. A warning lists the pages that were read this way, because the text can contain mistakes.

The models read English and are kept in `.docmill/models` in your home folder, or in `DOCMILL_OCR_MODELS`. For another language, put a matching PP-OCRv5 `read.onnx` and its characters, one per line in `letters.txt`, in a folder with `detect.onnx`. Only English has been tested.

## Server

```sh
docmill serve
```

Open <http://127.0.0.1:8080> for the web page, or use the API:

```sh
curl -F file=@report.pdf "http://127.0.0.1:8080/v1/convert?to=markdown"
curl --data-binary @report.pdf "http://127.0.0.1:8080/v1/convert?to=json"
```

| Query parameter | Values |
| --- | --- |
| `to` | `markdown` (default), `text`, `html`, `json`, `chunks` |
| `from` | Format of the file, if it should not be detected: `pdf`, `docx`, `html`, … |
| `chunk_size` | Largest chunk in characters, 2000 by default |
| `keep_boilerplate` | `true` keeps page headers, footers and menus |
| `ocr` | `false` skips reading scanned pages on a server started with `--ocr` |

Send a PDF password in the `X-Document-Password` header. Problems that did not stop the conversion, such as scanned pages, are listed as a JSON array in the `X-Docmill-Warnings` response header.

Errors look like `{"error": {"code": "password_required", "message": "…"}}`:

| Status | Codes |
| --- | --- |
| 400 | `bad_request` |
| 401 | `unauthorized` |
| 408 | `upload_timeout` |
| 413 | `too_large` |
| 415 | `unsupported` |
| 422 | `corrupt`, `password_required`, `timeout`, `crashed`, `internal` |
| 503 | `busy`; try again after the time in `Retry-After` |

### Settings

Each option of `docmill serve` can also be set as a variable.

| Variable | Default | Meaning |
| --- | --- | --- |
| `DOCMILL_LISTEN` | `127.0.0.1:8080` | Address to listen on |
| `DOCMILL_API_KEY` | none | Required as `Authorization: Bearer <key>` when set |
| `DOCMILL_WORKERS` | one per core | Documents processed at the same time |
| `DOCMILL_QUEUE` | 64 | Requests that may wait before new ones get 503 |
| `DOCMILL_MAX_SIZE_MB` | 100 | Largest upload |
| `DOCMILL_TIMEOUT` | 60, or 300 with OCR | Seconds before a document is given up |
| `DOCMILL_OCR` | `false` | Read scanned pages |
| `DOCMILL_OCR_MODELS` | `~/.docmill/models` | Folder of the OCR models |
| `DOCMILL_CACHE_DIR` | none | Folder for stored results; several servers can share it |
| `DOCMILL_CACHE_MAX_MB` | 1024 | Size at which the oldest results are removed |

### Scaling and safety

- Servers keep no state. Run as many as you like behind any load balancer, checking `/healthz`. `/metrics` has numbers for Prometheus.
- Each document is parsed in a separate worker process. A file that hangs or crashes its worker does not affect other requests.
- Docmill does not limit the memory of a worker by itself. For files from strangers, set a container memory limit. An upload is held in memory, so expect up to `(workers + queue) × largest upload` at worst.
- With OCR, each worker reading a scan uses up to 4 threads and about 300 MB. Lower `DOCMILL_WORKERS` if many scans arrive at once.
- There is no TLS. Put a reverse proxy in front when the server is reachable from outside. `/metrics` and the web page do not ask for the API key.

### Docker

```sh
docker build -t docmill .
docker run --memory 2g -p 8080:8080 -e DOCMILL_API_KEY=change-me -e DOCMILL_CACHE_DIR=/cache -v docmill-cache:/cache docmill
```

The image does not contain the OCR models. To use them, run `docmill ocr-setup` outside and add `-v ~/.docmill/models:/models:ro -e DOCMILL_OCR=true -e DOCMILL_OCR_MODELS=/models`.

## Library

```rust
let doc = docmill_core::parse(std::fs::read("report.pdf")?, Some("report.pdf"), &Default::default())?;
println!("{}", docmill_core::render::markdown(&doc));
for chunk in docmill_core::chunk::chunks(&doc, 2000) {
    println!("{:?}: {}", chunk.headings, chunk.text);
}
```

The `ocr` feature adds `docmill_core::ocr::Ocr` for scanned pages. It is off by default in the library.

## Accuracy and speed

On [opendataloader-bench](https://github.com/opendataloader-project/opendataloader-bench), 200 real PDFs with published results for other tools:

| | Overall | Reading order | Tables | Headings |
| --- | --- | --- | --- | --- |
| opendataloader (hybrid) | 0.907 | 0.934 | 0.928 | 0.821 |
| **Docmill** | **0.887** | **0.919** | **0.779** | **0.832** |
| nutrient | 0.885 | 0.925 | 0.708 | 0.819 |
| docling | 0.882 | 0.898 | 0.887 | 0.824 |
| opendataloader | 0.831 | 0.902 | 0.489 | 0.739 |
| pymupdf4llm | 0.732 | 0.885 | 0.401 | 0.412 |
| markitdown | 0.589 | 0.844 | 0.273 | 0.000 |

Half of these files were used to improve Docmill's rules, so this table flatters it. The other 100 files were only scored, never looked at. The same tools on those files:

| | Overall | Reading order | Tables | Headings |
| --- | --- | --- | --- | --- |
| opendataloader (hybrid) | 0.923 | 0.948 | 0.912 | 0.845 |
| nutrient | 0.914 | 0.940 | 0.753 | 0.882 |
| **Docmill** | **0.895** | **0.925** | **0.713** | **0.868** |
| docling | 0.892 | 0.912 | 0.870 | 0.840 |
| opendataloader | 0.861 | 0.911 | 0.569 | 0.793 |
| pymupdf4llm | 0.761 | 0.917 | 0.465 | 0.330 |
| markitdown | 0.680 | 0.897 | 0.395 | 0.000 |

These files are easier for every tool, so compare scores within one table, not between the two. Only 15 of them have tables. Before the rule changes, Docmill scored 0.884 on them. `eval/public_bench.py` shows both halves.

On a 12-thread Windows PC, a 1,008-page PDF took 0.5 s, and the server converted about 470 small mixed documents per second with 8 workers.

Scans were measured with image-only copies of the same PDFs, tilted by up to 1.3° and with noise added. On the half that was never looked at, they scored 0.845 (reading order 0.914, tables 0.702, headings 0.677), against 0.895 for the original files. A 30-page scan took about 1 s per page and 360 MB of memory. Real scans and photos can do worse.

## Limits

- Scanned pages need `--ocr`; without it they give a warning. Text inside pictures on pages that also have normal text is not read, and image files such as PNG or JPEG are not accepted. OCR does not find italics, and formulas come out badly.
- Old binary Word and PowerPoint files (`.doc`, `.ppt`) are not supported.
- Images and charts are left out, and formulas come out as plain text.
- Tables are found from lines, shading and alignment. Very irregular tables can come out wrong.

## Development

```sh
cargo test
python eval/make_corpus.py corpus              # documents with known contents; needs Edge or Chrome
sh eval/check.sh corpus                        # quick build, then accuracy
python eval/public_bench.py <benchmark folder> target/quick/docmill --dev    # real PDFs, tuning half
python eval/make_scans.py <benchmark folder> scans       # image-only copies, for --scans
python eval/fuzz.py target/quick/docmill 60 corpus    # damaged files
python eval/server_test.py target/quick/docmill corpus
```

The scripts need Python with `pymupdf`, `python-docx`, `python-pptx` and `openpyxl`, plus `pymupdf4llm` for the comparison.

## Licence

MIT or Apache 2.0, whichever you prefer.
