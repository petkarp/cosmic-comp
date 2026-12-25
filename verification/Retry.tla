------------------------------ MODULE Retry ------------------------------
EXTENDS TLC
CONSTANT Merge
VARIABLES queued, timer, force, skipped
vars == <<queued, timer, force, skipped>>
Init == /\ queued = FALSE /\ timer = FALSE /\ force = FALSE /\ skipped = FALSE

Request == /\ ~queued /\ queued' = TRUE /\ UNCHANGED <<timer, force, skipped>>

\* Empty render. A live timer retains the original closure's force value.
Empty(skip) ==
    /\ queued /\ queued' = FALSE /\ timer' = TRUE
    /\ skipped' = skip
    /\ force' = IF timer THEN force \/ (Merge /\ skip) ELSE skip

\* A successful render services outstanding content. Abstract away page flip.
Present == /\ queued /\ queued' = FALSE /\ timer' = FALSE /\ force' = FALSE /\ skipped' = FALSE

\* No animation or new external damage to rescue a missing retry.
Fire == /\ timer /\ timer' = FALSE /\ force' = FALSE
        /\ queued' = (queued \/ force) /\ UNCHANGED skipped

Next == Request \/ Empty(TRUE) \/ Empty(FALSE) \/ Present \/ Fire
RetryCovered == skipped => (queued \/ timer)
=============================================================================
