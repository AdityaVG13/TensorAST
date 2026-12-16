# Formal models

Bounded TLA+ models of two TensorAST protocols, checked with TLC. Every
action names the Rust function and lines it models, so a change to that code
should come with a change to the model.

| Model | Rust | What TLC proves within the bounds |
|---|---|---|
| `epoch/EpochPublish.tla` | `crates/tensor-epoch/src/lib.rs` | publication under `LEASE`, recovery and repair never promote an unpublished root, never roll back a published one, and fail closed on I/O errors |
| `recovery/RecoveryFuel.tla` | `crates/tensor-engine/src/control.rs`, `parse/mod.rs`, `parse/recovery/session/driver.rs` | every parse loop iteration is charged, fuel is never overdrawn, refusals are sticky and explained, and every parse ends |

## Running

`formal/check.sh` runs every model clean and then every deliberate mutant,
which must violate the property it targets. A control can omit the target
invariant to check that the other properties still hold. A filter matching
no checks exits 2. When a check runs, the script prints the path to its
retained temporary run files.

```sh
TLA2TOOLS=/path/to/tla2tools.jar formal/check.sh            # everything
TLA2TOOLS=/path/to/tla2tools.jar formal/check.sh RecoveryFuel
```

Checked with the TLA+ tools v1.8.0 release (`tla2tools.jar`, sha256
`23fd7a13617b05a86f2ed3de0d86776968fa1f4096bbff2f5db98190728d091d`) on
OpenJDK 17 with 4 workers.

## EpochPublish

Processes commit (stage a manifest, take `LEASE`, check the parent, rename
`CURRENT`, sync the directory, append `JOURNAL`) or repair `CURRENT`, while
the environment kills processes, loses power, deletes or truncates
`CURRENT`, damages a manifest, and makes `CURRENT` or `JOURNAL` unreadable.
`CURRENT` has a volatile and a durable view; a rename becomes durable only
through a directory sync, which is best effort. A damaged `CURRENT` keeps a
prefix of the id it held: 16 or more hex digits are unique, fewer may be
shared with any other root.

Bounds: 2 processes, 2 root ids, 1 damage event, 1 power loss.

Invariants: `TypeOK`, `LeaseExclusive`, `JournalOnlyPublished`,
`NeverPromotesUnpublished`, `NoSilentRollback`, `FailsClosed`,
`LongDigitsRestore`, `ShortDigitsNeverSelect`, `ShortDigitsVeto`,
`StaleCurrentFailsAudit`. Action properties: `PublishCheckHolds`,
`RepairWritesPublished`, `RepairNoRollback`.

| Mutant | Defect | Caught by |
|---|---|---|
| `stale_repair` | `repair` as shipped at 2bb2ae60: decides before `LEASE`, re-checks only `CURRENT` | `RepairNoRollback` |
| `no_veto` | short digits never veto the journal fallback | `ShortDigitsVeto` |
| `short_identifies` | short digits select a root like long ones | `ShortDigitsNeverSelect` |
| `check_outside_lease` | `publish` checks the parent before taking `LEASE` | `PublishCheckHolds` |
| `journal_before_rename` | `JOURNAL` is appended before `CURRENT` is renamed | `JournalOnlyPublished` |

`stale_repair` is a real defect TLC found in the shipped code, fixed in
#29 (a05a749d, `fix(epoch): recover again under the lease before repair
rewrites CURRENT`). A repair read `CURRENT` (missing) and `JOURNAL` (`[r1]`) while a
publisher held `LEASE` between renaming `CURRENT` to `r2` and appending `r2`
to `JOURNAL`, with `CURRENT` lost in that window. The publisher appended
and released `LEASE`; the repair took it, saw `CURRENT` still missing and
rewrote it to `r1`, rolling back the journaled `r2`. `repair` now recovers
again under `LEASE` and yields `Conflict` unless both the pointer and the
recovered root are unchanged. The regression test
`repair_never_rolls_back_a_root_journaled_after_it_looked` in
`crates/tensor-epoch/tests/epoch.rs` forces this interleaving with a FIFO
in place of `JOURNAL`.

## RecoveryFuel

One parse runs `parse_core`'s step loop. A step continues, skips a token,
records an input refusal, publishes, or opens a recovery session whose
rounds step frontiers. Every loop iteration charges the `Invocation` before
its body: `permit` per step, `Work::require` per round (one unit per live
head) and per frontier step. Charges poll every `WORK_PER_PERMISSION_POLL`
units, where a cancellation flag, a passed deadline or a callback refuses.
The model covers limited and unlimited invocations, with and without
observers, and runs each loop with and without its static cap
(`step_budget`, the session's round count, `MAX_STEP_LOOP`): uncapped, only
fuel can end a loop.

Bounds (scaled down): fuel 6, poll every 2 units, step budget 3, 2 rounds,
step loop 2, at most 2 units per charge. A charge crosses at most one poll
boundary (`MaxUnits <= PollEvery`); live heads are folded into one frontier
step loop per round; `run_step` and `step_round_frontier` outcomes are free
choices.

Invariants: `FuelNeverOverdrawn`, `TypeOK`, `IterationsCharged`,
`PublishOnlyUnrefused`, `RefusalExplained`, `ResourceOnlyAtBudget`. Action
property: `RefusalSticky`. Liveness under weak fairness: `Terminates`.

| Mutant | Defect | Caught by |
|---|---|---|
| `uncharged_round` | a session round skips its `Work::require` | `IterationsCharged`; with that invariant left out, `Terminates` (a two-state lasso of uncharged rounds) |
| `flat_round` | a round charges one unit even when there are two live heads | `IterationsCharged`; without it, the other checks including `Terminates` pass |
| `overdraw` | `charge_at` spends without checking the remaining fuel | `FuelNeverOverdrawn` |

`IterationsCharged` compares the increase in `spent` with the work owed
on entry to a loop body. A refusal can stop at a poll boundary after a
partial debit, because it does not enter the body.

## Results

`formal/check.sh` on 2026-12-15 (4 workers, Apple silicon):

| Check | Outcome | States generated | Distinct | Depth | Time |
|---|---|---:|---:|---:|---:|
| EpochPublish | pass | 145,291,529 | 23,704,536 | 42 | 169 s |
| `stale_repair` | `RepairNoRollback` violated | 9,785,929 | 2,063,705 | 21 | 20 s |
| `no_veto` | `ShortDigitsVeto` violated | 26,199 | 7,394 | 11 | 1 s |
| `short_identifies` | `ShortDigitsNeverSelect` violated | 1,204 | 440 | 7 | 0 s |
| `check_outside_lease` | `PublishCheckHolds` violated | 55,157 | 15,409 | 12 | 1 s |
| `journal_before_rename` | `JournalOnlyPublished` violated | 700 | 274 | 6 | 0 s |
| RecoveryFuel | pass, `Terminates` included | 12,538 | 5,046 | 46 | 1 s |
| `uncharged_round` | `IterationsCharged` violated | 200 | 85 | 5 | 0 s |
| `uncharged_round` without `IterationsCharged` | `Terminates` violated | 7,818 | 3,261 | 46 | 0 s |
| `overdraw` | `FuelNeverOverdrawn` violated | 1,193 | 439 | 8 | 1 s |

Mutant runs stop at the first violation, so their counts vary a little
between runs with several workers.

## Limits

The checks are exhaustive only within the bounds above. EpochPublish treats
the vault as a set of intact manifests, `JOURNAL` as its parsed lines (a torn
append is a failed one) and a rename as atomic; it does not model more than
two concurrent processes. RecoveryFuel abstracts the parser and recovery
search to the loop structure and the charges in it: it proves that the loops
terminate and account their work, not that recovery picks the right repair.
