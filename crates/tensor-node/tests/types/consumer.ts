import * as api from "tensor-node";
import type {
  CapsuleRequest,
  CapsuleView,
  CoreCapsuleView,
  CoreRequest,
  CoreResponse,
  ExecuteRequest,
  ExecuteResponse,
  Grade,
  LensView,
  View,
} from "tensor-node";

function decode<T>(text: string): T {
  return JSON.parse(text) as T;
}

const source = "fn helper() {}\nfn main() { helper(); }\n";
const names: string[] = api.languageNames();
const sexp: string = api.parseSexp("rust", source);
const captures: string[] = api.queryTexts("rust", source, "(function_item name: (identifier) @name)");

const lens = decode<LensView>(api.lensView("rust", "lib.rs", source, "definitions", "helper", 64, "exact"));
const lensTokens = decode<LensView>(api.lensView("rust", "lib.rs", source, "calls", "helper", 64, "degrade", 4096));
const lensNull = decode<LensView>(api.lensView("rust", "lib.rs", source, "dataflow", "helper", 64, "exact", null));
const grade: Grade = lens.receipt.grade;
const sufficient: boolean = lens.plan.sufficient;
const corroborated: boolean[] = lensTokens.edges.map((edge) => edge.corroborated);
const residue: string = lensNull.receipt.residue;

const capsule = decode<CapsuleView>(
  api.capsuleView("rust", "lib.rs", source, "definitions", "helper", 64, "exact", undefined, 3),
);
const capsuleTokens: number | null = capsule.fuel.tokens;
const intentTokens: number | null = capsule.intent.tokens;
const expiresEpoch: number = capsule.expires_epoch;

const parseRequest: ExecuteRequest = { op: "parse", language: "rust", source };
const parsed = decode<ExecuteResponse<"parse">>(api.execute(JSON.stringify(parseRequest)));
const parsedText: string = parsed.ok ? parsed.sexp : parsed.error;

const capsuleRequest: CapsuleRequest = { op: "capsule", language: "rust", source, lens: "definitions", name: "helper", tokens: null };
const capsuled = decode<ExecuteResponse<"capsule">>(api.execute(JSON.stringify(capsuleRequest)));
const capsuledFuel: number | null = capsuled.ok ? capsuled.view.fuel.tokens : null;

const openRequest: CoreRequest = { op: "core.open", store: "/tmp/tensor-node-store" };
const opened = decode<CoreResponse<"core.open">>(api.coreExecute(JSON.stringify(openRequest)));
const handle: number = opened.ok ? opened.handle : 0;
const issue: CoreRequest = { op: "core.capsule", handle, lens: "definitions", name: "helper", budget: 64, expires: 3 };
const issued = decode<CoreResponse<"core.capsule">>(api.coreExecute(JSON.stringify(issue)));
const issuedView: CoreCapsuleView | undefined = issued.ok ? issued.view : undefined;
const leaseTokens: number | undefined = issuedView?.capsule.fuel.tokens;
const rename: CoreRequest = { op: "core.rename", handle, capsule: issued.ok ? issued.capsule : 0, path: "lib.rs", old: "helper", new: "assist" };
const renamed = decode<CoreResponse<"core.rename">>(api.coreExecute(JSON.stringify(rename)));
const replacements: number = renamed.ok ? renamed.replacements : 0;
const stats = decode<CoreResponse<"core.stats">>(api.execute(JSON.stringify({ op: "core.stats", handle } satisfies ExecuteRequest)));
const parent: string | null = stats.ok ? stats.parent : null;
const anyCore = decode<CoreResponse>(api.coreExecute("{}"));
const coreView: View | undefined = anyCore.ok && "view" in anyCore ? anyCore.view : undefined;

const surface: { [Name in keyof typeof api]: unknown } = {
  languageNames: names,
  parseSexp: sexp,
  queryTexts: captures,
  lensView: [grade, sufficient, corroborated, residue],
  capsuleView: [capsuleTokens, intentTokens, expiresEpoch],
  coreExecute: [replacements, leaseTokens, coreView],
  execute: [parsedText, capsuledFuel, parent],
};

// @ts-expect-error unknown lens names are rejected at compile time
api.lensView("rust", "lib.rs", source, "tokens", "helper", 64, "exact");
// @ts-expect-error unknown modes are rejected at compile time
api.lensView("rust", "lib.rs", source, "calls", "helper", 64, "fast");
// @ts-expect-error capsuleView requires expires
api.capsuleView("rust", "lib.rs", source, "definitions", "helper", 64, "exact", 10);
// @ts-expect-error counts are numbers, not strings
api.lensView("rust", "lib.rs", source, "calls", "helper", "64", "exact");
// @ts-expect-error parseSexp returns text
const notNumber: number = api.parseSexp("rust", source);
// @ts-expect-error core.lens requires a budget
const noBudget: CoreRequest = { op: "core.lens", handle, lens: "calls", name: "helper" };
// @ts-expect-error a failure carries no payload
const leaked: number = (anyCore as CoreResponse<"core.open">).handle;

export { surface, notNumber, noBudget, leaked };
