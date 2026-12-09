#!/usr/bin/env python3
"""Executable invariant linter for TensorAST.

Turns architectural laws from docs/architecture/README.md and docs/architecture/layers.md
into fast mechanical checks that run in <0.5s.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import subprocess
import sys

FORBIDDEN_FILENAMES: tuple[str, ...] = (
    "_v2.rs",
    "improved.rs",
    "new_version.rs",
    "final_final.rs",
)

# Forbidden per-language string literals inside crates/tensor-engine/src/**/*.rs
# outside comments and #[cfg(test)] items.
FORBIDDEN_LANG_LITERALS: frozenset[str] = frozenset(
    {
        "bash",
        "c",
        "c_sharp",
        "cpp",
        "csharp",
        "css",
        "dart",
        "elixir",
        "go",
        "haskell",
        "hcl",
        "html",
        "java",
        "javascript",
        "json",
        "julia",
        "kotlin",
        "lua",
        "moonbit",
        "ocaml",
        "ocaml_interface",
        "ocaml_type",
        "perl",
        "php",
        "postfix",
        "python",
        "r",
        "ruby",
        "rust",
        "scala",
        "swift",
        "toml",
        "tsx",
        "typescript",
        "yaml",
        "zig",
    }
)

LANG_LIT_RE = re.compile(r'"([a-zA-Z_][a-zA-Z0-9_-]*)"')
MD_LINK_RE = re.compile(r"\[[^\]]+\]\(([^)#\s]+)(?:#[^)\s]+)?\)")
HTML_LINK_RE = re.compile(r'\b(?:href|src|srcset)="([^"#\s]+)(?:#[^"\s]+)?"')

# Strict crate DAG matching docs/architecture/layers.md (L0..L13).
# Edge u -> v in ALLOWED_DEPS[u] is allowed only if documented here.
LAYER_ORDER: dict[str, int] = {
    "tensor-digest": 0,
    "tensor-vault": 0,
    "tensor-epoch": 0,
    "tensor-engine": 1,
    "tensor-syntax": 6,
    "tensor-identity": 7,
    "tensor-index": 8,
    "tensor-adapter": 8,
    "tensor-relation": 9,
    "tensor-receipt": 10,
    "tensor-lens": 11,
    "tensor-cache": 12,
    "tensor-codemode": 13,
    "tensor-node": 13,
    "tensor-measure": 99,
}

EXTRA_FORBIDDEN_CALLS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("forbidden unsafe keyword", re.compile(r"\bunsafe\b")),
    ("forbidden .unwrap()", re.compile(r"\.unwrap\(")),
    ("forbidden stdout/stderr print macro", re.compile(r"\b(?:println|eprintln|dbg)!")),
    (
        "forbidden thread/process/daemon spawn",
        re.compile(r"\b(?:thread::spawn|tokio::spawn|Command::new)\b"),
    ),
    ("forbidden tensor_syntax ref in engine", re.compile(r"\btensor_syntax\b")),
)


@dataclass(frozen=True)
class Violation:
    rule: str
    location: str
    detail: str


def iter_non_test_rust_lines(path: Path) -> list[tuple[int, str]]:
    """Return non-comment lines before the first `#[cfg(test)]` block."""
    out: list[tuple[int, str]] = []
    in_block_comment = False
    for lineno, raw in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
        stripped = raw.strip()
        if stripped == "#[cfg(test)]":
            break
        if in_block_comment:
            if "*/" in stripped:
                in_block_comment = False
            continue
        if stripped.startswith("/*"):
            if "*/" not in stripped:
                in_block_comment = True
            continue
        if stripped.startswith("//"):
            continue
        code_part = stripped.split("//", 1)[0]
        if code_part:
            out.append((lineno, code_part))
    return out


def check_cargo_tree_sitter_and_layers(root: Path, violations: list[Violation]) -> None:
    crates_dir = root / "crates"
    manifests: list[Path] = []
    root_manifest = root / "Cargo.toml"
    if root_manifest.is_file():
        manifests.append(root_manifest)
    if crates_dir.is_dir():
        for p in sorted(crates_dir.iterdir()):
            ct = p / "Cargo.toml"
            if ct.is_file():
                manifests.append(ct)

    for mf in manifests:
        text = mf.read_text(encoding="utf-8", errors="replace")
        rel = mf.relative_to(root).as_posix()
        for line in text.splitlines():
            s = line.strip()
            if s.startswith("#"):
                continue
            if "tree-sitter" in s or "tree_sitter" in s:
                violations.append(Violation("no-tree-sitter", rel, s))
        if mf.parent.parent == crates_dir:
            crate_name = mf.parent.name
            my_layer = LAYER_ORDER.get(crate_name)
            if my_layer is None:
                continue
            deps = set(re.findall(r"(tensor-[a-z-]+)\s*=", text))
            if crate_name == "tensor-engine" and "tensor-syntax" in deps:
                violations.append(
                    Violation("layer-dag", rel, "tensor-engine must not depend on tensor-syntax")
                )
            for dep in sorted(deps):
                if dep == crate_name:
                    continue
                dep_layer = LAYER_ORDER.get(dep)
                if dep_layer is not None and my_layer < 99 and dep_layer > my_layer:
                    violations.append(
                        Violation(
                            "layer-dag",
                            rel,
                            f"{crate_name} (L{my_layer}) depends upward on {dep} (L{dep_layer})",
                        )
                    )
            if crate_name == "tensor-index" and "tensor-adapter" in deps:
                violations.append(
                    Violation("layer-dag", rel, "tensor-index must not depend on tensor-adapter")
                )

    lock = root / "Cargo.lock"
    if lock.is_file():
        for line in lock.read_text(encoding="utf-8", errors="replace").splitlines():
            if 'name = "tree-sitter' in line:
                violations.append(Violation("no-tree-sitter", "Cargo.lock", line.strip()))


def check_engine_source(root: Path, violations: list[Violation]) -> None:
    engine_src = root / "crates" / "tensor-engine" / "src"
    if not engine_src.is_dir():
        return

    subtype_in_parse = 0
    for rs in sorted(engine_src.rglob("*.rs")):
        rel = rs.relative_to(root).as_posix()
        is_parse = "/src/parse/" in f"/{rel}"
        for lineno, line in iter_non_test_rust_lines(rs):
            for rule_name, pattern in EXTRA_FORBIDDEN_CALLS:
                if pattern.search(line):
                    violations.append(Violation(rule_name, f"{rel}:{lineno}", line[:100]))
            if "has_subtype_table" in line and is_parse:
                subtype_in_parse += 1
            for match in LANG_LIT_RE.finditer(line):
                lit = match.group(1).lower()
                if lit in FORBIDDEN_LANG_LITERALS:
                    violations.append(
                        Violation(
                            "zero-per-language-literal",
                            f"{rel}:{lineno}",
                            f'forbidden language string "{match.group(1)}"',
                        )
                    )

    # Zero subtype checks allowed in parse/.
    if subtype_in_parse != 0:
        violations.append(
            Violation(
                "no-new-subtype-proxy",
                "crates/tensor-engine/src/parse",
                f"expected 0 has_subtype_table calls in parse/, found {subtype_in_parse}",
            )
        )


def check_file_hygiene(root: Path, violations: list[Violation]) -> None:
    crates_dir = root / "crates"
    if crates_dir.is_dir():
        for rs in sorted(crates_dir.rglob("*.rs")):
            name = rs.name
            if any(name.endswith(sfx) for sfx in FORBIDDEN_FILENAMES):
                violations.append(
                    Violation("forbidden-filename", rs.relative_to(root).as_posix(), name)
                )
    grammars_dir = root / "grammars"
    if grammars_dir.is_dir():
        for nt in sorted(grammars_dir.rglob("node-types.json")):
            violations.append(
                Violation("no-node-types-json", nt.relative_to(root).as_posix(), "remove node-types.json")
            )


def check_docs(root: Path, violations: list[Violation]) -> None:
    doc_paths: list[Path] = []
    for rel_md in ("README.md", "CONTRIBUTING.md", "NOTICE.md", "THIRD-PARTY-GRAMMARS.md", "docs/BENCHMARKS.md", "docs/KNOWN_ISSUES.md", "docs/ROADMAP.md"):
        p = root / rel_md
        if p.is_file():
            doc_paths.append(p)
    for sub in ("architecture", "known-issues"):
        sub_dir = root / "docs" / sub
        if sub_dir.is_dir():
            doc_paths.extend(sorted(sub_dir.glob("*.md")))
    crates_dir = root / "crates"
    if crates_dir.is_dir():
        doc_paths.extend(sorted(crates_dir.glob("*/CONTRACT.md")))

    in_repo_links: list[tuple[str, str, str]] = []
    for md_path in doc_paths:
        md_name = md_path.relative_to(root).as_posix()
        in_code_fence = False
        for lineno, line in enumerate(md_path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            if line.strip().startswith("```"):
                in_code_fence = not in_code_fence
                continue
            if in_code_fence:
                continue
            targets = [m.group(1) for m in MD_LINK_RE.finditer(line)]
            targets.extend(m.group(1) for m in HTML_LINK_RE.finditer(line))
            for target in targets:
                if "://" in target or target.startswith(("mailto:", "#", "data:")):
                    continue
                resolved = (md_path.parent / target).resolve()
                if not resolved.exists():
                    violations.append(
                        Violation(
                            "dead-doc-link",
                            f"{md_name}:{lineno}",
                            f"missing target: {target}",
                        )
                    )
                    continue
                try:
                    rel_target = resolved.relative_to(root).as_posix()
                except ValueError:
                    continue
                if rel_target:
                    in_repo_links.append((f"{md_name}:{lineno}", target, rel_target))

    if in_repo_links and (root / ".git").exists():
        unique_rels = sorted({rel for _, _, rel in in_repo_links})
        chk = subprocess.run(
            ["git", "-C", str(root), "check-ignore", "--stdin"],
            input="\n".join(unique_rels) + "\n",
            capture_output=True,
            text=True,
            check=False,
        )
        ignored = {line.strip() for line in chk.stdout.splitlines() if line.strip()}
        for loc, raw_target, rel_target in in_repo_links:
            if rel_target in ignored:
                violations.append(
                    Violation(
                        "gitignored-doc-link",
                        loc,
                        f"target resolves to gitignored path {rel_target}: {raw_target}",
                    )
                )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check TensorAST executable invariants")
    parser.add_argument("--root", default=".", help="Workspace root directory")
    parser.add_argument(
        "--strict-docs",
        action="store_true",
        help="Accepted for compatibility; doc pointer and dead-link checks are always enabled",
    )
    args = parser.parse_args(argv)
    root = Path(args.root).resolve()

    violations: list[Violation] = []
    check_cargo_tree_sitter_and_layers(root, violations)
    check_engine_source(root, violations)
    check_file_hygiene(root, violations)
    check_docs(root, violations)

    if violations:
        for v in violations:
            print(f"FAIL [{v.rule}] {v.location}: {v.detail}", file=sys.stderr)
        print(f"{len(violations)} invariant violation(s) found.", file=sys.stderr)
        return 1
    print("OK: all TensorAST code+docs invariants passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
