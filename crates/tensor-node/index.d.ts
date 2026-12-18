/** Lens names accepted by `lensView`, `capsuleView` and the lens/capsule requests. */
export type LensName =
  | "definitions"
  | "calls"
  | "dataflow"
  | "fields"
  | "effect"
  | "security"
  | "architecture"
  | "polyglot";

/** Materialization mode: `exact` refuses an insufficient budget, `degrade` trims the view. */
export type LensMode = "exact" | "degrade";

/** Evidence grade label, weakest `E0` to strongest `E5`. */
export type Grade = "E0" | "E1" | "E2" | "E3" | "E4" | "E5";

export interface ViewNode {
  path: string;
  name: string;
  kind: string;
  language: string;
  start: number;
  end: number;
  orbit: string;
}

export interface ViewEdge {
  path: string;
  name: string;
  language: string;
  target_language: string;
  start: number;
  end: number;
  corroborated: boolean;
}

export interface ViewField {
  orbit: string;
  key: string;
  value: string;
  grade: Grade;
}

export interface ViewModule {
  path: string;
  language: string;
  definitions: number;
}

/** A file the view depends on; `digest` is lowercase hex, or empty when the file is unknown. */
export interface ViewDependency {
  path: string;
  digest: string;
}

export interface Hologram {
  definitions: number;
  edges: number;
  included: number;
  included_edges: number;
  fields: number;
  included_fields: number;
  estimated_bytes: number;
  estimated_tokens: number;
  grade: Grade;
}

/** `frontier` and `result` are lowercase hex digests. */
export interface ViewReceipt {
  frontier: string;
  grade: Grade;
  result: string;
  residue: string;
}

/** One materialized lens view. */
export interface View {
  lens: LensName;
  nodes: ViewNode[];
  edges: ViewEdge[];
  fields: ViewField[];
  modules: ViewModule[];
  dependencies: ViewDependency[];
  hologram: Hologram;
  receipt: ViewReceipt;
}

export interface LensPlan {
  definitions: number;
  nodes: string[];
  edges: number;
  fields: number;
  minimum_budget: number;
  sufficient: boolean;
  grade: Grade;
  estimated_bytes: number;
  estimated_tokens: number;
}

/** Parsed result of `lensView` and the stateless `lens` op. */
export interface LensView extends View {
  plan: LensPlan;
}

/** `tokens` is `null` when the call set no token limit. */
export interface CapsuleIntent {
  lens: LensName;
  name: string;
  budget: number;
  tokens: number | null;
}

/** Parsed result of `capsuleView` and the stateless `capsule` op. */
export interface CapsuleView extends LensView {
  intent: CapsuleIntent;
  fuel: { nodes: number; tokens: number | null };
  expires_epoch: number;
  ambiguous: number;
}

/**
 * Lease of a core-session capsule. `fuel.tokens` records the platform maximum
 * (`2 ** 64 - 1` on 64-bit hosts, not exact as a JavaScript number) when no
 * token limit was set.
 */
export interface CoreCapsuleLease {
  expires_epoch: number;
  frontier: string;
  fuel: { nodes: number; tokens: number };
  ambiguities: number;
}

export interface CoreCapsuleView extends View {
  capsule: CoreCapsuleLease;
}

export interface ParseRequest {
  op: "parse";
  language: string;
  source: string;
}

export interface QueryRequest {
  op: "query";
  language: string;
  source: string;
  query: string;
}

/** Omitted or `null` optional fields take the defaults `path: "input"`, `budget: 0`, `mode: "exact"`, no token limit. */
export interface LensRequest {
  op: "lens";
  language: string;
  source: string;
  lens: LensName;
  name: string;
  path?: string | null;
  budget?: number | null;
  mode?: LensMode | null;
  tokens?: number | null;
}

/** `expires` defaults to `0` when omitted or `null`. */
export interface CapsuleRequest extends Omit<LensRequest, "op"> {
  op: "capsule";
  expires?: number | null;
}

/** `epoch` selects a historical root: exactly 32 bytes as hex. */
export interface CoreOpenRequest {
  op: "core.open";
  store: string;
  epoch?: string | null;
}

export interface CoreHandleRequest<Op extends "core.close" | "core.commit" | "core.reopen" | "core.stats"> {
  op: Op;
  handle: number;
}

export interface CoreFileRequest<Op extends "core.ingest" | "core.replace"> {
  op: Op;
  handle: number;
  language: string;
  path: string;
  source: string;
}

export interface CoreLensRequest {
  op: "core.lens";
  handle: number;
  lens: LensName;
  name: string;
  budget: number;
  tokens?: number | null;
}

export interface CoreCapsuleRequest extends Omit<CoreLensRequest, "op"> {
  op: "core.capsule";
  expires: number;
}

export interface CoreRenameRequest {
  op: "core.rename";
  handle: number;
  capsule: number;
  path: string;
  old: string;
  new: string;
}

/** Requests accepted by `coreExecute` (and by `execute`). */
export type CoreRequest =
  | CoreOpenRequest
  | CoreHandleRequest<"core.close">
  | CoreFileRequest<"core.ingest">
  | CoreFileRequest<"core.replace">
  | CoreLensRequest
  | CoreCapsuleRequest
  | CoreRenameRequest
  | CoreHandleRequest<"core.commit">
  | CoreHandleRequest<"core.reopen">
  | CoreHandleRequest<"core.stats">;

/** Requests accepted by `execute`. */
export type ExecuteRequest = ParseRequest | QueryRequest | LensRequest | CapsuleRequest | CoreRequest;

/** Success payloads of the stateless ops, keyed by `op`. */
export interface StatelessResults {
  parse: { sexp: string };
  query: { captures: string[] };
  lens: { view: LensView };
  capsule: { view: CapsuleView };
}

/** Success payloads of the core-session ops, keyed by `op`. `epoch` and `parent` digests are lowercase hex. */
export interface CoreResults {
  "core.open": { handle: number };
  "core.close": Record<never, never>;
  "core.ingest": { files: number };
  "core.replace": Record<never, never>;
  "core.lens": { view: View };
  "core.capsule": { capsule: number; view: CoreCapsuleView };
  "core.rename": { orbit: string; replacements: number; source: string };
  "core.commit": { epoch: string };
  "core.reopen": { files: number };
  "core.stats": { files: number; hits: number; misses: number; epoch: number; parent: string | null };
}

export type StatelessOp = keyof StatelessResults;
export type CoreOp = keyof CoreResults;
export type ExecuteOp = StatelessOp | CoreOp;

/** Refusal result: malformed JSON, unknown op, invalid field or a failed operation. */
export interface Failure {
  ok: false;
  error: string;
}

/** Parsed result of `coreExecute` for the given op(s). */
export type CoreResponse<Op extends CoreOp = CoreOp> =
  | Failure
  | (Op extends CoreOp ? { ok: true } & CoreResults[Op] : never);

/** Parsed result of `execute` for the given op(s). */
export type ExecuteResponse<Op extends ExecuteOp = ExecuteOp> =
  | Failure
  | (Op extends StatelessOp
      ? { ok: true } & StatelessResults[Op]
      : Op extends CoreOp
        ? { ok: true } & CoreResults[Op]
        : never);

/** Shipped host-selection names, in roster order. */
export declare function languageNames(): string[];

/**
 * Parse one source string and return the root S-expression.
 * @throws Error for an unknown language or a refused parse.
 */
export declare function parseSexp(language: string, source: string): string;

/**
 * Parse and run one query, returning capture text in match order.
 * @throws Error for an unknown language, a refused parse or an invalid query.
 */
export declare function queryTexts(language: string, source: string, query: string): string[];

/**
 * Materialize one lens and return JSON text of a {@link LensView}.
 * `budget` and `tokens` must be integers in `0..=4294967295`; omitted or `null` `tokens` means no limit.
 * @throws Error for an unknown language, lens or mode, a malformed count, failed ingestion or an exceeded budget.
 */
export declare function lensView(
  language: string,
  path: string,
  source: string,
  lens: LensName,
  name: string,
  budget: number,
  mode: LensMode,
  tokens?: number | null,
): string;

/**
 * Materialize one capsule and return JSON text of a {@link CapsuleView}.
 * Counts follow {@link lensView}; `expires` uses the same range.
 * @throws Error under the same conditions as {@link lensView}.
 */
export declare function capsuleView(
  language: string,
  path: string,
  source: string,
  lens: LensName,
  name: string,
  budget: number,
  mode: LensMode,
  tokens: number | null | undefined,
  expires: number,
): string;

/**
 * Execute one JSON-encoded {@link CoreRequest} and return JSON text of a {@link CoreResponse}.
 * Never throws for request problems; they come back as a {@link Failure}.
 */
export declare function coreExecute(request: string): string;

/**
 * Execute one JSON-encoded {@link ExecuteRequest} (stateless or `core.*`) and return JSON text of an {@link ExecuteResponse}.
 * Never throws for request problems; they come back as a {@link Failure}.
 */
export declare function execute(request: string): string;
