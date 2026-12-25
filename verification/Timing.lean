import Std

-- Fixed refresh, valid target already reached. All quantities are nanoseconds.
def alignedWait (elapsed period : Nat) := period - elapsed % period

theorem next_boundary (elapsed period : Nat) (hp : 0 < period) :
    0 < alignedWait elapsed period ∧ alignedWait elapsed period ≤ period ∧
    elapsed + alignedWait elapsed period = (elapsed / period + 1) * period ∧
    period - alignedWait elapsed period = elapsed % period := by
  unfold alignedWait
  have h := Nat.mod_lt elapsed hp
  have eq := Nat.mod_add_div elapsed period
  rw [Nat.add_mul, Nat.one_mul, Nat.mul_comm (elapsed / period) period]
  omega

-- With an early timestamp, now + period lands strictly between last and last + period.
-- The shifted clock used in presentation_delay therefore returns only the skew.
theorem early_target (now last period : Nat)
    (early : now < last) (small : last < now + period) :
    now + (last + period - (now + period)) = last ∧
    now + (last + period - now) = last + period := by
  omega

-- Apply the floor only for an overdue, known fixed-refresh target.
def guardedWait (elapsed period : Nat) :=
  max (alignedWait elapsed period) (period / 2)

theorem guarded_bounds (elapsed period : Nat) (hp : 0 < period) :
    0 < guardedWait elapsed period ∧
    period / 2 ≤ guardedWait elapsed period ∧
    guardedWait elapsed period ≤ period ∧
    (period / 2 ≤ alignedWait elapsed period →
      elapsed + guardedWait elapsed period = (elapsed / period + 1) * period) := by
  obtain ⟨pos, bound, eq, _⟩ := next_boundary elapsed period hp
  unfold guardedWait
  omega
