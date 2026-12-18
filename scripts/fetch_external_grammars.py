#!/usr/bin/env python3
"""Fetch the pinned external grammar specifications for the transfer panel.

The opt-in replays in `crates/tensor-syntax/tests/roster/recovery_pins/external.rs`
read `<cache>/<package>/src/grammar.json` and refuse any file whose SHA-256 is not
the one pinned in the sample tables. This script builds that cache:

* `external-10.sources.tsv`: each row pins a raw URL at a repository commit.
* `external-90.sources.tsv`: each row pins a raw URL at a repository commit.

Only `grammar.json` is written. Nothing is compiled or linked, and a file that
already matches its pinned hash is not downloaded again. Any hash mismatch or
failed download exits non-zero.

    python3 scripts/fetch_external_grammars.py /path/to/cache
    TA_GRAMMAR_CACHE=/path/to/cache cargo test --locked -p tensor-syntax \
        --profile test-fast --test roster -- --ignored external_grammar_transfer \
        extended_grammar_transfer
"""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CORPUS = ROOT / "corpora" / "engine-recovery-v1"
USER_AGENT = "TensorAST"
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
RAW_SOURCE_URL_RE = re.compile(
    r"^https://raw\.githubusercontent\.com/([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)/([0-9a-f]{40})/([A-Za-z0-9._/@+-]+)$"
)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _validate_url(package: str, url: str) -> None:
    match = RAW_SOURCE_URL_RE.match(url)
    if not match:
        raise ValueError(
            f"{package}: source URL must be a pinned raw.githubusercontent.com commit URL: {url!r}"
        )
    owner, repo, _rev, relpath = match.groups()
    segments = relpath.split("/")
    if (
        owner in (".", "..")
        or repo in (".", "..")
        or relpath.startswith("/")
        or relpath.endswith("/")
        or any(not seg or seg in (".", "..") for seg in segments)
    ):
        raise ValueError(f"{package}: unsafe path segments in source URL: {url!r}")


def download(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    for attempt in range(4):
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return response.read()
        except OSError as error:
            if attempt == 3:
                raise RuntimeError(f"{url}: {error}") from error
            time.sleep(2**attempt)
    raise AssertionError("unreachable")


def pins(size: int) -> dict[str, str]:
    rows: dict[str, str] = {}
    table = CORPUS / f"external-{size}.tsv"
    for line in table.read_text(encoding="utf-8").splitlines()[1:]:
        if not line.strip():
            continue
        package, digest = line.split("\t")[:2]
        if not _SHA256_RE.match(digest):
            raise ValueError(f"{table}: {package}: invalid SHA-256 {digest!r}")
        if rows.setdefault(package, digest) != digest:
            raise ValueError(f"{package}: conflicting grammar hashes")
    if len(rows) != size:
        raise ValueError(f"{table}: expected {size} packages")
    return rows


def manifest() -> list[tuple[str, str, str]]:
    """(package, pinned sha256, raw source URL) across external-10 and external-90."""
    rows: dict[str, tuple[str, str]] = {}
    missing_10 = pins(10)
    lines_10 = (CORPUS / "external-10.sources.tsv").read_text(encoding="utf-8").splitlines()
    if not lines_10 or lines_10[0].split("\t") != ["package", "grammar_sha256", "source"]:
        raise ValueError("external-10.sources.tsv: unexpected header")
    for line in lines_10[1:]:
        if not line.strip():
            continue
        parts = line.split("\t")
        if len(parts) != 3:
            raise ValueError(f"external-10.sources.tsv: expected 3 columns, got {len(parts)}: {line!r}")
        package, digest, url = parts
        _validate_url(package, url)
        if package in rows or missing_10.pop(package, None) != digest:
            raise ValueError(f"{package}: duplicate or inconsistent source pin")
        rows[package] = (digest, url)
    if missing_10:
        raise ValueError(f"missing external-10 sources: {sorted(missing_10)}")

    missing_90 = pins(90)
    lines_90 = (CORPUS / "external-90.sources.tsv").read_text(encoding="utf-8").splitlines()
    if not lines_90 or lines_90[0].split("\t") != ["cohort", "package", "grammar_sha256", "source"]:
        raise ValueError("external-90.sources.tsv: unexpected header")
    for line in lines_90[1:]:
        if not line.strip():
            continue
        parts = line.split("\t")
        if len(parts) != 4:
            raise ValueError(f"external-90.sources.tsv: expected 4 columns, got {len(parts)}: {line!r}")
        _, package, digest, url = parts
        _validate_url(package, url)
        if package in rows or missing_90.pop(package, None) != digest:
            raise ValueError(f"{package}: duplicate or inconsistent source pin")
        rows[package] = (digest, url)
    if missing_90:
        raise ValueError(f"missing external-90 sources: {sorted(missing_90)}")

    return [(package, digest, url) for package, (digest, url) in rows.items()]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("cache", type=Path, help="directory to fill (TA_GRAMMAR_CACHE)")
    args = parser.parse_args()
    failures = 0
    fetched = kept = 0
    for package, digest, url in manifest():
        if not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9._-]*", package):
            raise ValueError(f"invalid package directory: {package!r}")
        target = args.cache / package / "src" / "grammar.json"
        if any(path.is_symlink() for path in (target.parent.parent, target.parent, target)):
            raise ValueError(f"{package}: refusing a linked cache path")
        if not target.resolve().is_relative_to(args.cache.resolve()):
            raise ValueError(f"{package}: path outside the cache")
        if target.is_file() and sha256(target.read_bytes()) == digest:
            kept += 1
            continue
        try:
            data = download(url)
        except (RuntimeError, ValueError, OSError) as error:
            print(f"error: {error}", file=sys.stderr)
            failures += 1
            continue
        actual = sha256(data)
        if actual != digest:
            print(f"error: {package}: sha256 {actual}, pinned {digest}", file=sys.stderr)
            failures += 1
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=target.parent) as directory:
            staged = Path(directory) / target.name
            staged.write_bytes(data)
            staged.replace(target)
        fetched += 1
    print(f"external grammars: {fetched} fetched, {kept} already present, {failures} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
