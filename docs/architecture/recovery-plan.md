# Recovery for 100 more languages

**Provenance:** the 6,115-row replay, scanner panel, diagnostic sweeps and timings below are `UNREPRODUCIBLE` from this tree: they ran against a local black-box oracle manifest and harness that are not bundled ([reproducibility commands](../BENCHMARKS.md#6-reproducibility-commands), item 4). Only the [transfer panel](../../corpora/engine-recovery-v1/README.md#return-admission-transfer-panel) and the [external replays](../../corpora/engine-recovery-v1/README.md#external-grammar-transfer) have commands here.

**Plan with a working branch pilot, not a release claim.** Keep one parser and one tree. Give the existing recovery graph (`RecoveryDag`) responsibility for deciding which legal repairs survive. Start with returns to a caller, prove the change across unrelated grammars, then expand. Do not build a second recovery engine.

**The scaling rule:** a new grammar adds data and tests. Parsing a file pays for the active grammar, the damage and the bounded alternatives it exposes, never for the number of languages in the catalog.

**Current branch:** [40 of the 41 original differences now match](#shared-repair-replay). [The Perl extension counts one opening marker three times](../known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times), explaining the last difference. Earlier numbers below describe the experiment at each stage.

## Pilot result and next decision

The pilot matched two more reference trees, one after a skipped layout boundary and one after a physical closer. It changed no other visible digest. **5,407/5,449 live, 597/663 blind, 41 actionable differences left.** The [first transfer measurement](#first-transfer-measurement) eliminated 24 of 87 differences on new synthetic combinations, with no losses. It did not establish transfer to real languages or meet the 20% speed target.

The first hypothesis was too broad. Keeping every distinct target caller gained one visible case but broke two; the pilot preserves the original structural target grouping. Capacity rejection was reproducible in a controlled test but never seen at nominee placement in the visible replay. The gains came from deciding which already-available, equal-depth caller to try first. The [runtime contract](recovery.md#return-admission) describes the evidence required.

In a separate diagnostic sweep of 60,152 inputs across 20 small grammars, the final pilot changed 462 outputs. All 462 matched independent reference digests. The unchanged inputs were checked for stability, not all scored against the reference. Earlier variants regressed six previously matching examples on a damaged group. The [paired controls](../../crates/tensor-engine/tests/parse/caller_order.rs) keep that counterexample. This is development evidence, not a substitute for sealed combinations or real recipes.

## How much breakage should we budget for?

A failure here means that one complete `TSDUMP/2` tree differs from the pinned black-box reference. It is not necessarily a crash, a distinct engineering defect or a user-visible error on a valid file.

Before the pilot on `research/alpha-blockers`, including the two caller fixes on top of `9f0afde`, the 6,115-case replay matches **5,405/5,449 live** and **597/663 blind**. Exclude the stale duplicate from analysis, not from the live gate. The three quarantined fixtures stay outside live. That leaves 43 actionable differences in 5,448 visible comparisons across 34 pins. Of these, 42 are in 487 retained damage probes and one is in the layout panel. [Alpha checkpoint and lane definitions](../BENCHMARKS.md) describe the earlier baseline.

**Two scenarios, not additive:**

- Repeat the historical mix and coverage per pin: `100 × 43/34 ≈ 126` differing inputs. At that uneven coverage, 16/34 pins had a mismatch. Pins include versions; this is not a forecast of 47 broken languages.
- Give each new grammar five examples of each of four damage types: 100 × 20 = **2,000 probes**. If the retained panel's rates transfer, plan for **about 204 mismatches** before improvements. Budget for this more demanding mix.

| Damage | Measured differences | Rate | Projection per 500 probes |
|---|---:|---:|---:|
| Deletion | 17/143 | 11.9% | 59.4 |
| Duplication | 15/123 | 12.2% | 61.0 |
| Add a stray closer | 7/47 | 14.9% | 74.5 |
| Truncate | 3/174 | 1.7% | 8.6 |

**After the pilot**, duplication fell to 14/123. The other three rates did not change. That projects **199.44 differences in 2,000** (roughly 200), or 174 to 230 when omitting one related group at a time. The 10/30/60 rollout below is how we will check that estimate. Do not use this calculation as a forecast of bugs per customer file. The second gain was outside this panel.

For the pre-pilot table above, sum the unrounded rates times 500. Removing the repeated input still rounds to 204. Omitting one of 25 related groups at a time gives **178 to 235**. This measures sensitivity to the sample, not a confidence interval. The panel is selected, not representative of production edits. The estimate excludes compiler, scanner support, packaging and clean-parse failures on new grammars. Report those separately, including grammars that cannot run the panel.

### Predict *where* to look, without teaching the parser the answer

In the pre-pilot diagnostic replay, mark a file if more than one live alternative remains immediately after [graph condensation](../../crates/tensor-engine/src/parse/recovery/session/driver.rs) in any round, before expanding a paused alternative. The probe's 5,448 analysis digests matched the uninstrumented build. Count each file once for risk and each round for pressure.

| Retained probes | Differences | Risk |
|---|---:|---:|
| Multiple alternatives survived at least once | 32/201 | 15.9% |
| Never observed that condition | 10/286 | 3.5% |

The ratio is 4.55×, or 2.77× excluding truncations. In a retrospective check, collapse version pins, group JS/TS/TSX together and OCaml variants together, then hold out each group in turn. Fit the two rates on the other groups and sum predicted probabilities for the omitted group. Mean absolute **count** error over 25 groups was 1.13 vs 1.38 for the flat retained rate. The largest error was still 6.13. This is a triage signal, not a causal law or validation on new languages.

Before reading reference answers for a new cohort, record two forecasts: the edit mix above and, after a parser-only run, `flagged × 32/201 + unflagged × 10/286`. Never add them. Freeze the sampling rules and baseline flags so killing alternatives cannot improve the score. Compare forecast vs actual on unseen families; recalibrate only for the next cohort. Keep this measurement out of production decisions.

## What changes in the engine

The [current design](recovery.md) may discard a useful repair or let a weaker one displace it. In 6,313 diagnostic perturbations, suppressing alternatives at **one decision** reproduced the reference in 13 of 43 cases. One more matched with broader nomination. None of these interventions is a rule. Broadening returns globally lost 241 previously matching visible cases. The other 29 have no such witness yet.

**Example:** two histories reach the same parser state after popping the same number of symbols. One has already closed a layout frame, or would attach an earlier error to a different parent. One lexical observation might be shareable; the resulting trees are not interchangeable. Conversely, if the two proposals are the same operation on the very same history, pay for it once.

| Decision | Owner | Contract |
|---|---|---|
| What was read? | Input and symbolic machine | Carry the existing observation, including token span, provenance, receiver and resulting scanner snapshot. A zero-width token can change state. |
| Is the transition legal? | Nomination, machine and EOF rules | Check table actions, caller floor, scanner and progress. Preserve grammar order. Supply compact handles, not trees or a preferred winner. |
| Can a legal alternative disappear? | Existing DAG | Distinguish exact duplicate, compatible but separately packed, ordered preference, dominance and capacity eviction. Identify the competing handle or limit. A bucket hit is not proof. |
| When does the winner take effect? | Session and publication | Schedule from actual admission outcomes. Commit the winning journal once. No provisional tree and no retry from source. |

**One narrow interface.** Inside the existing DAG, offer a legal return against the current bounded round. Return a typed result: added, packed with a peer, already represented, rejected by a named comparison, or out of room. Fuel refusal stays separate and aborts the invocation. Only a represented repair can affect recovery success. The session need not reconstruct ranking, edit the peer chain or infer admission from a vector length.

**Which histories can share work?** Treat `(depth, state, owner)` as a lookup hint only. Begin with an exact same-history fast path. Before discarding a duplicate, check the caller stack and frame, observation before and after scanning, pending error island, saved errors, origin/owner, deferred path and journal effects. Share computation without discarding distinct outputs. Prefer compact arena IDs when identity is exact. If identities differ, retain the distinction until a comparison or an explicit bound resolves it. A cost estimate may stop a whole search only when it bounds every remaining legal candidate.

The graph is rebuilt each round today. Do not queue every possible return until the next round. Apply the same comparison policy during nomination and condensation, using existing handles and bounded local scratch. Keep the single-owner return limit and multi-owner reservations initially. Preserve the distinction between live slots and completion allowance. Keep 16 active classes, four packed edges per class and the existing overflow and fuel rules. Treat an inconclusive bounded stack comparison as unknown, not equality. When capacity forces a choice, call it eviction, not equivalence.

## Build order and stop conditions

Steps 1 to 4 describe the pilot. Step 5 has an evidence-based routing pass below. Step 6 now covers the synthetic panel and [100 external specifications](#one-hundred-external-specifications). All 499 valid originals now match when targeting the reference generator.

1. **Freeze the starting point.** Pin input, oracle, image and working-tree digests, including uncommitted fixes. Capture the visible pass set, refusals and aggregate blind count separately. Compare two builds of this branch, not the older `ShadowMode::RecoveryDag` fallback. Establish the release timing and allocation baseline before altering the parser.
2. **Make silent decisions observable, without changing them.** [`push_nominee`](../../crates/tensor-engine/src/parse/recovery/frontier/twin.rs) can return success on insertion, packing or overflow. [Return handling](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) can then mark recovery successful. Test whether capacity actually reaches that path. Trace proposed, accepted, displaced and committed separately using test-only hooks. Require zero output changes. Do not claim a cause from this code pattern alone.
3. **Pilot ordinary mid-input returns.** Start with two incompatible callers at equal depth and state, plus a genuinely identical pair. Replace lossy early deduplication in [target collection](../../crates/tensor-engine/src/parse/recovery/nominate/missing.rs) only where the new decision can explain both outcomes. Keep cohort prediction and actual admission consistent. Make the fallback of continuing to skip explicit; a legal return need not win. Compare before/after at the first irreversible decision. Require an abstract positive and negative control, gains in at least two unrelated grammar groups and no losses before extending the change. Otherwise stop and localize the earlier divergence.
4. **Remove duplicated work and policy.** Replace peer-specific success flags and first-arrival exits only after their meaning is represented. Test storage permutations with semantic rank fixed, not arbitrary grammar reorderings. Move surviving payloads once instead of reconstructing every candidate twice if profiling confirms the cost. Remove the superseded production path. Re-run the entire gate after each independent change.
5. **Expand by evidence.** Classify all 43 as wrong observation, wrong committed action, missing legal repair, wrong selection, publication difference or unresolved. A later matching tree does not clear an earlier scanner error. Route token differences to [lexer and receiver](lexer.md), committed-action differences to [table construction](compiler.md), and missing EOF chains to EOF nomination. Extend DAG ownership to insertion, skip and EOF competition only when the legal alternative reaches it. No blanket EOF unwinds or cost retuning.
6. **Qualify future grammars.** First use small synthetic grammars to break the design, then qualify the real recipes as they arrive. Neither substitutes for the other.

### Routing the original 43 differences

Use the earliest supported investigation first. These are **disjoint work queues**, not 43 diagnosed root causes. The [Alpha checkpoint table](../known-issues/recovery-and-parity.md#45-fixable-non-holdout-rows-at-the-alpha-checkpoint) records the primary area first suspected for each row. A different repair can hide an earlier mistake: suppressing an alternative also matched 579, 599, 602 and 1069, so those stay in the earlier queues.

| First check | Rows | Evidence or next comparison |
|---|---|---|
| Fixed by the pilot (2) | 1120, 6132 | Disabling only equal-depth reordering restored both pre-pilot differences. |
| Observation (10) | 579, 594, 599, 602, 760, 778, 858, 860, 896, 901 | Compare the first receiver, scanner snapshot and token span before any repair. |
| Committed action (4) | 1032, 1035, 1069, 1255 | Verify pre-error default reductions or an already committed shift before changing return order. |
| Missing alternative (2) | 120, 628 | Continuing nomination matched 120; check the second missing terminator at EOF on 628. |
| Selection witness (7) | 149, 636, 669, 756, 805, 814, 1117 | Suppressing one return reproduced the reference. Test why it displaced another legal path. This does not prove the scanner was right. |
| Unresolved (18) | 95, 148, 278, 293, 295, 584, 663, 698, 701, 758, 759, 761, 767, 768, 780, 804, 816, 821 | No matching perturbation in the sweep. Compare the first divergent operation, not just the final error span. |

No row has been proved to be a publication-only error. Comparing the 41 remaining full trees at this stage with digest-verified reference dumps gives an independent check. In order: **19** have different nonempty leaf byte intervals, **4** differ only in zero-width positions or counts at the interval level, **6** keep the intervals but change leaf labels or flags, **10** keep the ordered leaves but change error or missing-node spans, and **2** (780, 804) keep both and differ in grouping. Neither shared leaves nor different leaves identify which engine phase went wrong.

### Three more shared repairs

The [shared boundaries](recovery.md#what-a-rejected-token-can-change) moved **41 to 38** actionable differences. The visible replay went from 5,407 to **5,410 of 5,452**, with no lost match. Excluding the three quarantines gives 5,410 of 5,449 live. The stale duplicate stays in that gate. The other 663 remained at **598** in aggregate. All 41 original cases were also checked against fresh reference dumps, including cold and warm parses with exactly enough work and with one unit too little. Each generator target kept its own prior results on the 100 external specifications, including every edit. Across 10,214 local development examples, 68 trees changed and all 68 now match reference dumps. These checks overlap and do not measure unseen languages.

- **A complete value before a bad token.** On `a)b`, treating `b` as part of the earlier value can be wrong. [Paired examples](../../crates/tensor-engine/tests/parse/repair_order.rs) check a valid nested closer, a misplaced closer and a real continuation. Enabling reductions from every agreeing sibling unconditionally produced nine losses and no gains on the visible replay. Instead require the complete path to the single document body before committing anything. Price the pending error boundary when a competing restart has already finished. This fixes 1032 and 1035.
- **Unknown text stays together.** In `a[b}]` the ordinary scanner knows how to close the bracket. That does not give it permission to break an error run at that bracket. [The scanner control](../../crates/tensor-engine/tests/parse/recovery_machine.rs) changes only whether that row may restart scanning during recovery. Inserting a missing closer cannot manufacture that permission either.
- **A shorter stack is progress.** In `<[!!!!1` the fourth wrapper used to disappear. With a forced reduction, reaching the same state after completing a nested value need not be a loop. A real choice still stops the walk. Preserving the unknown run alone fixed neither full scanner case. Checking insertions and completing the forced reductions as well fixed 860. In 858, the nonempty leaf ranges now agree, but two readings of the next word compete. That case is still open.

**At the 38-case checkpoint.** Of the 38, **31** have a passing edit of the same source in the retained set. Fourteen of the 18 previously unassigned cases have such a control. Compare histories from the same original file before changing how repairs are ranked. The seven without a passing sibling are 148, 584, 669, 758, 759, 1069 and 1255. Use smaller independent controls for those.

| First visible difference, in order | Remaining | Of the 18 previously unassigned |
|---|---:|---|
| Nonempty leaf ranges | 16 | 148, 295, 663, 821 |
| Only zero-width positions or counts differ at the range level | 4 | 698, 758 |
| Same ranges but different labels or flags | 7 | 278, 293, 701, 768 |
| Same ordered leaves but different error or missing spans | 9 | 95, 584, 759, 761, 767, 816 |
| Same leaves and error spans, different grouping | 2 | 780, 804 |

These are symptoms, not five fixes. On **760 and 768** the same receiver rejects both possible word readings. The engine first reports a package name where the reference reads an ordinary identifier (bytes 811 and 764). A later assignment at byte 841 in 760 needs the opposite reading. The failure reduces to `f x`: all three single-byte deletions match. On `f x-y` the ordinary mode takes `x-y` as one key, but the reference and our error mode read `x`, `-`, `y`. In a diagnostic image only, substituting error lexing for that receiver made 768 exact and moved the first difference on 760 to the later assignment. The other 425 trees did not change. This is evidence about which observation to investigate, not a reason to hard-code a mode. In **858**, two reference paths read bytes 59..67 as a keyword and an identifier. Only the identifier reaches the next engine recovery. Test how long each interpretation remains available, not a blanket preference for one spelling. Only **293, 628, 758 and 767** entered recovery exclusively at the physical end in the engine trace. That makes them a separate first check, not proof the prefix was correct.

### Shared repair replay

On 2026-12-12 the branch matched **40 of the 41** trees left after the pilot. Three were already correct at the start of this comparison. The other 37 improvements span 15 grammar versions. No previously matching visible tree was lost. The engine still disagrees with [Perl 663](../known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times). The three HCL quarantines and duplicate Go expectation remain counted separately, with their original expected outputs intact.

| Comparison | Before | After | Prior matches lost |
|---|---:|---:|---:|
| Visible replay, including quarantines | 5,410 / 5,452 | 5,447 / 5,452 | 0 |
| Other replay inputs, aggregate only | 598 / 663 | 598 / 663 | Not inferred |
| 100 external grammars, current generator | 2,376 / 2,500 | 2,377 / 2,500 | 0 |
| Same inputs, inferred generator | 2,355 / 2,500 | 2,356 / 2,500 | 0 |
| Scanner panel, 27 grammars, clean controls | 135 / 135 | 135 / 135 | 0 |
| Same scanner panel, damaged inputs | 466 / 540 | 472 / 540 | 0 |

These panels overlap. They are regression checks, not a prediction for unseen languages. The 40 freshly compiled files matched the packaged bytes after decompression. The 41 original cases passed the exact-budget and one-unit-short checks on cold and warm paths. All 675 scanner reference trees were independently reproduced after rebuilding the legacy tools. That verifies the outputs, not binary identity.

**What changed.** The [reader](lexer.md#when-two-words-start-alike) and the [repair search](recovery.md#what-counts-as-progress) now use the same test for whether a different reading can be borrowed. When the only continuation of a narrower reading forces another step, counting how many other tokens fit the wider reading is not sufficient. A comment can leave a proven caller intact after a failed read. One shared next token does not by itself confirm that two repairs kept the same earlier expression. [Paired tests](../../crates/tensor-engine/tests/parse/recovery_boundaries.rs) exercise each decision in both directions, including cases where choosing the apparently better repair loses an exact tree.

**Timing tradeoff.** In two alternating local pairs, five samples per file, the sum of warm medians on 55 stress inputs was 279.70 / 279.48 ms before and 189.10 / 188.06 ms after. Eight changed trees became correct. On 63 clean inputs all trees stayed identical, but the corresponding sums rose from 110.43 / 110.24 ms to 133.83 / 132.71 ms. Charged work on clean inputs rose from 29,048,218 to 30,686,748 units. These are local measurements on optimized native binaries, not a release speedup claim.

### Restarting at a physical token

A new [shared restart rule](recovery.md#what-a-rejected-token-can-change) keeps the [three quarantined extra braces](../known-issues/recovery-and-parity.md#one-extra-brace) local. On eight additional small grammars crossing four sets of delimiters with two ways to wrap the rule, the damaged examples went from 0/32 to 32/32 and all 32 clean examples stayed correct. The independent comparison scanner permits a real empty name in its normal context but declines to invent one while handling an error. These are focused checks, not 32 previously failing external languages. On the earlier 675 scanner cases the complete outputs did not change. Neither did any previously matching visible replay result. The historical score remains 5,447/5,452 and the separate aggregate remains 598/663.

The same rule exposed repeated walks over long gaps. With 3,000 spaces after the extra brace in the third example, the unoptimized repair charged 32,074,741 work units. [Skipping ordinary spacing in two stack searches](recovery.md#what-a-rejected-token-can-change) brought that to 5,080,738, versus 10,239,412 in the older version that misgrouped the input. The shortcut alone changed no trees on 6,115 inputs plus five gap sizes. These counts measure parser work, not elapsed time.

The [Perl experiment](../known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times) and [Go correction](../known-issues/recovery-and-parity.md#manifest-pins-quarantined-fixtures-and-ignored-tests) were checked together in a separate replay: 5,449/5,452, with just the three HCL differences. This comparison changes the reference. It is not an engine gain or an update to the official score.

## The next 100: test the failures before the languages arrive

Use the existing [compiled and reloaded probes](../../crates/tensor-engine/tests/parse/recovery_cases.rs). Count exercised decisions, not files generated. Reserve whole combinations and mutation sites before changing policy. A matrix should include different structures, not renamed copies.

| Interaction to force | Likely failure | Required control |
|---|---|---|
| Recursive callers + hidden wrappers + same state | A valid sibling disappears or receives the wrong error | Change only the deeper caller. Compare full spans and children, not just acceptance. |
| Layout + zero-width scanner + EOF | A synthetic closer wins early or recovery stalls | Same byte, different snapshots; physical EOF vs range boundary. Demand progress or bounded refusal. |
| Keyword fallback + overlapping literals | The wrong token is already committed | Compare observations on clean and damaged prefixes before touching ranking. |
| Conflicts + aliases + equal cost | Temporary storage order changes public fields or ownership | Permute storage with fixed grammar rank. Include a control where changing declared precedence should matter. |
| Repeated damage + deep nesting + extras | Frontier, journal or allocation growth | Double the input size repeatedly. Track worst work, memory and charged refusal, not just the median. |

### First transfer measurement

The [frozen matrix](../../corpora/engine-recovery-v1/README.md#return-admission-transfer-panel) crosses five caller contexts, five item rules and four operand forms. All **100** produced distinct compiled images and matched the reference on their clean input. All **2,000** single edits produced an error in the reference. No build failures, lost passes or unexpected refusals. The [test](../../crates/tensor-engine/tests/parse/recovery_transfer.rs) now requires exact trees for 1,973 edits and checks the ordered leaves on all 63 original pilot misses, including the 36 that now match in full. It also checks compiled vs reloaded, work limits, edit and undo.

| Reference differences | Before | Pilot | After comparing repairs |
|---|---:|---:|---:|
| Delete (500) | 11 | 11 | 11 |
| Duplicate (500) | 60 | 36 | 0 |
| Stray closer (500) | 0 | 0 | 0 |
| Truncate (500) | 16 | 16 | 16 |
| **All edits (2,000)** | **87** | **63** | **27** |

**Pilot: 24 fewer differences (27.59%), short of the 50% target.** All 24 gains were the first item's doubled terminator, across flat and mixed lists and all four operand forms. Each caller context had 400 edits: flat 18 → 6, framed 22 → 22, nested 24 → 24, fixed 5 → 5, mixed 18 → 6. Disabling just the new ordering reproduced the old engine's digests on every input. The baseline and pilot were frozen before opening reference answers. This panel is now a regression set, not a blind set.

**The direction matters.** The pilot's 24 gains mark the later copy as erroneous. In the 36 remaining duplicates the reference marks the earlier operand instead. The [shared comparison](#which-value-belongs-to-the-rule) now gets both directions right. All 500 duplicate edits match. No inputs, grammar combinations or reference hashes changed. Of the 27 remaining edits, 11 disagree on error extent and 16 on whether the root itself is an error.

**What the forecast missed.** The two pre-pilot estimates were 203.50 from the edit mix and 137.52 from multiple live alternatives; the observed count was 87. The pilot mix estimate was 199.44 vs 63 observed. The risk flag still separated 47/544 failures from 40/1,456, but flagged **none** of the 24 gains. A single live frontier can contain several histories. In a diagnostic replay, also counting competing shallow, equal-depth return targets covered 71/87 failures in 854 edits, versus 47/87 in 544. That extra signal was identified after scoring. Measure both on the next cohort before using either as a predictor. These short, correlated grammar shapes cannot recalibrate a forecast for real languages.

A separate six-edit-per-grammar [compound damage check](../../corpora/engine-recovery-v1/README.md#return-admission-transfer-panel) improved from 576/600 to 600/600. The recursive boundary rule ran on 56 of these inputs without changing any of their winning trees. Its effect on unseen real grammars remains unproved. External scanner and layout behavior are not covered by these 100 shapes.

### Real language qualification

For real recipes, use cohorts of 10, then 30, then 60. Group related variants together. Choose sites deterministically from several clean samples per grammar before seeing results. For each of the 20 mutations, compare old vs new vs oracle, then edit and undo through the public parser. Preserve the original blind set separately. Record build failures, clean failures, damaged mismatches, newly broken passes, and distinct minimized causes as different counts. If a recipe needs a new scanner capability, isolate the missing reusable primitive; never encode a language switch.

**Transfer test:** compare against the frozen old engine on exactly the same runnable inputs. Target at least a 50% reduction in damaged mismatches across the new cohorts with zero lost passes. This is a goal, not a prediction. Report denominators, unsupported inputs and per-family results on open panels. Do not claim generalization from a zero-failure baseline, a synthetic-only result or tuning after unsealing.

### External cohort 1: ten unseen specifications

Initial measurement, before the [token fixes and larger replay](#one-hundred-external-specifications).

**Compilation went from 7/10 to 10/10. Recovery did not improve on the seven comparable grammars.** These are ten pinned external specifications without external scanners, not ten newly shipped languages. Five hand-written inputs and four single-site edits per input were fixed for each specification. The [opt-in public parser test](../../corpora/engine-recovery-v1/README.md#external-grammar-transfer) compares all 250 trees to independent reference digests. All 200 edit and undo pairs agreed with fresh parsing. That checks consistency, not reference correctness.

| Specification | Initially compiled | Original inputs matched / 5 | Edited inputs matched / 20 |
|---|---|---:|---:|
| Ada | No | 5 | 17 |
| Assembly | Yes | 5 | 20 |
| Device tree | Yes | 5 | 18 |
| Make | No | 2 | 12 |
| Newick | Yes | 5 | 18 |
| Objective-C | No | 5 | 17 |
| Pascal | Yes | 5 | 15 |
| Protocol buffers | Yes | 5 | 18 |
| Scheme | Yes | 1 | 6 |
| Solidity | Yes | 5 | 20 |
| **Total** | **7 → 10** | **43/50** | **161/200** |

Two [compiler boundaries](compiler.md#1-grammar-input--preparation-grammar) blocked three builds. Tree-only annotations inside a token caused Ada and Make to fail during preparation. Losing an inlined rule's associativity before an empty suffix caused an undeclared shift/reduce conflict in Objective-C. Both fixes use grammar structure only. The seven previously compiling external images stayed byte-identical. The new three account for 12/15 original matches and 46/60 edited matches; they have no pre-fix compile denominator.

**What counts as damage:** the reference marked one assembly seed malformed and accepted 31 mutations without an error. On the 49 reference-clean seeds, 42 matched. Of the 169 edits with a reference error, 137 matched. Restricting to the 42 clean, matching starting points leaves 147 edits with a reference error and 19 differences. The other 21 edits of those starting points all matched. Preserve the full sample as well as the conditional score.

**Forecast check:** both frozen runtimes matched the same 115/140 edits on the original seven. The mix forecast was 14.25 differences before the pilot and 13.96 after it, versus 25 observed. The live-frontier forecast was 8.50. The live flag found 6 differences in 29 edits; adding shallow caller competition found only one more while flagging 50 edits. Neither is a sufficient gate. Unlike the synthetic result, there were no changed winners. Do not extrapolate a rate for the next 90 from this scanner-free sample.

**Decision at this point:** fix the four Scheme and three Make differences on valid input before expanding. The following measurement uses this result as the baseline for these ten.

### One hundred external specifications

**With the same generator target: 100/100 built, 499/499 valid originals matched, and 1,884/2,000 edits matched.** See [target comparison](#regenerating-the-same-description) for the default build and the remaining differences.

**Before target selection:** 494/499 valid originals and 1,779/2,000 edits matched. These are full public tree comparisons against a separate parser, not just checks for an error marker. The first ten were used for diagnosis. The other 90 are [pinned tests](../../corpora/engine-recovery-v1/README.md#external-grammar-transfer), not additional products in the shipped catalog.

| Group | Built before → now | Valid originals matched | All edits matched | Edits with a reference error matched |
|---|---:|---:|---:|---:|
| First 10 | 10 → 10 | 49/49 | 172/200 | 141/169 |
| Next 30 | 29 → 30 | 150/150 | 531/600 | 353/422 |
| Last 60 | 54 → 60 | 295/300 | 1,076/1,200 | 704/828 |
| Total | 93 → 100 | 494/499 | 1,779/2,000 | 1,198/1,419 |

One of the 500 original samples already contained an error according to the reference. Its result also matched. Of the edits, 581 remained valid and all 581 matched. Of the 1,419 edits with errors, 221 still differed. Only 29 specifications matched all 25 examples. All five originals matched for 98 specifications.

**Same inputs, same denominator.** The comparison starts after the previous three compiler fixes, before the token changes. On the 93 previously runnable specifications, original matches rose from 446 to 460 of 465 and edit matches from 1,634 to 1,663 of 1,860. No previous match was lost. Only six of the 29 edit gains were on edits with a reference error (1,147 → 1,153 of 1,350). The 50% reduction target for errors was not met. Do not count results from the seven newly compilable specifications as paired gains.

**What changed:** [Declaration identity](compiler.md) prevents a broad matcher from inheriting a different declaration's earlier rank. [Separator ownership](lexer.md) now decides which bytes may continue a token rather than discarding individual matches too early. This fixed the seven original Make and Scheme differences. It also removed a separate pass that favored empty text even without a separator. The two internal lookups now agree on where to stop; six more specifications passed their build checks. For the seventh, a sample of the stalled build found 145 of 175 samples in repeated reachability searches. Reusing that answer within one verification mode let the same local compiler build Erlang in 11.10, 11.79 and 12.17 seconds, with identical bytes each time. Before that change the 180-second default limit expired. No limit or check was relaxed.

**Limits of the experiment:** five hand-written examples per specification, one marked site per example. The 90 additional specifications were selected from revision-pinned Helix entries with no external scanner. The reference CLI rejected the Pest and EDoc descriptions before scoring; Ghostty and GPR took their places. The 450 additional originals were checked for validity against the reference before running TensorAST. No TensorAST build failure was excluded. On the first run of the new 90, 83 compiled and none of their 1,660 edited outputs improved. Later changes were tested with separate small grammars for an empty field, a competing longer token and a shared closing prefix, then measured again here. The final numbers are regression checks, not a fresh prediction for unseen languages.

### Regenerating the same description

One input file can describe two different builds. With the same three-token test, CLI 0.20.8 hid the middle literal while CLI 0.25.10 preserved it as an anonymous child. Both generated ABI 14. A description's age is not the target compiler's age. In a control, adding schema metadata to all 52 unmarked descriptions fixed three valid samples but broke a previously passing edit. The [compiler](compiler.md) now lets callers specify the target without changing the input. The default still infers the original conventions.

The [two replays](../../corpora/engine-recovery-v1/README.md#external-grammar-transfer) run against the same 2,500 reference hashes. No sample selects its own target. One original was invalid and matched throughout. All 581 edits that remained valid also matched throughout.

| Build | Valid originals | Edited inputs | Of those, edits with errors |
|---|---:|---:|---:|
| Previous default | 494/499 | 1,779/2,000 | 1,198/1,419 |
| Default, before the incomplete-input changes | 494/499 | 1,797/2,000 | 1,216/1,419 |
| Current target, before sharing prefixes | 497/499 | 1,791/2,000 | 1,210/1,419 |
| Current target, after sharing prefixes | 499/499 | 1,795/2,000 | 1,214/1,419 |
| Current target, after checking which token already won | 499/499 | 1,813/2,000 | 1,232/1,419 |
| Default, after the incomplete-input changes | 494/499 | 1,835/2,000 | 1,254/1,419 |
| Current target, after the incomplete-input changes | 499/499 | 1,851/2,000 | 1,270/1,419 |
| Default, after comparing competing repairs | 494/499 | 1,852/2,000 | 1,271/1,419 |
| Current target, after comparing competing repairs | 499/499 | 1,868/2,000 | 1,287/1,419 |
| Default, after checking the end of input | 494/499 | 1,860/2,000 | 1,279/1,419 |
| Current target, after checking the end of input | 499/499 | 1,876/2,000 | 1,295/1,419 |
| Default, after the XML and completed-tree changes | 494/499 | 1,867/2,000 | 1,286/1,419 |
| Current target, after the XML and completed-tree changes | 499/499 | 1,883/2,000 | 1,302/1,419 |
| Default, after preserving hidden prefixes | 494/499 | 1,868/2,000 | 1,287/1,419 |
| Current target, after preserving hidden prefixes | 499/499 | 1,884/2,000 | 1,303/1,419 |

The last two differences were not missing punctuation. The reference included a space in two identifier ranges because another possible token could start with that space. [Small paired grammars](../../crates/tensor-engine/tests/support/lexer_cases/separators.rs) isolate that choice. A competing token may change a range without gaining permission to parse. At this point, five more valid originals and 16 more damaged edits matched than on the previous default.

Seven of the remaining differences had identical words and punctuation, but the error included a space or line break. The reference left that space outside. In a reduced grammar, changing spaces to tildes preserved the problem, and reversing the order of the two token declarations reversed the expected result. The issue was not trimming whitespace. A token that already won at a shared boundary was being excluded from recovery because it could continue past that boundary. [Paired tests](../../crates/tensor-engine/tests/support/lexer_cases/precedence_and_recovery.rs) cover both declaration orders, a literal, explicit priority and a candidate that has not yet matched.

An unrestricted comparison regressed four external edits and four visible examples. The final rule requires a comparable choice at the same position. A keyword lookup can change who wins, and a token that requires adjacency may be unavailable after a separator. The narrower rule added 18 current-target matches across six descriptions without losing a previous match. At that point all 25 samples matched for 31 descriptions. The inferred and current results are separate comparisons against the original baseline, not additive: one truncation now matches only on the inferred path.

### Incomplete input

The first change fixed which tokens were missing in 27 truncated inputs. At that point 26 matched the entire reference tree. In `y = [1`, the parser correctly marked the absent `]` at byte 6, but the reference put one more node around the list. Both parsers omitted that node with the bracket present. The [final choice](#choosing-between-completed-trees) now resolves this last difference without changing the insertion.

The [paired tests](../../crates/tensor-engine/tests/parse/eof_choice.rs) vary one rule at a time. An unfinished assignment can lack just its value, or still need a terminator after that value. A hidden choice does not make a required value optional. A list that can already close does not need an optional suffix first. A completed list item need not be thrown away when the next item is missing. [Runtime rules](recovery.md#session-eof-arbitration-and-publication-eof-nominate-session-publishrs) describe the checks.

Across the same 100 descriptions, both builds gained 38 exact matches in 19 descriptions: 30 truncations and eight deletions. Neither lost a previous match. Two nonmatching results changed: the list above and a deleted operand in NASM. Neither counts as a gain. On the current target 39 descriptions match all 25 cases. The separate shipped-language replay remained at 5,407/5,452 visible (including the three quarantined rows) and 597/663 blind.

### Choosing between completed trees

A grammar can accept a value directly or put another node around it. The clean tree is not always the right guide after a repair. The [paired tests](../../crates/tensor-engine/tests/parse/eof_choice.rs) change which row contains an error, add a required terminator, and give one alternative higher priority. The [shared decision](recovery.md#session-eof-arbitration-and-publication-eof-nominate-session-publishrs) applies only when the readings finish the same rule at the end of input.

This added six exact trees in one external grammar, Meson, on both builds. **All 27 truncated inputs above now match in full.** Across the 100 external grammars, the current build went from 2,377 to 2,383 matches out of 2,500 and the inferred build from 2,356 to 2,362. Neither lost a match. The [required cases](../../corpora/engine-recovery-v1/external-90.tsv) now include those six and the earlier XML gain. No reference hashes changed.

A later check found that an error starting at byte zero could lose its first hidden token. In Batch, truncating `exit /b 0` before the last digit left an error starting at byte 5 instead of byte 0. Keeping that token's extent raised the counts to 2,384/2,500 (current) and 2,363/2,500 (inferred). The [external replay](../../crates/tensor-syntax/tests/roster/recovery_pins/external.rs) now requires that exact result from both builds. Deleting the opening brace in the Alloy logging example still differs from the reference.

### Which value belongs to the rule?

In `[1 2, 3,]`, removing either number costs the same. The parser used to mark the first number as the error. It now keeps `1` and marks `2`. This is not a rule to always keep the first number. In the [paired examples](../../crates/tensor-engine/tests/parse/repair_order.rs), the same input `!a b;` needs opposite answers depending on whether `!` belongs to the same rule as the value. Adding a hidden name for that value should not change the answer. Adding a visible node can.

The [shared comparison](recovery.md#competing-repairs) checks what each alternative actually kept. It replaces separate searches at three points in recovery, including a comparison of the source spelling. Changing the spacing or replacing a letter with another letter is no longer a substitute for checking which rule can finish.

Both builds gained **17 exact trees across 13 descriptions**: 11 duplicated tokens and six deletions. Sixteen had the right leaves in the wrong groups, one had a different leaf extent. No other external tree changed. On the current target, 47 descriptions now match all 25 samples, up from 39. The 499 valid originals, the one invalid original and 581 valid edits still match.

After the code was fixed, a separate check crossed four new rule arrangements, three ways of naming the value, and two token types. All 48 clean inputs and 192 edits matched across the 24 generated grammars. These small variations test this choice, not support for 24 more languages.

At this step the separate shipped replay still matched 5,407/5,452 visible results, including the three quarantined rows. No visible match was lost. Two already different results changed (760 and 768). The other 663 samples still scored 597. During diagnosis I inspected examples and individual outcomes from that set. Treat it as regression coverage, not an independent measure of new-language behavior. Use a fresh, unseen set for any future blind claim.

### When recovery sees the end twice

A character can be both spacing and an optional part of a rule. In the [smallest control](../../crates/tensor-engine/tests/parse/eof_choice.rs), `a~` includes the optional ending. In `a?~` the parser has already read through the spacing while skipping the bad character. Reading it again can invent a child. Keeping every such ending out of the tree is also wrong: a competing repair may still be able to use it. [End handling](recovery.md#competing-repairs) now checks the receiving rule, the scanner position and the other active repair before deciding.

On the same 100 descriptions, both builds gained **eight exact trees in five descriptions**: four deletions and four extra closers. Seven had different leaves and one had a different root. No other external result changed. The current target now matches all 25 cases in 50 descriptions. The shipped replay held at 5,407/5,452 visible, with no previously matching case lost. The other set moved from 597 to 598/663 in aggregate. It is not an unseen test.

### When another error changes the better choice

If two repairs can read the same next token, the first choice can still matter later. In the [paired controls](../../crates/tensor-engine/tests/parse/repair_order.rs), adding another ending changes which earlier mistake can be combined with it. Keep both histories until the actual return tells us which costs less. If a rule has already finished, an error after it need not become part of that rule.

A local check crossed optional endings, spacing, visible and hidden groups, and prefixes in 96 small grammars, with 32 inputs each. Matching trees rose from 2,460 to 3,029 after the end changes and to 3,072 after the competing-repair changes. None regressed. A first attempt to compare just one previous pair lost 33 matches on a different 288-input check. Following the same two positions back to their original disagreement fixed that failure. All 96 further checks with longer repetitions matched. These are overlapping development checks, not more shipped languages. The last change did not move the 100 external or 6,115 shipped results.

That choice must stop at the start of a nested rule. An early version broke an existing declaration test by moving an error from the second closing bracket to the first. A smaller [control](../../crates/tensor-engine/tests/parse/repair_order.rs) isolates the case where the following value has its own rule. The final version leaves all 960 declaration variations unchanged, including 893 exact matches and 67 existing differences. In a broader 60,152-input replay, 28 trees changed and all 28 now match the reference. Only changed trees were scored in that replay.

**Current target:** 116 edits still differ in 50 descriptions. Of the 500 inputs for each edit type, 30 deletions, 41 duplications, 17 extra closers and 28 truncations differ. All 500 original trees match.

**Earlier breakdown, before the XML, completed-tree and hidden-prefix changes:** 124 edits differed in 50 descriptions. These are mutually exclusive observations, not 124 diagnosed causes. Compare in table order and stop at the first matching row. A leaf here is a nonempty childless node other than ERROR; compare kind and byte range in order.

| First difference | Delete | Duplicate | Extra closer | Truncate | Total |
|---|---:|---:|---:|---:|---:|
| Only one root is ERROR | 5 | 1 | 1 | 12 | 19 |
| Only one tree marks any token missing | 3 | 3 | 0 | 0 | 6 |
| Same leaves, different surrounding tree or metadata | 12 | 11 | 13 | 10 | 46 |
| Different leaves | 13 | 27 | 4 | 9 | 53 |

At that stage the 46 same-leaf differences spanned 20 descriptions. The six disagreements about whether a token was missing came from deletions and duplications, not truncations. A separate reduced probe also shows why word recognition alone is insufficient: without a terminator between two adjacent identifiers, recovery can mark the first instead of the second.

## Performance and readability are release criteria

- **Measure the tail.** Just 55 of 5,448 visible inputs account for 14,346/17,223 (83.3%) rounds with multiple alternatives after condensation. This is not CPU time. Fix that stress set before A/B and include passing cases. Measure all retained inputs and the standard clean corpus separately.
- **Profile before optimizing.** Before the pilot, [DAG conversion](../../crates/tensor-engine/src/parse/recovery/dag/mod.rs) cloned paths, pasts, tags and seeds going in and out. [Journal scoring](../../crates/tensor-engine/src/parse/recovery/dag/merge.rs) walked up to 64 steps per call. Count copies, bytes, scans, allocations, work and peak live handles. Prefer borrowing during comparison and moving the winner. Reuse metrics by immutable journal identity only if measured, preserving the exact window and fuel contract. No new global cache.
- **Proposed performance target:** at least 20% lower p95 of per-input warm medians on the fixed stress set. Use the [release harness](../../crates/tensor-engine/examples/bench.rs), same host, images, inputs and flags, 21 samples per file, at least three alternating A/B pairs. Report cold, warm, switches, tail, worst cases, memory and variance. Investigate any repeatable clean or damaged-panel slowdown above 3% or outside measured noise. Do not ship a speed-only patch without a reproducible win. Never buy speed by dropping work charges or sacrificing parity.
- **Readability test:** one place decides competition, one place updates admission state. Both ordinary and existing-peer returns use it. A new ranking rule changes one owner and its tests. A caller cannot mistake overflow for success. Remove duplicate branches, not just move them out of the roughly 2,200-line production section of `session/returns.rs`. No new public API, wire version, dependency or language switch.

### Pilot measurements

Local macOS arm64 release builds, same owned language images, 21 samples per file, three paired passes in AB/BA/AB order. Take each file's median across the three runs of medians, then nearest-rank p95 across files. All times in ms. The stress and retained sets overlap. Do not add them.

| Fixed panel | Warm p95 before → after | Cold p95 before → after |
|---|---:|---:|
| 55 highest-pressure visible files | 24.679 → 21.880 | 27.844 → 23.312 |
| 487 retained damage probes | 1.765 → 1.662 | 5.436 → 5.307 |
| 63 visible clean performance files | 6.223 → 6.238 | 6.460 → 6.462 |

The stress p95 improved 11.34%, short of the 20% goal. Its worst warm file median fell from 130.54 to 108.28 ms. Clean p95 was 0.24% slower. For every file over 3% slower in the first comparison, a follow-up with 51 samples and three paired passes found no repeatable slowdown over 3%. This does not establish a clean speedup.

In the retained panel, median peak process footprint rose from 148.65 to 153.67 MB. In the stress panel it fell from 130.53 to 127.65 MB. On one fixed stress input (visible 771), allocation events fell from 523,128 to 402,884 for the whole diagnostic process, not per parse. Journal summaries use 16 bytes per stored step. Recheck that memory trade on larger files before broadening.

### Cost of repeated mistakes

Two versions of the [same small rule](../../crates/tensor-engine/tests/parse/repair_order.rs) used a direct choice or a named value. With 256, 512 and 1,024 successive mistakes in each, walking back to the first mistake on every comparison took 4,324 of 5,389 samples. That was a regression in the first working implementation. Keeping the last verified pair of returns reduced the work at 1,024 repetitions from 16,702,467 to 2,539,011 units for the direct choice and from 17,282,752 to 1,538,752 for the named value.

On the same six inputs and release harness, three alternating comparisons took 80.3%, 80.4% and 80.0% less time. The same-build comparison had 0.2% spread. All six tree hashes were identical. This measures the repeated-error path, **not** an overall parser speedup. The [test](../../crates/tensor-engine/tests/parse/recovery_experiment.rs) checks that doubling the repetitions does not quadruple the comparisons. At 64 repetitions, 192 of 259 checks reused a proved pair; a clean parse reused none.

### Recheck after the shared repair changes

Three release-build comparisons on the same fixed panels used the pilot method above, with the original pre-pilot binary rerun alongside the new one. Within each pair both parsers read the same frozen language files. This measures runtime changes, not time saved by compiling different grammars.

| Panel | Warm p95 (ms) | Cold p95 (ms) | Sum of warm medians (ms) |
|---|---:|---:|---:|
| 55 high-pressure files | 23.025 → 18.792 | 26.193 → 20.178 | 318.648 → 248.554 |
| 487 retained probes | 1.594 → 1.008 | 4.682 → 2.355 | 402.480 → 307.714 |
| 63 clean files | 6.089 → 6.075 | 6.340 → 6.311 | 112.051 → 99.689 |

Warm p95 improved **18.39%** on the high-pressure files, short of 20%. All 55 were faster. Three retained probes were over 3% slower in the first comparison; none repeated that slowdown in three paired passes with 51 samples. Clean p95 moved less than 1%. Median peak footprint rose from 126.24 to 127.60 MB on the stress panel and 153.62 to 154.08 MB on the clean panel. It fell from 157.32 to 156.99 MB on the retained panel. No prior match was lost: the retained panel gained one tree and changed two existing misses. All clean hashes stayed fixed.

The first comparison exposed repeated work on shorter files. On two affected probes, using the [summary of each row](../../crates/tensor-engine/src/parse/recovery/facts.rs) instead of reading it again cut elapsed time by 50.1%. On a separate repeated load-and-parse check, [scanning packed rows once](wire-format.md) cut time by 31.4%. Checking for a positive answer from the start state before searching every caller cut another 69.6% on that check. The last grammar had 23,033 states and 350,546 possible nonterminal transitions. These targeted measurements compare successive implementations and cannot be added or applied to the whole suite.

### Cost of checking sibling rows

The first correct implementation scanned every execution row for each step of a possible completion. The two affected single-value examples took four and six such scans of 23,033 rows. On a repeated parse, 28.2% of samples landed in the lookup. [RecoveryIndex](../../crates/tensor-engine/src/parse/recovery/facts.rs) now links rows sharing an origin on first use. It retains one 32-bit index per execution row (92,132 bytes in this grammar), not a copy of each action. Interrupted construction publishes nothing.

On the two examples, the isolated scan took about 9.42 µs per lookup. Building links once took 15.87 µs and following the links took about 1 ns before checking actions. The second lookup covers setup. Even the cold examples reuse the index on 3/4 and 5/6 lookups. In the repeated load-and-parse check the same-build noise check gave **NOISE**, spread 0.7%. The indexed version against the first correct version gave **KEPT**, 39.7%, 39.8%, 39.5% in three rounds, identical digests and 0.5% to 1.1% more peak memory. This comparison is not against the earlier incorrect parser.

The whole change is a correctness tradeoff. The following compares the previous branch with the final code using matching test-fast binaries, not the release pilot above. The first comparison used three pairs with 11 samples each; a repeat used four pairs with five samples each. Times are warm p95 in ms.

| Panel | First comparison | Repeat |
|---|---:|---:|
| 55 stress | 21.383 → 21.721 | 21.962 → 21.990 |
| 487 retained | 1.097 → 1.191 | 1.150 → 1.155 |
| 63 clean | 6.717 → 6.765 | 6.653 → 6.716 |

The stress sum on the repeat was 289.896 → 289.670 ms. Clean and stress results and charged work were unchanged. The retained run changed four trees and charged 82,699,314 → 82,818,365 units. In particular, the newly correct 860 rose from 54 to 142 µs on the repeat. There is no overall speedup claim.

## What must pass

- Reproduce each mechanism with fewer than 15 tokens on compiled and reloaded images, plus exact-fuel success and one-unit-short refusal without partial output. Include saturated capacity, different snapshots at the same byte, equal stack suffixes with different deeper callers, multiple owners, and unchanged clean behavior.
- Require a superset of previously passing visible cases, 100% clean parity, zero unexpected refusals, and at least 597/663 on the existing regression set **in aggregate only**. That set is no longer blind. Use a fresh, isolated sample for any blind claim. Keep the stale pin and quarantines separate. Never infer per-row stability from the aggregate. Verify new grammar cohorts against independent black-box trees, not the old engine.
- Run the [workspace and packaging gates](../KNOWN_ISSUES.md#before-you-write-a-patch), strict invariants, compiler-free API and roster tests, and [release measurements](../BENCHMARKS.md#6-reproducibility-commands). Rebuild affected images before compiler comparisons. No tuning on sealed inputs. If a gate fails, withhold that change and keep the counterexample.
