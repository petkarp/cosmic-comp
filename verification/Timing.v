From Coq Require Import Arith Lia.

Definition aligned_wait (elapsed period : nat) := period - elapsed mod period.

Theorem next_boundary (elapsed period : nat) (hp : 0 < period) :
  0 < aligned_wait elapsed period <= period /\
  elapsed + aligned_wait elapsed period = (elapsed / period + 1) * period /\
  period - aligned_wait elapsed period = elapsed mod period.
Proof.
  unfold aligned_wait.
  pose proof (Nat.mod_upper_bound elapsed period ltac:(lia)).
  pose proof (Nat.div_mod elapsed period ltac:(lia)).
  rewrite Nat.mul_add_distr_r, Nat.mul_1_l, (Nat.mul_comm (elapsed / period)).
  lia.
Qed.

Theorem early_target (now last period : nat)
  (early : now < last) (small : last < now + period) :
  now + (last + period - (now + period)) = last /\
  now + (last + period - now) = last + period.
Proof. lia. Qed.

Print Assumptions next_boundary.
Print Assumptions early_target.

(* In the early case the adjusted clock is less than one period past last.
   Include the integer division from presentation_delay and the miss test. *)
Definition early_prediction (now last period : nat) :=
  now + (last + ((now + period - last) / period + 1) * period - (now + period)).

Theorem false_miss (now last period : nat)
  (early : now < last) (small : last < now + period) :
  early_prediction now last period = last /\
  last + period - early_prediction now last period > period / 2.
Proof.
  unfold early_prediction.
  rewrite Nat.div_small by lia.
  pose proof (Nat.div_lt period 2 ltac:(lia) ltac:(lia)).
  lia.
Qed.
Print Assumptions false_miss.

Definition guarded_wait (elapsed period : nat) :=
  Nat.max (aligned_wait elapsed period) (period / 2).

Theorem guarded_bounds (elapsed period : nat) (hp : 0 < period) :
  0 < guarded_wait elapsed period /\
  period / 2 <= guarded_wait elapsed period <= period /\
  (period / 2 <= aligned_wait elapsed period ->
    elapsed + guarded_wait elapsed period = (elapsed / period + 1) * period).
Proof.
  destruct (next_boundary elapsed period hp) as [bounds [eq savings]].
  pose proof (Nat.div_lt period 2 ltac:(lia) ltac:(lia)).
  unfold guarded_wait. lia.
Qed.
Print Assumptions guarded_bounds.
