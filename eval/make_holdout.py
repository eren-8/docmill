"""Creates a second set of documents with other layouts and another PDF producer (MuPDF).

Usage: python eval/make_holdout.py <output folder> [path to Edge or Chrome]
Do not tune the converter on these; they show how it does on layouts it has not seen.
"""
import json, pathlib, random, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
import importlib.util, types

out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
browser = sys.argv[2] if len(sys.argv) > 2 else r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
src = (pathlib.Path(__file__).parent / "make_corpus.py").read_text(encoding="utf8")
lib = types.ModuleType("lib"); argv, sys.argv = sys.argv, ["x", str(out)]
exec(src[: src.index("BASE =")], lib.__dict__); sys.argv = argv
lib.rnd.seed(99)
BASE = "table{border-collapse:collapse;margin:14px 0}td,th{padding:5px 12px;text-align:left}@page{size:A4;margin:18mm}"
STYLES = {
    "running-header": BASE + "body{font:10.5pt/1.45 Cambria,serif}td,th{border:.5px solid #888}@page{margin:25mm 20mm;@top-center{content:'Annual Review of Things';font:9pt Arial}@bottom-center{content:'Page ' counter(page) ' of ' counter(pages);font:9pt Arial}}",
    "two-loose": BASE + "body{font:9pt/1.5 Calibri;columns:2;column-gap:10mm}h1{column-span:all}td,th{border:1px solid #444;padding:2px 5px}h2,h3{break-after:avoid}table{break-inside:avoid}",
    "centred-titles": BASE + "body{font:12pt/1.6 'Palatino Linotype',serif}h1,h2,h3{text-align:center;font-weight:normal}h2{font-size:16pt}h3{font-size:14pt}tr{border-bottom:1px solid #bbb}table{width:100%}",
    "small-bold-heads": BASE + "body{font:8.5pt/1.3 'Segoe UI'}h2,h3{font-size:10pt}td,th{border:1px solid #ccc}th{background:#234;color:#fff}",
    "airy": BASE + "body{font:11pt/1.8 Verdana;width:130mm;text-align:justify}p{margin:0 0 1.2em}li{margin:.5em 0}td{padding:8px 26px 8px 0}thead{border-bottom:2px solid #000}",
    "numeric-right": BASE + "body{font:10pt/1.35 Tahoma}td:not(:first-child),th:not(:first-child){text-align:right;padding-left:30px}thead{border-bottom:1px solid}table{border-bottom:1px solid;border-top:1px solid}",
}
truth, jobs = {}, []
for name, css in STYLES.items():
    for i, n in enumerate((4, 9, 16)):
        blocks = lib.content(n, name != "two-loose")
        p = out / f"{name}-{i}.html"; p.write_text(lib.to_html(blocks, css), encoding="utf8")
        truth[f"{name}-{i}.pdf"] = blocks; jobs.append(p)

def pdf(p):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as prof:
        subprocess.run([browser, "--headless", "--disable-gpu", "--no-first-run", f"--user-data-dir={prof}", "--no-pdf-header-footer",
                        f"--print-to-pdf={p.with_suffix('.pdf').resolve()}", p.resolve().as_uri()], capture_output=True, timeout=90)
    p.unlink()
with ThreadPoolExecutor(6) as ex: list(ex.map(pdf, jobs))

import pymupdf
for i, n in enumerate((4, 9, 16)):
    # MuPDF draws table lines itself and uses the built-in Type 1 fonts.
    blocks = [b for b in lib.content(n) if b[0] != "code"]
    story = pymupdf.Story(lib.to_html(blocks, "body{font-family:serif;font-size:11px}td,th{border:1px solid #000;padding:3px}"))
    w = pymupdf.DocumentWriter(str(out / f"mupdf-{i}.pdf")); more = 1
    while more:
        dev = w.begin_page(pymupdf.paper_rect("a4")); more, _ = story.place(pymupdf.paper_rect("a4") + (50, 50, -50, -50)); story.draw(dev); w.end_page()
    w.close(); truth[f"mupdf-{i}.pdf"] = blocks
(out / "truth.json").write_text(json.dumps(truth), encoding="utf8")
print(len(truth), "documents")
