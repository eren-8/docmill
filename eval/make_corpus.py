"""Creates documents whose correct contents are known, for measuring accuracy.

Usage: python eval/make_corpus.py <output folder> [path to Edge or Chrome]
Needs python-docx, python-pptx and openpyxl for the Office files.
"""
import html, json, pathlib, random, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
browser = sys.argv[2] if len(sys.argv) > 2 else r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
rnd = random.Random(7)
WORDS = """time river market signal garden engine policy window number letter system travel winter method museum
forest bridge doctor planet record simple modern early quiet strong common public recent local careful measure
compare explain improve reduce follow produce consider develop support between during without through because
although several often rarely perhaps nearly about water energy history science teacher village harvest""".split()

def sentence(n=None):
    w = [rnd.choice(WORDS) for _ in range(n or rnd.randint(8, 18))]
    return (" ".join(w)).capitalize() + "."
def para(k=None): return " ".join(sentence() for _ in range(k or rnd.randint(3, 6)))
def title(n=4): return " ".join(rnd.choice(WORDS).capitalize() for _ in range(n))
def table(r, c, wordy=False):
    cell = (lambda: sentence(9)[:-1]) if wordy else (lambda: rnd.choice([rnd.choice(WORDS), f"{rnd.uniform(1, 999):.2f}", f"{rnd.randint(1, 9999)}"]))
    return [[f"{rnd.choice(WORDS).capitalize()} {i + 1}" for i in range(c)]] + [[cell() for _ in range(c)] for _ in range(r)]

def content(sections, wide_tables=True):
    b = [("h1", title(5)), ("p", para())]
    for s in range(sections):
        b += [("h2", f"{title(3)}"), ("p", para()), ("p", para())]
        k = s % 5
        if k == 0: b += [("ul", [sentence() for _ in range(4)])]
        if k == 1: b += [("h3", title(3)), ("p", para()), ("table", table(6, 4 if wide_tables else 3))]
        if k == 2: b += [("ol", [sentence(rnd.randint(6, 30)) for _ in range(4)])]
        if k == 3: b += [("code", "def area(w, h):\n    if w < 0:\n        return None\n    return w * h")]
        if k == 4: b += [("table", table(4, 3, wide_tables)), ("p", para())]
    return b

def to_html(blocks, css, head=""):
    o = []
    for k, v in blocks:
        if k in ("h1", "h2", "h3", "p"): o.append(f"<{k}>{html.escape(v)}</{k}>")
        elif k in ("ul", "ol"): o.append(f"<{k}>" + "".join(f"<li>{html.escape(i)}</li>" for i in v) + f"</{k}>")
        elif k == "code": o.append(f"<pre><code>{html.escape(v)}</code></pre>")
        elif k == "table":
            row = lambda r, t: "<tr>" + "".join(f"<{t}>{html.escape(c)}</{t}>" for c in r) + "</tr>"
            o.append("<table><thead>" + row(v[0], "th") + "</thead><tbody>" + "".join(row(r, "td") for r in v[1:]) + "</tbody></table>")
    return f"<!doctype html><html><head><meta charset=utf-8><title>{html.escape(blocks[0][1])}</title><style>{css}</style></head><body>{head}{''.join(o)}</body></html>"

BASE = "body{font:11pt/1.4 Georgia,serif}table{border-collapse:collapse;margin:1em 0}td,th{padding:4px 10px;text-align:left}pre{font:9.5pt/1.3 Consolas,monospace}@page{size:A4;margin:20mm}"
STYLES = {
    "plain-grid": BASE + "td,th{border:1px solid #333}",
    "justified": BASE + "p{text-align:justify;hyphens:auto}td,th{border:1px solid #999}",
    "sans-shaded": BASE + "body{font:10pt/1.5 Arial,sans-serif}th{background:#dde}tr:nth-child(even) td{background:#f1f1f5}pre{background:#eee;padding:8px}",
    "rules-only": BASE + "table{border-top:1.5px solid;border-bottom:1.5px solid}thead{border-bottom:1px solid}h2{font-size:12pt}h3{font-size:11pt}",
    "no-lines": BASE + "body{font:11pt/1.35 Calibri,sans-serif}td,th{padding:3px 18px 3px 0}p{margin:0;text-indent:1.5em}h1+p,h2+p,h3+p{text-indent:0}",
    "two-columns": BASE + "body{font:9.5pt/1.25 'Times New Roman',serif;columns:2;column-gap:8mm;text-align:justify}h1{column-span:all;text-align:center}td,th{border-bottom:1px solid #333;padding:2px 6px}h2,h3{break-after:avoid}table{break-inside:avoid}",
    "letter-tight": BASE + "@page{size:letter landscape;margin:12mm}body{font:9pt/1.2 Verdana}td,th{border:1px solid #333}",
}
truth, jobs = {}, []
for name, css in STYLES.items():
    for i, n in enumerate((3, 8, 20)):
        blocks = content(n, name != "two-columns")
        f = f"{name}-{i}"
        src = out / f"{f}.html"
        src.write_text(to_html(blocks, css, "<nav>Home About Contact</nav>" if False else ""), encoding="utf8")
        truth[f + ".pdf"] = truth[f + ".html"] = blocks
        jobs.append(src)

def pdf(src):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as prof:
        subprocess.run([browser, "--headless", "--disable-gpu", "--no-first-run", f"--user-data-dir={prof}", "--no-pdf-header-footer",
                        f"--print-to-pdf={src.with_suffix('.pdf').resolve()}", src.resolve().as_uri()], capture_output=True, timeout=90)
with ThreadPoolExecutor(4) as ex: list(ex.map(pdf, jobs))

import docx, pptx, openpyxl
from pptx.util import Inches
for i, n in enumerate((3, 8, 20)):
    blocks = content(n); d = docx.Document()
    for k, v in blocks:
        if k[0] == "h": d.add_heading(v, int(k[1]))
        elif k == "p": d.add_paragraph(v)
        elif k in ("ul", "ol"):
            for it in v: d.add_paragraph(it, style="List Bullet" if k == "ul" else "List Number")
        elif k == "code": d.add_paragraph(v)
        elif k == "table":
            t = d.add_table(len(v), len(v[0])); t.style = "Table Grid"
            for r, row in enumerate(v):
                for c, x in enumerate(row): t.cell(r, c).text = x
    d.save(out / f"word-{i}.docx"); truth[f"word-{i}.docx"] = blocks
prs = pptx.Presentation(); blocks = []
for i in range(12):
    t, items = title(4), [sentence(8) for _ in range(4)]
    s = prs.slides.add_slide(prs.slide_layouts[1]); s.shapes.title.text = t
    s.placeholders[1].text = "\n".join(items); blocks += [("h2", t), ("ul", items)]
    if i % 3 == 0:
        v = table(3, 3); s = prs.slides.add_slide(prs.slide_layouts[5]); s.shapes.title.text = "Table " + t
        tb = s.shapes.add_table(4, 3, Inches(1), Inches(2), Inches(6), Inches(2)).table
        for r, row in enumerate(v):
            for c, x in enumerate(row): tb.cell(r, c).text = x
        blocks += [("h2", "Table " + t), ("table", v)]
prs.save(out / "slides.pptx"); truth["slides.pptx"] = blocks
wb = openpyxl.Workbook(); blocks = []
for i in range(3):
    ws = wb.active if i == 0 else wb.create_sheet(); ws.title = f"Sheet {i + 1}"; v = table(200, 6)
    for row in v: ws.append(row)
    blocks += [("h2", ws.title), ("table", v)]
wb.save(out / "sheets.xlsx"); truth["sheets.xlsx"] = blocks
with zipfile.ZipFile(out / "book.epub", "w") as z:
    z.writestr("mimetype", "application/epub+zip")
    z.writestr("META-INF/container.xml", '<container><rootfiles><rootfile full-path="OPS/c.opf"/></rootfiles></container>')
    ch = [content(4) for _ in range(3)]
    z.writestr("OPS/c.opf", '<package xmlns:dc="x"><metadata><dc:title>Book</dc:title></metadata><manifest>' + "".join(f'<item id="c{i}" href="c{i}.xhtml"/>' for i in range(3)) + "</manifest><spine>" + "".join(f'<itemref idref="c{i}"/>' for i in range(3)) + "</spine></package>")
    for i, c in enumerate(ch): z.writestr(f"OPS/c{i}.xhtml", to_html(c, ""))
truth["book.epub"] = [b for c in ch for b in c]
(out / "truth.json").write_text(json.dumps(truth), encoding="utf8")
print(len(truth), "documents;", len(list(out.glob("*.pdf"))), "PDFs")
