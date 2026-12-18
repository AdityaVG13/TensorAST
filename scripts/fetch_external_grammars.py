#!/usr/bin/env python3
"""Fetch the pinned external grammar specifications for the transfer panel.

The opt-in replays in `crates/tensor-syntax/tests/roster/recovery_pins/external.rs`
read `<cache>/<package>/src/grammar.json` and refuse any file whose SHA-256 is not
the one pinned in the sample tables. This script builds that cache:

* `external-10.tsv`: each package name is `<crate>-<version>`; the JSON comes from
  that crate's published archive on crates.io (`src/grammar.json` inside it).
* `external-90.sources.tsv`: each row pins a raw URL at a repository revision.

Only `grammar.json` is written. Nothing is compiled or linked, and a file that
already matches its pinned hash is not downloaded again. Any hash mismatch, a
missing file in an archive or a failed download exits non-zero.

    python3 scripts/fetch_external_grammars.py /path/to/cache
    TA_GRAMMAR_CACHE=/path/to/cache cargo test --locked -p tensor-syntax \
        --profile test-fast --test roster -- --ignored external_grammar_transfer \
        extended_grammar_transfer
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import re
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CORPUS = ROOT / "corpora" / "engine-recovery-v1"
CRATES = "https://static.crates.io/crates/{name}/{name}-{version}.crate"


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def download(url: str) -> bytes:
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except OSError as error:
            if attempt == 3:
                raise RuntimeError(f"{url}: {error}") from error
            time.sleep(2**attempt)
    raise AssertionError("unreachable")


def split_crate(package: str) -> tuple[str, str]:
    name, _, version = package.rpartition("-")
    if not name or not version[:1].isdigit():
        raise ValueError(f"{package}: expected <crate>-<version>")
    return name, version


def from_crate(package: str) -> bytes:
    name, version = split_crate(package)
    archive = download(CRATES.format(name=name, version=version))
    member = f"{package}/src/grammar.json"
    with tarfile.open(fileobj=io.BytesIO(gzip.decompress(archive)), mode="r:") as tar:
        try:
            handle = tar.extractfile(member)
        except KeyError:
            handle = None
        if handle is None:
            raise RuntimeError(f"{package}: archive has no {member}")
        return handle.read()


def pins(size: int) -> dict[str, str]:
    rows: dict[str, str] = {}
    table = CORPUS / f"external-{size}.tsv"
    for line in table.read_text(encoding="utf-8").splitlines()[1:]:
        package, digest = line.split("\t")[:2]
        if rows.setdefault(package, digest) != digest:
            raise ValueError(f"{package}: conflicting grammar hashes")
    if len(rows) != size:
        raise ValueError(f"{table}: expected {size} packages")
    return rows


def manifest() -> list[tuple[str, str, str | None]]:
    """(package, pinned sha256, source URL or None for a crates.io archive)."""
    rows: dict[str, tuple[str, str | None]] = {p: (d, None) for p, d in pins(10).items()}
    missing = pins(90)
    for line in (CORPUS / "external-90.sources.tsv").read_text().splitlines()[1:]:
        _, package, digest, url = line.split("\t")
        if package in rows or missing.pop(package, None) != digest or not url:
            raise ValueError(f"{package}: duplicate or inconsistent source pin")
        rows[package] = (digest, url)
    if missing:
        raise ValueError(f"missing sources: {sorted(missing)}")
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
            data = download(url) if url else from_crate(package)
        except (RuntimeError, ValueError, tarfile.TarError, OSError) as error:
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
