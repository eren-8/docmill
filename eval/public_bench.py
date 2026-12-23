"""Scores Docmill on opendataloader-bench, split into a tuning half and a held-out half.

Usage: python eval/public_bench.py <opendataloader-bench folder> <docmill program> [--dev | --all] [--diff old.json] [--save new.json] [--scans folder]
Run it with the benchmark's own Python environment. Neighbouring files often come from the same
source, so the split is by blocks of ten. Only look at files in the tuning half while changing rules.
--scans reads image-only copies of the PDFs (see eval/make_scans.py) with text recognition instead.
"""
import json, pathlib, shutil, subprocess, sys
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

bench, exe = pathlib.Path(sys.argv[1]), shutil.which(sys.argv[2]) or sys.argv[2]
sys.path.insert(0, str(bench / "src"))
DEV = {1, 3, 4, 8, 10, 14, 16, 17, 18, 19}
arg = lambda n: sys.argv[sys.argv.index(n) + 1] if n in sys.argv else None
is_dev = lambda i: (int(i[-4:]) - 1) // 10 in DEV

def convert(pdf):
    if arg("--scans"): pdf = pathlib.Path(arg("--scans")) / pdf.name
    more = ["--ocr", "-j", "4"] if arg("--scans") else []
    return pdf.stem, subprocess.run([exe, "convert", str(pdf), *more], capture_output=True).stdout.decode("utf8", "replace")

def score(job):
    from evaluator_heading_level import evaluate_heading_level
    from evaluator_reading_order import evaluate_reading_order
    from evaluator_table import evaluate_table
    i, md = job
    gt = (bench / "ground-truth/markdown" / f"{i}.md").read_text(encoding="utf8")
    return i, {"nid": evaluate_reading_order(gt, md)[0], "teds": evaluate_table(gt, md)[0], "mhs": evaluate_heading_level(gt, md)[0]}

if __name__ == "__main__":
    pdfs = [p for p in sorted((bench / "pdfs").glob("*.pdf")) if "--dev" not in sys.argv or is_dev(p.stem)]
    with ThreadPoolExecutor(3 if arg("--scans") else 8) as ex: out = list(ex.map(convert, pdfs))
    with ProcessPoolExecutor(8) as ex: res = dict(ex.map(score, out, chunksize=4))
    mean = lambda v: sum(v) / max(1, len(v))
    whole = lambda s: mean([x for x in s.values() if x is not None])
    parts = [("tuning half", True)] if "--dev" in sys.argv else [("tuning half", True), ("held-out half", False), ("all", None)]
    for name, want in parts:
        r = [s for i, s in res.items() if want is None or is_dev(i) == want]
        cols = "  ".join(f"{k} {mean([s[k] for s in r if s[k] is not None]):.3f}" for k in ("nid", "teds", "mhs"))
        print(f"{name:14} {len(r):3} files  overall {mean([whole(s) for s in r]):.3f}  {cols}  ({sum(s['teds'] is not None for s in r)} with tables)")
    if arg("--diff"):
        old = json.loads(pathlib.Path(arg("--diff")).read_text())
        ch = sorted((whole(s) - whole(old[i]), i) for i, s in res.items() if is_dev(i) and i in old)
        show = lambda i: f"{i[-3:]} " + " ".join(f"{k} {old[i][k]:.2f}>{res[i][k]:.2f}" for k in ("nid", "teds", "mhs") if res[i][k] is not None and abs(res[i][k] - old[i][k]) > .005)
        print("worse:", *[show(i) for d, i in ch if d < -.01][:15], sep="\n  ")
        print("better:", *[show(i) for d, i in reversed(ch) if d > .01][:15], sep="\n  ")
    if arg("--save"): pathlib.Path(arg("--save")).write_text(json.dumps(res))
