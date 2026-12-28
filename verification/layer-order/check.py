"""Exercise the actual index comparison from the patched Smithay source."""

from pathlib import Path
import subprocess
import sys
import tempfile

source = Path(sys.argv[1]).parent / "smithay/src/backend/renderer/damage/mod.rs"
code = source.read_text()
start = code.index("let mut comparison_index = render_element_z_index;")
guard = code[start:code.index("!s.instance_matches(", start)]
harness = """
use std::collections::HashMap;
struct Old { last_z_index: usize }
struct State { last_instances: Vec<Old> }
struct Scene { elements: HashMap<usize, State> }
struct Tracker { last_state: Scene }
struct Element(usize);
impl Element { fn id(&self) -> &usize { &self.0 } }
impl Tracker {
    fn check(&self, elements: &[Element]) {
        let mut relative_order = None;
        let mut retained = Vec::new();
        for (render_element_z_index, e) in elements.iter().enumerate() {
            let Some(s) = self.last_state.elements.get(e.id()) else {continue};
            GUARD
            if comparison_index == e.0 { retained.push(e.0); }
            if relative_order == Some(false) {assert_eq!(comparison_index, render_element_z_index);}
        }
        // No two retained layers may have crossed.
        assert!(retained.windows(2).all(|p| p[0] < p[1]));
        let old: Vec<_> = elements.iter().map(|e| e.0).filter(|&i| i < 5).collect();
        if old.windows(2).all(|p| p[0] < p[1]) {assert_eq!(old, retained);}
    }
}
fn main() {
    let elements = (0..5).map(|i| (i,State{last_instances: vec![Old{last_z_index:i}]})).collect();
    let tracker = Tracker{last_state: Scene{elements}};
    for mut n in 0..7usize.pow(6) {
        let scene: Vec<_> = (0..6).map(|_| {let id=n%7; n/=7; Element(id)}).collect();
        tracker.check(&scene);
    }
    println!("117649 layer sequences passed");
}
"""
with tempfile.TemporaryDirectory() as tmp:
    binary = Path(tmp) / "check"
    subprocess.run(["rustc", "--edition=2021", "-", "-o", binary],
                   input=harness.replace("GUARD", guard), text=True, check=True)
    subprocess.run([binary], check=True)
