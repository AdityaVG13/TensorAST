#!/usr/bin/env python3
"""Freeze input-only engine corpora with the outside-repo pinned oracle.

Run explicitly; never imported or invoked by Rust tests. Existing kernel fixtures
are read-only. Upstream expected trees are discarded, not parsed or retained.
"""

from __future__ import annotations

from collections.abc import Iterator, Sequence
import hashlib
from typing import NamedTuple
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[4]
ORACLES = Path.home() / "Downloads/ts-oracles"
PINS = {
    "json": ("tree-sitter-json-c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2", "json", "v0.20.2 / c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2", "old"),
    "css": ("tree-sitter-css-98c7b3dceb24f1ee17f1322f3947e55638251c37", "css", "v0.20.0 / 98c7b3dceb24f1ee17f1322f3947e55638251c37", "old"),
    "html": ("tree-sitter-html-74cab04e10b71811a32dfdde10fd0162d55c54cc", "html", "v0.20.1 / 74cab04e10b71811a32dfdde10fd0162d55c54cc", "old"),
    "r": ("tree-sitter-r-1.3.0", "r", "1.3.0", "new"),
}
# Grammars whose pin exists only as a shared library the oracle can `dlopen`
# (`ta-oracle-new --library PATH NAME --dump2`), built from the published
# package with `cc -dynamiclib -fPIC -I src src/parser.c src/scanner.c`.
# The oracle has no `--batch` mode for a loaded library, so `freeze` writes one
# dump per fixture through `--dump2` instead.
LIBRARY = {
    "hcl": ("tree-sitter-hcl-1.1.0", "1.1.0", "libhcl110.dylib"),
    "yaml": ("tree-sitter-yaml-0.7.2", "0.7.2", "libyaml072.dylib"),
}


# A corpus row may be named after its pin (`yaml_v0_5_0`) while the oracle knows
# the grammar by its family name.
OBSERVE = {"yaml_v0_5_0": "yaml"}


def oracle(lang: str, binary: str) -> list[str]:
    """Observation command for `lang`, ending before the mode flag."""
    if lang in LIBRARY:
        return [
            str(ORACLES / f"ta-oracle-{binary}"),
            "--library",
            str(ORACLES / LIBRARY[lang][2]),
            lang,
        ]
    return [str(ORACLES / f"ta-oracle-{binary}"), OBSERVE.get(lang, lang)]


def oracle_note(lang: str, binary: str) -> str:
    if lang in LIBRARY:
        return f"`ta-oracle-{binary} --library {LIBRARY[lang][2]} {lang}`, runtime 0.27.1"
    return f"`ta-oracle-{binary}`, runtime 0.27.1"
HAND = {
    "json": {
        "service": '{\n  "service": "catalog",\n  "port": 8080,\n  "enabled": true,\n  "tags": ["search", "public"],\n  "limits": {"retries": 3, "timeout": 0.25},\n  "fallback": null\n}\n',
        "records": '[\n  {"id": 1, "name": "café", "score": -1.2e3},\n  {"id": 2, "name": "line\\nbreak", "score": 0}\n]\n',
        "package": '{"name":"sample","version":"1.0.0","scripts":{"test":"check"},"private":false}\n',
    },
    "css": {
        "layout": '/* responsive cards */\n:root { --gap: 1rem; }\n.cards { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--gap); }\n@media (max-width: 40rem) { .cards { grid-template-columns: 1fr; } }\n',
        "buttons": 'button.primary:hover, a[aria-current="page"] {\n  color: #fff; background: rgb(20, 40, 80);\n  border: 1px solid transparent; padding: .5rem 1rem;\n}\nbutton:disabled { opacity: 0.5; }\n',
        "animation": '@keyframes fade { from { opacity: 0; } to { opacity: 1; } }\n.notice::before { content: "Note: "; }\n.notice { animation: fade 250ms ease-in; margin: calc(1rem + 2px); }\n',
    },
    "html": {
        "page": '<!doctype html>\n<html lang="en"><head><title>Catalog</title></head>\n<body><main id="catalog"><h1>Catalog</h1><p>Tea &amp; coffee</p>\n<ul><li>Tea</li><li>Coffee</li></ul></main></body></html>\n',
        "form": '<form action="/search" method="get">\n  <!-- visible label -->\n  <label for="q">Search</label><input id="q" name="q" required>\n  <button type="submit">Go</button>\n</form>\n',
        "embedded": '<section class="panel"><style>.panel { color: navy; }</style>\n<script>const state = {ready: true};</script><br><img src="icon.png" alt="Icon">\n<custom-card data-id="42">Ready</custom-card></section>\n',
    },
    "r": {
        "summary": '# Summarize measurements by group\nmeasurements <- data.frame(group = c("a", "a", "b"), value = c(2, 4, 9))\nresult <- aggregate(value ~ group, data = measurements, FUN = mean)\nprint(result)\n',
        "function": 'weighted_mean <- function(x, weights = rep(1, length(x))) {\n  stopifnot(length(x) == length(weights))\n  keep <- !is.na(x) & !is.na(weights)\n  sum(x[keep] * weights[keep]) / sum(weights[keep])\n}\nweighted_mean(c(1, 3, NA), c(1, 2, 1))\n',
        "control": 'totals <- numeric(5)\nfor (i in seq_along(totals)) {\n  if (i %% 2 == 0) { totals[i] <- i^2 } else { totals[i] <- -i }\n}\nwhile (sum(totals) < 10) totals <- totals + 1\n',
        "model": 'fit <- lm(mpg ~ wt + factor(cyl), data = mtcars)\ncoefficients <- coef(fit)\npredicted <- predict(fit, newdata = head(mtcars))\nlist(coefficients = coefficients, predicted = predicted)\n',
        "lists": 'config <- list(host = "localhost", ports = c(8000L, 8001L), enabled = TRUE)\nconfig$ports <- config$ports[config$ports > 8000L]\nnames(config) <- c("host", "ports", "enabled")\nconfig[["enabled"]] && length(config$ports) > 0L\n',
        "closures": 'make_counter <- function(start = 0L) {\n  value <- start\n  function(step = 1L) { value <<- value + step; value }\n}\ncounter <- make_counter()\nvapply(seq_len(3), function(i) counter(i), integer(1))\n',
    },
}


class FrozenInput(NamedTuple):
    stem: str
    suffix: str
    origin: str
    data: bytes


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def observe(lang: str, binary: str, data: bytes) -> bytes:
    run = subprocess.run(
        oracle(lang, binary) + ["--dump2"],
        input=data, capture_output=True, check=True,
    )
    if not run.stdout.startswith(b"TSDUMP/2\n"):
        raise RuntimeError(f"{lang}: oracle did not produce TSDUMP/2")
    return run.stdout


def clean(dump: bytes) -> bool:
    for row in dump.decode("utf-8").splitlines()[1:]:
        cols = row.split("\t")
        if len(cols) != 15:
            raise RuntimeError(f"malformed oracle row: {row}")
        if "+" in cols[11:14]:
            return False
    return True


def input_sections(path: Path) -> Iterator[tuple[int, int, bytes]]:
    """Retain only text after a heading pair and before its input separator."""
    state = "seek"
    body: list[bytes] = []
    case, start = 0, 0
    with path.open("rb") as stream:
        for number, line in enumerate(stream, 1):
            heading = re.fullmatch(rb"={3,}\s*", line) is not None
            if state == "seek":
                if heading:
                    state = "title"
            elif state == "title":
                if heading:
                    state, body, start = "input", [], number + 1
                    case += 1
            elif re.fullmatch(rb"-{3,}\s*", line):
                yield case, start, b"".join(body)
                state, body = "seek", []
            else:
                body.append(line)
    if state == "input":
        raise RuntimeError(f"unterminated input section: {path}:{start}")


def freeze(
    lang: str,
    pin: str,
    binary: str,
    sources: Sequence[FrozenInput],
    upstream_note: str,
    *,
    directory: str = "v1",
    malformed: bool = False,
    grammar: str | None = None,
) -> None:
    grammar = grammar or lang
    dest = ROOT / f"corpora/engine-{lang}-{directory}"
    dest.mkdir(parents=True, exist_ok=True)
    rows: list[str] = []
    skipped = 0
    extensions: set[str] = set()
    for stem, suffix, origin, data in sources:
        if not data.strip() or (not malformed and not clean(observe(lang, binary, data))):
            skipped += 1
            continue
        target = dest / f"{stem}.{suffix}"
        if target.exists() and target.read_bytes() != data:
            raise RuntimeError(f"refusing to change frozen input: {target}")
        target.write_bytes(data)
        rows.append(f"{stem}\t{origin}\t{sha(data)}\n")
        extensions.add(suffix)
    if lang in LIBRARY:
        for stem, suffix, _origin, data in sources:
            target = dest / f"{stem}.{suffix}"
            if target.exists():
                target.with_suffix(".ts2").write_bytes(observe(lang, binary, data))
    else:
        for suffix in sorted(extensions):
            # The actual frozen outputs always come from the requested batch2 mode.
            subprocess.run(
                oracle(lang, binary) + ["--batch2", str(dest), suffix],
                check=True, capture_output=True,
            )
    for stem, suffix, origin, data in sources:
        if (dest / f"{stem}.{suffix}").exists():
            dump = (dest / f"{stem}.ts2").read_bytes()
            if (malformed or clean(dump)) and dump != observe(lang, binary, data):
                raise RuntimeError(f"not an exact frozen oracle dump: {stem}")
    (dest / "MANIFEST.tsv").write_text("stem\torigin\tsha256\n" + "".join(sorted(rows)))
    if lang in LIBRARY:
        commands = "\n".join(
            f"~/Downloads/ts-oracles/ta-oracle-{binary} --library {LIBRARY[lang][2]} {lang} --dump2 "
            f"< corpora/engine-{lang}-{directory}/{stem}.{suffix} > corpora/engine-{lang}-{directory}/{stem}.ts2"
            for stem, suffix, _origin, _data in sources
            if (dest / f"{stem}.{suffix}").exists()
        )
    else:
        commands = "\n".join(
            f"~/Downloads/ts-oracles/ta-oracle-{binary} {OBSERVE.get(lang, lang)} --batch2 "
            f"corpora/engine-{lang}-{directory} {suffix}"
            for suffix in sorted(extensions)
        )
    grammar_sha = sha((ROOT / f"grammars/{grammar}/grammar.json").read_bytes())
    (dest / "README.md").write_text(
        f"# {lang} engine parity corpus v1\n\n"
        f"Pin: tree-sitter-{lang} {pin}; {oracle_note(lang, binary)}.\n"
        f"Grammar SHA-256: `{grammar_sha}` (vendored `grammars/{grammar}/grammar.json`).\n\n"
        f"{len(rows)} inputs; {skipped} empty or excluded candidates.\n"
        f"{upstream_note}\n"
        "Input bytes include corpus framing whitespace; expected upstream trees are never retained.\n"
        "`MANIFEST.tsv` records stem, input origin (including line), and input SHA-256.\n"
        "Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs\n"
        f"retain the MIT notice in `../../grammars/{grammar}/LICENSE`.\n\n"
        f"Frozen command (from repository root):\n```sh\n{commands}\n```\n"
        "Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.\n"
        "It uses only grammar data, corpus input sections, and the external oracle;\n"
        "Rust parity tests never invoke an oracle or regenerate their expectations.\n"
    )
    print(f"{lang} {directory}: froze {len(rows)} inputs, excluded {skipped}")


def new_corpora() -> None:
    for lang, (directory, ext, pin, binary) in PINS.items():
        upstream = ORACLES / directory / "test/corpus"
        sources: list[FrozenInput] = []
        for path in sorted(upstream.rglob("*.txt")) if upstream.is_dir() else []:
            relative = path.relative_to(upstream)
            prefix = re.sub(r"[^a-zA-Z0-9]+", "_", str(relative.with_suffix("")))
            for case, line, data in input_sections(path):
                origin = f"~/Downloads/ts-oracles/{directory}/test/corpus/{relative}:{line} input #{case}"
                sources.append(FrozenInput(f"up_{prefix}_{case:03}", ext, origin, data))
        for name, source in HAND[lang].items():
            sources.append(FrozenInput(f"hand_{name}", ext, f"handwritten engine-v1 {lang}/{name}", source.encode()))
        note = f"Input sections from local `{upstream}` plus realistic handwritten files."
        if not upstream.is_dir():
            note = "The local pinned package has no `test/corpus`; all inputs are realistic handwritten files."
        freeze(lang, pin, binary, sources, note)


def check_heldouts() -> None:
    for lang, short, extensions in [
        ("go", "go", {"go"}),
        ("javascript", "js", {"js", "jsx"}),
        ("python", "python", {"py", "pyi"}),
    ]:
        directory = ROOT / f"corpora/kernel-{short}-heldout-v1"
        inputs = sorted(p for p in directory.iterdir() if p.suffix[1:] in extensions)
        if not inputs:
            raise RuntimeError(f"missing heldout inputs: {directory}")
        matching = sum(observe(lang, "new", p.read_bytes()) == p.with_suffix(".ts2").read_bytes() for p in inputs)
        print(f"{lang}: existing heldout A-pin oracle equality {matching}/{len(inputs)}")
        if matching != len(inputs):
            sources = [
                FrozenInput(p.stem, p.suffix[1:], str(p.relative_to(ROOT)), p.read_bytes())
                for p in inputs
            ]
            freeze(lang, "0.25.0", "new", sources,
                   "Inputs reused byte-identically from the kernel heldout corpus; its old dumps differ from the A pin.")


def audit() -> None:
    """Read-only byte/hash/oracle audit; never compile the engine."""
    origins = {lang: ORACLES / pin[0] for lang, pin in PINS.items()}
    origins.update({
        "lua": ORACLES / "tree-sitter-lua-0.5.0",
        "toml": ORACLES / "tree-sitter-toml-474fbbec27e27d76b45aeaf9191e8acb13a699e2",
    })
    registry = Path.home() / ".cargo/registry/src/index.crates.io-1949cf8c6b5b557f"
    for lang in ("go", "python", "javascript"):
        origins[lang] = registry / f"tree-sitter-{lang}-0.25.0"
    for lang, origin in origins.items():
        vendored = ROOT / "grammars" / lang / "grammar.json"
        if vendored.read_bytes() != (origin / "src" / "grammar.json").read_bytes():
            raise RuntimeError(f"not byte-identical: {vendored}")
    print(f"grammar data: all {len(origins)} grammar.json files byte-identical to pinned origins")
    index = (ROOT / "grammars/parity-corpora.tsv").read_text().splitlines()[1:]
    total = 0
    for row in index:
        lang, directory_name, suffixes, count = row.split("\t")
        directory = ROOT / directory_name
        inputs = sorted(p for p in directory.iterdir() if p.suffix[1:] in suffixes.split(","))
        if len(inputs) != int(count):
            raise RuntimeError(f"{lang}: corpus input count changed")
        manifest: dict[str, str] = {}
        for line in (directory / "MANIFEST.tsv").read_text().splitlines()[1:]:
            stem, _origin, digest = line.split("\t")
            manifest[stem] = digest
        binary = "old" if lang in ("json", "toml", "css", "html") else "new"
        for path in inputs:
            if sha(path.read_bytes()) != manifest[path.stem]:
                raise RuntimeError(f"manifest digest differs: {path}")
            if observe(lang, binary, path.read_bytes()) != path.with_suffix(".ts2").read_bytes():
                raise RuntimeError(f"frozen dump differs from pinned oracle: {path}")
        total += len(inputs)
        print(f"{lang}: {len(inputs)} hashes and frozen dumps match ta-oracle-{binary}")
    print(f"audit: {total} corpus inputs; no engine build or test invoked")


if __name__ == "__main__":
    if sys.argv[1:] == ["--audit"]:
        audit()
    elif sys.argv[1:]:
        raise SystemExit("usage: freeze_corpora.py [--audit]")
    else:
        new_corpora()
        check_heldouts()
