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
import tomllib

FORBIDDEN_FILENAMES: tuple[str, ...] = (
    "_v2.rs",
    "improved.rs",
    "new_version.rs",
    "final_final.rs",
)

# Static non-catalog language string literals banned inside
# crates/tensor-engine/src/**/*.rs outside comments and #[cfg(test)] items.
STATIC_FORBIDDEN_LANG_LITERALS: frozenset[str] = frozenset({"postfix", "proto"})

LANG_LIT_RE = re.compile(r'"([a-zA-Z_][a-zA-Z0-9_-]*)"')
MD_LINK_RE = re.compile(r"\[[^\]]+\]\(([^)#\s]+)(?:#[^)\s]+)?\)")
HTML_LINK_RE = re.compile(r'\b(?:href|src|srcset)="([^"#\s]+)(?:#[^"\s]+)?"')

# Strict crate DAG matching docs/architecture/layers.md (L0..L13).
# Edge u -> v in ALLOWED_DEPS[u] is allowed only if documented here.
LAYER_ORDER: dict[str, int] = {
    "tensor-digest": 0,
    "tensor-json": 0,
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
    "tensor-ffi": 13,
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


_COMMIT_SHA_RE = re.compile(r"^[0-9a-f]{40}$")
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
_SAFE_REPO_RE = re.compile(r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
_EXT_SOURCE_URL_RE = re.compile(
    r"^https://raw\.githubusercontent\.com/([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)/([0-9a-f]{40})/([A-Za-z0-9._/@+-]+)$"
)


def _is_safe_repo(repo: str) -> bool:
    if not _SAFE_REPO_RE.match(repo):
        return False
    owner, name = repo.split("/")
    return owner not in (".", "..") and name not in (".", "..")


def _is_safe_upstream_path(path: str) -> bool:
    if not path or path.startswith("/") or path.endswith("/") or "\\" in path:
        return False
    if any(ord(c) <= 0x20 or ord(c) == 0x7F or c in "?#%" for c in path):
        return False
    return all(seg and seg not in (".", "..") for seg in path.split("/"))


def _is_safe_ext_source_url(url: str) -> bool:
    match = _EXT_SOURCE_URL_RE.match(url)
    if not match:
        return False
    owner, repo, _rev, relpath = match.groups()
    return owner not in (".", "..") and repo not in (".", "..") and _is_safe_upstream_path(relpath)


def _has_forbidden_registry_host(line: str) -> bool:
    low = line.lower()
    return "static.crates.io" in low or "registry.npmjs.org" in low


def check_recipe_sources(root: Path, violations: list[Violation]) -> None:
    recipe_sources_by_name: dict[str, set[tuple[str, str]]] = {}
    recipes_dir = root / "recipes"
    if recipes_dir.is_dir():
        recipe_files = sorted(recipes_dir.glob("*.recipe"))
        if not recipe_files:
            violations.append(
                Violation(
                    "no-tree-sitter-recipe-source",
                    "recipes",
                    "recipes/ contains no .recipe files",
                )
            )
        for rpath in recipe_files:
            rel = rpath.relative_to(root).as_posix()
            sources: set[tuple[str, str]] = set()
            has_non_bundled = False
            for lineno, raw in enumerate(
                rpath.read_text(encoding="utf-8", errors="replace").splitlines(), 1
            ):
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                if _has_forbidden_registry_host(line):
                    violations.append(
                        Violation("no-package-registry-url", f"{rel}:{lineno}", line[:100])
                    )
                words = line.split()
                if words[0] == "source":
                    if (
                        len(words) != 4
                        or words[1] != "git"
                        or not _is_safe_repo(words[2])
                        or not _COMMIT_SHA_RE.match(words[3])
                    ):
                        violations.append(
                            Violation("pinned-git-sha-recipe-source", f"{rel}:{lineno}", line)
                        )
                    else:
                        sources.add((words[2], words[3]))
                elif words[0] == "file":
                    want_len = 5 if len(words) >= 2 and words[1] == "query" else 4
                    if len(words) != want_len:
                        violations.append(
                            Violation("recipe-file-arity", f"{rel}:{lineno}", line)
                        )
                        continue
                    path_tok = words[3] if want_len == 5 else words[2]
                    if path_tok.startswith("@"):
                        bundled = path_tok[1:]
                        if (
                            not bundled
                            or bundled.startswith(".")
                            or any(
                                ord(c) <= 0x20 or ord(c) == 0x7F or c in "/\\?#%"
                                for c in bundled
                            )
                        ):
                            violations.append(
                                Violation("recipe-file-path", f"{rel}:{lineno}", line)
                            )
                    else:
                        has_non_bundled = True
                        if not _is_safe_upstream_path(path_tok):
                            violations.append(
                                Violation("recipe-file-path", f"{rel}:{lineno}", line)
                            )
            if has_non_bundled and not sources:
                violations.append(
                    Violation(
                        "pinned-git-sha-recipe-source",
                        rel,
                        "recipe has non-bundled files but no valid `source git` line",
                    )
                )
            recipe_sources_by_name[rpath.stem] = sources

    scripts_dir = root / "scripts"
    if scripts_dir.is_dir():
        for script in sorted(scripts_dir.rglob("*")):
            if not script.is_file() or script.suffix not in (".py", ".sh", ".js"):
                continue
            if "__pycache__" in script.parts or script.name == "check_invariants.py":
                continue
            rel_script = script.relative_to(root).as_posix()
            for lineno, raw in enumerate(
                script.read_text(encoding="utf-8", errors="replace").splitlines(), 1
            ):
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                if _has_forbidden_registry_host(line):
                    violations.append(
                        Violation("no-package-registry-url", f"{rel_script}:{lineno}", line[:100])
                    )

    crates_dir = root / "crates"
    if crates_dir.is_dir():
        for crate_src in sorted(crates_dir.glob("*/src")):
            if not crate_src.is_dir():
                continue
            for rs in sorted(crate_src.rglob("*.rs")):
                rel = rs.relative_to(root).as_posix()
                for lineno, line in iter_non_test_rust_lines(rs):
                    if _has_forbidden_registry_host(line):
                        violations.append(
                            Violation("no-package-registry-url", f"{rel}:{lineno}", line[:100])
                        )

    corpus_dir = root / "corpora" / "engine-recovery-v1"
    all_seen_pkgs: set[str] = set()
    for pin_name, src_name, expected_cols, expected_header, pkg_idx, dig_idx in (
        (
            "external-10.tsv",
            "external-10.sources.tsv",
            3,
            ["package", "grammar_sha256", "source"],
            0,
            1,
        ),
        (
            "external-90.tsv",
            "external-90.sources.tsv",
            4,
            ["cohort", "package", "grammar_sha256", "source"],
            1,
            2,
        ),
    ):
        tsv = corpus_dir / src_name
        pin_tsv = corpus_dir / pin_name
        rel = tsv.relative_to(root).as_posix()
        pin_rel = pin_tsv.relative_to(root).as_posix()
        if not tsv.is_file():
            violations.append(
                Violation(
                    "external-sources-missing", rel, f"missing required source table {src_name}"
                )
            )
            continue
        pinned: dict[str, str] = {}
        if not pin_tsv.is_file():
            violations.append(
                Violation(
                    "external-pins-missing", pin_rel, f"missing required pin table {pin_name}"
                )
            )
        else:
            for pin_lineno, raw in enumerate(
                pin_tsv.read_text(encoding="utf-8", errors="replace").splitlines()[1:], 2
            ):
                if not raw.strip():
                    continue
                parts = raw.split("\t")
                if len(parts) >= 2:
                    pkg, dig = parts[0], parts[1]
                    if pinned.setdefault(pkg, dig) != dig:
                        violations.append(
                            Violation(
                                "external-pins-conflict",
                                f"{pin_rel}:{pin_lineno}",
                                f"{pkg}: conflicting hashes {dig} vs {pinned[pkg]}",
                            )
                        )
        seen_pkgs: set[str] = set()
        lines = tsv.read_text(encoding="utf-8", errors="replace").splitlines()
        if not lines or lines[0].split("\t") != expected_header:
            violations.append(
                Violation(
                    "external-sources-header",
                    f"{rel}:1",
                    f"expected header {expected_header}",
                )
            )
        for lineno, raw in enumerate(lines[1:], 2):
            if not raw.strip():
                continue
            if _has_forbidden_registry_host(raw):
                violations.append(
                    Violation("no-package-registry-url", f"{rel}:{lineno}", raw[:100])
                )
            parts = raw.split("\t")
            if len(parts) != expected_cols:
                violations.append(
                    Violation(
                        "external-sources-format",
                        f"{rel}:{lineno}",
                        f"expected {expected_cols} tab-separated columns, found {len(parts)}",
                    )
                )
                continue
            pkg, dig, url = parts[pkg_idx], parts[dig_idx], parts[-1]
            if not _SHA256_RE.match(dig):
                violations.append(
                    Violation("external-sources-digest", f"{rel}:{lineno}", dig[:80])
                )
            if not _is_safe_ext_source_url(url):
                violations.append(
                    Violation("external-sources-url", f"{rel}:{lineno}", url[:120])
                )
            if pkg in seen_pkgs or pkg in all_seen_pkgs:
                violations.append(
                    Violation("external-sources-duplicate", f"{rel}:{lineno}", pkg)
                )
            seen_pkgs.add(pkg)
            all_seen_pkgs.add(pkg)
            if pinned:
                if pkg not in pinned:
                    violations.append(
                        Violation("external-sources-orphan", f"{rel}:{lineno}", pkg)
                    )
                elif pinned[pkg] != dig:
                    violations.append(
                        Violation(
                            "external-sources-mismatch",
                            f"{rel}:{lineno}",
                            f"{pkg}: {dig} != pinned {pinned[pkg]}",
                        )
                    )
        if pinned:
            for missing_pkg in sorted(set(pinned) - seen_pkgs):
                violations.append(
                    Violation("external-sources-missing-row", rel, missing_pkg)
                )

    catalog = root / "crates" / "tensor-syntax" / "catalog.tsv"
    origins_path = root / "grammars" / "origins.json"
    if not origins_path.is_file():
        violations.append(
            Violation("origins-missing", "grammars/origins.json", "origins.json is missing")
        )
        return
    if catalog.is_file():
        import json

        try:
            origins = json.loads(origins_path.read_text(encoding="utf-8"))
        except ValueError as error:
            violations.append(
                Violation("origins-format", "grammars/origins.json", f"invalid JSON: {error}")
            )
            return
        if not isinstance(origins, dict):
            violations.append(
                Violation("origins-format", "grammars/origins.json", "expected a JSON object")
            )
            return
        seen_dirs: set[str] = set()
        seen_names: set[str] = set()
        for lineno, raw in enumerate(
            catalog.read_text(encoding="utf-8", errors="replace").splitlines(), 1
        ):
            line = raw.rstrip("\r")
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) != 7:
                continue
            row_name, grammar_dir = parts[0], parts[2]
            seen_names.add(row_name)
            seen_dirs.add(grammar_dir)
            entry = origins.get(grammar_dir)
            if not isinstance(entry, dict):
                violations.append(
                    Violation(
                        "origins-missing",
                        f"grammars/origins.json ({grammar_dir})",
                        f"missing entry for catalog row at line {lineno}",
                    )
                )
                continue
            repo = entry.get("repo")
            rev = entry.get("rev")
            valid_repo = isinstance(repo, str) and _is_safe_repo(repo)
            valid_rev = isinstance(rev, str) and bool(_COMMIT_SHA_RE.match(rev))
            if not valid_repo:
                violations.append(
                    Violation(
                        "origins-repo",
                        f"grammars/origins.json ({grammar_dir})",
                        f"repo {repo!r} must be owner/repo",
                    )
                )
            if not valid_rev:
                violations.append(
                    Violation(
                        "origins-rev",
                        f"grammars/origins.json ({grammar_dir})",
                        f"rev {rev!r} must be a 40-char lowercase hex commit SHA",
                    )
                )
            if valid_repo and valid_rev:
                sources = recipe_sources_by_name.get(row_name)
                if sources is None:
                    violations.append(
                        Violation(
                            "recipe-missing",
                            f"recipes/{row_name}.recipe",
                            f"missing recipe for catalog row {row_name!r}",
                        )
                    )
                elif (repo, rev) not in sources:
                    violations.append(
                        Violation(
                            "origins-recipe-mismatch",
                            f"recipes/{row_name}.recipe",
                            f"does not list `source git {repo} {rev}` from grammars/origins.json ({grammar_dir})",
                        )
                    )
        for orphan in sorted(set(origins) - seen_dirs):
            violations.append(
                Violation(
                    "origins-orphan",
                    f"grammars/origins.json ({orphan})",
                    "entry is not referenced by any row in crates/tensor-syntax/catalog.tsv",
                )
            )
        for orphan_recipe in sorted(set(recipe_sources_by_name) - seen_names):
            violations.append(
                Violation(
                    "recipe-orphan",
                    f"recipes/{orphan_recipe}.recipe",
                    "recipe is not referenced by any row in crates/tensor-syntax/catalog.tsv",
                )
            )


def load_forbidden_lang_literals(root: Path, violations: list[Violation]) -> frozenset[str]:
    catalog = root / "crates" / "tensor-syntax" / "catalog.tsv"
    if not catalog.is_file():
        violations.append(
            Violation(
                "catalog-missing",
                "crates/tensor-syntax/catalog.tsv",
                "canonical catalog.tsv is missing",
            )
        )
        return STATIC_FORBIDDEN_LANG_LITERALS
    literals: set[str] = set(STATIC_FORBIDDEN_LANG_LITERALS)
    row_count = 0
    for lineno, raw in enumerate(
        catalog.read_text(encoding="utf-8", errors="replace").splitlines(), 1
    ):
        line = raw.rstrip("\r")
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) != 7:
            violations.append(
                Violation(
                    "catalog-format",
                    f"crates/tensor-syntax/catalog.tsv:{lineno}",
                    f"expected 7 tab-separated columns, found {len(parts)}",
                )
            )
            continue
        row_count += 1
        literals.add(parts[0].lower())
        for seg in parts[2].split("/"):
            seg_l = seg.lower()
            if seg_l and not re.match(r"^v\d", seg_l):
                literals.add(seg_l)
    if row_count == 0:
        violations.append(
            Violation(
                "catalog-format",
                "crates/tensor-syntax/catalog.tsv",
                "catalog.tsv contains no language rows",
            )
        )
    return frozenset(literals)


def check_engine_source(root: Path, violations: list[Violation]) -> None:
    engine_src = root / "crates" / "tensor-engine" / "src"
    if not engine_src.is_dir():
        return

    forbidden_literals = load_forbidden_lang_literals(root, violations)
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
                if lit in forbidden_literals:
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


def _disabled_test_targets(root: Path, violations: list[Violation]) -> list[tuple[str, Path]]:
    root_manifest = root / "Cargo.toml"
    if not root_manifest.is_file():
        return []
    ws_doc = tomllib.loads(root_manifest.read_text(encoding="utf-8", errors="replace"))
    ws = ws_doc.get("workspace", {}) if isinstance(ws_doc, dict) else {}
    pkg_dirs: list[Path] = []
    if isinstance(ws, dict) and isinstance(ws.get("members"), list):
        excluded = {p.resolve() for pat in ws.get("exclude", []) if isinstance(pat, str) for p in root.glob(pat)}
        seen: set[Path] = set()
        for pat in ws["members"]:
            if isinstance(pat, str):
                for cand in sorted(root.glob(pat)):
                    rc = cand.resolve()
                    if rc not in excluded and rc not in seen and (rc / "Cargo.toml").is_file():
                        seen.add(rc)
                        pkg_dirs.append(rc)
    elif "package" in ws_doc:
        pkg_dirs.append(root)
    out: list[tuple[str, Path]] = []
    for pdir in pkg_dirs:
        doc = tomllib.loads((pdir / "Cargo.toml").read_text(encoding="utf-8", errors="replace"))
        pkg_name = doc.get("package", {}).get("name", pdir.name)
        lib = doc.get("lib")
        if isinstance(lib, dict) and lib.get("test") is False:
            out.append((f"{pkg_name}:{lib.get('name', pkg_name.replace('-', '_'))}", pdir / lib.get("path", "src/lib.rs")))
        for b in doc.get("bin", []) if isinstance(doc.get("bin"), list) else []:
            if isinstance(b, dict) and b.get("test") is False:
                bname = b.get("name", pkg_name)
                default_p = "src/main.rs" if (bname == pkg_name and (pdir / "src/main.rs").is_file()) else f"src/bin/{bname}.rs"
                out.append((f"{pkg_name}:{bname}", pdir / b.get("path", default_p)))
    return out


def _rust_tokens(src: str) -> list[tuple[str, str, int]]:
    toks: list[tuple[str, str, int]] = []
    i, n, line = 0, len(src), 1
    while i < n:
        ch = src[i]
        if ch in " \t\r\v\f":
            i += 1
        elif ch == "\n":
            line += 1
            i += 1
        elif src.startswith("//", i):
            nl = src.find("\n", i + 2)
            i = n if nl < 0 else nl
        elif src.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth > 0:
                if src[i] == "\n":
                    line += 1
                    i += 1
                elif src.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif src.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        elif src.startswith(('r"', "r#", 'br"', "br#", 'cr"', "cr#"), i):
            pfx = 2 if ch in ("b", "c") else 1
            j = i + pfx
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                close_pat = '"' + "#" * (j - i - pfx)
                end = src.find(close_pat, j + 1)
                body = src[j + 1 :] if end < 0 else src[j + 1 : end]
                toks.append(("str", body, line))
                line += body.count("\n")
                i = n if end < 0 else end + len(close_pat)
            elif pfx == 1 and j == i + 2 and j < n and (src[j].isalpha() or src[j] == "_" or src[j] > "\x7f"):
                k = j + 1
                while k < n and (src[k].isalnum() or src[k] == "_" or src[k] > "\x7f"):
                    k += 1
                toks.append(("ident", src[i:k], line))
                i = k
            else:
                toks.append(("ident", src[i : i + pfx], line))
                i += pfx
        elif (q := 1 if src.startswith(('b"', 'c"'), i) else (0 if ch == '"' else -1)) >= 0:
            j, start, sl = i + q + 1, i + q + 1, line
            while j < n and src[j] != '"':
                if src[j] == "\\":
                    line += src[j : j + 2].count("\n")
                    j += 2
                else:
                    line += src[j] == "\n"
                    j += 1
            toks.append(("str", src[start:j], sl))
            i = min(n, j + 1)
        elif (c := 1 if src.startswith("b'", i) else (0 if ch == "'" else -1)) >= 0 and (
            (i + c + 1 < n and src[i + c + 1] == "\\") or (i + c + 2 < n and src[i + c + 1] not in ("'", "\n") and src[i + c + 2] == "'")
        ):
            p = i + c + 1 + (1 if src[i + c + 1] == "\\" else 0)
            while p < n and src[p] not in ("'", "\n"):
                p += 2 if src[p] == "\\" else 1
            i = p + 1 if (p < n and src[p] == "'") else p
        elif ch.isalpha() or ch == "_" or ch > "\x7f":
            j = i + 1
            while j < n and (src[j].isalnum() or src[j] == "_" or src[j] > "\x7f"):
                j += 1
            toks.append(("ident", src[i:j], line))
            i = j
        elif src.startswith("::", i):
            toks.append(("punct", "::", line))
            i += 2
        else:
            toks.append(("punct", ch, line))
            i += 1
    return toks


def _attr_span(toks: list[tuple[str, str, int]], i: int) -> tuple[int, int, int] | None:
    """Return `(inner_start, inner_end, next_i)` if `toks[i:]` starts an outer/inner attribute."""
    nt = len(toks)
    if i + 1 >= nt or toks[i][1] != "#":
        return None
    off = 2 if (i + 2 < nt and toks[i + 1][1] == "!" and toks[i + 2][1] == "[") else (1 if toks[i + 1][1] == "[" else 0)
    if not off:
        return None
    depth, j = 1, i + off + 1
    while j < nt and depth > 0:
        depth += (toks[j][1] == "[") - (toks[j][1] == "]")
        j += 1
    return (i + off + 1, j - 1, j)


def _collect_target_rust_files(entry: Path) -> list[tuple[Path, list[tuple[str, str, int]]]]:
    if not entry.is_file():
        return []
    entry_res = entry.resolve()
    visited: set[Path] = set()
    queue: list[Path] = [entry_res]
    collected: list[tuple[Path, list[tuple[str, str, int]]]] = []
    while queue:
        cur = queue.pop(0)
        if cur in visited or not cur.is_file():
            continue
        visited.add(cur)
        toks = _rust_tokens(cur.read_text(encoding="utf-8", errors="replace"))
        collected.append((cur, toks))
        base_dir = cur.parent if (cur == entry_res or cur.name == "mod.rs") else (cur.parent / cur.stem)
        dir_stack: list[tuple[int, Path]] = [(0, base_dir)]
        brace_depth, pending_path, i, nt = 0, None, 0, len(toks)
        while i < nt:
            span = _attr_span(toks, i)
            if span is not None:
                s, e, i = span
                if toks[s - 2][1] != "!" and e - s >= 3 and toks[s][1] == "path" and toks[s + 1][1] == "=" and toks[s + 2][0] == "str":
                    pending_path = toks[s + 2][1]
                continue
            kind, val, _ = toks[i]
            if val == "{":
                brace_depth += 1
            elif val in ("}", ";"):
                if val == "}":
                    brace_depth = max(0, brace_depth - 1)
                    if len(dir_stack) > 1 and brace_depth < dir_stack[-1][0]:
                        dir_stack.pop()
                pending_path = None
            elif kind == "ident" and val == "mod" and i + 2 < nt and toks[i + 1][0] == "ident":
                mname, nxt = toks[i + 1][1].removeprefix("r#"), toks[i + 2][1]
                if nxt == ";":
                    tdir = dir_stack[-1][1]
                    cand = (tdir / pending_path) if pending_path is not None else ((tdir / f"{mname}.rs") if (tdir / f"{mname}.rs").is_file() else (tdir / mname / "mod.rs"))
                    queue.append(cand.resolve())
                    pending_path, i = None, i + 3
                    continue
                if nxt == "{":
                    brace_depth += 1
                    sub = dir_stack[-1][1]
                    pp = Path(pending_path) if pending_path is not None else None
                    sub = ((sub / pp) if not pp.suffix else (sub / pp).parent / pp.stem) if pp else (sub / mname)
                    dir_stack.append((brace_depth, sub))
                    pending_path, i = None, i + 3
                    continue
            elif kind == "ident" and val == "include" and i + 4 < nt and [t[1] for t in toks[i + 1 : i + 3]] == ["!", "("] and toks[i + 3][0] == "str" and toks[i + 4][1] == ")":
                queue.append((cur.parent / toks[i + 3][1]).resolve())
                i += 5
                continue
            elif kind == "ident" and val in ("fn", "struct", "enum", "trait", "impl", "use", "type", "const", "static"):
                pending_path = None
            i += 1
    return collected


def _split_top_level_commas(toks: list[tuple[str, str, int]]) -> list[list[tuple[str, str, int]]]:
    parts: list[list[tuple[str, str, int]]] = []
    cur: list[tuple[str, str, int]] = []
    depth = 0
    for tok in toks:
        v = tok[1]
        depth += v in ("(", "[", "{")
        depth = max(0, depth - (v in (")", "]", "}")))
        if v == "," and depth == 0:
            parts.append(cur)
            cur = []
        else:
            cur.append(tok)
    if cur or parts:
        parts.append(cur)
    return parts


def _cfg_has_positive_test(toks: list[tuple[str, str, int]]) -> bool:
    if len(toks) == 1:
        return toks[0][0] == "ident" and toks[0][1].removeprefix("r#") == "test"
    if len(toks) >= 3 and toks[0][0] == "ident" and toks[1][1] == "(" and toks[-1][1] == ")":
        if toks[0][1].removeprefix("r#") in ("all", "any"):
            return any(_cfg_has_positive_test(a) for a in _split_top_level_commas(toks[2:-1]))
    return False


def _attr_has_test_marker(inner: list[tuple[str, str, int]]) -> str | None:
    i, n = (1 if inner and inner[0][1] == "::" else 0), len(inner)
    segs: list[str] = []
    while i < n and inner[i][0] == "ident":
        segs.append(inner[i][1].removeprefix("r#"))
        i += 2 if (i + 1 < n and inner[i + 1][1] == "::") else 1
        if i <= n and inner[i - 1][1] != "::":
            break
    if not segs:
        return None
    path = "::".join(segs)
    if (path == "test" or path.endswith("::test")) and (i == n or inner[i][1] == "("):
        return f"#[{path}]"
    if i < n and inner[i][1] == "(" and inner[-1][1] == ")":
        arg = inner[i + 1 : -1]
        if path in ("cfg", "core::cfg", "std::cfg") and _cfg_has_positive_test(arg):
            return "#[cfg(test)]"
        if path in ("cfg_attr", "core::cfg_attr", "std::cfg_attr"):
            parts = _split_top_level_commas(arg)
            if parts and _cfg_has_positive_test(parts[0]):
                return "#[cfg_attr(test, ...)]"
            return next((hit for a in parts[1:] if (hit := _attr_has_test_marker(a)) is not None), None)
    return None


def check_disabled_test_targets(root: Path, violations: list[Violation]) -> None:
    for label, src_path in _disabled_test_targets(root, violations):
        for rs_path, toks in _collect_target_rust_files(src_path):
            rel = rs_path.relative_to(root).as_posix() if rs_path.is_relative_to(root) else str(rs_path)
            i, nt = 0, len(toks)
            while i < nt:
                span = _attr_span(toks, i)
                if span is None:
                    i += 1
                    continue
                s, e, next_i = span
                marker = _attr_has_test_marker(toks[s:e])
                if marker is not None:
                    violations.append(
                        Violation("test-disabled-target", f"{rel}:{toks[i][2]}", f"target `{label}` has test = false but contains {marker}")
                    )
                i = next_i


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
    check_recipe_sources(root, violations)
    check_engine_source(root, violations)
    check_file_hygiene(root, violations)
    check_docs(root, violations)
    check_disabled_test_targets(root, violations)

    if violations:
        for v in violations:
            print(f"FAIL [{v.rule}] {v.location}: {v.detail}", file=sys.stderr)
        print(f"{len(violations)} invariant violation(s) found.", file=sys.stderr)
        return 1
    print("OK: all TensorAST code+docs invariants passed.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
