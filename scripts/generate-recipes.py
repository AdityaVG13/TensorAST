#!/usr/bin/env python3
"""Write recipes/<name>.recipe for every catalog row.

A recipe pins the upstream bytes and TensorAST-authored `@` files a language
file is compiled from, so `tensorast add` can rebuild it anywhere without
hardcoding a compiler-output hash:

* inputs are the files `examples/dump.rs` compiles: `grammars/<dir>/grammar.json`,
  `scanner.json`, the query packs of `pack_dir` (the grammar's `queries/`, else
  the first pin directory beside it or its family directory), and the licence;
* every input is looked up by SHA-256 among the members of the pinned crates.io
  and npm tarballs below (downloaded once into target/recipe-sources/, or
  $TENSORAST_RECIPE_CACHE when set, named by their SHA-256, so that directory
  also serves `tensorast add --from`); a file no tarball holds is tried at the
  git ref; a file no source holds is marked `@<name>` and resolved directly from
  `grammars/` in a checkout (staged into `recipes/<name>/` only when packaging);
* `abi` and `version` come from grammars/origins.json (keyed by grammar dir);
* the licence text is also written to crates/tensor-syntax/src/languages/<name>.LICENSE,
  where development builds (TENSORAST_LANG_DIR) find it for third_party_notices().

Rerun after any grammar, query, scanner or origins.json change:

    python3 scripts/generate-recipes.py            # every row
    python3 scripts/generate-recipes.py rust go    # named rows
"""
import concurrent.futures as cf
import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile
import threading

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GRAMMARS = os.path.join(ROOT, "grammars")
CRATE = os.path.join(ROOT, "crates", "tensor-syntax")
RECIPES = os.path.join(ROOT, "recipes")
LANGUAGES = os.path.join(CRATE, "src", "languages")
CATALOG = os.path.join(CRATE, "catalog.tsv")
CACHE = os.environ.get("TENSORAST_RECIPE_CACHE") or os.path.join(ROOT, "target", "recipe-sources")
UA = "TensorAST"

# name: (git repo, git ref, [(kind, package, version)]), from the upstream audit.
UPSTREAM = {
    "rust": ("tree-sitter/tree-sitter-rust", "v0.24.2", [("crate", "tree-sitter-rust", "0.24.2")]),
    "python": ("tree-sitter/tree-sitter-python", "v0.25.0", [("crate", "tree-sitter-python", "0.25.0"), ("npm", "tree-sitter-python", "0.25.0")]),
    "javascript": ("tree-sitter/tree-sitter-javascript", "v0.25.0", [("crate", "tree-sitter-javascript", "0.25.0"), ("npm", "tree-sitter-javascript", "0.25.0")]),
    "typescript": ("tree-sitter/tree-sitter-typescript", "v0.23.2", [("crate", "tree-sitter-typescript", "0.23.2"), ("npm", "tree-sitter-typescript", "0.23.2")]),
    "tsx": ("tree-sitter/tree-sitter-typescript", "v0.23.2", [("crate", "tree-sitter-typescript", "0.23.2"), ("npm", "tree-sitter-typescript", "0.23.2")]),
    "go": ("tree-sitter/tree-sitter-go", "v0.25.0", [("crate", "tree-sitter-go", "0.25.0"), ("npm", "tree-sitter-go", "0.25.0")]),
    "java": ("tree-sitter/tree-sitter-java", "v0.23.5", [("crate", "tree-sitter-java", "0.23.5"), ("npm", "tree-sitter-java", "0.23.5")]),
    "c": ("tree-sitter/tree-sitter-c", "v0.24.2", [("crate", "tree-sitter-c", "0.24.2"), ("npm", "tree-sitter-c", "0.24.1")]),
    "cpp": ("tree-sitter/tree-sitter-cpp", "v0.23.4", [("crate", "tree-sitter-cpp", "0.23.4"), ("npm", "tree-sitter-cpp", "0.23.4")]),
    "csharp": ("tree-sitter/tree-sitter-c-sharp", "v0.23.5", [("crate", "tree-sitter-c-sharp", "0.23.5"), ("npm", "tree-sitter-c-sharp", "0.23.5")]),
    "kotlin": ("tree-sitter-grammars/tree-sitter-kotlin", "v1.1.0", [("crate", "tree-sitter-kotlin-ng", "1.1.0"), ("npm", "@tree-sitter-grammars/tree-sitter-kotlin", "1.1.0")]),
    "ruby": ("tree-sitter/tree-sitter-ruby", "v0.23.1", [("crate", "tree-sitter-ruby", "0.23.1"), ("npm", "tree-sitter-ruby", "0.23.1")]),
    "php": ("tree-sitter/tree-sitter-php", "v0.25.1", [("crate", "tree-sitter-php", "0.25.1")]),
    "swift": ("alex-pinkus/tree-sitter-swift", "0.7.4", [("crate", "tree-sitter-swift", "0.7.4")]),
    "dart": ("nielsenko/tree-sitter-dart", "v0.2.0", [("crate", "tree-sitter-dart", "0.2.0")]),
    "moonbit": ("moonbitlang/tree-sitter-moonbit", "b63ce9169bcd831157f3b79ef8ff9219d305f9d0", [("crate", "tree-sitter-moonbit", "0.1.0")]),
    "lua": ("tree-sitter-grammars/tree-sitter-lua", "v0.5.0", [("crate", "tree-sitter-lua", "0.5.0")]),
    "bash": ("tree-sitter/tree-sitter-bash", "v0.25.1", [("crate", "tree-sitter-bash", "0.25.1"), ("npm", "tree-sitter-bash", "0.25.1")]),
    "zig": ("tree-sitter-grammars/tree-sitter-zig", "v1.1.2", [("crate", "tree-sitter-zig", "1.1.2"), ("npm", "@tree-sitter-grammars/tree-sitter-zig", "1.1.2")]),
    "scala": ("tree-sitter/tree-sitter-scala", "v0.26.3", [("crate", "tree-sitter-scala", "0.26.3")]),
    "haskell": ("tree-sitter/tree-sitter-haskell", "v0.24.1", [("crate", "tree-sitter-haskell", "0.24.1")]),
    "elixir": ("elixir-lang/tree-sitter-elixir", "v0.3.5", [("crate", "tree-sitter-elixir", "0.3.5"), ("npm", "tree-sitter-elixir", "0.3.5")]),
    "julia": ("tree-sitter/tree-sitter-julia", "v0.23.1", [("crate", "tree-sitter-julia", "0.23.1"), ("npm", "tree-sitter-julia", "0.23.1")]),
    "perl": ("ganezdragon/tree-sitter-perl", "883ab51150f32583e4f6877a6bf16e9f83b8935f", [("crate", "tree-sitter-perl", "1.1.2")]),
    "r": ("r-lib/tree-sitter-r", "v1.3.0", [("crate", "tree-sitter-r", "1.3.0"), ("npm", "@davisvaughan/tree-sitter-r", "1.3.0")]),
    "hcl": ("tree-sitter-grammars/tree-sitter-hcl", "v1.1.0", [("crate", "tree-sitter-hcl", "1.1.0")]),
    "ocaml": ("tree-sitter/tree-sitter-ocaml", "v0.26.0", [("crate", "tree-sitter-ocaml", "0.26.0")]),
    "ocaml_interface": ("tree-sitter/tree-sitter-ocaml", "v0.26.0", [("crate", "tree-sitter-ocaml", "0.26.0")]),
    "ocaml_type": ("tree-sitter/tree-sitter-ocaml", "v0.26.0", [("crate", "tree-sitter-ocaml", "0.26.0")]),
    "json": ("tree-sitter/tree-sitter-json", "v0.20.2", [("crate", "tree-sitter-json", "0.20.2"), ("npm", "tree-sitter-json", "0.20.2")]),
    "html": ("tree-sitter/tree-sitter-html", "v0.20.1", [("npm", "tree-sitter-html", "0.20.1"), ("crate", "tree-sitter-html", "0.20.3")]),
    "css": ("tree-sitter/tree-sitter-css", "v0.20.0", [("crate", "tree-sitter-css", "0.20.0"), ("npm", "tree-sitter-css", "0.20.0")]),
    "yaml": ("tree-sitter-grammars/tree-sitter-yaml", "v0.7.2", [("crate", "tree-sitter-yaml", "0.7.2")]),
    "yaml_v0_5_0": ("ikatyang/tree-sitter-yaml", "v0.5.0", [("npm", "tree-sitter-yaml", "0.5.0"), ("crate", "tree-sitter-yaml", "0.0.1")]),
    "toml": ("ikatyang/tree-sitter-toml", "v0.5.1", [("npm", "tree-sitter-toml", "0.5.1"), ("crate", "tree-sitter-toml", "0.20.0")]),
    "protobuf": ("coder3101/tree-sitter-proto", "0.6.1", [("crate", "tree-sitter-proto", "0.6.1")]),
    "go_v0_20_0": ("tree-sitter/tree-sitter-go", "v0.20.0", [("crate", "tree-sitter-go", "0.20.0"), ("npm", "tree-sitter-go", "0.20.0")]),
    "javascript_v0_20_1": ("tree-sitter/tree-sitter-javascript", "v0.20.1", [("crate", "tree-sitter-javascript", "0.20.1"), ("npm", "tree-sitter-javascript", "0.20.1")]),
    "typescript_v0_20_3": ("tree-sitter/tree-sitter-typescript", "v0.20.3", [("crate", "tree-sitter-typescript", "0.20.3"), ("npm", "tree-sitter-typescript", "0.20.3")]),
    "tsx_v0_20_3": ("tree-sitter/tree-sitter-typescript", "v0.20.3", [("crate", "tree-sitter-typescript", "0.20.3"), ("npm", "tree-sitter-typescript", "0.20.3")]),
    "python_v0_20_4": ("tree-sitter/tree-sitter-python", "v0.20.4", [("crate", "tree-sitter-python", "0.20.4"), ("npm", "tree-sitter-python", "0.20.4")]),
}

INDEX_LOCK = threading.Lock()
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
    result = subprocess.run(["curl", "-fsSL", "--retry", "2", "-A", UA, url], capture_output=True)
    return result.stdout if result.returncode == 0 else None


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


def url(kind, package, version):
    if kind == "crate":
        return f"https://static.crates.io/crates/{package}/{package}-{version}.crate"
    base = package.rsplit("/", 1)[-1]
    return f"https://registry.npmjs.org/{package}/-/{base}-{version}.tgz"


def tarball(source):
    """(sha256, {package-relative path: bytes}) of a source tarball, cached."""
    index_path = os.path.join(CACHE, "index.json")
    index = json.loads(read(index_path)) if os.path.exists(index_path) else {}
    link = url(*source)
    digest = index.get(link)
    if digest is None or not os.path.exists(os.path.join(CACHE, digest)):
        data = curl(link)
        if data is None:
            return None
        digest = sha256(data)
        write_if_changed(os.path.join(CACHE, digest), data)
        with INDEX_LOCK:
            index = json.loads(read(index_path)) if os.path.exists(index_path) else {}
            index[link] = digest
            write_if_changed(index_path, (json.dumps(index, indent=1, sort_keys=True) + "\n").encode())
    data = read(os.path.join(CACHE, digest))
    members = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive.getmembers():
            if member.isfile() and "/" in member.name:
                members[member.name.split("/", 1)[1]] = archive.extractfile(member).read()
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


def origin(grammar_dir):
    origins = json.loads(read(os.path.join(GRAMMARS, "origins.json")))
    entry = origins.get(grammar_dir)
    if entry is None:
        return None, None
    version = entry.get("version")
    return entry.get("abi"), (".".join(str(part) for part in version) if version else None)


def recipe(name, grammar_dir):
    repo, ref, sources = UPSTREAM[name]
    grammar = os.path.join(GRAMMARS, grammar_dir)
    unpacked = {}
    with cf.ThreadPoolExecutor(4) as pool:
        for source, result in zip(sources, pool.map(tarball, sources)):
            if result is None:
                print(f"{name}: {url(*source)} is unavailable; skipped", file=sys.stderr)
            else:
                unpacked[source] = result
    # (role words, local bytes, expected path suffix or None, bundled name)
    inputs = [(["grammar"], read(os.path.join(grammar, "grammar.json")), "grammar.json", "grammar.json")]
    scanner = os.path.join(grammar, "scanner.json")
    if os.path.isfile(scanner):
        inputs.append((["scanner"], read(scanner), None, "scanner.json"))
    # The grammar's own licence; else the one its package ships at the root;
    # else its family directory's (shared by several grammars).
    license_path = local_license(grammar)
    if license_path is None and not any(
        name in members for _, members in unpacked.values() for name in LICENSE_NAMES
    ):
        license_path = local_license(os.path.dirname(grammar))
    license_bytes = read(license_path) if license_path else None
    packs = pack_dir(grammar)
    queries = []
    if packs:
        for entry in sorted(os.listdir(packs)):
            if entry.endswith(".scm"):
                queries.append((["query", entry[:-4]], read(os.path.join(packs, entry)), entry, entry))
    used_sources = []
    lines = []
    bundled = {}

    def locate(local, suffix):
        """Package path of `local` in the tarballs, preferring `suffix` matches."""
        digest = sha256(local)
        for source, (_, members) in unpacked.items():
            found = sorted(path for path, data in members.items() if sha256(data) == digest)
            if found:
                found.sort(key=lambda path: (not path.endswith(suffix or ""), path.count("/"), path))
                return found[0]
        return None

    def git_path(digest):
        for path in LICENSE_NAMES:
            data = curl(f"https://raw.githubusercontent.com/{repo}/{ref}/{path}")
            if data is not None and sha256(data) == digest:
                return path
        return None

    license_line = None
    if license_bytes is None:
        # No local licence: the first tarball root licence, if any source ships one.
        for _, members in unpacked.values():
            root = [path for path in LICENSE_NAMES if path in members]
            if root:
                license_bytes = members[root[0]]
                license_line = ("license", root[0], sha256(license_bytes), False)
                break
    elif (path := locate(license_bytes, "LICENSE")) is not None:
        license_line = ("license", path, sha256(license_bytes), False)
    else:
        base = os.path.basename(license_path)
        if (path := git_path(sha256(license_bytes))) is not None:
            license_line = ("license", path, sha256(license_bytes), False)
        else:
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
    upstream_files = [(path, digest) for _, path, digest in files if not path.startswith("@")]
    for source in sources:
        if source not in unpacked:
            continue
        digest, members = unpacked[source]
        if any(path in members and sha256(members[path]) == want for path, want in upstream_files):
            used_sources.append((source, digest))
    abi, version = origin(grammar_dir)
    lines.append(f"name {name}")
    if abi is not None:
        lines.append(f"abi {abi}")
    if version is not None:
        lines.append(f"version {version}")
    for (kind, package, pkg_version), digest in used_sources:
        lines.append(f"source {kind} {package} {pkg_version} {digest}")
    lines.append(f"source git {repo} {ref}")
    for role, path, digest in files:
        lines.append(f"file {role} {path} {digest}")
    text = "\n".join(lines) + "\n"
    write_if_changed(os.path.join(RECIPES, f"{name}.recipe"), text.encode())
    if license_bytes is not None:
        write_if_changed(os.path.join(LANGUAGES, f"{name}.LICENSE"), license_bytes)
    authored = sorted(path[1:] for _, path, _ in files if path.startswith("@"))
    return f"{name}: sources={len(used_sources)}+git bundled={','.join(authored) or '-'}"


def main():
    rows = catalog()
    if len(rows) != len(UPSTREAM) or {name for name, _ in rows} != set(UPSTREAM):
        sys.exit("catalog rows and the UPSTREAM table differ: add the new row's upstream sources")
    wanted = set(sys.argv[1:])
    unknown = wanted - set(UPSTREAM)
    if unknown:
        sys.exit(f"not catalog rows: {' '.join(sorted(unknown))}")
    os.makedirs(CACHE, exist_ok=True)
    for name, grammar_dir in rows:
        if wanted and name not in wanted:
            continue
        print(recipe(name, grammar_dir))


if __name__ == "__main__":
    main()
