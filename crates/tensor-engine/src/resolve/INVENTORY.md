# Declared conflicts: facts and oracle observations

## Mechanism (as implemented)

Every multi-action cell becomes one singleton `Deferred` action; all probe states
follow `decision_base`. Per cell the resolver first tries the finite product P
(candidate-owned lexical streams, A/B/T summaries, caller-domain quotient,
recursive wrapper summaries). A refused proof whose `continuation::Refusal` is a
construction bound or caller-dependent winners falls back to the runtime
tree-free recognizers (`parse/deferred/recognizer.rs`), provided nullable
derivations are finite. Every other refusal (unproved mixed-action tie,
zero-width token cycle, inconsistent extra entry contexts, malformed input,
resource exhaustion) is a named `CompileError`; nothing chooses action zero.
`resolve::build` retries an unsupported resolution once on the exactly merged LR
automaton. Both mechanisms rank readings by the reference version law
(`continuation/versions.rs` doc; shared code in `parse/deferred/version_law.rs`).

Bounds (proof refusals, never truncation): 512 product nodes, 8,192
configurations and distinct labelled caller paths, 128 exposed stack edges,
131,072 reduction-closure steps, 16 cursor registers / recognizers per cell.
Runtime: `DecisionCache` 16,384 entries; the scanner snapshot table starts at
8,192 slots and doubles when half full, so its size is not a limit. Resolver work
is charged to the compile `Budget` (stage `resolve`).

## Black-box observations (not engine verification)

Commands, outside the repo: CLI v0.25.10 `generate src/grammar.json`, `build -o
probe.dylib`; `ta-oracle-new --library PATH NAME --dump2 < probe.txt`.

- `look`: `x!u -> source(a(id),!,u)`; `x!v -> source(b(id),!,v)`.
- `combined`: `xmmmm? -> source(b(id),m,m,m,m,?)`.
- `tie`: `source=choice(b,a)`, declarations a before b, both=id: `x -> a`.
- Nested dynamic: a=dynamic(1,dynamic(4,id)), b=dynamic(3,id): `x -> b`.
- Sequence annotations: a=seq(dynamic(2,x),dynamic(3,y)), b=dynamic(4,xy):
  `xy -> b`, not a (a production does not sum child annotations).
- a=seq(dynamic(-5,x),dynamic(2,y)), b=dynamic(-3,xy): `xy -> b`;
  strongest absolute child annotation wins.
- `sum`: a initially3, b initially1; parent right adds4: `x! -> right(b(id),!)`.
  This is an actual sum *across reductions*, not a local precedence preference.

Real A-pin probes through `ta-oracle-new LANG --dump2`:

- JS `const f = (a, [b, {c: d}]) => d; const e = (a, [b, {c: d}]);` gives
  formal_parameters/array_pattern/object_pattern versus
  parenthesized_expression/sequence_expression/array/object, without ERROR.
- Go `package p\nfunc f() { _ = T[U](x); _ = a[b] }\n` gives generic_type inside
  type_conversion_expression versus index_expression, without ERROR.
- Python `match value:\n    case [head, *tail]:\n        result = head\nresult = [head, *tail]\n`
  gives list_pattern/splat_pattern versus list/list_splat, without ERROR.

Scratch probes (`--library ./probe.dylib NAME --dump2`):

- `/private/tmp/ta-w2a-lex`: `x!ifu` gives `source(a(id),!,if,u)`; `x!ifu?`
  gives `source(b(id),!,name,?)`, with name spanning bytes2..5 versus if2..4.
  `candidate_modes_keep_distinct_token_boundaries` pins both complete dumps;
  union lexing, max/min cursor shortcuts and global probe failure all fail it.
- `/private/tmp/ta-w2a-sr`: `source=(a x)|b, a=x, b=x x`, `xx` chooses b
  (the initial shift); `ta-w2a-srd` with a's dynamic precedence1 chooses a.
- `/private/tmp/ta-w2a-srshape`: `(a x)|(x c), a=x, c=x`, `xx` chooses x,c.
- `/private/tmp/ta-w2a-assoc`: `e=(e+e)|x`, `x+x+x` groups `(x+x)+x`
  (the initial reduce). Thus an unproved universal shift-default, reduce-default
  or mixed-action rule-order default would be wrong. Such ties remain named
  refusals, not an invented oracle rule.
- `/private/tmp/ta-w2a-extras`: common extra `a`, candidate tokens `ab`/`b`,
  with b's dynamic precedence1: `x!ab` chooses b, whose final b starts at byte3.
  `candidate_modes_preserve_contextual_extra_skipping` pins the complete dump;
  even an ordinary-token-disjointness union or tuple shortcut fails this probe.
- `/private/tmp/ta-w3a-balanced`: `x((m)m)?` gives b(id), seven anonymous
  tokens; `recursive_wrapper_summary_matches_the_oracle_without_group_rebuilds`
  pins that complete dump and >128 nested groups. Finite-depth windows, wrong
  closer selection and invented group tree nodes fail it.
- `/private/tmp/ta-w3a-recursive`: `x(x(m)?)?` gives b,b;
  `x(x(m)!)?` gives b,a. `recursive_group_endpoints_are_shared_by_later_inner_decisions`
  pins both complete dumps and a linear probe-count ceiling across 384 nested
  decision positions; no group memo, per-invocation memo, and snapshot-blind memo
  mutants fail it.
- `/private/tmp/ta-w3a-callers`: `(((x)))` gives four right nodes and b(id),
  whose dynamic score is1. `/private/tmp/ta-w3a-caller-context`: `((x))!`
  requires left/a despite b's dynamic1; `((x))?` requires right/b.
  `recursive_caller_domains_keep_both_contexts_and_dynamic_precedence` pins both
  complete tagged dumps and 320 caller levels. Numeric caller bounds and
  cross-domain dominance fail it.
