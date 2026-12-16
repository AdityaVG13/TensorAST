"use strict";

const { existsSync } = require("node:fs");
const { join } = require("node:path");

const targets = new Map([
  ["darwin-arm64", "darwin-arm64"],
  ["linux-x64", "linux-x64-gnu"],
]);

function load() {
  const host = `${process.platform}-${process.arch}`;
  const target = targets.get(host);
  if (target === undefined) {
    throw new Error(
      `tensor-node has no native binary for ${host}; supported: ${[...targets.values()].join(", ")}`,
    );
  }
  const file = join(__dirname, `tensor-node.${target}.node`);
  if (!existsSync(file)) {
    throw new Error(
      `tensor-node native binary for ${target} is missing: ${file}; build it with ` +
        "`cargo build -p tensor-node --release` and copy target/release/libtensor_node." +
        `${process.platform === "darwin" ? "dylib" : "so"} to that path`,
    );
  }
  try {
    return require(file);
  } catch (cause) {
    throw new Error(`tensor-node failed to load ${file} (built for ${target})`, { cause });
  }
}

const binding = load();

module.exports = binding;
module.exports.languageNames = binding.languageNames;
module.exports.parseSexp = binding.parseSexp;
module.exports.queryTexts = binding.queryTexts;
module.exports.lensView = binding.lensView;
module.exports.capsuleView = binding.capsuleView;
module.exports.coreExecute = binding.coreExecute;
module.exports.execute = binding.execute;
