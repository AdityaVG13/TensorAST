#!/usr/bin/env python3
"""Write recipes/<name>.recipe for every catalog row.

A recipe pins the upstream bytes and TensorAST-authored `@` files a language
file is compiled from, so `tensorast add` can rebuild it anywhere without
hardcoding a compiler-output hash:

* inputs are the files `examples/dump.rs` compiles: `grammars/<dir>/grammar.json`,
  `scanner.json`, the query packs of `pack_dir` (the grammar's `queries/`, else
  the first pin directory beside it or its family directory), and the licence;
* every input is looked up by SHA-256 among the members of the pinned GitHub
  commit archive (downloaded once into the maintainer-only cache
  `target/recipe-sources/`, or `$TENSORAST_RECIPE_CACHE` when set, for path
  discovery); a file the archive does not hold is marked `@<name>` and
  resolved directly from `grammars/` in a checkout (staged into
  `recipes/<name>/` only when packaging);
* `abi`, `version`, `repo` and pinned 40-char commit `rev` come from
  grammars/origins.json (keyed by grammar dir);
* the licence text is also written to crates/tensor-syntax/src/languages/<name>.LICENSE,
  where development builds (TENSORAST_LANG_DIR) find it for third_party_notices().

Rerun after any grammar, query, scanner or origins.json change:

    python3 scripts/generate-recipes.py            # every row
    python3 scripts/generate-recipes.py rust go    # named rows
"""
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tarfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GRAMMARS = os.path.join(ROOT, "grammars")
CRATE = os.path.join(ROOT, "crates", "tensor-syntax")
RECIPES = os.path.join(ROOT, "recipes")
LANGUAGES = os.path.join(CRATE, "src", "languages")
CATALOG = os.path.join(CRATE, "catalog.tsv")
CACHE = os.environ.get("TENSORAST_RECIPE_CACHE") or os.path.join(ROOT, "target", "recipe-sources")
UA = "TensorAST"
COMMIT_SHA_RE = re.compile(r"^[0-9a-f]{40}$")

LICENSE_NAMES = ("LICENSE", "LICENSE.md", "LICENSE.txt", "LICENCE", "COPYING")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    with open(path, "rb") as handle:
        return handle.read()


def write_if_changed(path, data):
    if os.path.exists(path) and read(path) == data:
        return
    os.makedirs(os.path.dirname(path), exist_ok=True)
    temp = f"{path}.tmp-{os.getpid()}"
    with open(temp, "wb") as handle:
        handle.write(data)
    os.replace(temp, path)


def curl(url):
    result = subprocess.run(
        [
            "curl",
            "-fsSL",
            "-g",
            "--connect-timeout",
            "30",
            "--max-time",
            "120",
            "--retry",
            "2",
            "-A",
            UA,
            "--",
            url,
        ],
        capture_output=True,
    )
    return result.stdout if result.returncode == 0 else None


def is_safe_upstream_path(path):
    if not isinstance(path, str) or not path or path.startswith("/") or path.endswith("/") or "\\" in path:
        return False
    if any(ord(c) <= 0x20 or ord(c) == 0x7F or c in "?#%" for c in path):
        return False
    return all(seg and seg not in (".", "..") for seg in path.split("/"))


def catalog():
    rows = []
    with open(CATALOG, encoding="utf-8") as handle:
        for raw in handle:
            line = raw.rstrip("\r\n")
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) != 7:
                raise ValueError(f"{CATALOG}: expected 7 columns, got {len(parts)}: {line!r}")
            rows.append((parts[0], parts[2]))
    return rows


def git_tarball(repo, ref):
    """(sha256, {repo-relative path: bytes}) of a pinned GitHub revision archive, cached."""
    index_path = os.path.join(CACHE, "index.json")
    index = json.loads(read(index_path)) if os.path.exists(index_path) else {}
    link = f"https://codeload.github.com/{repo}/tar.gz/{ref}"
    digest = index.get(link)
    data = None
    if digest is not None:
        cached_path = os.path.join(CACHE, digest)
        if os.path.exists(cached_path):
            cached = read(cached_path)
            if sha256(cached) == digest:
                data = cached
    if data is None:
        data = curl(link)
        if data is None:
            return None
        digest = sha256(data)
        write_if_changed(os.path.join(CACHE, digest), data)
        index = json.loads(read(index_path)) if os.path.exists(index_path) else {}
        index[link] = digest
        write_if_changed(index_path, (json.dumps(index, indent=1, sort_keys=True) + "\n").encode())
    members = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive.getmembers():
            if member.isfile() and "/" in member.name:
                rel = member.name.split("/", 1)[1]
                if not is_safe_upstream_path(rel):
                    continue
                extracted = archive.extractfile(member)
                if extracted is not None:
                    members[rel] = extracted.read()
    return digest, members


def is_pin(name):
    tag = name.startswith("v") and name[1:2].isdigit()
    return tag or (len(name) == 40 and all(c in "0123456789abcdefABCDEF" for c in name))


def pack_dir(grammar):
    """The query directory examples/dump.rs uses for this grammar directory."""
    own = os.path.join(grammar, "queries")
    if os.path.isdir(own):
        return own
    for base in (grammar, os.path.dirname(grammar)):
        if not os.path.isdir(base):
            continue
        pins = sorted(
            os.path.join(base, entry)
            for entry in os.listdir(base)
            if is_pin(entry)
            and not os.path.exists(os.path.join(base, entry, "grammar.json"))
            and os.path.isdir(os.path.join(base, entry, "queries"))
        )
        if pins:
            return os.path.join(pins[0], "queries")
    return None


def local_license(*bases):
    for base in bases:
        for name in LICENSE_NAMES:
            path = os.path.join(base, name)
            if os.path.isfile(path):
                return path
    return None


def is_safe_repo(repo):
    if not isinstance(repo, str) or not re.fullmatch(r"[A-Za-z0-9._-]+/[A-Za-z0-9._-]+", repo):
        return False
    owner, name = repo.split("/")
    return owner not in (".", "..") and name not in (".", "..")


def load_origins():
    path = os.path.join(GRAMMARS, "origins.json")
    origins = json.loads(read(path))
    if not isinstance(origins, dict):
        raise ValueError(f"{path}: expected an object")
    return origins


def origin_fields(grammar_dir, entry):
    if entry is None or not isinstance(entry, dict):
        raise ValueError(f"grammars/origins.json: missing entry for {grammar_dir!r}")
    repo = entry.get("repo")
    rev = entry.get("rev")
    if not is_safe_repo(repo):
        raise ValueError(f"grammars/origins.json: {grammar_dir!r} repo {repo!r} must be owner/repo")
    if not isinstance(rev, str) or not COMMIT_SHA_RE.match(rev):
        raise ValueError(
            f"grammars/origins.json: {grammar_dir!r} rev {rev!r} must be a 40-char lowercase hex commit SHA"
        )
    version = entry.get("version")
    abi = entry.get("abi")
    return repo, rev, abi, (".".join(str(part) for part in version) if version else None)


def recipe(name, grammar_dir, entry):
    repo, ref, abi, version = origin_fields(grammar_dir, entry)
    grammar = os.path.join(GRAMMARS, grammar_dir)
    result = git_tarball(repo, ref)
    if result is None:
        raise RuntimeError(f"{name}: {repo}@{ref} archive is unavailable")
    _, members = result
    # (role words, local bytes, expected path suffix or None, bundled name)
    inputs = [(["grammar"], read(os.path.join(grammar, "grammar.json")), "grammar.json", "grammar.json")]
    scanner = os.path.join(grammar, "scanner.json")
    if os.path.isfile(scanner):
        inputs.append((["scanner"], read(scanner), None, "scanner.json"))
    # The grammar's own licence; else the one its archive ships at the root;
    # else its family directory's (shared by several grammars).
    license_path = local_license(grammar)
    if license_path is None and not any(name in members for name in LICENSE_NAMES):
        license_path = local_license(os.path.dirname(grammar))
    license_bytes = read(license_path) if license_path else None
    packs = pack_dir(grammar)
    queries = []
    if packs:
        for entry in sorted(os.listdir(packs)):
            if entry.endswith(".scm"):
                queries.append((["query", entry[:-4]], read(os.path.join(packs, entry)), entry, entry))
    lines = []
    bundled = {}

    def locate(local, suffix):
        """Archive path of `local` in the pinned git archive, preferring `suffix` matches."""
        digest = sha256(local)
        found = sorted(path for path, data in members.items() if sha256(data) == digest)
        if found:
            found.sort(key=lambda path: (not path.endswith(suffix or ""), path.count("/"), path))
            return found[0]
        return None

    license_line = None
    if license_bytes is None:
        # No local licence: the first archive root licence, if present.
        root = [path for path in LICENSE_NAMES if path in members]
        if root:
            license_bytes = members[root[0]]
            license_line = ("license", root[0], sha256(license_bytes), False)
    elif (path := locate(license_bytes, "LICENSE")) is not None:
        license_line = ("license", path, sha256(license_bytes), False)
    else:
        base = os.path.basename(license_path)
        license_line = ("license", "@" + base, sha256(license_bytes), True)
        bundled[base] = license_bytes
    files = []
    for role, local, suffix, bundle_name in inputs:
        if role == ["scanner"]:
            files.append((" ".join(role), "@" + bundle_name, sha256(local)))
            bundled[bundle_name] = local
            continue
        path = locate(local, suffix)
        if path is None:
            files.append((" ".join(role), "@" + bundle_name, sha256(local)))
            bundled[bundle_name] = local
        else:
            files.append((" ".join(role), path, sha256(local)))
    if license_line:
        role, path, digest, is_bundled = license_line
        files.append((role, path, digest))
    for role, local, suffix, bundle_name in queries:
        path = locate(local, "queries/" + suffix)
        if path is None:
            files.append((" ".join(role), "@" + bundle_name, sha256(local)))
            bundled[bundle_name] = local
        else:
            files.append((" ".join(role), path, sha256(local)))
    lines.append(f"name {name}")
    if abi is not None:
        lines.append(f"abi {abi}")
    if version is not None:
        lines.append(f"version {version}")
    lines.append(f"source git {repo} {ref}")
    for role, path, digest in files:
        lines.append(f"file {role} {path} {digest}")
    text = "\n".join(lines) + "\n"
    write_if_changed(os.path.join(RECIPES, f"{name}.recipe"), text.encode())
    if license_bytes is not None:
        write_if_changed(os.path.join(LANGUAGES, f"{name}.LICENSE"), license_bytes)
    authored = sorted(path[1:] for _, path, _ in files if path.startswith("@"))
    return f"{name}: source=git bundled={','.join(authored) or '-'}"


def main():
    rows = catalog()
    origins = load_origins()
    row_names = {name for name, _ in rows}
    wanted = set(sys.argv[1:])
    unknown = wanted - row_names
    if unknown:
        sys.exit(f"not catalog rows: {' '.join(sorted(unknown))}")
    selected = [(name, grammar_dir) for name, grammar_dir in rows if not wanted or name in wanted]
    for name, grammar_dir in selected:
        try:
            origin_fields(grammar_dir, origins.get(grammar_dir))
        except ValueError as error:
            sys.exit(f"{name}: {error}")
    os.makedirs(CACHE, exist_ok=True)
    for name, grammar_dir in selected:
        try:
            print(recipe(name, grammar_dir, origins[grammar_dir]))
        except RuntimeError as error:
            sys.exit(str(error))


if __name__ == "__main__":
    main()
