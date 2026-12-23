"""Shows wrong headings in the tuning half. Usage: python eval/public_heads.py <bench> <docmill> [ids...]"""
import pathlib, re, shutil, subprocess, sys
bench, exe = pathlib.Path(sys.argv[1]), shutil.which(sys.argv[2])
DEV = {1, 3, 4, 8, 10, 14, 16, 17, 18, 19}
ids = [int(x) for x in sys.argv[3:]] or range(1, 201)
sys.stdout.reconfigure(encoding="utf8")
key = lambda s: re.sub(r"\W", "", re.sub(r"<[^>]*>", "", s)).lower()
for i in ids:
    if (i - 1) // 10 not in DEV: continue
    f = f"01030000000{i:03}"; gt = (bench / f"ground-truth/markdown/{f}.md").read_text(encoding="utf8")
    md = subprocess.run([exe, "convert", str(bench / f"pdfs/{f}.pdf")], capture_output=True).stdout.decode()
    heads = lambda s: [l for l in s.splitlines() if re.match(r"#+ ", l)]
    G, M = heads(gt), heads(md); gk, mk = {key(x) for x in G}, {key(x) for x in M}
    for h in M:
        if key(h) not in gk: print(i, "+", h[:90])
    for h in G:
        if key(h) not in mk:
            near = [l for l in md.splitlines() if key(h)[:18] and key(h)[:18] in key(l)]
            print(i, "-", h[:70], " | ours:", near[0][:80] if near else "(absent)")
