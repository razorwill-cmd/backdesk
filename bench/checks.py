"""End-state checks for benchmark attempts (see tasks.toml for the kinds)."""
import re
import struct
import subprocess
import zlib

from bench import db

FRONTEND = "learning-with-ai-frontend-1"
DARK_MAX_MEAN = 100  # mean brightness (0-255) of the page area counted as "dark"
PAGE_TOP = 230  # screen rows above this are window title + browser chrome


def http_seen(since, method, path, status):
    """A request in the app's nginx access log since `since` (ISO 8601 UTC)."""
    r = subprocess.run(["docker", "logs", "--since", since, FRONTEND], capture_output=True, text=True, timeout=30)
    pat = re.compile(r'"' + re.escape(method) + r" " + re.escape(path) + r'[^"]* HTTP/[\d.]+" ' + re.escape(status))
    return any(pat.search(line) for line in (r.stdout + r.stderr).splitlines())


def png_rgb(data):
    """Decodes an 8-bit RGB/RGBA PNG into (width, height, rows of RGB tuples)."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    pos, idat = 8, b""
    w = h = ctype = 0
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert depth == 8 and ctype in (2, 6), "only 8-bit RGB/RGBA"
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    bpp = 3 if ctype == 2 else 4
    raw = zlib.decompress(idat)
    stride = w * bpp
    prev = bytearray(stride)
    rows = []
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if f == 1:
                line[i] = (line[i] + a) & 255
            elif f == 2:
                line[i] = (line[i] + b) & 255
            elif f == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append([tuple(line[x * bpp:x * bpp + 3]) for x in range(w)])
        prev = line
    return w, h, rows


def page_is_dark(env, backdesk="backdesk"):
    """Mean brightness of the page area (below the browser chrome) of the hidden desktop."""
    import os
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "s.png")
        subprocess.run([backdesk, "screenshot", "--scale", "0.25", "--out", out], env=env,
                       capture_output=True, timeout=60, check=True)
        with open(out, "rb") as f:
            w, h, rows = png_rgb(f.read())
    top = PAGE_TOP // 4
    px = [sum(p) / 3 for row in rows[top:] for p in row]
    return bool(px) and sum(px) / len(px) <= DARK_MAX_MEAN


def evaluate(check, ctx):
    """ctx: {"since": iso, "final_text": str, "env": dict for backdesk}."""
    kind = check["kind"]
    if kind == "all":
        return all(evaluate(c, ctx) for c in check["checks"])
    if kind == "http":
        return http_seen(ctx["since"], check["method"], check["path"], check["status"])
    if kind == "dark":
        return page_is_dark(ctx["env"])
    if kind == "sql_equals":
        return db.scalar(check["sql"]) == str(check["expect"])
    if kind == "sql_count":
        return int(db.scalar(check["sql"]) or 0) == int(check["expect"])
    if kind == "answer_sql":
        want = str(db.scalar(check["sql"]))
        return re.search(r"(?<!\d)" + re.escape(want) + r"(?!\d)", ctx.get("final_text", "")) is not None
    raise ValueError(f"unknown check kind {kind!r}")
