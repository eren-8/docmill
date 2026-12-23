"""Feeds damaged copies of good files to Docmill and checks that every one ends cleanly.

Usage: python eval/fuzz.py <docmill program> <seconds> <folder>... [--ocr]
A clean end is a result or an error message. A crash or a hang is a failure.
"""
import collections, os, pathlib, random, shutil, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

exe, seconds = shutil.which(sys.argv[1]) or sys.argv[1], float(sys.argv[2])
ocr = ["--ocr"] if "--ocr" in sys.argv else []
seeds = [p for d in sys.argv[3:] if d != "--ocr" for p in pathlib.Path(d).iterdir() if p.suffix in (".pdf", ".docx", ".pptx", ".xlsx", ".epub", ".html") and p.stat().st_size < 400_000]
end, tally, bad = time.time() + seconds, collections.Counter(), []
keep = pathlib.Path(tempfile.gettempdir()) / "docmill-fuzz"; keep.mkdir(exist_ok=True)

def damage(data, r):
    b = bytearray(data)
    for _ in range(r.choice([1, 3, 10, 60])):
        i, k = r.randrange(len(b)), r.randrange(6)
        if k == 0: b[i] = r.randrange(256)
        elif k == 1: del b[i : i + r.randrange(1, 200)]
        elif k == 2: j = r.randrange(len(b)); b[i:i] = b[j : j + r.randrange(1, 400)]
        elif k == 3: b[i : i + 4] = r.choice([b"9999999999", b"-1", b"0 0 R", b"\0\0\0\0", b"\xff\xff\xff\xff"])
        elif k == 4: b = b[: max(10, i)]
        else:
            digits = [j for j in range(i, min(i + 300, len(b))) if 48 <= b[j] <= 57]
            if digits: b[r.choice(digits)] = 48 + r.randrange(10)
        if len(b) < 10: break
    return bytes(b)

def work(n):
    r = random.Random(n)
    while time.time() < end:
        seed = r.choice(seeds); data = damage(seed.read_bytes(), r)
        try:
            p = subprocess.run([exe, "convert", *ocr, "-j", "1", "-t", r.choice(["markdown", "html", "chunks"]), "-"], input=data, capture_output=True, timeout=120 if ocr else 20)
            code = p.returncode
            state = "ok" if code == 0 else "internal error" if b"internal error" in p.stderr else "clean error" if code == 1 else f"CRASH {code}"
        except subprocess.TimeoutExpired: state, p = "HANG", None
        tally[state] += 1
        if state not in ("ok", "clean error"):
            f = keep / f"{state.split()[0].lower()}-{n}-{tally[state]}{seed.suffix}"; f.write_bytes(data); bad.append((state, f.name, p.stderr[-200:].decode(errors="replace") if p else ""))
with ThreadPoolExecutor(max(2, (os.cpu_count() or 4) - 2)) as ex: list(ex.map(work, range(max(2, (os.cpu_count() or 4) - 2))))
print(sum(tally.values()), "damaged files:", dict(tally))
for b in bad[:15]: print(b)
sys.exit(any(k.startswith(("CRASH", "HANG")) for k in tally))
