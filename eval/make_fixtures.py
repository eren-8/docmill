"""Creates the small files used by the automated tests. Run again only to change them.

Usage: python eval/make_fixtures.py <output folder> [path to Edge or Chrome]
"""
import pathlib, subprocess, sys, tempfile, zipfile
import io
from PIL import Image
import pymupdf

out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
browser = sys.argv[2] if len(sys.argv) > 2 else r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
filler = "The river crossed the old village and the bridge was repaired in spring by the people who lived nearby. " * 6
page = f"""<!doctype html><meta charset=utf-8><title>Field Guide</title><style>
@page{{size:A5;margin:22mm 15mm;@top-left{{content:'Field Guide 2026'}}@bottom-right{{content:counter(page)}}}}
body{{font:10pt/1.4 Georgia}}table{{border-collapse:collapse}}td,th{{border:1px solid;padding:3px 8px}}</style>
<h1>Field Guide</h1><p>Visit <a href="https://example.com/a?b=1">the example site</a> for <b>bold facts</b> and <i>quiet notes</i>. Area is 10 m<sup>2</sup> of H<sub>2</sub>O.</p>
<ul><li>First<ul><li>Nested one</li><li>Nested two</li></ul></li><li>Second</li></ul>
<table><tr><th>Region</th><th colspan=2>Sales</th></tr><tr><td rowspan=2>North</td><td>Q1</td><td>10</td></tr><tr><td>Q2</td><td>20</td></tr></table>
<h2>Languages</h2><p dir=rtl lang=he>שלום עולם 123 טוב</p><p lang=zh>这是一个用来测试换行的中文段落，文字之间没有空格，所以换行时也不应该出现多余的空格，这一点对搜索很重要。</p>
<h2>Long text</h2><p>{filler}</p><p>{filler}</p><p>{filler}</p><p>{filler}</p><p>{filler}</p>"""
with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as t:
    src = pathlib.Path(t) / "guide.html"; src.write_text(page, encoding="utf8")
    subprocess.run([browser, "--headless", "--disable-gpu", "--no-first-run", f"--user-data-dir={t}/p", "--no-pdf-header-footer",
                    f"--print-to-pdf={(out / 'guide.pdf').resolve()}", src.as_uri()], capture_output=True, timeout=90)

d = pymupdf.open(); p = d.new_page(); p.insert_text((72, 90), "Secret plans", fontsize=20, fontname="hebo"); p.insert_text((72, 130), "Meet at noon.")
d.save(out / "locked.pdf", encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="open sesame", owner_pw="owner")
pix = d[0].get_pixmap(dpi=60, colorspace=pymupdf.csGRAY); s = pymupdf.open(); s.new_page().insert_image(pymupdf.paper_rect("a4"), pixmap=pix); s.save(out / "scan.pdf", deflate=True)
r = pymupdf.open(); p = r.new_page(width=842, height=595); p.insert_text((80, 100), "Turned page", fontsize=22); p.insert_text((80, 150), "Text on a page stored sideways."); p.set_rotation(90)
q = r.new_page()
for i, line in enumerate(("Letters written upwards on the page", "still read from left to right.")): q.insert_text((200 + i * 15, 600), line, rotate=90)
r.save(out / "turned.pdf")

# Tables drawn in ways that are easy to get wrong.
t = pymupdf.open(); p = t.new_page()
def cells(p, x, y, rows, dy, dx=110):
    for r, row in enumerate(rows):
        for c, text in enumerate(row): p.insert_text((x + c * dx, y + r * dy), text, fontsize=10)
p.insert_text((72, 60), "Lines with slanted ends", fontsize=10)
for y in (80, 100, 120, 140): p.draw_polyline([(70, y), (400, y), (399, y + 1), (71, y + 1), (70, y)], color=None, fill=(0, 0, 0))
for x in (70, 180, 290, 400): p.draw_polyline([(x, 80), (x + 1, 81), (x + 1, 140), (x, 141), (x, 80)], color=None, fill=(0, 0, 0))
cells(p, 76, 94, [["Kind", "Place", "Count"], ["Oak", "", "12"], ["Elm", "Hill", "7"]], 20)
p.insert_text((72, 190), "Shading inside shading of the same colour", fontsize=10)
for c in range(3):
    p.draw_rect((70 + c * 110, 210, 179 + c * 110, 250), color=None, fill=(1, .9, .8)); p.draw_rect((76 + c * 110, 214, 172 + c * 110, 230), color=None, fill=(1, .9, .8))
for y in (210, 250, 270, 290): p.draw_line((70, y), (400, y))
for x in (70, 180, 290, 400): p.draw_line((x, 210), (x, 290))
cells(p, 80, 225, [["Name", "Size", "Age"]], 1); cells(p, 80, 264, [["Ann", "Tall", "41"], ["Bob", "Short", "39"]], 20)
p.insert_text((72, 340), "Every fifth row shaded, header above", fontsize=10)
for y in (372, 432):
    for c in range(3): p.draw_rect((70 + c * 110, y, 180 + c * 110, y + 12), color=None, fill=(.9, .9, .9))
cells(p, 76, 369, [["Model", "Score", "Rank"]] + [[f"M{i}", f"{90 - i}.5", str(i)] for i in range(1, 7)], 12)
p = t.new_page(); p.insert_text((72, 80), "Contents", fontsize=10)
for i, (a, b) in enumerate([("Preface", "v"), ("First steps", "1"), ("Tools", "14"), ("Going further", "30"), ("Index", "58")]):
    p.insert_text((72, 110 + i * 18), a, fontsize=10); p.insert_text((400, 110 + i * 18), b, fontsize=10)
p.insert_text((72, 250), "4", fontsize=20); p.insert_text((72, 285), "Going further", fontsize=20)
p.insert_text((72, 320), "The text of the chapter starts here and is long enough to be a paragraph of its own.", fontsize=10)
p.insert_text((72, 360), "Figure 4.1: A picture of a tree", fontsize=14)
t.save(out / "tables.pdf", deflate=True)

# The same scanned page four times: straight, on its right side, upside down, and on its left side, slightly tilted.
t = pymupdf.open(); p = t.new_page()
p.insert_text((72, 90), "Harvest report", fontsize=20, fontname="hebo")
for i, line in enumerate(["The farm sold more apples than in any year before, mostly because", "the spring was warm and the new trees carried fruit for the first time."]):
    p.insert_text((72, 130 + i * 15), line, fontsize=11, fontname="helv")
for y in (180, 200, 220, 240): p.draw_line((72, y), (402, y))
for x in (72, 182, 292, 402): p.draw_line((x, 180), (x, 240))
cells(p, 78, 194, [["Fruit", "Weight", "Price"], ["Apples", "1200", "3.50"], ["Pears", "840", "4.10"]], 20)
x = p.get_pixmap(dpi=150, colorspace=pymupdf.csGRAY); scan = Image.frombytes("L", (x.width, x.height), x.samples)
o = pymupdf.open()
for angle in (0, 90, 180, 270):
    a = scan.rotate(0.8, fillcolor=255, resample=Image.BICUBIC).rotate(angle, expand=True); b = io.BytesIO(); a.save(b, "JPEG", quality=60)
    q = o.new_page(width=a.width * .48, height=a.height * .48); q.insert_image(q.rect, stream=b.getvalue())
o.save(out / "scans.pdf", deflate=True)

W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
T = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
run = lambda t, p="": f'<w:r><w:rPr>{p}</w:rPr><w:t xml:space="preserve">{t}</w:t></w:r>'
par = lambda inner, p="": f"<w:p><w:pPr>{p}</w:pPr>{inner}</w:p>"
item = lambda t, l, n: par(run(t), f'<w:numPr><w:ilvl w:val="{l}"/><w:numId w:val="{n}"/></w:numPr>')
cell = lambda t, p="": f"<w:tc><w:tcPr>{p}</w:tcPr>{par(run(t))}</w:tc>"
lvl = lambda i, f: f'<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="{f}"/></w:lvl>'
body = (par(run("Plan"), '<w:pStyle w:val="Titel"/>') + par(run("Costs &amp; dates"), '<w:pStyle w:val="berschrift2"/>')
    + par(run("See ") + f'<w:hyperlink r:id="rId9">{run("the site")}</w:hyperlink>' + run(" now") + '<w:r><w:footnoteReference w:id="2"/></w:r>' + run(". x") + run("2", '<w:vertAlign w:val="superscript"/>'))
    + f'<w:p><w:ins>{run("kept")}</w:ins><w:del><w:r><w:delText>removed</w:delText></w:r></w:del></w:p>'
    + item("one", 0, 1) + item("sub", 1, 1) + item("two", 0, 1) + item("dot", 0, 2)
    + f'<w:tbl><w:tr>{cell("A", "<w:gridSpan w:val=&quot;2&quot;/>".replace("&quot;", chr(34)))}{cell("B")}</w:tr><w:tr>{cell("tall", "<w:vMerge w:val=" + chr(34) + "restart" + chr(34) + "/>")}{cell("1")}{cell("2")}</w:tr><w:tr>{cell("", "<w:vMerge/>")}{cell("3")}{cell("4")}</w:tr></w:tbl>')
with zipfile.ZipFile(out / "plan.docx", "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("[Content_Types].xml", '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>')
    z.writestr("_rels/.rels", f'<Relationships><Relationship Id="a" Type="{T}officeDocument" Target="word/document.xml"/></Relationships>')
    z.writestr("word/_rels/document.xml.rels", f'<Relationships><Relationship Id="s" Type="{T}styles" Target="styles.xml"/><Relationship Id="n" Type="{T}numbering" Target="numbering.xml"/><Relationship Id="f" Type="{T}footnotes" Target="footnotes.xml"/><Relationship Id="rId9" Type="{T}hyperlink" Target="https://example.com" TargetMode="External"/></Relationships>')
    z.writestr("word/document.xml", f"<w:document {W}><w:body>{body}</w:body></w:document>")
    z.writestr("word/styles.xml", f'<w:styles {W}><w:style w:styleId="Titel"><w:name w:val="Title"/></w:style><w:style w:styleId="Base2"><w:name w:val="Base"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style><w:style w:styleId="berschrift2"><w:name w:val="Mein Stil"/><w:basedOn w:val="Base2"/></w:style></w:styles>')
    z.writestr("word/numbering.xml", f'<w:numbering {W}><w:abstractNum w:abstractNumId="0">{lvl(0, "decimal")}{lvl(1, "bullet")}</w:abstractNum><w:abstractNum w:abstractNumId="1">{lvl(0, "bullet")}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>')
    z.writestr("word/footnotes.xml", f'<w:footnotes {W}><w:footnote w:id="2">{par(run(" The note."))}</w:footnote></w:footnotes>')
    z.writestr("docProps/core.xml", '<cp:coreProperties xmlns:cp="c" xmlns:dc="d"><dc:title>The Plan</dc:title><dc:creator>Ada</dc:creator></cp:coreProperties>')
print(*(f"{f.name} {f.stat().st_size}" for f in sorted(out.iterdir())), sep="\n")
