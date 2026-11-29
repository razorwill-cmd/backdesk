"""End-state checks for benchmark attempts (see tasks.toml for the kinds)."""
import json
import os
import re
import struct
import subprocess
import tempfile
import zlib

from bench import db

FRONTEND = "learning-with-ai-frontend-1"
DARK_MAX_MEAN = 100  # mean brightness (0-255) of the page area counted as "dark"
PAGE_TOP = 230  # rows above this are the title bar + Brave's toolbar at 1536x960 (bench size)
APP_TITLE = "Learning with AI"


def _access_log(since, ua):
    """The app's nginx access-log lines since `since` made by the browser with user agent `ua`."""
    r = subprocess.run(["docker", "logs", "--since", since, FRONTEND], capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError(f"docker logs {FRONTEND} failed: {r.stderr.strip()}")
    tag = f'"{ua}"'
    return [line for line in (r.stdout + r.stderr).splitlines() if tag in line]


def _request(method, path, status):
    return re.compile(r'"' + re.escape(method) + r" " + re.escape(path) + r'([^" ]*)[^"]* HTTP/[\d.]+" ' + re.escape(status))


def http_seen(since, method, path, status, ua):
    """A request by this run's browser in the app's access log since `since`."""
    pat = _request(method, path, status)
    return any(pat.search(line) for line in _access_log(since, ua))


def login_throttled(since, ua):
    """The app's login rate limit refused this run's browser (an infrastructure error)."""
    return http_seen(since, "POST", "/api/auth/login", "429", ua)


def answer_number(text):
    """The number right after DONE in the agent's final message, if any."""
    m = re.search(r"DONE\W*?(\d+)", text or "")
    return m.group(1) if m else None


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


def _desktop_json(env, backdesk="backdesk"):
    r = subprocess.run([backdesk, "desktop", "--json"], env=env, capture_output=True, text=True, timeout=60, check=True)
    return json.loads(r.stdout)


def _mean_page_brightness(env, backdesk="backdesk"):
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "s.png")
        subprocess.run([backdesk, "screenshot", "--scale", "0.25", "--out", out], env=env,
                       capture_output=True, timeout=60, check=True)
        with open(out, "rb") as f:
            _, _, rows = png_rgb(f.read())
    top = PAGE_TOP // 4
    px = [sum(p) / 3 for row in rows[top:] for p in row]
    return sum(px) / len(px) if px else 255


def page_is_dark(env):
    """The app's page is on screen (focused window) and mostly dark. An empty desktop
    is black too, so the app window must be there."""
    wins = _desktop_json(env).get("windows", [])
    if not any(w.get("focused") and APP_TITLE in (w.get("title") or "") for w in wins):
        return False
    return _mean_page_brightness(env) <= DARK_MAX_MEAN


def invites_kept(ctx):
    """Every invite that existed before the run still exists, and every invite this
    run's browser deleted was created during the run."""
    before = set(ctx["invites_before"])
    now = {r[0] for r in db.query("SELECT code FROM signup_invites")}
    if not before <= now:
        return False
    pat = _request("DELETE", "/api/admin/invites/", "204")
    deleted = {m.group(1) for line in _access_log(ctx["since"], ctx["ua"]) if (m := pat.search(line))}
    return bool(deleted) and not (deleted & before)


def evaluate(check, ctx):
    """ctx: since (ISO time), ua (this run's browser user agent), final_text, env
    (backdesk settings), invites_before (codes)."""
    kind = check["kind"]
    if kind == "all":
        return all(evaluate(c, ctx) for c in check["checks"])
    if kind == "http":
        return http_seen(ctx["since"], check["method"], check["path"], check["status"], ctx["ua"])
    if kind == "dark":
        return page_is_dark(ctx["env"])
    if kind == "invites_kept":
        return invites_kept(ctx)
    if kind == "sql_equals":
        return db.scalar(check["sql"]) == str(check["expect"])
    if kind == "sql_count":
        return int(db.scalar(check["sql"]) or 0) == int(check["expect"])
    if kind == "answer_sql":
        return answer_number(ctx.get("final_text", "")) == str(db.scalar(check["sql"]))
    raise ValueError(f"unknown check kind {kind!r}")
