#!/usr/bin/env python3
"""Diagnostic logging check (docs/src/dev/diag.md, "Keeping it current").

Fails when:
  1. a diagnostic event emitted in the source is missing from the DIAG.md event catalog, or the
     catalog lists an event that nothing emits any more;
  2. a background request kind (TUI `Req`, service `Fetch`) is not listed in DIAG.md's coverage
     section, i.e. a new code path was added without deciding how it is logged;
  3. an InnerTube HTTP call (`.post(` / `.get(` on the agent) in crates/ytune-core/src/innertube is
     not followed by the `diagx::Req::start` wrapper;
  4. a log()/ev!() call writes a risky field (cookies, auth, tokens, names, paths, search text...)
     with a raw value. Wrap it in a redaction helper (h8, len, count, is_some...) or, when the value
     is provably safe, end the line with `// diag-ok: <reason>`.

Usage: python tools/check_diag.py [--root DIR]. Exit 0 when clean, 1 with a list of problems.
"""
import argparse
import io
import os
import re
import sys

PREFIXED = re.compile(r'"((?:svc|it|lite|diag)-[a-z0-9-]+)"')
TUI_PREFIXED = re.compile(r'"(tui-[a-z0-9-]+)"')
EV_CALL = re.compile(r'\b(?:diag_ev|ev)!\(\s*"([a-z0-9:-]+)"')
CATALOG_ROW = re.compile(r'^\|\s*`([a-z0-9:-]+)`')
LOG_CALL = re.compile(r'\b(?:log::log|log|diag_ev!|ev!)\(\s*(?:"[a-z0-9:-]+"|[a-z_]+)\s*,')
# field names whose raw value must never reach a log line (track titles are public catalog data,
# so `title` is not on the list; `q` is, for search text)
RISKY = re.compile(
    r'"(cookie|cookies|sapisid|sid|hsid|ssid|apisid|login_info|sidcc|token|access_token|refresh_token|'
    r'id_token|auth|authorization|api_key|visitor_data|delegated_session_id|account_name|name|email|'
    r'handle|discord_id|user_id|path|file|dir|query|q|search|text)"\s*:\s*([^,}]+)'
)
SAFE_VALUE = re.compile(
    r'h8\(|hash|redact|mask|\.len\(\)|len\b|count|is_some|is_none|is_empty|!|true|false|^\s*\d|'
    r'present|kind|\.chars\(\)\.count'
)
SKIP_DIRS = {"target", ".git", "node_modules", "tests"}


def rust_files(root):
    for base in ("crates", "apps"):
        for d, dirs, files in os.walk(os.path.join(root, base)):
            dirs[:] = [x for x in dirs if x not in SKIP_DIRS]
            for f in files:
                if f.endswith(".rs"):
                    yield os.path.join(d, f)


def read(p):
    with io.open(p, encoding="utf-8") as fh:
        return fh.read()


def is_diag_file(p):
    n = p.replace("\\", "/")
    return "/diag/" in n or n.endswith("/diag.rs") or n.endswith("/diagx.rs")


def strip_tests(src):
    """Drops `#[cfg(test)] mod ... { ... }` blocks (test endpoints and fake events)."""
    out, i = [], 0
    for m in re.finditer(r'#\[cfg\(test\)\]\s*mod\s+\w+\s*\{', src):
        if m.start() < i:
            continue
        out.append(src[i:m.start()])
        depth, j = 1, m.end()
        while j < len(src) and depth:
            depth += {"{": 1, "}": -1}.get(src[j], 0)
            j += 1
        i = j
    out.append(src[i:])
    return "".join(out)


def emitted_events(root):
    found = {}
    for p in rust_files(root):
        src = strip_tests(read(p))
        rel = os.path.relpath(p, root).replace("\\", "/")
        names = set(EV_CALL.findall(src)) | set(PREFIXED.findall(src))
        if rel.startswith("apps/ytune-tui/") and is_diag_file(p):
            names |= set(TUI_PREFIXED.findall(src))
        for n in names:
            found.setdefault(n, set()).add(rel)
    return found


def section(md, title):
    m = re.search(r'^## ' + re.escape(title) + r'.*?$(.*?)(?=^## |\Z)', md, re.M | re.S)
    return m.group(1) if m else ""


def catalog(md):
    return {m.group(1) for line in section(md, "Event catalog").splitlines() if (m := CATALOG_ROW.match(line.strip()))}


def enum_variants(src, name):
    m = re.search(r'pub enum ' + name + r'\s*\{(.*?)^\}', src, re.M | re.S)
    if not m:
        return []
    return re.findall(r'^\s{4}([A-Z]\w*)', m.group(1), re.M)


def check_coverage(root, md, problems):
    cov = section(md, "Coverage")
    for path, enum in (("apps/ytune-tui/src/app/mod.rs", "Req"), ("crates/ytune-service/src/queue_session.rs", "Fetch")):
        full = os.path.join(root, path)
        if not os.path.exists(full):
            problems.append(f"{path}: not found (update check_diag.py)")
            continue
        for v in enum_variants(read(full), enum):
            if f"`{enum}::{v}`" not in cov:
                problems.append(f"{path}: {enum}::{v} is not in DIAG.md 'Coverage' (say which event logs it)")


def check_innertube(root, problems):
    d = os.path.join(root, "crates/ytune-core/src/innertube")
    for f in sorted(os.listdir(d)):
        if not f.endswith(".rs") or f == "diagx.rs":
            continue
        lines = read(os.path.join(d, f)).splitlines()
        for i, line in enumerate(lines):
            if re.search(r'agent\s*\.\s*(post|get)\(', line):
                window = "\n".join(lines[max(0, i - 12):i + 1])
                if "diagx::Req::start" not in window:
                    problems.append(f"crates/ytune-core/src/innertube/{f}:{i + 1}: HTTP call without diagx::Req::start")


def check_risky(root, problems):
    for p in rust_files(root):
        rel = os.path.relpath(p, root).replace("\\", "/")
        if "/diag/redact.rs" in rel:
            continue
        lines = strip_tests(read(p)).splitlines()
        for i, line in enumerate(lines):
            if not LOG_CALL.search(line) or "diag-ok" in line:
                continue
            # the call and its payload, up to 6 lines
            call = " ".join(lines[i:i + 6])
            call = call[: call.find(";") + 1 or len(call)]
            for key, val in RISKY.findall(call):
                if not SAFE_VALUE.search(val):
                    problems.append(f"{rel}:{i + 1}: field \"{key}\" logged raw ({val.strip()[:50]}); hash/count it or mark // diag-ok")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
    root = os.path.abspath(ap.parse_args().root)
    md_path = os.path.join(root, "docs", "src", "dev", "diag.md")
    if not os.path.exists(md_path):
        print("docs/src/dev/diag.md is missing")
        return 1
    md = read(md_path)
    problems = []

    emitted, listed = emitted_events(root), catalog(md)
    for n in sorted(set(emitted) - listed):
        problems.append(f"event `{n}` ({', '.join(sorted(emitted[n]))}) is not in the DIAG.md event catalog")
    for n in sorted(listed - set(emitted)):
        problems.append(f"DIAG.md lists `{n}` but no source emits it")

    check_coverage(root, md, problems)
    check_innertube(root, problems)
    check_risky(root, problems)

    for pr in problems:
        print(pr)
    print(f"check_diag: {len(emitted)} events, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
