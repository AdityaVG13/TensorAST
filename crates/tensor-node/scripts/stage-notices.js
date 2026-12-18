"use strict";

// npm only packs files inside the package. Stage from the repository on every
// pack, never from a possibly outdated copy in a previous tarball.
const { copyFileSync, mkdirSync, readFileSync, writeFileSync } = require("node:fs");
const { join, resolve } = require("node:path");
const root = resolve(__dirname, "../../..");
const licenses = resolve(__dirname, "../licenses");

mkdirSync(licenses, { recursive: true });
for (const file of ["LICENSE", "THIRD-PARTY-GRAMMARS.md"]) {
  copyFileSync(join(root, file), join(licenses, file));
}

let notice = readFileSync(join(root, "NOTICE.md"), "utf8");
const iterator = "crates/tensor-syntax/src/streaming_iterator.LICENSE";
if (notice.includes(iterator)) {
  // The npm package does not ship the Rust source tree referenced in NOTICE.
  notice += "\n## Vendored streaming iterator\n\n" + readFileSync(join(root, iterator), "utf8");
}
writeFileSync(join(licenses, "NOTICE.md"), notice);
