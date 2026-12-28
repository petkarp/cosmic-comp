"""Replay v49 DP-5 timing records through the isolated forecast function."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile

source = (Path(sys.argv[1]) / "src/backend/kms/surface/timings.rs").read_text()
code = source[source.index("// Forecast only"):source.index("// End forecast")]
base = next(line for line in source.splitlines() if line.startswith("const BASE_SAFETY_MARGIN"))
main = """
fn main() {
    let mut forecast = Forecast::default();
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let data: Vec<_> = line.split_whitespace().map(|n| n.parse::<u64>().unwrap()).collect();
        let ns = Duration::from_nanos;
        let period = ns(data[0]);
        let wait = ns(data[3]);
        let limited = forecast.limit(period, ns(data[1]), ns(data[2]), wait);
        assert!(limited <= wait && wait - limited <= period / 10);
        println!("{}", (wait - limited).as_nanos());
        if data[4] != 2 {
            forecast.pending = Some(data[4] == 1);
            forecast.observe(period, ns(data[5]), ns(data[6]), data[7] == 1);
        }
    }
}
"""

def rows(path):
    with open(path) as stream:
        return [{k:int(v) for k,v in row.items() if k not in ("output", "client_commits")}
                for row in csv.DictReader(stream)]

def replay(binary, probe, trace):
    probes = rows(probe)[1:]
    period, = set(p["refresh_ns"] for p in probes)
    frames = rows(trace)
    commits = {p["sequence"]:p["commit_ns"] for p in probes}
    frames = [r for r in frames if probes[0]["sequence"] <= r["sequence"] <= probes[-1]["sequence"]]
    assert set(commits) <= {r["sequence"] for r in frames}
    lines = []
    for r in frames:
        assert r["hw_clock"] and not r["dropped"] and not r["source_trace"]
        now, target = r["scheduled_ns"], r["target_ns"]
        wait = max(0, r["planned_ns"]-now)
        if r.get("cursor_pass_ns") or r.get("cursor_predicted"):
            wait = 0  # final timer chosen by the cursor policy
        heavy = int(bool(r["blur_count"] or r["animations"] or r["damage_pixels"] >= 3840*2160//4))
        if r["fullscreen"] or r["primary_direct"]:
            heavy = 2
        late = int(r["presented_ns"]-target > period//2)
        cost = r["submitted_ns"]-r["renderer_ns"]
        lines.append(f"{period} {now} {target} {wait} {heavy} {r['presented_ns']} {cost} {late}")
    out = subprocess.check_output([binary], input="\n".join(lines), text=True)
    shifts = list(map(int,out.split()))
    risks = []
    for r,shift in zip(frames,shifts,strict=True):
        if not shift:
            continue
        seq = r["sequence"]
        if r["start_ns"]-shift < commits.get(seq,0) <= r["start_ns"]:
            risks.append(seq)
        if r["presented_ns"]-r["target_ns"] > period//2:
            print("late sequence",seq,"advance us",shift//1000,"estimated submission slack us",
                  (r["target_ns"]-r["submitted_ns"]+shift)//1000)
    print(probe,"frames",len(frames),"earlier",sum(s>0 for s in shifts),
          "max advance us",max(shifts)//1000,"probe commits crossed",risks)

with tempfile.TemporaryDirectory() as tmp:
    binary = Path(tmp)/"policy"
    subprocess.run(["rustc","--edition=2024","-","-o",binary],check=True,text=True,
                   input="use std::time::Duration;\n"+base+"\n"+code+main)
    for probe, trace in zip(sys.argv[2::2],sys.argv[3::2],strict=True):
        replay(binary,probe,trace)
