-------------------------- MODULE Adaptive --------------------------
EXTENDS Naturals
Profiles == {"Battery", "Balanced", "Performance"}
VARIABLES original, last, manual, busy, quiet, boost, current
vars == <<original,last,manual,busy,quiet,boost,current>>
Reset == /\ original = "-" /\ last = "-" /\ manual = FALSE /\ busy = 0 /\ quiet = 0 /\ boost = FALSE
Init == Reset /\ current \in Profiles
Override == manual \/ (last # "-" /\ current # last)
Restore == IF original = "-" \/ Override THEN current ELSE original
Hot(sample) == sample \in {"core","aggregate"}
Inc(n, limit) == IF n < limit THEN n+1 ELSE n
Sample(s, low) ==
    LET b == IF low THEN 0 ELSE IF s = "event" THEN busy
             ELSE IF Hot(s) THEN Inc(busy,2) ELSE 0
        q == IF s = "event" THEN quiet ELSE IF s = "idle" THEN Inc(quiet,6) ELSE 0
        up == ~low /\ (b = 2 \/ (boost /\ q < 6))
    IN /\ original' = (IF original = "-" THEN current ELSE original)
       /\ manual' = Override
       /\ busy' = (IF Override THEN busy ELSE b)
       /\ quiet' = (IF Override THEN quiet ELSE q)
       /\ boost' = (IF Override THEN boost ELSE up)
       /\ current' = (IF Override THEN current ELSE IF up THEN "Balanced" ELSE "Battery")
       /\ last' = current'
User(p) == current' = p /\ UNCHANGED <<original,last,manual,busy,quiet,boost>>
Connect == original' = "-" /\ last' = "-" /\ manual' = FALSE
           /\ busy' = 0 /\ quiet' = 0 /\ boost' = FALSE /\ current' = Restore
Next == Connect \/ (\E p \in Profiles : User(p))
        \/ (\E s \in {"event","idle","medium","core","aggregate"}, low \in BOOLEAN : Sample(s,low))
Spec == Init /\ [][Next]_vars
Bounds == busy \in 0..2 /\ quiet \in 0..6 /\ ~(busy > 0 /\ quiet > 0)
ManualWins == [][Override /\ (Connect \/ (\E s \in {"event","idle","medium","core","aggregate"}, low \in BOOLEAN : Sample(s,low))) => current' = current]_vars
LowWins == [][(~Override /\ (\E s \in {"event","idle","medium","core","aggregate"} : Sample(s,TRUE))) => current' = "Battery"]_vars
CoreBoost == [][~Override /\ busy = 1 /\ Sample("core",FALSE) => current' = "Balanced"]_vars
Release == [][~Override /\ quiet = 5 /\ Sample("idle",FALSE) => current' = "Battery"]_vars
RestoreAC == [][Connect /\ ~Override /\ original # "-" => current' = original]_vars
=====================================================================
