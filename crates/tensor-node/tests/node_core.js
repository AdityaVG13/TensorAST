// Usage: node node_core.js /path/to/libtensor_node.so-or-.node
const fs = require("node:fs");
const path = require("node:path");
const core = require(process.argv[2]);

function loadCatalogNames() {
  const direct = path.resolve(__dirname, "../../tensor-syntax/catalog.tsv");
  let catalogPath = fs.existsSync(direct) ? direct : null;
  if (!catalogPath) {
    const parent = path.resolve(__dirname, "../..");
    const sibling = fs
      .readdirSync(parent, { withFileTypes: true })
      .sort((a, b) => a.name.localeCompare(b.name))
      .find(
        (entry) =>
          entry.isDirectory() &&
          entry.name.startsWith("tensor-syntax-") &&
          fs.existsSync(path.join(parent, entry.name, "catalog.tsv")),
      );
    if (sibling) {
      catalogPath = path.join(parent, sibling.name, "catalog.tsv");
    }
  }
  if (!catalogPath) {
    throw new Error("cannot locate tensor-syntax/catalog.tsv");
  }
  const rows = [];
  const lines = fs.readFileSync(catalogPath, "utf8").split(/\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].replace(/\r$/, "");
    if (line === "" || line.startsWith("#")) continue;
    const parts = line.split("\t");
    if (parts.length !== 7) {
      throw new Error(`${catalogPath}:${i + 1}: expected 7 tab-separated columns, got ${parts.length}`);
    }
    rows.push(parts[0]);
  }
  if (rows.length === 0) {
    throw new Error(`catalog.tsv at ${catalogPath} contained no language rows`);
  }
  return rows;
}

const roster = loadCatalogNames();
const names = core.languageNames();
if (names.length !== roster.length) throw new Error(`expected ${roster.length} languages, got ${names.length}`);
if (JSON.stringify(names) !== JSON.stringify(roster)) {
  throw new Error(`roster mismatch: ${JSON.stringify(names)}`);
}
const src = "fn helper() {}\nfn main() { helper(); }\n";
const sexp = core.parseSexp("rust", "fn kept() {}");
if (!sexp.includes("function_item")) throw new Error(sexp);
// The general `execute` entry point must reach the same stateless core.
const viaExecute = JSON.parse(
  core.execute(JSON.stringify({ op: "parse", language: "rust", source: "fn kept() {}" })),
);
if (!viaExecute.ok || !`${viaExecute.sexp}`.includes("function_item")) {
  throw new Error(`execute parse=${JSON.stringify(viaExecute)}`);
}
// A scanner-bearing grammar (python carries scanner.json) must parse both clean
// and damaged input through the host and report damage rather than accept it.
const encoded = core.parseSexp("python", "def kept():\n  return 1\n");
if (!encoded.includes("function_definition")) throw new Error(encoded);
// The reference parses a dedented body after `def f():` as an empty block plus a
// module-level statement, so the damaged input is the frozen missing_colon case.
const damaged = core.parseSexp("python", "def ready(value)\n    return value > 0\n");
if (!/\((ERROR|MISSING)\b/.test(damaged)) {
  throw new Error(`damaged input reported no ERROR/MISSING: ${damaged}`);
}
// Formats take the same path.
if (!core.parseSexp("json", '{"ok": true}').includes("object")) {
  throw new Error("json object missing");
}
function refusalOf(call) {
  try {
    call();
    return "";
  } catch (error) {
    return `${error}`;
  }
}
if (!refusalOf(() => core.parseSexp("missing", "")).includes("unknown language")) {
  throw new Error("unknown language accepted");
}
if (refusalOf(() => core.queryTexts("rust", "fn f() {}", "(unclosed")) === "") {
  throw new Error("invalid query accepted");
}
const captures = core.queryTexts(
  "rust",
  "fn kept() {}",
  "(function_item name: (identifier) @name)",
);
if (captures.join(",") !== "kept") throw new Error(captures.join(","));
const view = JSON.parse(
  core.lensView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "calls",
    "main",
    8,
    "exact",
  ),
);
if (view.lens !== "calls") throw new Error(view.lens);
if (view.nodes.length !== 1) throw new Error(`nodes=${view.nodes.length}`);
if (view.edges.length !== 1) throw new Error(`edges=${view.edges.length}`);
if (view.dependencies.length !== 1) {
  throw new Error(`dependencies=${view.dependencies.length}`);
}
if (!/^[0-9a-f]{64}$/.test(view.dependencies[0].digest)) {
  throw new Error(view.dependencies[0].digest);
}
if (!/^[0-9a-f]{64}$/.test(view.receipt.frontier)) {
  throw new Error(view.receipt.frontier);
}
if (!view.plan.sufficient) throw new Error(JSON.stringify(view.plan));
if (view.hologram.definitions !== 1) {
  throw new Error(`hologram defs=${view.hologram.definitions}`);
}
if (view.hologram.included_edges !== 1) {
  throw new Error(`hologram edges=${view.hologram.included_edges}`);
}
if (view.hologram.grade !== "E2") throw new Error(view.hologram.grade);
let refused = false;
try {
  core.lensView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "calls",
    "main",
    8,
    "exact",
    0,
  );
} catch (error) {
  refused = `${error}`.includes("token budget");
}
if (!refused) throw new Error("token budget refusal missing");
// The typed host argument must not coerce. Reading a 32-bit integer from
// JavaScript applies ToUint32, which would turn -1 into 4294967295, 1.5 into 1
// and 2 ** 32 into 0; a bad budget or limit would then be granted instead of
// refused, or silently narrow a valid grant.
for (const budget of [-1, 1.5, Math.PI, NaN, Infinity, 2 ** 32, 2 ** 40]) {
  const refusal = refusalOf(() =>
    core.lensView("rust", "a.rs", src, "calls", "main", budget, "exact"),
  );
  if (!refusal.includes("integer")) {
    throw new Error(`budget ${budget} must refuse as an integer: ${refusal}`);
  }
}
for (const tokens of [-1, 1.5, 2 ** 32]) {
  const refusal = refusalOf(() =>
    core.lensView("rust", "a.rs", src, "calls", "main", 8, "exact", tokens),
  );
  if (!refusal.includes("integer")) {
    throw new Error(`tokens ${tokens} must refuse as an integer: ${refusal}`);
  }
}
for (const expires of [-1, 1.5, 2 ** 32]) {
  const refusal = refusalOf(() =>
    core.capsuleView(
      "rust",
      "a.rs",
      src,
      "calls",
      "main",
      8,
      "exact",
      undefined,
      expires,
    ),
  );
  if (!refusal.includes("integer")) {
    throw new Error(`expires ${expires} must refuse as an integer: ${refusal}`);
  }
}
const dataflow = JSON.parse(
  core.lensView(
    "rust",
    "d.rs",
    "struct S {}\nfn f(x: S) {}\n",
    "dataflow",
    "f",
    8,
    "exact",
  ),
);
if (dataflow.lens !== "dataflow") throw new Error(dataflow.lens);
if (dataflow.edges.length !== 1) {
  throw new Error(`dataflow edges=${dataflow.edges.length}`);
}
if (dataflow.edges[0].name !== "S") throw new Error(dataflow.edges[0].name);
const fields = JSON.parse(
  core.lensView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "fields",
    "main",
    8,
    "exact",
  ),
);
if (fields.lens !== "fields") throw new Error(fields.lens);
if (fields.fields.length !== 4) throw new Error(`fields=${fields.fields.length}`);
if (fields.hologram.fields !== 4) {
  throw new Error(`hologram fields=${fields.hologram.fields}`);
}
if (fields.hologram.included_fields !== 4) {
  throw new Error(`hologram included=${fields.hologram.included_fields}`);
}
const effect = JSON.parse(
  core.lensView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "effect",
    "main",
    8,
    "exact",
  ),
);
if (effect.lens !== "effect") throw new Error(effect.lens);
if (effect.fields.length !== 0) {
  throw new Error(`effect fields=${effect.fields.length}`);
}
const architecture = JSON.parse(
  core.lensView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "architecture",
    "main",
    8,
    "exact",
  ),
);
if (architecture.lens !== "architecture") throw new Error(architecture.lens);
if (architecture.modules.length !== 1) {
  throw new Error(`modules=${architecture.modules.length}`);
}
if (architecture.modules[0].language !== "rust") {
  throw new Error(architecture.modules[0].language);
}
const capsule = JSON.parse(
  core.capsuleView(
    "rust",
    "a.rs",
    "fn helper() {}\nfn main() { helper(); }\n",
    "calls",
    "main",
    8,
    "exact",
    undefined,
    3,
  ),
);
if (capsule.intent.lens !== "calls") throw new Error(capsule.intent.lens);
if (capsule.fuel.nodes !== 8) throw new Error(`fuel=${capsule.fuel.nodes}`);
if (capsule.expires_epoch !== 3) throw new Error(`expires=${capsule.expires_epoch}`);
if (capsule.ambiguous !== 0) throw new Error(`ambiguous=${capsule.ambiguous}`);
// Absent token limit is "no limit"; reporting 0 would claim the opposite of the
// grant the call made, and would contradict the intent it reports beside it.
if (capsule.intent.tokens !== null) throw new Error(`intent tokens=${capsule.intent.tokens}`);
if (capsule.fuel.tokens !== capsule.intent.tokens) {
  throw new Error(`fuel tokens=${capsule.fuel.tokens} intent=${capsule.intent.tokens}`);
}
const limited = JSON.parse(
  core.capsuleView("rust", "a.rs", src, "calls", "main", 8, "exact", 100, 3),
);
if (limited.fuel.tokens !== 100 || limited.intent.tokens !== 100) {
  throw new Error(`limited fuel=${limited.fuel.tokens} intent=${limited.intent.tokens}`);
}
// A token limit is enforced on the capsule path too, not just accepted.
if (!refusalOf(() => core.capsuleView("rust", "a.rs", src, "calls", "main", 8, "exact", 0, 3)).includes("token budget")) {
  throw new Error("capsule token limit not enforced");
}
const os = require("node:os");
const store = fs.mkdtempSync(path.join(os.tmpdir(), "tensor-node-core-"));
function coreCall(request) {
  const response = JSON.parse(core.coreExecute(JSON.stringify(request)));
  if (!response.ok) throw new Error(response.error);
  return response;
}
function coreRefusal(request) {
  return JSON.parse(core.coreExecute(JSON.stringify(request)));
}
const opened = coreCall({ op: "core.open", store });
const handle = opened.handle;
coreCall({
  op: "core.ingest",
  handle,
  language: "rust",
  path: "a.rs",
  source: "fn helper() {}\nfn main() { helper(); }\n",
});
coreCall({
  op: "core.ingest",
  handle,
  language: "typescript",
  path: "a.ts",
  source: "function helper() {}\nfunction main() { helper(); }\n",
});
const coreView = coreCall({
  op: "core.lens",
  handle,
  lens: "calls",
  name: "main",
  budget: 8,
});
if (coreView.view.edges.length !== 2) throw new Error("core pair missing");
// A malformed or absent source field must not clear or create a file, and an
// invalid request must leave the candidate exactly as it was.
const beforeNodes = JSON.stringify(coreView.view.nodes);
for (const source of [42, null, true, ["fn x() {}"]]) {
  const response = coreRefusal({
    op: "core.ingest",
    handle,
    language: "rust",
    path: "b.rs",
    source,
  });
  if (response.ok) throw new Error(`source ${JSON.stringify(source)} accepted`);
}
const missing = coreRefusal({
  op: "core.ingest",
  handle,
  language: "rust",
  path: "b.rs",
});
if (missing.ok) throw new Error("absent source accepted as a replacement");
if (coreCall({ op: "core.stats", handle }).files !== 2) {
  throw new Error("refused ingest changed the file set");
}
// A refused rename must not move the base candidate, and the capsule it
// consumed must not be reusable.
const authority = coreCall({
  op: "core.capsule",
  handle,
  lens: "definitions",
  name: "helper",
  budget: 2,
  tokens: 100,
  expires: 20,
});
const badName = coreRefusal({
  op: "core.rename",
  handle,
  capsule: authority.capsule,
  path: "a.rs",
  old: "helper",
  new: "two words",
});
if (badName.ok) throw new Error("whitespace name accepted");
if (!`${badName.error}`.includes("whitespace")) {
  throw new Error(`bad name error=${badName.error}`);
}
const afterNodes = JSON.stringify(
  coreCall({ op: "core.lens", handle, lens: "calls", name: "main", budget: 8 }).view.nodes,
);
if (afterNodes !== beforeNodes) throw new Error("refused rename changed the base view");
if (coreCall({ op: "core.stats", handle }).files !== 2) {
  throw new Error("refused rename changed the file set");
}
if (coreRefusal({ op: "core.rename", handle, capsule: authority.capsule, path: "a.rs", old: "helper", new: "util" }).ok) {
  throw new Error("consumed capsule was accepted again");
}
const retry = coreCall({
  op: "core.capsule",
  handle,
  lens: "definitions",
  name: "helper",
  budget: 2,
  tokens: 100,
  expires: 20,
});
const rename = coreCall({
  op: "core.rename",
  handle,
  capsule: retry.capsule,
  path: "a.rs",
  old: "helper",
  new: "util",
});
if (rename.replacements !== 2) throw new Error("rename references missing");
if (rename.source !== "fn util() {}\nfn main() { util(); }\n") {
  throw new Error(`rename source=${JSON.stringify(rename.source)}`);
}
// Only the intended file changed: the other language's definition of the old
// name still exists under the old name.
const untouched = coreCall({
  op: "core.lens",
  handle,
  lens: "definitions",
  name: "helper",
  budget: 8,
});
if (untouched.view.nodes.length !== 1 || untouched.view.nodes[0].path !== "a.ts") {
  throw new Error(`unintended file changed: ${JSON.stringify(untouched.view.nodes)}`);
}
const committed = coreCall({ op: "core.commit", handle });
if (!/^[0-9a-f]{64}$/.test(committed.epoch)) throw new Error("bad epoch");
// Unknown handles, unknown operations and undecodable requests fail closed.
for (const request of ["{not json", "[]", "null"]) {
  if (JSON.parse(core.coreExecute(request)).ok) {
    throw new Error(`undecodable request accepted: ${request}`);
  }
}
for (const request of [
  { op: "core.nope", handle },
  { op: "core.stats", handle: 999999 },
  { op: "core.close", handle: 999999 },
]) {
  if (coreRefusal(request).ok) throw new Error(`accepted ${JSON.stringify(request)}`);
}
coreCall({ op: "core.close", handle });
const reopened = coreCall({ op: "core.open", store });
const stats = coreCall({ op: "core.stats", handle: reopened.handle });
if (stats.files !== 2) throw new Error(`reopened files=${stats.files}`);
const reopenedView = coreCall({
  op: "core.lens",
  handle: reopened.handle,
  lens: "definitions",
  name: "util",
  budget: 8,
});
if (reopenedView.view.nodes.length !== 1) {
  throw new Error(`reopened rename not retained: ${JSON.stringify(reopenedView.view.nodes)}`);
}
coreCall({ op: "core.close", handle: reopened.handle });
const stale = JSON.parse(core.coreExecute(JSON.stringify({ op: "core.close", handle: reopened.handle })));
if (stale.ok) throw new Error("stale handle accepted");
console.log(
  `node=${process.version} napi=${process.versions.napi} arch=${process.arch} platform=${process.platform} names=${names.length} sexp=${sexp} query=${captures.join(",")} nodes=${view.nodes.length} edges=${view.edges.length} deps=${view.dependencies.length} dataflow=${dataflow.edges.length} fields=${fields.fields.length} effect=${effect.fields.length} coreFiles=${stats.files} coreReplacements=${rename.replacements}`,
);
missingStoreRequestsFailClosed();
function missingStoreRequestsFailClosed() {
  for (const fields of [{}, { store: "" }, { store: 42 }, { store: null }, { store: false }]) {
    const response = JSON.parse(core.coreExecute(JSON.stringify({ op: "core.open", ...fields })));
    if (response.ok) throw new Error(`invalid store accepted: ${JSON.stringify(fields)}`);
  }
}
