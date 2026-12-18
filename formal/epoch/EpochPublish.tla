---------------------------- MODULE EpochPublish ----------------------------
(***************************************************************************)
(* Bounded model of tensor-epoch publication and recovery.                 *)
(*                                                                         *)
(* Source: crates/tensor-epoch/src/lib.rs at c46390a4 (PR #29 before its  *)
(* review fixes in 55c5954f, which this model does not yet cover):        *)
(* main 2bb2ae60 (after PR #16) plus repair under the lease and the        *)
(* torn-journal fixes.  Each action names the Rust function and lines it   *)
(* models.                                                                 *)
(*                                                                         *)
(* Several processes commit (stage, then publish under LEASE) or repair    *)
(* CURRENT, while the environment crashes processes, loses power, damages  *)
(* CURRENT or a manifest, and makes CURRENT or JOURNAL unreadable.  The    *)
(* directory holds two views of CURRENT: what readers see (curVol) and     *)
(* what survives a power loss (curDur); a rename reaches curDur only       *)
(* through a directory sync, which is best effort.                         *)
(*                                                                         *)
(* A damaged CURRENT keeps a prefix of the id it was written from.  The    *)
(* prefix is classified like leading_hex_digits (lib.rs:928-936): "long"   *)
(* is 16 or more digits (IDENTIFYING_DIGITS, lib.rs:47), "short" is 1 to   *)
(* 15, "none" is 0.  A short prefix may be shared by any other root id     *)
(* (alias, chosen exhaustively); a long prefix is assumed unique, which is *)
(* the 64-bit argument lib.rs:45-46 makes.                                 *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Procs,          \* callers of commit and repair
    Roots,          \* root ids a caller can stage (content addresses)
    NoRoot,         \* no root: an absent parent or a never-written pointer
    NoProc,         \* nobody holds LEASE
    MaxDamage,      \* external damage events (pointer or manifest)
    MaxPowerLoss,   \* power losses
    Mutant          \* "none", or one deliberate defect from Mutants

Mutants == {"none", "no_veto", "short_identifies", "check_outside_lease",
            "journal_before_rename", "stale_repair"}

ASSUME /\ NoRoot \notin Roots
       /\ NoProc \notin Procs
       /\ Mutant \in Mutants
       /\ MaxDamage \in Nat
       /\ MaxPowerLoss \in Nat

VARIABLES
    curVol,     \* CURRENT as readers see it
    curDur,     \* CURRENT as it survives a power loss
    ptrIoErr,   \* reading CURRENT fails with an I/O error that is not damage
    journal,    \* JOURNAL lines that parse (journal, lib.rs:913-923)
    jDurable,   \* JOURNAL's directory entry survives a power loss
    jIoErr,     \* reading JOURNAL fails with an I/O error that is not damage
    staged,     \* manifests in the vault
    parentOf,   \* parent named by each staged manifest (fixed by its id)
    intact,     \* staged roots whose manifest and catalogs still load
    lease,      \* holder of the LEASE advisory lock
    pc,         \* per-process program counter
    exp,        \* expected parent a committing caller passes to publish
    root,       \* root a committing caller staged
    snap,       \* pointer a repairing caller observed
    rec,        \* root a repairing caller chose
    seen,       \* write counter when a publisher's parent check passed
    renamed,    \* ghost: roots ever renamed onto CURRENT
    wseq,       \* ghost: write counter of each root's latest rename
    wver,       \* ghost: number of renames onto CURRENT
    damage,     \* ghost: damage events so far
    power       \* ghost: power losses so far

store == <<curVol, curDur, ptrIoErr, journal, jDurable, jIoErr, staged, parentOf, intact>>
local == <<lease, pc, exp, root, snap, rec, seen>>
ghost == <<renamed, wseq, wver, damage, power>>
vars == <<store, local, ghost>>

Kinds == {"missing", "valid", "short", "long", "none"}
Pointers == [kind : Kinds, id : Roots \cup {NoRoot}, alias : SUBSET Roots]
Missing(id) == [kind |-> "missing", id |-> id, alias |-> {}]
Valid(id) == [kind |-> "valid", id |-> id, alias |-> {}]

Range(s) == {s[i] : i \in DOMAIN s}
Max(S) == CHOOSE x \in S : \A y \in S : y <= x

\* What current() returns for a readable pointer (lib.rs:457-464).
CurOf(ptr) == IF ptr.kind = "valid" THEN ptr.id ELSE NoRoot

Outcomes == [res : {"ok", "none", "err", "pass"}, id : Roots \cup {NoRoot}, current : BOOLEAN]
Err == [res |-> "err", id |-> NoRoot, current |-> FALSE]
Nothing == [res |-> "none", id |-> NoRoot, current |-> FALSE]
Pass == [res |-> "pass", id |-> NoRoot, current |-> FALSE]
Found(r, c) == [res |-> "ok", id |-> r, current |-> c]

\* Whether manifest m starts with the digits a corrupt pointer kept.
Matches(ptr, m) ==
    \/ m = ptr.id
    \/ ptr.kind = "short" /\ m \in ptr.alias

(***************************************************************************)
(* recover() as a function of the observed pointer and the current store. *)
(***************************************************************************)

\* recover_from_journal, lib.rs:726-745: newest entry other than sup that loads.
FromJournal(sup, empty) ==
    LET hits == {i \in DOMAIN journal : journal[i] # sup /\ journal[i] \in intact}
    IN  IF hits = {} THEN empty ELSE Found(journal[Max(hits)], FALSE)

\* root_identified_by, lib.rs:656-673, over manifests_starting_with, lib.rs:698-723.
Identified(ptr) ==
    LET cands == {m \in intact : Matches(ptr, m)}
    IN  IF Cardinality(cands) > 1 THEN Err
        ELSE IF cands = {} THEN Pass
        ELSE Found(CHOOSE m \in cands : TRUE, FALSE)

\* refuse_unjournaled_match, lib.rs:679-693.
Veto(ptr) ==
    IF journal = <<>> THEN Pass
    ELSE IF \E m \in intact : Matches(ptr, m) /\ m \notin Range(journal)
         THEN Err
         ELSE Pass

\* root_named_by_corrupt_pointer, lib.rs:639-653.
NamedByCorrupt(ptr) ==
    CASE ptr.kind = "long" -> Identified(ptr)
      [] ptr.kind = "short" /\ Mutant = "short_identifies" -> Identified(ptr)
      [] ptr.kind = "none" -> Pass
      [] Mutant = "no_veto" -> Pass
      [] OTHER -> Veto(ptr)

\* recover_observed after read_pointer, lib.rs:607-632.
RecoverFrom(ptr) ==
    CASE ptr.kind = "missing" ->
           IF jIoErr THEN Err ELSE FromJournal(NoRoot, Nothing)
      [] ptr.kind = "valid" ->
           IF ptr.id \in intact THEN Found(ptr.id, TRUE)
           ELSE IF jIoErr THEN Err
           ELSE FromJournal(ptr.id, Err)
      [] OTHER ->
           IF jIoErr THEN Err
           ELSE LET named == NamedByCorrupt(ptr)
                IN  IF named.res = "pass" THEN FromJournal(NoRoot, Err) ELSE named

\* recover(), lib.rs:600-635; an unreadable CURRENT fails closed (lib.rs:633).
Recover == IF ptrIoErr THEN Err ELSE RecoverFrom(curVol)

(***************************************************************************)
(* audit() and Audit::is_chain, lib.rs:784-821 and 415-423.               *)
(***************************************************************************)

FirstSeen == {i \in DOMAIN journal : \A j \in 1..(i - 1) : journal[j] # journal[i]}

AuditIsChain ==
    /\ ~ptrIoErr
    /\ curVol.kind = "valid"
    /\ ~jIoErr
    /\ journal # <<>>
    /\ LET R == Range(journal)
       IN  /\ R \subseteq intact
           /\ \A i \in FirstSeen :
                 LET prev == {j \in FirstSeen : j < i}
                 IN  parentOf[journal[i]] = (IF prev = {} THEN NoRoot ELSE journal[Max(prev)])
           /\ curVol.id \in R
           /\ journal[Max(FirstSeen)] = curVol.id

(***************************************************************************)
(* PointerSnapshot equality (lib.rs:948-953) compares Corrupt pointers by  *)
(* bytes.  Missing and Valid snapshots compare exactly.  Corrupt pointers  *)
(* without hex digits (an empty file, say) can be byte-identical whatever  *)
(* root they came from; short prefixes can coincide when each root shares  *)
(* the other's prefix; long prefixes only for the same root.  Different    *)
(* trailing garbage can make any corrupt pair differ.                      *)
(***************************************************************************)
MaySnapshotMatch(a, b) ==
    CASE a.kind # b.kind -> FALSE
      [] a.kind = "missing" -> TRUE
      [] a.kind = "valid" -> a.id = b.id
      [] a.kind = "none" -> TRUE
      [] a.kind = "short" -> a.id = b.id \/ (a.id \in b.alias /\ b.id \in a.alias)
      [] OTHER -> a.id = b.id

MustSnapshotMatch(a, b) == a.kind \in {"missing", "valid"} /\ MaySnapshotMatch(a, b)

(***************************************************************************)
(* Processes.                                                              *)
(***************************************************************************)

LeasedPcs ==
    {"rename", "sync", "append", "r_check", "r_rename", "r_sync", "r_append"}
        \cup (IF Mutant = "check_outside_lease" THEN {} ELSE {"check"})

Release(p) == lease' = IF lease = p THEN NoProc ELSE lease

Init ==
    /\ curVol = Missing(NoRoot)
    /\ curDur = Missing(NoRoot)
    /\ ptrIoErr = FALSE
    /\ journal = <<>>
    /\ jDurable = FALSE
    /\ jIoErr = FALSE
    /\ staged = {}
    /\ parentOf = [r \in Roots |-> NoRoot]
    /\ intact = {}
    /\ lease = NoProc
    /\ pc = [p \in Procs |-> "idle"]
    /\ exp = [p \in Procs |-> NoRoot]
    /\ root = [p \in Procs |-> NoRoot]
    /\ snap = [p \in Procs |-> Missing(NoRoot)]
    /\ rec = [p \in Procs |-> NoRoot]
    /\ seen = [p \in Procs |-> 0]
    /\ renamed = {}
    /\ wseq = [r \in Roots |-> 0]
    /\ wver = 0
    /\ damage = 0
    /\ power = 0

\* A caller reads current() (lib.rs:457-464) to pick the parent it expects.
BeginCommit(p) ==
    /\ pc[p] = "idle"
    /\ staged # Roots
    /\ ~ptrIoErr
    /\ curVol.kind \in {"missing", "valid"}
    /\ exp' = [exp EXCEPT ![p] = CurOf(curVol)]
    /\ pc' = [pc EXCEPT ![p] = "stage"]
    /\ UNCHANGED <<store, lease, root, snap, rec, seen, ghost>>

\* commit (lib.rs:570-578) runs root and stage (lib.rs:471-488, 534-538):
\* verify, then put the manifest; its id fixes its parent.
\* This check excludes reuse of content addresses, even after failed
\* publication or loss of CURRENT. See README for the restart counterexample.
Stage(p) ==
    /\ pc[p] = "stage"
    /\ \E r \in Roots \ staged :
         /\ staged' = staged \cup {r}
         /\ intact' = intact \cup {r}
         /\ parentOf' = [parentOf EXCEPT ![r] = exp[p]]
         /\ root' = [root EXCEPT ![p] = r]
    /\ pc' = [pc EXCEPT ![p] = IF Mutant = "check_outside_lease" THEN "check" ELSE "lease"]
    /\ UNCHANGED <<curVol, curDur, ptrIoErr, journal, jDurable, jIoErr,
                   lease, exp, snap, rec, seen, ghost>>

\* publish takes LEASE first (lib.rs:555, Lease::acquire lib.rs:971-983);
\* a held lock is RootError::Busy (lib.rs:980).
AcquireLease(p) ==
    /\ pc[p] = "lease"
    /\ \/ /\ lease = NoProc
          /\ lease' = p
          /\ pc' = [pc EXCEPT ![p] = IF Mutant = "check_outside_lease" THEN "rename" ELSE "check"]
       \/ /\ lease # NoProc
          /\ lease' = lease
          /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<store, exp, root, snap, rec, seen, ghost>>

\* publish re-checks the staged root and the parent (lib.rs:556-559).
Check(p) ==
    /\ pc[p] = "check"
    /\ LET ok == /\ root[p] \in intact
                 /\ ~ptrIoErr
                 /\ curVol.kind \in {"missing", "valid"}
                 /\ CurOf(curVol) = exp[p]
                 /\ parentOf[root[p]] = exp[p]
       IN  \/ /\ ok
              /\ pc' = [pc EXCEPT ![p] =
                          CASE Mutant = "check_outside_lease" -> "lease"
                            [] Mutant = "journal_before_rename" -> "append"
                            [] OTHER -> "rename"]
              /\ seen' = [seen EXCEPT ![p] = wver]
              /\ lease' = lease
           \/ /\ ~ok
              /\ pc' = [pc EXCEPT ![p] = "idle"]
              /\ seen' = seen
              /\ Release(p)
    /\ UNCHANGED <<store, exp, root, snap, rec, ghost>>

\* write_pointer (lib.rs:860-872): temp file, write, sync_all, then one rename.
Rename(p, r, next) ==
    /\ curVol' = Valid(r)
    /\ renamed' = renamed \cup {r}
    /\ wver' = wver + 1
    /\ wseq' = [wseq EXCEPT ![r] = wver + 1]
    /\ pc' = [pc EXCEPT ![p] = next]
    /\ UNCHANGED <<curDur, ptrIoErr, journal, jDurable, jIoErr, staged, parentOf, intact,
                   lease, exp, root, snap, rec, seen, damage, power>>

\* A failed temp write or rename returns the error (lib.rs:867-872).
RenameFails(p, at) ==
    /\ pc[p] = at
    /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ Release(p)
    /\ UNCHANGED <<store, exp, root, snap, rec, seen, ghost>>

RenameOk(p) == pc[p] = "rename" /\ Rename(p, root[p], "sync")

\* sync_directory (lib.rs:873, 995-1000) is best effort: a refused or failed
\* fsync is ignored.  A successful one makes every entry durable.
SyncDir(p, at, next, done) ==
    /\ pc[p] = at
    /\ \/ /\ curDur' = curVol
          /\ jDurable' = (jDurable \/ journal # <<>>)
       \/ UNCHANGED <<curDur, jDurable>>
    /\ IF done
       THEN pc' = [pc EXCEPT ![p] = "idle"] /\ Release(p)
       ELSE pc' = [pc EXCEPT ![p] = next] /\ lease' = lease
    /\ UNCHANGED <<curVol, ptrIoErr, journal, jIoErr, staged, parentOf, intact,
                   exp, root, snap, rec, seen, ghost>>

\* append_journal (lib.rs:880-909), its result ignored (lib.rs:561, 773).
\* Creating JOURNAL adds a directory entry that no sync covers yet.
AppendJournal(p, r, at, next, done) ==
    /\ pc[p] = at
    /\ \/ /\ journal' = Append(journal, r)
          /\ jDurable' = (journal # <<>> /\ jDurable)
       \/ UNCHANGED <<journal, jDurable>>
    /\ IF done
       THEN pc' = [pc EXCEPT ![p] = "idle"] /\ Release(p)
       ELSE pc' = [pc EXCEPT ![p] = next] /\ lease' = lease
    /\ UNCHANGED <<curVol, curDur, ptrIoErr, jIoErr, staged, parentOf, intact,
                   exp, root, snap, rec, seen, ghost>>

Publish(p) ==
    \/ AcquireLease(p)
    \/ Check(p)
    \/ RenameOk(p)
    \/ RenameFails(p, "rename")
    \/ SyncDir(p, "sync", "append", Mutant = "journal_before_rename")
    \/ AppendJournal(p, root[p], "append",
                     IF Mutant = "journal_before_rename" THEN "rename" ELSE "idle",
                     Mutant # "journal_before_rename")

\* repair (lib.rs:760-777) starts with recover_observed (lib.rs:761), which
\* reads the pointer first (lib.rs:606, read_pointer lib.rs:841-858).
BeginRepair(p) ==
    /\ pc[p] = "idle"
    /\ ~ptrIoErr
    /\ snap' = [snap EXCEPT ![p] = curVol]
    /\ pc' = [pc EXCEPT ![p] = "r_decide"]
    /\ UNCHANGED <<store, lease, exp, root, rec, seen, ghost>>

\* The rest of recover_observed (lib.rs:607-632) reads JOURNAL and the vault;
\* repair stops when recovery failed, found nothing, or CURRENT is already
\* good (lib.rs:761-766).
Decide(p) ==
    /\ pc[p] = "r_decide"
    /\ LET o == RecoverFrom(snap[p])
       IN  IF o.res = "ok" /\ ~o.current
           THEN /\ rec' = [rec EXCEPT ![p] = o.id]
                /\ pc' = [pc EXCEPT ![p] = "r_lease"]
           ELSE /\ rec' = rec
                /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<store, lease, exp, root, snap, seen, ghost>>

\* repair takes LEASE (lib.rs:767).
RepairLease(p) ==
    /\ pc[p] = "r_lease"
    /\ \/ /\ lease = NoProc
          /\ lease' = p
          /\ pc' = [pc EXCEPT ![p] = "r_check"]
       \/ /\ lease # NoProc
          /\ lease' = lease
          /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<store, exp, root, snap, rec, seen, ghost>>

\* Under the lease repair runs recover_observed again (lib.rs:768-771) and
\* goes on only when both the pointer snapshot and the recovered root are
\* unchanged; otherwise it yields Conflict, or the error recover returned.
\* With no writer able to interleave, the reads are taken as one step.
\* Mutant "stale_repair" is repair at 2bb2ae60 (lib.rs:764-767 there),
\* which re-read only the pointer.
RepairCheck(p) ==
    /\ pc[p] = "r_check"
    /\ LET same == Mutant = "stale_repair" \/ RecoverFrom(curVol) = Found(rec[p], FALSE)
       IN  \/ /\ ~ptrIoErr
              /\ MaySnapshotMatch(curVol, snap[p])
              /\ same
              /\ pc' = [pc EXCEPT ![p] = "r_rename"]
              /\ lease' = lease
           \/ /\ \/ ptrIoErr
                 \/ ~MustSnapshotMatch(curVol, snap[p])
                 \/ ~same
              /\ pc' = [pc EXCEPT ![p] = "idle"]
              /\ Release(p)
    /\ UNCHANGED <<store, exp, root, snap, rec, seen, ghost>>

RepairRenameOk(p) == pc[p] = "r_rename" /\ Rename(p, rec[p], "r_sync")

Repair(p) ==
    \/ Decide(p)
    \/ RepairLease(p)
    \/ RepairCheck(p)
    \/ RepairRenameOk(p)
    \/ RenameFails(p, "r_rename")
    \/ SyncDir(p, "r_sync", "r_append", FALSE)
    \/ AppendJournal(p, rec[p], "r_append", "idle", TRUE)

(***************************************************************************)
(* Environment.                                                            *)
(***************************************************************************)

\* A killed process: the OS drops its flock (Lease, lib.rs:962-993).
Crash(p) ==
    /\ pc[p] # "idle"
    /\ pc' = [pc EXCEPT ![p] = "idle"]
    /\ Release(p)
    /\ UNCHANGED <<store, exp, root, snap, rec, seen, ghost>>

\* Power loss: unsynced directory entries are lost and every process restarts.
PowerLoss ==
    /\ power < MaxPowerLoss
    /\ curVol' = curDur
    /\ journal' = IF jDurable THEN journal ELSE <<>>
    /\ ptrIoErr' = FALSE
    /\ jIoErr' = FALSE
    /\ pc' = [p \in Procs |-> "idle"]
    /\ lease' = NoProc
    /\ power' = power + 1
    /\ UNCHANGED <<curDur, jDurable, staged, parentOf, intact,
                   exp, root, snap, rec, seen, renamed, wseq, wver, damage>>

\* The OS may write back directory entries at any time.
FlushPointer ==
    /\ curDur # curVol
    /\ curDur' = curVol
    /\ UNCHANGED <<curVol, ptrIoErr, journal, jDurable, jIoErr, staged, parentOf, intact,
                   local, ghost>>

FlushJournal ==
    /\ ~jDurable
    /\ journal # <<>>
    /\ jDurable' = TRUE
    /\ UNCHANGED <<curVol, curDur, ptrIoErr, journal, jIoErr, staged, parentOf, intact,
                   local, ghost>>

Damaged(id) ==
    {Missing(id), [kind |-> "none", id |-> id, alias |-> {}],
     [kind |-> "long", id |-> id, alias |-> {}]}
        \cup {[kind |-> "short", id |-> id, alias |-> S] : S \in SUBSET (Roots \ {id})}

\* CURRENT is deleted, cut short, or overwritten after its leading digits.
DamagePointer ==
    /\ damage < MaxDamage
    /\ curVol.kind # "missing"
    /\ \E d \in Damaged(curVol.id) :
         /\ curVol' = d
         /\ curDur' = d
    /\ damage' = damage + 1
    /\ UNCHANGED <<ptrIoErr, journal, jDurable, jIoErr, staged, parentOf, intact,
                   local, renamed, wseq, wver, power>>

\* A manifest, catalog or member blob is lost or corrupted.
DamageManifest ==
    /\ damage < MaxDamage
    /\ \E r \in intact : intact' = intact \ {r}
    /\ damage' = damage + 1
    /\ UNCHANGED <<curVol, curDur, ptrIoErr, journal, jDurable, jIoErr, staged, parentOf,
                   local, renamed, wseq, wver, power>>

TogglePointerIo ==
    /\ ptrIoErr' = ~ptrIoErr
    /\ UNCHANGED <<curVol, curDur, journal, jDurable, jIoErr, staged, parentOf, intact,
                   local, ghost>>

ToggleJournalIo ==
    /\ jIoErr' = ~jIoErr
    /\ UNCHANGED <<curVol, curDur, ptrIoErr, journal, jDurable, staged, parentOf, intact,
                   local, ghost>>

Environment ==
    \/ \E p \in Procs : Crash(p)
    \/ PowerLoss
    \/ FlushPointer
    \/ FlushJournal
    \/ DamagePointer
    \/ DamageManifest
    \/ TogglePointerIo
    \/ ToggleJournalIo

Next ==
    \/ \E p \in Procs :
         \/ BeginCommit(p)
         \/ Stage(p)
         \/ Publish(p)
         \/ BeginRepair(p)
         \/ Repair(p)
    \/ Environment

Spec == Init /\ [][Next]_vars

(***************************************************************************)
(* Safety.                                                                 *)
(***************************************************************************)

TypeOK ==
    /\ curVol \in Pointers
    /\ curDur \in Pointers
    /\ ptrIoErr \in BOOLEAN
    /\ journal \in Seq(Roots)
    /\ jDurable \in BOOLEAN
    /\ jIoErr \in BOOLEAN
    /\ staged \subseteq Roots
    /\ parentOf \in [Roots -> Roots \cup {NoRoot}]
    /\ intact \subseteq staged
    /\ lease \in Procs \cup {NoProc}
    /\ rec \in [Procs -> Roots \cup {NoRoot}]
    /\ renamed \subseteq staged
    /\ Recover \in Outcomes
    /\ Recover.res # "pass"

\* At most one process is inside the leased section.
LeaseExclusive == \A p \in Procs : pc[p] \in LeasedPcs => lease = p

\* JOURNAL records only roots CURRENT has named.
JournalOnlyPublished == Range(journal) \subseteq renamed

\* recover never returns a root that CURRENT never named.
NeverPromotesUnpublished == Recover.res = "ok" => Recover.id \in renamed

\* Compare with the surviving pointer's id, except when no digits or
\* journal record remain. PowerLoss can replace that id with an older one.
\* This is not an invariant about the last acknowledged publish.
NoSilentRollback ==
    LET o == Recover
        last == curVol.id
    IN  ( /\ last \in intact
          /\ \/ o.res = "none"
             \/ o.res = "ok" /\ o.id # last /\ wseq[o.id] < wseq[last] )
        => curVol.kind \in {"missing", "none"} /\ last \notin Range(journal)

\* I/O errors on CURRENT, or on JOURNAL when it is needed, fail closed.
FailsClosed ==
    /\ ptrIoErr => Recover.res = "err"
    /\ (jIoErr /\ ~(curVol.kind = "valid" /\ curVol.id \in intact)) => Recover.res = "err"

\* Sixteen or more digits name the intact root they begin.
LongDigitsRestore ==
    (~ptrIoErr /\ ~jIoErr /\ curVol.kind = "long" /\ curVol.id \in intact)
        => Recover = Found(curVol.id, FALSE)

\* Fewer digits never select a root: any root recovered comes from JOURNAL.
ShortDigitsNeverSelect ==
    (curVol.kind = "short" /\ Recover.res = "ok") => Recover.id \in Range(journal)

\* Fewer digits veto the journal fallback when they match an intact root the
\* journal does not record.
ShortDigitsVeto ==
    (/\ ~ptrIoErr
     /\ ~jIoErr
     /\ curVol.kind = "short"
     /\ journal # <<>>
     /\ \E m \in intact : Matches(curVol, m) /\ m \notin Range(journal))
        => Recover.res = "err"

\* A CURRENT older than a journaled write never passes the chain audit.
StaleCurrentFailsAudit ==
    (\E i \in DOMAIN journal :
        curVol.id \notin Roots \/ wseq[journal[i]] > wseq[curVol.id])
        => ~AuditIsChain

\* No other rename lands between a publisher's parent check and its rename.
PublishCheckHolds == [][\A p \in Procs : RenameOk(p) => wver = seen[p]]_vars

\* repair writes only roots CURRENT has named before.
RepairWritesPublished == [][\A p \in Procs : RepairRenameOk(p) => rec[p] \in renamed]_vars

\* repair never rolls back the intact root CURRENT was last written with,
\* except in the evidence-free case recover itself allows.
RepairNoRollback ==
    [][\A p \in Procs :
         RepairRenameOk(p) =>
           LET last == curVol.id
           IN  ( /\ last \in intact
                 /\ rec[p] # last
                 /\ wseq[rec[p]] < wseq[last] )
               => curVol.kind \in {"missing", "none"} /\ last \notin Range(journal)]_vars

=============================================================================
