# tensor-receipt contract

## Purpose and layer

L10. This crate defines the following canonical evidence records and fixed verification checks. Verification checks the stated bindings; it does not re-run a parser, resolve a name or raise the grade of a result.

- `Receipt`: one result described relative to a dependency frontier, a
  rule-pack set, an evidence grade and channel, a result digest and an explicit
  residue.
- `IdentityReceipt`: the mediation path of one identity epoch; for every live
  orbit, the deciding event with its grade and channel, plus the retired ledger
  and the ambiguity count.

A receipt is an account, not a re-execution. The crate is a serialization and
verification boundary; producers such as lenses and the identity layer remain
responsible for computing truthful facts.

Dependencies, exactly as declared in `Cargo.toml`:

- `tensor-digest`: SHA-256 for the integrity suffix and for `IdentityReceipt`
  digests.
- `tensor-identity`: `Index`, `OrbitId`, `Event`, `Grade`, `Channel`.
- dev-only: `tensor-syntax`, so tests can build a real language handle.

Callers today: `tensor-lens` builds `Receipt`s from real views, `tensor-cache`
and `tensor-codemode` carry them, the dev-only `tensor-measure` harness reports
their layout sizes, and the integration tests of `tensor-lens` and
`tensor-codemode` verify them with `Verifier`.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `Receipt`, `Verifier`, `DecodeError`, `VerifyError` |
| `src/identity.rs` | `Mediation`, `IdentityReceipt`, `of`, `encode`, `decode`, `digest`, `verify` |
| `src/calibration.rs` | `Calibration`, `GradeCalibration` (experimental) |
| `src/constants.rs` | `Constant`, `Amendment`, `ConstantsLedger` (experimental) |

## Public surface

`Receipt`:

- `Receipt::new(frontier, rules, grade, channel, result, residue)`.
- Accessors: `frontier`, `rules`, `grade`, `channel`, `result`, `residue`.
- `encode()`: canonical bytes with a SHA-256 integrity suffix.
- `decode(bytes)`: integrity-checked inverse.

`Verifier`:

- `Verifier::new(frontier, minimum, require_residue)`.
- `verify(&Receipt)`: checks exactly three fixed fields; the frontier digest
  matches, the grade is at least `minimum`, and residue is non-empty when
  required.

`IdentityReceipt`:

- `Mediation::new(id, event, grade, channel)` with `id`, `event`, `grade`,
  `channel`.
- `IdentityReceipt::new(file, epoch, source, language, orbits, retired,
  ambiguities)` for raw construction, and `IdentityReceipt::of(&Index)` to read
  a committed index.
- Accessors: `file`, `epoch`, `source`, `language`, `orbits`, `retired`,
  `ambiguities`.
- `encode`, `decode`, `digest`, `verify(&Index)`.

Errors: `DecodeError(&'static str)` and `VerifyError { FrontierMismatch,
GradeTooLow, MissingResidue, Identity(&'static str) }`.

Experimental: `Calibration` / `GradeCalibration` (`record`, `grade`,
`confidence`, `overconfidence`, `curve`, `is_empty`), and `ConstantsLedger` /
`Constant` / `Amendment` (`declare`, `amend`, `constant`, `amendments`).

## On-disk formats

Both formats are canonical, versioned and self-checking.

- Receipt: magic `TRCP`, version `1`, flags `u16 = 0`, frontier, `u32` rule
  count and rule digests, one grade byte, one channel byte, result digest,
  `u32` residue length and UTF-8 residue, then the SHA-256 integrity suffix.
- Identity receipt: magic `TIDR`, version `1`, flags `u16 = 0`, file name,
  `u32` epoch, source digest, language digest, mediations (id bits, event,
  grade, channel), retired ids and `u32` ambiguity count, then the integrity
  suffix.

Decode refuses a short buffer, wrong magic/version/flags, an integrity
mismatch, a count larger than the remaining bytes allow, an unknown grade or
channel byte, non-UTF-8 residue, a truncated field and trailing bytes.

## Invariants

- Equal receipt fields produce identical bytes; the encoding has no map
  iteration, clock or platform dependency.
- The integrity suffix detects accidental corruption. It is not a signature and
  proves nothing about who produced the bytes.
- `Verifier::verify` checks only the frontier, the minimum grade and residue
  presence. It never re-runs a lens, never acquires source, never queries a
  workspace and never upgrades a grade.
- A frontier is the caller's declared dependency set. A lens receipt binds the
  fingerprint of the files its view actually read, so an unrelated file change
  leaves it valid; other producers may bind their own frontier.
- Residue is explicit text naming omissions, degradation or limits. A receipt
  with an acceptable grade can still be incomplete, and `require_residue`
  refuses an empty or whitespace-only residue.
- `IdentityReceipt::of` skips a live orbit that has no worldline, so the receipt
  cannot be built for an inconsistent index; `verify` then reports the missing
  orbit instead of hiding the gap.
- `IdentityReceipt::verify` compares, in order: file, epoch, source digest,
  language digest, retired ledger, ambiguity count, orbit count, then each live
  orbit's presence, uniqueness, final worldline event, grade and channel. It
  reads the supplied `Index`; it never recomputes syntax.
- Accepted evidence is never silently strengthened: `VerifyError::Identity`
  names the first field that disagreed.

## Error model

- `DecodeError`: malformed or corrupt bytes, with a static reason.
- `VerifyError::FrontierMismatch`: the receipt belongs to another frontier.
- `VerifyError::GradeTooLow`: the declared grade is below the policy minimum.
- `VerifyError::MissingResidue`: the policy requires explicit residue.
- `VerifyError::Identity(&'static str)`: the first identity field that did not
  match (`file`, `epoch`, `source`, `language`, `retired ledger`,
  `ambiguity count`, `orbit count`, `missing orbit`, `duplicate orbit`,
  `missing worldline`, `event`, `evidence`).

Producers must preserve their own structured refusals and residue. An empty
residue is not a substitute for an omitted dependency.

## Determinism class

Encoding, decoding and every fixed check are deterministic for the same receipt
and expected values. No clock, randomness, network, locale or platform layout
participates. `IdentityReceipt::digest` is the SHA-256 of the canonical bytes,
so it is stable across runs and platforms for the same epoch content.

Not deterministic by construction: whether a producer's claimed result is true.
That is the producer's obligation, outside this crate's check.

## Fuel, cancellation and call boundary

Encoding, decoding and verification are bounded synchronous calls over
in-memory values: no I/O, no callback, no thread, no watcher, retry or timer.
There is no fuel counter because there is no recursion or search. A caller must
bound receipt size itself (rule count, residue length, orbit count) and must
include producer work in any end-to-end deadline.

## Unsafe boundary

`#![forbid(unsafe_code)]` at the crate root. No unsafe leaves.

## Feature flags

None.

## Tests

`crates/tensor-receipt/tests/receipt.rs`:

- `canonical_receipts_round_trip_and_verify`
- `frontier_grade_residue_and_integrity_fail_closed`
- `identity_receipts_name_each_mediation_and_verify`
- `calibration_curve_measures_overconfidence_per_grade` (experimental module)
- `constants_ledger_prices_amendments_and_refuses_duplicates` (experimental
  module)

`crates/tensor-lens/tests/lens.rs` verifies real lens receipts and
`crates/tensor-codemode/tests/core_session.rs` decodes a stored lens receipt and
verifies it independently with this crate.

## Status and limits

Implemented: canonical receipt and identity-receipt codecs with integrity
suffixes, the fixed three-field verifier, per-orbit identity mediation
verification, and the two experimental utilities at their local behavior.

Not implemented, therefore not claimed:

- Cryptographic signatures, key management, authentication or non-repudiation.
- Proof-carrying code, general computation validation or semantic truth
  checking. The fixed verifier cannot detect a false claim whose fields agree
  with producer state that is itself wrong.
- Adapter, performance or external-service validation.
- Calibration as an authority: recorded numbers do not become valid by being
  recorded, and a priced amendment is not a governance authority. Neither module
  is wired into alpha receipt verification or core commits.
- Any latency claim.

Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md). A verified receipt binds a result to its declared evidence; it does not qualify a new lens family or a later release candidate.
