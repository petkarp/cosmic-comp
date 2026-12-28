"""Compile the checkout's queue methods in isolation with real calloop timers."""
from pathlib import Path
import subprocess

out = Path("target/formal")
out.mkdir(parents=True, exist_ok=True)
src = Path("src/backend/kms/surface")
baseline = "51c6e52b16ae23f7e9cf65e19bb2fbdc0d59f158"


def source(path, candidate):
    if candidate:
        return path.read_text()
    return subprocess.check_output(["git", "show", f"{baseline}:{path}"], text=True)


def section(surface, start, end):
    i = surface.index(start)
    return surface[i:surface.index(end, i)]


for candidate in (False, True):
    surface = source(src / "mod.rs", candidate)
    timings = source(src / "timings.rs", candidate)
    state = section(surface, "#[derive(Debug, Default)]\npub enum QueueState", "impl QueueState")
    methods = section(surface, "    fn on_estimated_vblank",
                      "    #[profiling::function]\n    fn redraw(")
    methods += section(surface, "    fn queue_estimated_vblank", "    fn update_mirroring")
    methods = methods.replace("super::take_input", "take_input")
    code = timings + state + Path("verification/scheduler.rs").read_text().replace(
        "// QUEUE METHODS", methods)
    code += "\nstruct TestTrace { work: TestWork }\n"
    name = "candidate" if candidate else "baseline"
    path = out / (name + ".rs")
    path.write_text(code)
    cmd = ["rustc", "--edition=2024", "-Adead_code", "-Ctarget-cpu=native",
           "-Ldependency=target/release/deps", str(path), "-o", str(out / name)]
    if candidate:
        cmd.extend(["--cfg", "candidate"])
    for crate in ["smithay", "tracing"]:
        libs = Path("target/release/deps").glob(f"lib{crate}-*.rlib")
        lib = max(libs, key=lambda lib: lib.stat().st_mtime_ns)
        cmd.extend(["--extern", f"{crate}={lib}"])
    subprocess.run(cmd, check=True)
    subprocess.run([out / name], check=True)
