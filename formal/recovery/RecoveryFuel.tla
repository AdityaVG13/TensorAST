---------------------------- MODULE RecoveryFuel ----------------------------
(***************************************************************************)
(* Bounded model of how tensor-engine charges parsing and error recovery   *)
(* to an Invocation, and why every parse ends.                             *)
(*                                                                         *)
(* Source: crates/tensor-engine at main 2bb2ae60.  Each action names the   *)
(* Rust function and lines it models.                                      *)
(*                                                                         *)
(* One parse runs parse_core's step loop; a step may open a recovery       *)
(* session, whose rounds step frontiers in a bounded loop.  Every modeled  *)
(* loop iteration charges the Invocation before its body runs; loops the   *)
(* model leaves out are not covered.  Each loop is checked with and        *)
(* without its static cap (capped): uncapped, only fuel                    *)
(* ends the loop, so an iteration that charges nothing could cycle for     *)
(* ever.  An unlimited Invocation relies on the caps alone.  Constants are *)
(* scaled down: PollEvery stands for WORK_PER_PERMISSION_POLL (256),       *)
(* Budget for step_budget, Rounds for the session's round count and        *)
(* StepLoop for MAX_STEP_LOOP (1024).                                      *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
    Fuel,       \* units Invocation::new(fuel) grants (control.rs:346-349)
    PollEvery,  \* WORK_PER_PERMISSION_POLL (control.rs:563)
    Budget,     \* step_budget of the modeled input (parse/mod.rs:304-312)
    Rounds,     \* session rounds (recovery/session/driver.rs:96-98)
    StepLoop,   \* MAX_STEP_LOOP (recovery/facts.rs:31)
    MaxUnits,   \* largest single charge: live heads in a round (driver.rs:100)
    Mutant      \* "none", or one deliberate defect from Mutants

Mutants == {"none", "uncharged_round", "flat_round", "overdraw"}

ASSUME /\ Mutant \in Mutants
       /\ \A n \in {Fuel, PollEvery, Budget, Rounds, StepLoop, MaxUnits} : n \in Nat
       /\ 1 <= MaxUnits /\ MaxUnits <= PollEvery

VARIABLES
    limited,    \* Invocation::new(fuel), not Invocation::unlimited (control.rs:346-366)
    observed,   \* a callback, logger, cancellation flag or deadline is attached
    capped,     \* the loops' static caps apply; FALSE leaves only fuel
    cancel,     \* the cancellation flag is set or the deadline has passed
    remaining,  \* Invocation.remaining
    spent,      \* Invocation.spent, what work() reports (control.rs:402-404)
    sincePoll,  \* Invocation.since_poll
    failure,    \* Invocation.failure: the first refusal
    pc,         \* where the parse is
    steps,      \* parse_core step-loop iterations, counted when capped
    round,      \* session rounds, counted when capped
    turns,      \* frontier step-loop iterations this round, counted when capped
    charged     \* ghost: the body received the full debit its caller required

fixed == <<limited, observed, capped, cancel>>
meter == <<remaining, spent, sincePoll, failure>>
vars == <<fixed, meter, pc, steps, round, turns, charged>>

Refusals == {"none", "fuel", "cancelled", "callback", "input", "resource"}
Heads == {"parse", "round", "turn"}
Bodies == {"step", "frontier", "stepping"}
Done == {"published", "refused"}

(***************************************************************************)
(* The Invocation meter.                                                   *)
(***************************************************************************)

\* charge_at's inner loop (control.rs:571-585) or charge_work on the
\* unobserved fast path (control.rs:436-441).  An unlimited Invocation
\* starts at u64::MAX, which no bounded run exhausts.
Spend(x) ==
    /\ spent' = spent + x
    /\ remaining' = IF limited THEN remaining - x ELSE remaining

\* What poll (control.rs:488-505) and notify (control.rs:506-520) may
\* answer: a set flag or passed deadline refuses (cancelled, 473-487); an
\* attached callback may refuse.
PollAnswers ==
    IF cancel THEN {"cancelled"}
    ELSE IF observed THEN {"ok", "callback"}
    ELSE {"ok"}

\* fail (control.rs:461-472) keeps only the first refusal; the caller
\* returns nothing.
Refuse(kind) ==
    /\ failure' = IF failure = "none" THEN kind ELSE failure
    /\ pc' = "refused"
    /\ charged' = FALSE

\* Control::charge and Control::checkpoint on an Invocation
\* (control.rs:635-648): w units, polling whenever since_poll reaches
\* PollEvery and, for a checkpoint (force), once more at the end
\* (charge_at, control.rs:562-593).  On success the parse moves to next.
\* due is the work owed by the loop, independent of the requested debit w.
ChargeDue(w, force, next, due) ==
    LET first == PollEvery - sincePoll
        boundary == w >= first
        Pass(x, since) ==
            /\ Spend(x)
            /\ sincePoll' = since
            /\ failure' = failure
            /\ pc' = next
            /\ charged' = (next \in Bodies /\ spent' = spent + due)
    IN  \/ /\ failure # "none"
           /\ Refuse(failure)
           /\ UNCHANGED <<remaining, spent, sincePoll>>
        \/ /\ failure = "none"
           /\ ~limited /\ ~observed
           /\ Pass(w, sincePoll)
        \/ /\ failure = "none"
           /\ (limited \/ observed)
           /\ IF limited /\ remaining < w /\ Mutant # "overdraw"
              THEN /\ Refuse("fuel")
                   /\ UNCHANGED <<remaining, spent, sincePoll>>
              ELSE \/ /\ (~boundary \/ "ok" \in PollAnswers)
                      /\ (~force \/ "ok" \in PollAnswers)
                      /\ Pass(w, IF force THEN 0
                                 ELSE IF boundary THEN w - first
                                 ELSE sincePoll + w)
                   \/ /\ boundary
                      /\ \E a \in PollAnswers \ {"ok"} :
                           /\ Spend(first)
                           /\ sincePoll' = 0
                           /\ Refuse(a)
                   \/ /\ force
                      /\ (~boundary \/ "ok" \in PollAnswers)
                      /\ \E a \in PollAnswers \ {"ok"} :
                           /\ Spend(w)
                           /\ sincePoll' = 0
                           /\ Refuse(a)

(***************************************************************************)
(* The parse.                                                              *)
(***************************************************************************)

Charge(w, force, next) == ChargeDue(w, force, next, w)

Init ==
    /\ limited \in BOOLEAN
    /\ observed \in BOOLEAN
    /\ capped \in BOOLEAN
    /\ limited \/ capped
    /\ cancel = FALSE
    /\ remaining = Fuel
    /\ spent = 0
    /\ sincePoll = 0
    /\ failure = "none"
    /\ pc = "start"
    /\ steps = 0
    /\ round = 0
    /\ turns = 0
    /\ charged = FALSE

\* parse_core opens with a checkpoint (parse/mod.rs:1374-1376).
Start ==
    /\ pc = "start"
    /\ Charge(1, TRUE, "parse")
    /\ UNCHANGED <<fixed, steps, round, turns>>

\* parse_core's step loop (parse/mod.rs:1386-1391): permit charges one
\* unit (parse/input.rs:104-106) before each step.
ParseHead ==
    /\ pc = "parse"
    /\ ~capped \/ steps < Budget
    /\ Charge(1, FALSE, "step")
    /\ steps' = IF capped THEN steps + 1 ELSE steps
    /\ UNCHANGED <<fixed, round, turns>>

\* The loop ran its whole budget: a recorded refusal stands, otherwise a
\* Resource refusal (parse/mod.rs:1427-1435).
OutOfBudget ==
    /\ pc = "parse"
    /\ capped /\ steps = Budget
    /\ Refuse("resource")
    /\ UNCHANGED <<fixed, remaining, spent, sincePoll, steps, round, turns>>

\* One step (run_step, parse/mod.rs:1410-1425): continue the loop, skip a
\* token for one Recover unit (skip_token, parse/mod.rs:276-301), open a
\* recovery session, record an input refusal that the next charge returns
\* (refuse_input, control.rs:545-561), or publish.  Publication charges
\* Publish work (finish_with_control, parse/mod.rs:1320 and 1355, whose
\* permits are builder.rs:205-399).
Step ==
    /\ pc = "step"
    /\ \/ /\ pc' \in {"parse", "round"}
          /\ charged' = FALSE
          /\ UNCHANGED meter
       \/ Charge(1, FALSE, "parse")
       \/ /\ failure' = IF failure = "none" THEN "input" ELSE failure
          /\ pc' = "parse"
          /\ charged' = FALSE
          /\ UNCHANGED <<remaining, spent, sincePoll>>
       \/ Charge(1, FALSE, "published")
    /\ round' = 0
    /\ UNCHANGED <<fixed, steps, turns>>

\* A session round (run_seeds, recovery/session/driver.rs:96-100): the
\* round count is fixed when the session opens, and each round first
\* requires one unit per live head (Work::require, control.rs:236-243).
\* Mutant "uncharged_round" drops that require; "flat_round" always
\* requests one unit even if the session has multiple live heads.
RoundHead ==
    /\ pc = "round"
    /\ ~capped \/ round < Rounds
    /\ round' = IF capped THEN round + 1 ELSE round
    /\ turns' = 0
    /\ IF Mutant = "uncharged_round"
       THEN /\ pc' = "frontier"
            /\ UNCHANGED <<meter, charged>>
       ELSE \E u \in 1..MaxUnits :
                ChargeDue(IF Mutant = "flat_round" THEN 1 ELSE u,
                          FALSE, "frontier", u)
    /\ UNCHANGED <<fixed, steps>>

\* Out of rounds, the session gives up and the step loop goes on.
RoundsSpent ==
    /\ pc = "round"
    /\ capped /\ round = Rounds
    /\ pc' = "parse"
    /\ charged' = FALSE
    /\ UNCHANGED <<fixed, meter, steps, round, turns>>

\* advance_round_frontiers (driver.rs:282-320) steps the live heads; held
\* heads are skipped without a step (driver.rs:294-301), which can end the
\* round with nothing but its require charged.
Frontier ==
    /\ pc = "frontier"
    /\ pc' \in {"turn", "round"}
    /\ charged' = FALSE
    /\ UNCHANGED <<fixed, meter, steps, round, turns>>

\* The frontier step loop requires one unit per step (driver.rs:303-304).
TurnHead ==
    /\ pc = "turn"
    /\ ~capped \/ turns < StepLoop
    /\ turns' = IF capped THEN turns + 1 ELSE turns
    /\ Charge(1, FALSE, "stepping")
    /\ UNCHANGED <<fixed, steps, round>>

TurnsSpent ==
    /\ pc = "turn"
    /\ capped /\ turns = StepLoop
    /\ pc' = "round"
    /\ charged' = FALSE
    /\ UNCHANGED <<fixed, meter, steps, round, turns>>

\* step_round_frontier (driver.rs:305-309) keeps stepping, stops, or ends
\* the session with a repair and returns to the step loop.
Stepping ==
    /\ pc = "stepping"
    /\ pc' \in {"turn", "round", "parse"}
    /\ charged' = FALSE
    /\ UNCHANGED <<fixed, meter, steps, round, turns>>

Proc ==
    \/ Start
    \/ ParseHead
    \/ OutOfBudget
    \/ Step
    \/ RoundHead
    \/ RoundsSpent
    \/ Frontier
    \/ TurnHead
    \/ TurnsSpent
    \/ Stepping

\* A caller sets the cancellation flag, or the deadline passes.
Cancel ==
    /\ observed
    /\ ~cancel
    /\ pc \notin Done
    /\ cancel' = TRUE
    /\ UNCHANGED <<limited, observed, capped, meter, pc, steps, round, turns, charged>>

Finished ==
    /\ pc \in Done
    /\ UNCHANGED vars

Next == Proc \/ Cancel \/ Finished

Spec == Init /\ [][Next]_vars /\ WF_vars(Proc)

(***************************************************************************)
(* Properties.                                                             *)
(***************************************************************************)

\* Work never exceeds the fuel granted, and fuel goes only to work.
FuelNeverOverdrawn == limited => (remaining >= 0 /\ spent + remaining = Fuel)

TypeOK ==
    /\ limited \in BOOLEAN
    /\ observed \in BOOLEAN
    /\ capped \in BOOLEAN
    /\ cancel \in BOOLEAN
    /\ remaining \in 0..Fuel
    /\ spent \in Nat
    /\ sincePoll \in 0..(PollEvery - 1)
    /\ failure \in Refusals
    /\ pc \in {"start"} \cup Heads \cup Bodies \cup Done
    /\ steps \in 0..Budget
    /\ round \in 0..Rounds
    /\ turns \in 0..StepLoop
    /\ charged \in BOOLEAN

\* Only a successful transition into a loop body owes the full charge.
\* Refusals may stop at a poll boundary after a partial debit.
IterationsCharged == pc \in Bodies => charged

\* A parse publishes only while no refusal is recorded.
PublishOnlyUnrefused == pc = "published" => failure = "none"

\* A parse that returns nothing leaves the refusal that explains it.
RefusalExplained == pc = "refused" => failure # "none"

\* In this model the step-loop budget is the only source of a Resource
\* refusal.  The engine has others (probe_from, parse/input.rs:1398-1434;
\* the parse wrapper, parse/mod.rs:524-526), so this is not a Rust claim.
ResourceOnlyAtBudget == failure = "resource" => (capped /\ steps = Budget)

\* The first refusal is never replaced.
RefusalSticky == [][failure # "none" => failure' = failure]_vars

\* Every parse ends, published or refused.
Terminates == <>(pc \in Done)

=============================================================================
