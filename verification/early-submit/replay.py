# SPDX-License-Identifier: GPL-3.0-only
"""Replay recorded waits. Unrecorded input/force flags make eligibility approximate."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "performance-dashboard"))
from latency import key, pending_flip, rows

source = Path(sys.argv[1]) / "src/backend/kms/surface/timings.rs"
deps = Path(os.getenv("CARGO_TARGET_DIR", root / "target")) / "release/deps"
template = (root / "verification/cursor-merge/replay.rs").read_text()
rust = source.read_text() + template[template.index("impl Timings {"):] + """
fn main() {
    use std::io::BufRead;
    let ns = Duration::from_nanos;
    let period = ns(std::env::args().nth(1).unwrap().parse().unwrap());
""" + template[template.index("    let mut t = Timings {"):template.index("    let (mut matched")] + """
    for line in std::io::stdin().lock().lines() {
        let v: Vec<_> = line.unwrap().split_whitespace().map(|n| n.parse::<u64>().unwrap()).collect();
        let now = ns(v[0]);
        let target = ns(v[1]);
        let wait = ns(v[2]) - now;
        let new = t.post_flip_wait(now, target, wait);
        assert!(new >= wait);
        if new > wait {
            assert!(new <= period/2);
            assert!(now + new + Duration::from_millis(6) <= target);
        }
        println!("{}", (new-wait).as_nanos());
        t.presented_from_trace(ns(v[3]), ns(v[4]), ns(v[5]), target, ns(v[3].saturating_sub(v[2])));
    }
}
"""


def replay(binary, directory):
    frames = list(rows(directory / "trace.txt"))
    probes = {key(p):p for file in directory.glob("*.csv") for p in list(rows(file))[1:]}
    period, = {p["refresh_ns"] for p in probes.values()}
    assert probes.keys() <= {key(r) for r in frames}
    columns = "scheduled_ns target_ns planned_ns renderer_ns submitted_ns presented_ns".split()
    data = []
    for frame in frames:
        assert frame["hw_clock"] and not frame["dropped"] and not frame["source_trace"]
        data.append(" ".join(str(frame[k]) for k in columns))
    output = subprocess.check_output([binary, str(period)], input="\n".join(data), text=True)
    shifts = list(map(int, output.split()))
    assert len(shifts) == len(frames)
    attempted = joined = tight = pending = already_late = 0
    for i in range(1,len(frames)-1):
        prev, r, nxt = frames[i-1:i+2]
        p = probes.get(key(nxt))
        blocked = p and pending_flip(p, nxt, r)
        missed = r["presented_ns"] - r["target_ns"] > period//2
        if blocked:
            pending += 1
            already_late += missed
        if not shifts[i] or abs(prev["callback_ns"]-r["scheduled_ns"]) > 750_000:
            continue
        if not prev["primary_changed"] or any(prev[k] for k in
                ("animations","overlays","fullscreen","primary_direct","capture_count")):
            continue
        if any(r[k] for k in ("cursor_predicted","cursor_pass_ns","cursor_changed","animations")):
            continue
        attempted += 1
        at = r["planned_ns"] + shifts[i]
        cost = r["submitted_ns"] - r["planned_ns"]
        if blocked and not missed and p["commit_ns"] + 500_000 <= at:
            joined += 1
            cost = max(cost, nxt["submitted_ns"] - nxt["planned_ns"])
        tight += at + cost + 2_000_000 > r["target_ns"]
    print(directory, "samples",len(probes),"pending",pending,"preceded by late",already_late,
          "possible extensions",attempted,"possible joins",joined,"under 2ms reserve",tight)


with tempfile.TemporaryDirectory() as work:
    binary = Path(work) / "policy"
    cmd = ["rustc","--edition=2024","-Adead_code","-Ctarget-cpu=native","-Ldependency="+str(deps)]
    for crate in ("smithay", "tracing"):
        lib = max(deps.glob(f"lib{crate}-*.rlib"), key=lambda p:p.stat().st_mtime_ns)
        cmd.extend(["--extern", f"{crate}={lib}"])
    subprocess.run([*cmd, "-", "-o", binary],input=rust,text=True,check=True)
    for path in sys.argv[2:]:
        replay(binary, Path(path))
