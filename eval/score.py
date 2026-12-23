"""Scores converters on the documents from make_corpus.py.

Usage: python eval/score.py <corpus folder> <docmill program> [--rival]
text: words found in the right order. headings, cells: F1 score of exact matches.
"""
import collections, difflib, json, pathlib, re, shutil, subprocess, sys, tempfile, time

corpus, exe = pathlib.Path(sys.argv[1]), sys.argv[2]
truth = json.loads((corpus / "truth.json").read_text(encoding="utf8"))
norm = lambda s: re.sub(r"\s+", " ", re.sub(r"[*_`\\]|<br>", " ", s)).strip()
squash = lambda s: re.sub(r"[\W_]+", "", s).lower()

def f1(want, got):
    w, g = collections.Counter(want), collections.Counter(got)
    hit = sum((w & g).values())
    return 1.0 if not want and not got else 2 * hit / max(1, len(want) + len(got))

def parse_md(md):
    heads, cells, words, code = [], [], [], False
    for line in md.splitlines():
        if line.startswith("```"): code = not code; continue
        if code: words += norm(line).split(); continue
        if re.fullmatch(r"\|?[\s|:-]+\|?", line) and "-" in line: continue
        if line.startswith("|"):
            row = [norm(c) for c in re.split(r"(?<!\\)\|", line.strip())[1:-1]]
            cells += [squash(c) for c in row if squash(c)]; words += " ".join(row).split(); continue
        m = re.match(r"(#+) (.*)", line)
        if m: heads.append((len(m[1]), squash(m[2]))); line = m[2]
        words += re.sub(r"^\s*([-•]|\d+\.)\s", "", norm(line)).split()
    return heads, cells, words

def score(blocks, md):
    heads, cells, words = [], [], []
    for k, v in blocks:
        if k[0] == "h": heads.append((int(k[1]), squash(v))); words += v.split()
        elif k == "table": cells += [squash(c) for r in v for c in r]; words += [w for r in v for c in r for w in c.split()]
        elif k in ("ul", "ol"): words += " ".join(v).split()
        else: words += norm(v).split()
    h, c, w = parse_md(md)
    clean = lambda ws: [x for x in map(squash, ws) if x]
    text = difflib.SequenceMatcher(None, clean(words), clean(w), autojunk=False).ratio()
    return text, f1([x[1] for x in heads], [x[1] for x in h]), f1(cells, c) if cells else None

def report(name, results, secs):
    groups = collections.defaultdict(list)
    for f, s in results.items():
        g = re.sub(r"-\d\.", ".", f) if not f.endswith(".html") else "all .html"
        groups[g].append(s); groups["TOTAL PDF" if f.endswith(".pdf") else "TOTAL OTHER"].append(s)
    print(f"\n{name}   ({secs:.2f} s)\n{'':24}{'text':>8}{'headings':>10}{'cells':>8}")
    for g, rows in sorted(groups.items(), key=lambda x: (x[0].startswith("TOTAL"), x[0])):
        avg = lambda i: (lambda v: f"{sum(v) / len(v):.3f}" if v else "-")([r[i] for r in rows if r[i] is not None])
        print(f"{g:24}{avg(0):>8}{avg(1):>10}{avg(2):>8}")

with tempfile.TemporaryDirectory() as tmp:
    t = time.perf_counter(); res = {}
    exe = shutil.which(exe) or exe
    subprocess.run([exe, "convert", str(corpus), "-o", tmp], stderr=subprocess.DEVNULL)
    secs = time.perf_counter() - t
    for f, blocks in truth.items():
        stem = pathlib.Path(tmp) / (pathlib.Path(f).stem + ".md"); full = pathlib.Path(tmp) / (f + ".md")
        # Files sharing a stem get their full name, in alphabetical order: html first, then pdf.
        p = full if full.exists() else stem
        res[f] = score(blocks, p.read_text(encoding="utf8")) if p.exists() else (0, 0, 0)
    report("docmill", res, secs)
if "--rival" in sys.argv:
    import contextlib, io, pymupdf4llm
    res, t = {}, 0.0
    for f, blocks in truth.items():
        if f.endswith(".pdf"):
            s = time.perf_counter()
            with contextlib.redirect_stdout(io.StringIO()): md = pymupdf4llm.to_markdown(str(corpus / f))
            t += time.perf_counter() - s; res[f] = score(blocks, md)
    report("pymupdf4llm " + pymupdf4llm.__version__ if hasattr(pymupdf4llm, "__version__") else "pymupdf4llm", res, t)
