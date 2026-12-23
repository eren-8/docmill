"""Starts Docmill servers and checks limits, errors, isolation, caching and speed over HTTP.

Usage: python eval/server_test.py <docmill program> <corpus folder>
"""
import http.client, json, os, pathlib, shutil, subprocess, sys, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor

exe, corpus = shutil.which(sys.argv[1]) or sys.argv[1], pathlib.Path(sys.argv[2])
fix = pathlib.Path(__file__).resolve().parent.parent / "crates/docmill-core/tests/fixtures"
failures = []

def check(name, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"  ({detail})" if detail != "" else ""))
    if not ok: failures.append(name)

class Server:
    def __init__(self, port, *args, **env):
        self.port = port
        self.p = subprocess.Popen([exe, "serve", "--listen", f"127.0.0.1:{port}", *args], env={**os.environ, **env}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.p.stdout.readline()
    def __enter__(self): return self
    def __exit__(self, *_): self.p.terminate(); self.p.wait()
    def ask(self, data=b"", path="/v1/convert", method="POST", conn=None, **headers):
        if data is slow: path = "/v1/convert?from=html"
        c = conn or http.client.HTTPConnection("127.0.0.1", self.port, timeout=90)
        c.request(method, path, data if method == "POST" else None, {k.replace("_", "-"): v for k, v in headers.items()})
        r = c.getresponse(); body = r.read()
        if not conn: c.close()
        return r.status, dict((k.lower(), v) for k, v in r.getheaders()), body
    def get(self, path): return self.ask(path=path, method="GET")

def code(r): return json.loads(r[2])["error"]["code"]
pdf, slow = (corpus / "plain-grid-1.pdf").read_bytes(), b"<div>" * 120_000 + b"x"
tmp = tempfile.mkdtemp(prefix="docmill-test-")
try:
    with Server(18081, "--cache-dir", tmp, "--max-size-mb", "2", "--timeout", "3", "--workers", "2") as s:
        check("health", s.get("/healthz")[2] == b"ok")
        r = s.ask(pdf); check("converts a raw body", r[0] == 200 and r[2].startswith(b"# ") and r[1]["x-docmill-cache"] == "miss")
        r2 = s.ask(pdf); check("second time comes from the cache", r2[1]["x-docmill-cache"] == "hit" and r2[2] == r[2])
        form = b'--B\r\nContent-Disposition: form-data; name="file"; filename="a.csv"\r\n\r\na;b\n1;2\n\r\n--B--\r\n'
        r = s.ask(form, "/v1/convert?to=json", Content_Type="multipart/form-data; boundary=B")
        check("converts a form upload", r[0] == 200 and json.loads(r[2])["metadata"]["format"] == "csv")
        for to in ("markdown", "text", "html", "json", "chunks"): check(f"output {to}", s.ask(pdf, f"/v1/convert?to={to}")[0] == 200)
        check("unknown option is refused", s.ask(pdf, "/v1/convert?too=text")[0] == 400)
        check("empty upload is refused", s.ask(b"")[0] == 400)
        r = s.ask(b"\x7fELF" + bytes(range(256)) * 9); check("unknown file type", r[0] == 415 and code(r) == "unsupported")
        r = s.ask(pdf[:300]); check("damaged file", r[0] == 422, code(r))
        locked = (fix / "locked.pdf").read_bytes(); n = len(os.listdir(tmp))
        r = s.ask(locked); check("password needed", r[0] == 422 and code(r) == "password_required")
        r = s.ask(locked, X_Document_Password="open sesame")
        check("password works and the result is not stored", b"Meet at noon" in r[2] and r[1]["x-docmill-cache"] == "off" and len(os.listdir(tmp)) == n)
        r = s.ask((fix / "scan.pdf").read_bytes()); check("warnings header", "OCR" in r[1].get("x-docmill-warnings", ""))
        r = s.ask(b"a" * (3 << 20)); check("too large", r[0] == 413 and code(r) == "too_large")
        c = http.client.HTTPConnection("127.0.0.1", 18081, timeout=30); c.putrequest("POST", "/v1/convert"); c.putheader("Transfer-Encoding", "chunked"); c.endheaders()
        try:
            for _ in range(40): c.send(b"10000\r\n" + b"a" * 65536 + b"\r\n")
            c.send(b"0\r\n\r\n")
        except OSError: pass
        try: st = c.getresponse().status
        except OSError: st = "closed"
        check("too large without a declared size", st in (413, "closed"), st)
        t = time.time(); r = s.ask(slow); took = time.time() - t
        check("slow file is stopped in time", r[0] == 422 and code(r) == "timeout" and took < 5, f"{took:.1f} s")
        t = time.time()
        with ThreadPoolExecutor(2) as ex:
            jobs = [ex.submit(s.ask, slow)]; time.sleep(.3); r = s.ask(pdf + b"\n%"); took = time.time() - t; jobs[0].result()
        check("others are served meanwhile", r[0] == 200 and took < 1.5, f"{took:.2f} s")
        check("still works afterwards", s.ask(pdf + b"\n")[0] == 200)
        m = s.get("/metrics")[2].decode(); check("metrics", "docmill_cache_hits_total 2" in m and "docmill_requests_in_progress 0" in m, [l for l in m.splitlines() if "hits_total " in l or "in_progress " in l][1::2])
        with Server(18082, "--cache-dir", tmp) as s2: check("a second server shares the cache", s2.ask(pdf)[1]["x-docmill-cache"] == "hit")
    with Server(18083, "--workers", "1", "--queue", "1", "--timeout", "4", DOCMILL_API_KEY="k3y") as s:
        check("key required", s.ask(pdf)[0] == 401 and s.ask(pdf, Authorization="Bearer nope")[0] == 401)
        check("key accepted", s.ask(pdf, Authorization="Bearer k3y")[0] == 200)
        with ThreadPoolExecutor(8) as ex: got = [r for r in ex.map(lambda _: s.ask(slow, Authorization="Bearer k3y"), range(8))]
        busy = [r for r in got if r[0] == 503]
        check("full queue answers 503 at once", len(busy) == 6 and busy[0][1].get("retry-after") == "1", f"{len(busy)} of 8")
        check("recovers after the rush", s.ask(pdf, Authorization="Bearer k3y")[0] == 200)
    scan = (fix / "scans.pdf").read_bytes()
    with Server(18085) as s:
        r = s.ask(scan); check("scans give a warning", r[0] == 200 and b"need OCR" in r[1]["x-docmill-warnings"].encode())
        check("asking for text recognition without models", s.ask(scan, "/v1/convert?ocr=true")[0] == 400)
    if (pathlib.Path(os.environ.get("DOCMILL_OCR_MODELS", pathlib.Path.home() / ".docmill/models")) / "read.onnx").exists():
        with Server(18086, "--cache-dir", tmp, DOCMILL_OCR="true") as s:
            t = time.time(); r = s.ask(scan); check("scans are read", r[2].count(b"| Apples | 1200 | 3.50 |") == 4, f"{time.time() - t:.1f} s for 4 pages")
            r = s.ask(scan, "/v1/convert?ocr=false"); check("text recognition can be turned off", r[2].strip() == b"" and r[1]["x-docmill-cache"] == "miss")
            with ThreadPoolExecutor(6) as ex: got = list(ex.map(lambda i: s.ask(scan + b"%" * i), range(1, 7)))
            check("six scans at once", all(g[2].count(b"# Harvest report") == 4 for g in got))
    else: print("skipped: text recognition (run docmill ocr-setup)")
    # Throughput: every upload differs, so nothing could come from a cache.
    files = [p.read_bytes() for p in corpus.iterdir() if p.suffix in (".pdf", ".docx", ".xlsx", ".pptx", ".epub")]
    for workers in (1, 2, 4, 8):
        if workers > (os.cpu_count() or 1): break
        with Server(18084, "--workers", str(workers), "--queue", "200") as s:
            end, times, errors, lock = time.time() + 4, [], [], threading.Lock()
            def client(k):
                conn, i, mine = http.client.HTTPConnection("127.0.0.1", 18084, timeout=30), k, []
                while time.time() < end:
                    t = time.perf_counter(); st = s.ask(files[i % len(files)], conn=conn)[0]; mine.append(time.perf_counter() - t); i += 1
                    if st != 200: errors.append(st)
                with lock: times.extend(mine)
            with ThreadPoolExecutor(workers * 2) as ex: list(ex.map(client, range(workers * 2)))
            times.sort(); check(f"{workers} workers", not errors, f"{len(times) / 4:.0f} documents/s, median {times[len(times)//2]*1e3:.0f} ms, 99% under {times[len(times)*99//100]*1e3:.0f} ms")
finally:
    shutil.rmtree(tmp, ignore_errors=True)
print("FAILED: " + ", ".join(failures) if failures else "all server checks passed"); sys.exit(bool(failures))
