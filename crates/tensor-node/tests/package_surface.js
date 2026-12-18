// Usage: node tests/package_surface.js
// Loads the package through its loader and fails when the native exports, the
// loader's ESM-visible names and the `index.d.ts` declarations disagree, or when
// the loader stops refusing unsupported hosts and missing binaries clearly.
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const root = path.resolve(__dirname, "..");
const loader = path.join(root, "index.js");

function difference(left, right) {
  return [...left].filter((name) => !right.has(name)).sort();
}

function expectSame(label, actual, declared) {
  const missing = difference(actual, declared);
  const stale = difference(declared, actual);
  assert.deepEqual(
    { missing, stale },
    { missing: [], stale: [] },
    `${label}: names without an index.d.ts declaration (missing) or declared but absent (stale)`,
  );
}

function refusal(load) {
  try {
    load();
  } catch (error) {
    return error;
  }
  throw new Error("loader did not refuse");
}

function withHost(platform, arch, run) {
  const saved = ["platform", "arch"].map((key) => [key, Object.getOwnPropertyDescriptor(process, key)]);
  Object.defineProperty(process, "platform", { value: platform, configurable: true });
  Object.defineProperty(process, "arch", { value: arch, configurable: true });
  try {
    return run();
  } finally {
    for (const [key, descriptor] of saved) Object.defineProperty(process, key, descriptor);
  }
}

async function main() {
  const declarations = fs.readFileSync(path.join(root, "index.d.ts"), "utf8");
  const declared = new Set([...declarations.matchAll(/^export declare function (\w+)\(/gm)].map((m) => m[1]));
  assert.equal(
    [...declarations.matchAll(/^export declare (?!function )/gm)].length,
    0,
    "index.d.ts declares a runtime value that is not a function",
  );

  const binding = require(root);
  const native = Object.keys(require.cache).filter(
    (file) => path.dirname(file) === root && file.endsWith(".node"),
  );
  assert.equal(native.length, 1, `expected one loaded binary, got ${JSON.stringify(native)}`);
  const addon = require(native[0]);
  assert.equal(binding, addon, "loader must export the native module object itself");
  expectSame("native exports", new Set(Object.keys(addon)), declared);
  for (const name of declared) assert.equal(typeof addon[name], "function", `${name} is not a function`);

  const esm = await import(pathToFileURL(loader).href);
  const named = new Set(Object.keys(esm).filter((name) => name !== "default" && name !== "module.exports"));
  expectSame("ESM named exports", named, declared);

  for (const [platform, arch] of [["win32", "x64"], ["linux", "arm64"], ["darwin", "x64"], ["freebsd", "x64"]]) {
    delete require.cache[loader];
    const error = withHost(platform, arch, () => refusal(() => require(loader)));
    assert.equal(
      error.message,
      `tensor-node has no native binary for ${platform}-${arch}; supported: darwin-arm64, linux-x64-gnu`,
    );
  }

  const getReport = process.report.getReport;
  process.report.getReport = () => ({ header: {} });
  try {
    delete require.cache[loader];
    const error = withHost("linux", "x64", () => refusal(() => require(loader)));
    assert.equal(
      error.message,
      "tensor-node has no native binary for linux-x64-musl; supported: darwin-arm64, linux-x64-gnu",
    );
  } finally {
    process.report.getReport = getReport;
  }

  const bare = fs.mkdtempSync(path.join(os.tmpdir(), "tensor-node-loader-"));
  try {
    fs.copyFileSync(loader, path.join(bare, "index.js"));
    const error = refusal(() => require(path.join(bare, "index.js")));
    assert.match(error.message, /^tensor-node native binary for (darwin-arm64|linux-x64-gnu) is missing: /);
  } finally {
    fs.rmSync(bare, { recursive: true, force: true });
  }

  console.log(`tensor-node package surface ok: ${declared.size} exports via ${path.basename(native[0])}`);
}

if (process.argv[2] === "--pack-list") {
  const [packed] = JSON.parse(fs.readFileSync(0, "utf8"));
  const files = new Set(packed.files.map(({ path }) => path));
  for (const notice of ["LICENSE", "NOTICE.md", "THIRD-PARTY-GRAMMARS.md"]) {
    assert(files.has(`licenses/${notice}`), `packed artifact lacks ${notice}`);
  }
  const binaries = fs.readdirSync(root).filter((name) => name.endsWith(".node"));
  assert.notEqual(binaries.length, 0, "no native binary in the package directory to pack");
  for (const binary of binaries) assert(files.has(binary), `packed artifact lacks ${binary}`);
} else {
  main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}
