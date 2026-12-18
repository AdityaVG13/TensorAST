import { execute, languageNames } from "tensor-node";
import type { ExecuteResponse } from "tensor-node";

const names: string[] = languageNames();
const result = JSON.parse(execute(JSON.stringify({ op: "parse", language: names[0] ?? "rust", source: "" }))) as ExecuteResponse<"parse">;

export const sexp: string = result.ok ? result.sexp : result.error;
