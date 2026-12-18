# TensorAST Benchmarks & Verification Ledger

**Repository state:** Alpha checkpoint (`main`, 2026-12-08; [`Cargo.toml`](../Cargo.toml)) · **Artifact format:** `.tlang` (40 shipped languages) · **Engine scope:** Zero per-language logic, zero GLR, `#![forbid(unsafe_code)]`.

This document records verified measurements only. Every result names its exact scope, host environment, milestone, and pass/fail status without extrapolating unverified gates.

---

## 1. Qualification & Status Summary (Alpha Checkpoint)

| Gate | Status | Verified Result | Notes & Scope |
|---|---|---|---|
| **Static invariants & docs** | **PASS** | `0` violations | [`scripts/check_invariants.py`](../scripts/check_invariants.py) (`--strict-docs`): L0-L13 DAG, zero language literals, zero `unsafe`/`.unwrap()`/spawns, valid links |
| **Workspace clippy** | **PASS** | `0` warnings / `0` errors | `--workspace --all-targets`, `-p tensor-engine --no-default-features`, and `-p tensor-syntax --no-default-features --features all-languages --tests` (`-D warnings`) |
| **Workspace unit & integration suite** | **PASS** | `757 passed, 0 failed, 25 ignored` | `cargo test --workspace --profile test-fast` across 48 test binaries + doctests on Linux `x86_64` and macOS `aarch64`, plus `85/85` on `tensor-syntax --no-default-features --test api` |
| **Language image regeneration** | **PASS** | `40 / 40` images built & validated | [`scripts/regenerate-language-files.sh`](../scripts/regenerate-language-files.sh) (`8m16s` incl. release build); `40/40` local SHA-256 checksums verified |
| **Clean-row parity & parse errors** | **PASS** | `100.00%` clean · `0` errors | `0` engine/refusal errors across all `6,115` replay rows (`TSDUMP/2`); `15/15` checked-in `tensor-syntax::roster` tests green |
| **Live non-holdout parity** | **99.16%** | `5,403 / 5,449` (`5,403 / 5,452` total) | `45` fixable malformed-input GLR tiebreak diffs + `1` stale duplicate pin (`go 3804`) + `3` quarantined `hcl` rows (`{184, 191, 202}`) |
| **Blind holdout parity** | **90.05%** | `597 / 663` aggregate (`errs = 0`) | Aggregate count only under strict holdout isolation; remaining `66` diffs are malformed recovery shapes |
| **Workspace test latency audit** | **FAIL** | `11,768.32 ms` (limit `6,500.00 ms`) | [`scripts/test_latency_audit.py`](../scripts/test_latency_audit.py) (`tensor-engine::engine` `1,488.80 ms > 1,200 ms`, `tensor-syntax::api` `5,446.07 ms`, `tensor-syntax::roster` `4,422.87 ms`) |
| **Post-Alpha sub-1ms runtime law** | **NOT MET** | `17 / 31` cold `<1ms` at 2 KB | Median warm `336.7 us` (2 KB), `1.97 ms` (10 KB), `7.56 ms` (40 KB) on Linux `x86_64` 1.10 GHz CPU; Post-Alpha optimization target |
| **macOS `aarch64` native host** | **PASS** | `verify-native.sh --run` passed | `tensor-syntax::api` `87/87`, `roster` `15/15`, `codemode` `5/5`, `core_session` `12/12`, `tensor-node` N-API `node_core.js`, `parse_query` |
| **macOS `aarch64` SDK archive** | **PASS** | `build-sdk-archive.sh` + `verify-sdk.sh --run` | `709` members, `0` metadata leaks, live `tensorast add --all` across 40 recipes, compiler-free `api` `85/85`, `package-caller`, `tensor-node` N-API |
| **Linux `x86_64` native & SDK (current images)** | **PENDING** | Prior pass on `2026-12-07` | Needs fresh [`scripts/verify-native.sh`](../scripts/verify-native.sh) (`--run`) and [`scripts/verify-sdk.sh`](../scripts/verify-sdk.sh) (`--run`) on current images; Windows deferred to [Roadmap](ROADMAP.md) |

---

## 2. Differential Oracle Parity (`TSDUMP/2`, `6,115` Rows)

Differential parity compares full S-expression, field, span, point, flag, and `ERROR`/`MISSING` output against pinned black-box oracle dumps across the differential manifest (`6,115` total rows: `5,452` non-holdout across 34 catalog entries and `663` blind holdout across 6 held-out entries).

### 2.1 Parity Progression Through Alpha Checkpoint (`errs = 0` Throughout)

| Milestone | Key Change | Live NH (`/ 5,449`) | Live NH % | Total NH (`/ 5,452`) | Blind HO (`/ 663`) |
|---|---|---|---|---|---|
| Foundations | `EndBorrowClass`, `RecoveryDag`, `UnifiedDfa` baseline | `5,365` | `98.46%` | `5,365` | `597` (`90.05%`) |
| Entry EOF borrowing | Rival-free entry EOF observation borrowing in `lexgen` | `5,378` (`+13`) | `98.70%` | `5,378` | `597` (`90.05%`) |
| Layout zero-cost | Zero tree cost for skipped invisible layout boundaries | `5,383` (`+5`) | `98.79%` | `5,383` | `597` (`90.05%`) |
| Broad unary reduction | Broad unary reduction preference over anonymous singleton wrapper | `5,384` (`+1`) | `98.81%` | `5,384` | `597` (`90.05%`) |
| Separator closer lending | Unique separator closer lending (`lexgen/donors.rs`) | `5,385` (`+1`) | `98.83%` | `5,385` | `597` (`90.05%`) |
| Wave 3 | Raw wrapper discard, layout-boundary pop, quote dedent suppress, separator reopen, in-session coalesce | `5,390` (`+5`) | `98.92%` | `5,390` | `597` (`90.05%`) |
| Wave 4 | Compatible-mode pattern loans, depth>=1 same-literal reopen | `5,392` (`+2`) | `98.95%` | `5,392` | `597` (`90.05%`) |
| Wave 5 | Per-mode widened-portable flag, native-word anchors, widened vs recovery run arbitration, midstream quote-closer scoping | `5,396` (`+4`) | `99.03%` | `5,396` | `597` (`90.05%`) |
| Wave 6 | EOF-substituted recovery run guard, sealed paired enclosure protection, witnessed-mode word pattern lending | `5,399` (`+3`) | `99.08%` | `5,399` | `597` (`90.05%`) |
| Wave 7A | Sealed paired-enclosure sibling block, `bash` expansion error word run, full-stack strict cost+dynamic dominance (`bash 386`, `python_v0_20_4 811`, `typescript 1125`) | `5,402` (`+3`) | `99.14%` | `5,402` | `597` (`90.05%`) |
| Wave 7B (Alpha checkpoint) | Parked direct-shift rival observation in unary return selection (`elixir 113`) | `5,403` (`+1`) | `99.16%` | `5,403` | `597` (`90.05%`) |

### 2.2 Non-Holdout Breakdown by Replay Lane (Wave 7B Replay)

| Lane | Passed / Total | Failed | Notes |
|---|---|---|---|
| `dart` | `1,537 / 1,537` | `0` | Clean + probe panel |
| `manifest` | `1,228 / 1,228` | `0` | Clean manifest inputs |
| `frozen` | `701 / 701` | `0` | Clean checked-in frozen corpora |
| `price` | `480 / 480` | `0` | Price-sensitive boundary panel |
| `named EOF panel` | `353 / 353` | `0` | EOF missing-nomination panel |
| `scanner panel` | `192 / 192` | `0` | External scanner boundary cases |
| `tag panel` | `144 / 144` | `0` | Tag extraction & boundary panel |
| `c` | `72 / 72` | `0` | C declaration & recovery panel |
| `javascript` | `72 / 72` | `0` | ECMAScript scanner & recovery panel |
| `go damaged` | `40 / 40` | `0` | Go damaged-syntax panel |
| `lua-panel` | `11 / 11` | `0` | Lua long-bracket panel |
| `python-layout` | `89 / 90` | `1` | Malformed indentation tiebreak |
| `go quote` | `41 / 42` | `1` | Duplicate source of `go 95` with stale historical pin (`row 3804`) |
| `retained` | `443 / 490` | `47` | `44` malformed tiebreaks + `3` quarantined `hcl` rows |
| **Total Non-Holdout** | **`5,403 / 5,452`** | **`49`** | **`5,403 / 5,449` (`99.16%`)** excluding `3` quarantined `hcl` rows |

### 2.3 Non-Holdout Breakdown by Catalog Language (`34` NH Entries)

Seventeen of the 34 non-holdout catalog entries are at **100.0% parity** (`0` failures): `bash`, `c`, `cpp`, `csharp`, `css`, `html`, `java`, `javascript`, `javascript_v0_20_1`, `json`, `lua`, `python`, `rust`, `toml`, `tsx_v0_20_3`, `yaml`, and `yaml_v0_5_0`.

Exact per-language parity counts from the Wave 7B replay:

| Language / Pin | Passed / Total | Fails | Failing Row IDs / Notes |
|---|---|---|---|
| `bash` | `56 / 56` | `0` | - |
| `c` | `141 / 141` | `0` | - |
| `cpp` | `50 / 50` | `0` | - |
| `csharp` | `54 / 54` | `0` | - |
| `css` | `100 / 100` | `0` | - |
| `dart` | `2,100 / 2,103` | `3` | `[278, 293, 295]` |
| `elixir` | `63 / 64` | `1` | `[120]` |
| `go` | `172 / 174` | `2` | `[95]` + stale pin `[3804]` (byte-identical source to `95`) |
| `go_v0_20_0` | `56 / 58` | `2` | `[148, 149]` |
| `hcl` | `58 / 61` | `3` | `[184, 191, 202]` quarantined (checked against `libhcl110.dylib`) |
| `html` | `72 / 72` | `0` | - |
| `java` | `46 / 46` | `0` | - |
| `javascript` | `157 / 157` | `0` | - |
| `javascript_v0_20_1` | `50 / 50` | `0` | - |
| `json` | `35 / 35` | `0` | - |
| `julia` | `57 / 59` | `2` | `[628, 636]` |
| `kotlin` | `67 / 72` | `5` | `[579, 584, 594, 599, 602]` |
| `lua` | `117 / 117` | `0` | - |
| `moonbit` | `418 / 427` | `9` | `[756, 758, 759, 760, 761, 767, 768, 778, 780]` |
| `ocaml` | `58 / 60` | `2` | `[896, 901]` |
| `ocaml_type` | `51 / 53` | `2` | `[1032, 1035]` |
| `perl` | `75 / 79` | `4` | `[662, 663, 666, 669]` |
| `php` | `54 / 56` | `2` | `[698, 701]` |
| `python` | `92 / 92` | `0` | - |
| `python_v0_20_4` | `156 / 162` | `6` | `[804, 805, 814, 816, 821, 6132]` |
| `r` | `60 / 62` | `2` | `[858, 860]` |
| `rust` | `117 / 117` | `0` | - |
| `toml` | `171 / 171` | `0` | - |
| `tsx` | `52 / 53` | `1` | `[1069]` |
| `tsx_v0_20_3` | `46 / 46` | `0` | - |
| `typescript` | `74 / 76` | `2` | `[1117, 1120]` |
| `typescript_v0_20_3` | `49 / 50` | `1` | `[1255]` |
| `yaml` | `243 / 243` | `0` | - |
| `yaml_v0_5_0` | `236 / 236` | `0` | - |
| **Total Non-Holdout** | **`5,403 / 5,452`** | **`49`** | `17` languages at 100%, `45` fixable NH fails + `1` pin + `3` `hcl` |

### 2.4 Blind Holdout Summary

| Partition | Passed / Total | Rate | Parse Errors | Isolation Policy |
|---|---|---|---|---|
| **Blind Holdout Aggregate** | **`597 / 663`** | **`90.05%`** | `0` | Strictly aggregate reporting only; per-language / per-row holdout breakdowns are prohibited by project policy |

All `66` remaining holdout diffs and all `45` remaining live non-holdout diffs occur strictly inside malformed-input error-recovery tree shapes; clean inputs match `100%`.

### 2.5 After the Alpha Checkpoint

These measurements come after the Alpha checkpoint and do not replace its rows. Diagnosis has since inspected cases from the `663`-row set, so its aggregate is regression coverage, not a blind measure.

| Replay | Source | Result | Notes |
|---|---|---|---|
| `6,115`-row `TSDUMP/2` replay (2026-12-12) | External black-box oracle manifest (not bundled) | `5,447 / 5,449` live NH (`5,447 / 5,452` total); `598 / 663` aggregate | [Shared repair replay](architecture/recovery-plan.md#shared-repair-replay). Remaining: `perl 663`, stale pin `go 3804`, `3` quarantined `hcl` rows |
| 100 external grammars, current generator | `Transfer checks` workflow on `ubuntu-latest` ([run](https://github.com/AdityaVG13/TensorAST/actions/runs/49935938184)) | `2,384 / 2,500` exact trees | `500 / 500` originals, `1,884 / 2,000` edits ([details](architecture/recovery-plan.md#one-hundred-external-specifications)) |
| 100 external grammars, inferred generator | Same run | `2,363 / 2,500` exact trees | Same reference hashes as the current generator |
| 41-language image regeneration and receipt check (2026-12-18) | `sh scripts/check_language_files.sh` (`ubuntu-latest` CI on PR #38 `6ab37f00`) and local Apple M5 Max staged build (`4m 17s`) | `41 / 41` raw `.tlang` SHA-256s + `284`-row `receipts.tsv` match fresh build | Adds `protobuf` (41 recipes) and version-independent receipt checks (`scripts/check_language_receipts.sh`, `16 / 16` cases) |
| Bounded TLA+ models (2026-12-18) | `TLA2TOOLS=... TLC_WORKERS=8 sh formal/check.sh` (Apple M5 Max, OpenJDK 17, TLA+ tools v1.8.0) | `12 / 12` checks pass (`1m 24s`) | `EpochPublish` (`145,291,529` states, 5 mutants caught) + `RecoveryFuel` (`12,538` states, 5 mutant/control checks); see [formal/README.md](../formal/README.md) |
| `.tlang` v12 derived public states (2026-12-18) | Apple M5 Max: `sh scripts/regenerate-language-files.sh` (`TENSORAST_TARGET_LIMIT_GIB=32`) and `/usr/bin/time -l cargo run --release -p tensor-engine --features compiler --example bench -- --storage owned --samples 31` (7 languages: `c`, `json`, `julia`, `python`, `rust`, `swift`, `typescript`) | `41 / 41` images: `78,928,272 B` (`75.27 MiB`) raw (`-38.06%` vs v11) and `13,060,191 B` (`12.46 MiB`) macOS `gzip -9 -n` (`-24.02%`); bench `55,212,087,146` -> `53,364,153,207` instructions retired (`-3.35%`) | All `21` `load_p50` and `cold_p50` rows faster (up to `-43.9%` load on `julia`); `19 / 21` `warm_p50` faster (`2` within `+0.2%`); `41 / 41` `public_states`, `prepared_identity()`, v11->v12 upgrade, and `997` non-holdout parses match v11 with `0` failures |

---

## 3. Clean-File Runtime Latency (`corpora/engine-perf-v1`)

Measured with [`crates/tensor-engine/examples/bench.rs`](../crates/tensor-engine/examples/bench.rs) under exact production flags:

- **Host:** Linux `x86_64`, `Intel(R) Core(TM) i7-10710U CPU @ 1.10GHz` (12 logical cores)
- **Build & Harness:** `--release` (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`), system allocator, `samples = 21`, `--storage owned`, resident `.tlang` bytes (validation + index build counted in `load` and `cold`; no disk I/O or process reset; drop excluded)
- **Dataset:** Separator closer lending benchmark (`93` genuine clean files across `31` languages in `corpora/engine-perf-v1/`: ~2 KB, ~10 KB, and ~40 KB tiers)

### 3.1 Cross-Release Stability (`93` Rows, `--storage owned`)

| Benchmark Artifact | Milestone | `cold_p50` Sum (ms) | `cold_p50` Median (us) | `warm_p50` Sum (ms) | `warm_p50` Median (us) | Max `warm_max` (ms) |
|---|---|---|---|---|---|---|
| Baseline (`EndBorrowClass` / `RecoveryDag` / `UnifiedDfa`) | Baseline | `455.21 ms` | `2,679.0 us` | `394.23 ms` | `1,965.0 us` | `49.81 ms` |
| Broad unary reduction pass | Broad unary reduction | `452.37 ms` | `2,575.8 us` | `393.49 ms` | `1,935.3 us` | `49.80 ms` |
| Separator closer lending pass | Separator closer lending (vs baseline) | `460.21 ms` (`+1.10%`) | `2,698.7 us` (`+0.74%`) | `396.83 ms` (`+0.66%`) | `1,921.3 us` (`-2.22%`) | `67.22 ms` (`moonbit` 40K outlier) |

### 3.2 Latency by File-Size Tier (Separator Closer Lending Pass)

| File Tier | Rows | `load_p50` Med / Max | `cold_p50` Med / Max | `warm_p50` Med / Max | `warm_p99` Med / Max | `warm_ns/B` Med / Max | Cold `<1ms` | Warm p99 `<1ms` |
|---|---|---|---|---|---|---|---|---|
| **~2 KB** | `31` | `291.7 us` / `1,248.7 us` | `857.4 us` / `2,233.6 us` | `336.7 us` / `1,416.9 us` | `423.2 us` / `1,478.5 us` | `168.6` / `689.1` | `17 / 31` | `29 / 31` |
| **~10 KB** | `31` | `298.2 us` / `1,248.0 us` | `2,714.4 us` / `11,595.5 us` | `1,971.9 us` / `10,227.3 us` | `2,220.3 us` / `13,449.8 us` | `206.2` / `1,190.5` | `1 / 31` | `2 / 31` |
| **~23-45 KB** | `31` | `302.0 us` / `1,241.4 us` | `8,236.0 us` / `53,433.6 us` | `7,556.5 us` / `49,790.5 us` | `7,655.8 us` / `67,223.0 us` | `200.9` / `1,244.9` | `0 / 31` | `0 / 31` |

### 3.3 Full `31`-Language Latency Table (`bench_wave2_rank3v2.txt`)

All times are `p50` in microseconds (`us`) unless noted; `warm ns/B` is `warm_ns_per_byte_p50`. Note that a cold `<1ms` verdict reflects `cold_max < 1 ms` as recorded by `bench.rs`.

| Language | `.tlang` Raw | `load_p50` (10K) | 2 KB `cold` / `warm` (`ns/B`) | 10 KB `cold` / `warm` (`ns/B`) | 40 KB `cold` / `warm` (`ns/B`) |
|---|---|---|---|---|---|
| `bash` | `2,252 KB` | `467.1 us` | `1,086.9` / `336.7` (`154.2`) | `2,142.7` / `1,382.3` (`163.0`) | `7,928.4` / `6,879.2` (`172.0`) |
| `c` | `1,557 KB` | `174.4 us` | `388.2` / `100.5` (`51.2`) | `3,288.1` / `2,664.9` (`270.5`) | `6,522.0` / `5,748.8` (`145.2`) |
| `cpp` | `5,258 KB` | `496.4 us` | `1,712.8` / `276.0` (`138.0`) | `3,226.7` / `2,303.9` (`230.4`) | `53,433.6` / `49,790.5` (`1,244.9`) |
| `css` | `196 KB` | `40.0 us` | `267.1` / `193.8` (`98.6`) | `1,444.9` / `1,328.3` (`137.5`) | `3,145.1` / `3,020.8` (`128.9`) |
| `dart` | `1,885 KB` | `399.0 us` | `835.9` / `372.6` (`189.6`) | `11,279.7` / `9,789.4` (`963.2`) | `9,099.6` / `8,566.1` (`266.0`) |
| `elixir` | `2,650 KB` | `341.4 us` | `1,970.3` / `1,416.9` (`689.1`) | `6,038.4` / `5,404.3` (`543.1`) | `11,116.7` / `10,315.4` (`259.2`) |
| `go` | `847 KB` | `98.8 us` | `753.2` / `514.8` (`257.5`) | `2,028.2` / `1,756.5` (`175.6`) | `11,874.7` / `11,468.9` (`286.6`) |
| `haskell` | `5,988 KB` | `797.3 us` | `1,356.6` / `520.2` (`218.4`) | `8,166.3` / `6,993.2` (`468.7`) | `12,164.7` / `10,933.2` (`362.4`) |
| `html` | `46 KB` | `27.8 us` | `216.6` / `165.5` (`80.9`) | `1,528.1` / `1,470.2` (`147.8`) | `3,022.8` / `2,920.2` (`81.8`) |
| `java` | `1,132 KB` | `111.2 us` | `435.0` / `218.5` (`109.3`) | `2,290.8` / `1,921.3` (`194.1`) | `8,398.7` / `7,949.5` (`200.9`) |
| `javascript` | `1,085 KB` | `145.7 us` | `597.6` / `368.8` (`184.0`) | `648.2` / `448.7` (`45.2`) | `5,037.2` / `4,675.7` (`117.4`) |
| `json` | `15 KB` | `11.9 us` | `260.2` / `231.0` (`116.3`) | `1,333.6` / `1,272.8` (`128.6`) | `4,820.0` / `4,763.3` (`119.4`) |
| `julia` | `7,665 KB` | `950.5 us` | `1,612.4` / `520.5` (`219.4`) | `3,094.8` / `1,971.9` (`195.6`) | `11,552.0` / `10,273.8` (`327.1`) |
| `kotlin` | `4,446 KB` | `530.2 us` | `949.3` / `336.3` (`168.6`) | `1,666.9` / `1,037.4` (`102.8`) | `15,558.1` / `14,803.7` (`387.8`) |
| `lua` | `198 KB` | `47.8 us` | `193.4` / `112.5` (`112.2`) | `2,714.4` / `2,524.3` (`278.0`) | `9,072.2` / `8,844.7` (`260.5`) |
| `moonbit` | `6,704 KB` | `749.1 us` | `1,298.1` / `308.9` (`153.8`) | `3,493.0` / `2,234.3` (`221.3`) | `19,130.5` / `17,914.5` (`428.8`) |
| `ocaml/ocaml` | `8,038 KB` | `1,104.2 us` | `1,426.9` / `235.7` (`116.9`) | `3,648.8` / `2,242.8` (`218.4`) | `13,179.8` / `11,807.4` (`275.9`) |
| `ocaml/ocaml-interface` | `7,910 KB` | `1,167.2 us` | `1,563.1` / `329.3` (`168.6`) | `3,067.8` / `1,614.8` (`126.5`) | `3,610.6` / `2,336.3` (`99.6`) |
| `perl` | `2,636 KB` | `259.9 us` | `795.7` / `383.2` (`176.6`) | `11,595.5` / `10,227.3` (`1,190.5`) | `20,087.8` / `19,236.6` (`490.6`) |
| `php` | `2,573 KB` | `225.6 us` | `926.8` / `522.5` (`252.2`) | `2,891.5` / `2,357.1` (`239.1`) | `8,802.7` / `8,154.1` (`234.3`) |
| `python` | `1,470 KB` | `180.6 us` | `857.4` / `590.9` (`295.5`) | `1,843.5` / `1,510.5` (`151.1`) | `5,869.3` / `5,478.3` (`136.9`) |
| `r` | `954 KB` | `128.0 us` | `900.3` / `722.7` (`349.8`) | `3,285.1` / `3,089.6` (`310.4`) | `11,481.6` / `11,252.0` (`295.0`) |
| `ruby` | `3,450 KB` | `316.3 us` | `614.8` / `231.7` (`115.8`) | `2,418.3` / `1,872.3` (`208.4`) | `6,357.5` / `5,696.9` (`192.6`) |
| `rust` | `1,875 KB` | `251.0 us` | `672.3` / `321.9` (`161.0`) | `1,452.8` / `959.3` (`95.9`) | `7,910.6` / `6,995.7` (`192.9`) |
| `scala` | `12,984 KB` | `1,248.0 us` | `2,233.6` / `579.8` (`250.0`) | `4,672.2` / `3,103.4` (`304.0`) | `6,399.7` / `4,701.1` (`190.8`) |
| `swift` | `7,060 KB` | `861.4 us` | `1,902.9` / `597.6` (`299.2`) | `3,784.7` / `2,375.1` (`235.4`) | `22,319.0` / `21,238.6` (`467.5`) |
| `toml` | `86 KB` | `23.4 us` | `387.3` / `331.2` (`165.7`) | `1,226.6` / `1,141.2` (`113.5`) | `5,076.0` / `5,012.9` (`153.6`) |
| `tsx` | `3,276 KB` | `402.2 us` | `882.8` / `393.4` (`196.7`) | `2,698.7` / `2,058.4` (`206.2`) | `8,229.6` / `7,556.5` (`203.2`) |
| `typescript` | `2,729 KB` | `391.2 us` | `621.5` / `181.2` (`99.3`) | `949.1` / `473.1` (`47.1`) | `2,615.3` / `1,774.6` (`44.0`) |
| `yaml` | `415 KB` | `179.5 us` | `934.7` / `575.8` (`288.2`) | `2,220.9` / `1,818.3` (`188.8`) | `5,570.1` / `5,175.6` (`186.3`) |
| `zig` | `2,898 KB` | `298.2 us` | `822.1` / `345.2` (`172.6`) | `2,975.1` / `2,394.2` (`240.0`) | `8,236.0` / `7,463.8` (`186.8`) |

**Post-Alpha Latency Targets Derived from Measurement:**
1. **Cold load time:** `load_p50` alone exceeds `1.0 ms` on `scala` (`1.25 ms`), `ocaml_interface` (`1.17 ms`), and `ocaml` (`1.10 ms`) due to load-time `.tlang` decoding/index validation over `8-13 MB` raw payloads.
2. **High `ns/B` outliers:** `cpp` 40 KB (`49.79 ms` warm, `1,244.9 ns/B`), `perl` 10 KB (`10.23 ms` warm, `1,190.5 ns/B`), and `dart` 10 KB (`9.79 ms` warm, `963.2 ns/B`) exhibit elevated per-byte costs (conflict decision probe Churn / GLR-free fallback density) relative to `typescript` 40 KB (`44.0 ns/B`) and `javascript` 10 KB (`45.2 ns/B`).

---

## 4. Compiler Resource Envelope & Artifact Footprint (Alpha Checkpoint)

All `40` catalog languages compiled and validated cleanly for the Alpha checkpoint via [`scripts/regenerate-language-files.sh`](../scripts/regenerate-language-files.sh) (`8m16s` wall time including `1m28s` release build of `examples/dump`).

| Metric (All 40 Grammars) | Minimum | Median | Maximum | Limit (`CompileLimits`) | Peak Utilization |
|---|---|---|---|---|---|
| **Work Units** | `0.61M` | `536.0M` | `2,984.1M` | `8,589.9M` | `34.7%` (`scala`) |
| **Derived Table Cells** | `0.042M` | `19.74M` | `119.78M` | `134.22M` | `89.2%` (`scala`) |
| **Cumulative Allocation** | `3.43 MB` | `1.36 GB` | `8.70 GB` | `12.88 GB` (`12 GiB`) | `67.5%` (`scala`) |
| **Raw `.tlang` Payload** | `15,680 B` (`json`) | `2,293,616 B` | `13,384,744 B` (`scala`) | `256 MiB` wire budget | `121.28 MiB` total (40 images) |
| **Compressed `.tlang.gz`** | `4,283 B` (`json`) | `256,732 B` | `1,648,939 B` (`scala`) | - | `16.19 MiB` total (`7.49x` ratio) |

### 4.1 Top 8 Heaviest Grammars at Compile Time

| Grammar | Work (`M`) | Table Cells (`M`) | Cum. Alloc (`GB`) | Raw `.tlang` | `.tlang.gz` |
|---|---|---|---|---|---|
| `scala` | `2,984.1M` (`34.7%`) | `119.78M` (`89.2%`) | `8.70 GB` (`67.5%`) | `13,384,744 B` | `1,648,939 B` |
| `julia` | `1,709.4M` (`19.9%`) | `112.52M` (`83.8%`) | `5.63 GB` (`43.7%`) | `7,882,304 B` | `882,987 B` |
| `csharp` | `1,779.1M` (`20.7%`) | `119.00M` (`88.7%`) | `5.34 GB` (`41.4%`) | `7,557,744 B` | `870,253 B` |
| `ocaml` | `2,312.5M` (`26.9%`) | `92.20M` (`68.7%`) | `5.05 GB` (`39.2%`) | `8,288,568 B` | `1,302,583 B` |
| `ocaml_type` | `2,095.0M` (`24.4%`) | `84.49M` (`62.9%`) | `4.60 GB` (`35.7%`) | `7,857,008 B` | `1,193,321 B` |
| `ocaml_interface` | `2,210.4M` (`25.7%`) | `83.15M` (`62.0%`) | `4.52 GB` (`35.1%`) | `8,127,176 B` | `1,272,876 B` |
| `zig` | `755.5M` (`8.8%`) | `117.98M` (`87.9%`) | `4.37 GB` (`33.9%`) | `2,967,952 B` | `314,507 B` |
| `moonbit` | `890.0M` (`10.4%`) | `97.88M` (`72.9%`) | `4.20 GB` (`32.6%`) | `6,885,592 B` | `767,869 B` |

**Compile Optimization Milestone:** Reusing `FinishScratch`, `Rc<[Config]>` subset interning, `CellInterner` per LR minimize split, single-pass `build_reuse_rivals`, and memoized `pair_walks` reduced `scala` cumulative allocation from `9.07 GB` to `8.70 GB` and cut the `finite_checkpoint` multi-grammar compile benchmark from `52.41s / 110.72s` (wall / CPU) to `50.54s / 106.35s`. Note that `scala`, `csharp`, `zig`, and `julia` remain above `80%` of the `134.22M` `max_table_cells` ceiling.

---

## 5. Workspace Test Suite Speed & Audit (`--profile test-fast`)

### 5.1 Suite Optimization History vs Current State

| Snapshot | Binaries | Passed / Failed / Ignored | Audit Wall Sum | Warm Workspace Wall | Key Event |
|---|---|---|---|---|---|
| Pre-refactor baseline | `55` | `701 / 1 / -` | - | `170.25s` (`402.03s` CPU) | Uncached `query/structure.rs` (`185s` CPU across 4 tests); 19 engine binaries |
| Stage 3B | `36` | `692 / 0 / 22` | `5,974.74 ms` (PASS `<8,000 ms`) | `9.28s` | Cached `QueryStructureIndex`, consolidated engine binaries `19 -> 3` |
| Demonolithized suite | `36` | `730 / 0 / 25` | `4,657.62 ms` (PASS `<6,500 ms`) | `6.28s` (`27.1x` speedup) | Split heavy tests; tightened ceilings to `6,500 / 1,200 / 4,500 ms` |
| **Alpha checkpoint (current)** | `36` | **`757 / 0 / 25`** | **`11,768.32 ms` (FAIL `>6,500 ms`)** | - | Regenerated `40` `.tlang.gz` images + Waves 3-7 added `+27` tests and slowed `api`, `roster`, and `engine` |

### 5.2 Current Audit Breakdown (`scripts/test_latency_audit.py --sample-per-test tensor_engine`)

| Binary / Suite | Wall Time (ms) | Limit (ms) | Tests (`Pass / Fail / Ign`) | Verdict |
|---|---|---|---|---|
| `tensor-syntax::api` | `5,446.07 ms` | (in workspace sum) | `87 / 0 / 0` | Main contributor (`46.3%` of workspace total; previously `248 ms` after Stage 3B) |
| `tensor-syntax::roster` | `4,422.87 ms` | `4,500.00 ms` | `15 / 0 / 0` | Passing (`98.3%` of ceiling) |
| `tensor-engine::engine` | `1,488.80 ms` | `1,200.00 ms` | `417 / 0 / 22` | **FAIL** (`+288.80 ms` over limit) |
| `tensor-engine::tensor_engine` (lib) | `139.66 ms` | - | `82 / 0 / 0` | Per-test sample: `spawn_p50 = 808.2 us`, `net p50 = 1,831.4 us`, `p95 = 26.9 ms`, `max = 83.6 ms` |
| `tensor-identity::identity` | `92.00 ms` | - | `27 / 0 / 0` | - |
| `tensor-epoch::epoch` | `34.51 ms` | - | `10 / 0 / 0` | - |
| Remaining 30 binaries | `144.41 ms` | - | `119 / 0 / 3` | Sub-`25 ms` each (`langfile` `12.67 ms`, `codemode` + `core_session` `24.29 ms`) |
| **Workspace Total** | **`11,768.32 ms`** | **`6,500.00 ms`** | **`757 / 0 / 25`** | **FAIL** (`+5,268.32 ms` over limit; all `757` functional assertions pass) |

---

## 6. Reproducibility Commands

Local static invariant check (runs in `<0.5s` on macOS or Linux):

```sh
python3 scripts/check_invariants.py --strict-docs && git diff --check
```

Target-host Linux `x86_64` verification lanes (one Cargo invocation at a time):

```sh
# 1. Regenerate and load-validate all 41 .tlang.gz language images and receipts.tsv
sh scripts/regenerate-language-files.sh

# 2. Clean-file release latency benchmark (21 samples, owned storage)
cargo run --release -p tensor-engine --example bench -- \
  --samples 21 --langfiles /tmp/cat-langfiles --storage owned

# 3. Workspace fast suite and fail-closed latency audit
cargo test --workspace --profile test-fast
python3 scripts/test_latency_audit.py --sample-per-test tensor_engine

# 4. Differential oracle replay runs against an external black-box oracle manifest (not bundled)

# 4b. External grammar transfer (100 pinned specifications, hash-checked fetch) and shipped image check
python3 scripts/fetch_external_grammars.py /path/to/cache
TA_GRAMMAR_CACHE=/path/to/cache cargo test --locked -p tensor-syntax --profile test-fast --test roster \
  -- --ignored --nocapture external_grammar_transfer extended_grammar_transfer
sh scripts/check_language_files.sh
sh scripts/check_language_receipts.sh

# 5. Native host and isolated SDK archive qualification
sh scripts/verify-native.sh --run
sh scripts/build-sdk-archive.sh
sh scripts/verify-sdk.sh --check <EXTRACTED>
sh scripts/verify-sdk.sh --run <EXTRACTED>

# 6. Run bounded TLA+ models (requires Java 17+ and pinned tla2tools.jar)
TLA2TOOLS=/path/to/tla2tools.jar sh formal/check.sh
```
