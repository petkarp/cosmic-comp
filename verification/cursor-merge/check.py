"""Run the patched queue methods with calloop and simulated cursor-only frames."""
from pathlib import Path
import subprocess
import sys

source = Path(sys.argv[1]) / 'src/backend/kms/surface'
out = source.parents[3] / 'cursor-check'
out.mkdir(exist_ok=True)
surface = (source / 'mod.rs').read_text()
timings = (source / 'timings.rs').read_text()


def section(start, end):
    i = surface.index(start)
    return surface[i:surface.index(end, i)]


state = section('#[derive(Debug, Default)]\npub enum QueueState', 'impl QueueState')
queue = section('    fn on_estimated_vblank', '    #[profiling::function]\n    fn redraw(')
queue += section('    fn queue_estimated_vblank', '    fn update_mirroring')
queue = queue.replace('super::take_input', 'take_input')
timer = section('                    let first_pass = Duration::from', '                // Most frames')
harness = Path('verification/scheduler.rs').read_text()
harness = harness.replace('// QUEUE METHODS', queue.replace('take_input(&self.output)',
    'if self.predict_cursor { (Duration::ZERO, now) } else { take_input(&self.output) }'))
harness = harness.replace('    renders: usize,', '    renders: usize,\n    predict_cursor: bool, previous_cursor_move: bool,')
harness = harness.replace('        renders: 0,', '        renders: 0,\n        predict_cursor: false, previous_cursor_move: false,')
harness = harness.replace('        #[cfg(candidate)] _: Duration,', '''
        scheduled: Duration,
        allow_retry: bool,''').replace(') -> Result<(), ()>', ') -> anyhow::Result<()>')
harness = harness.replace('        // First render', '''
        if self.trace.is_some() {
            self.renders += 1;
            let started = Duration::from(self.clock.now());
            let estimated_presentation = target;
            if allow_retry {
                let at = started + Duration::from_millis(3);
''' + timer + '''
            self.state = QueueState::WaitingForVBlank { redraw_needed: false };
            return Ok(());
        }
        // First render''')
harness = harness.replace('    // Anchor the VRR test', '''
    h.trace = Some(TestTrace::default());
    for cancel in [false, true] {
        h.renders = 0;
        h.queue_redraw(false);
        ev.dispatch(ms(100), &mut h).unwrap();
        assert_eq!(h.renders, 1);
        assert!(matches!(h.state, QueueState::Queued(_)));
        for _ in 0..100 { h.queue_redraw(false); }
        if cancel { h.queue_redraw(true); }
        ev.dispatch(ms(100), &mut h).unwrap();
        ev.dispatch(ms(10), &mut h).unwrap();
        assert_eq!(h.renders, 2);
        assert!(matches!(h.state, QueueState::WaitingForVBlank { redraw_needed: false }));
        h.state = QueueState::Idle;
    }
    println!("single retry and forced replacement passed");
    h.renders = 0;
    h.predict_cursor = true;
    h.previous_cursor_move = true;
    let end = seed_history(&mut h, period);
    h.timings.previous_frames.back_mut().unwrap().render_start =
        (end - Duration::from_micros(2500)).into();
    h.queue_redraw(false);
    ev.dispatch(ms(100), &mut h).unwrap();
    assert_eq!(h.renders, 1);
    assert!(!h.previous_cursor_move);
    assert!(h.trace.as_ref().unwrap().frame.cursor_predicted);
    assert!(matches!(h.state, QueueState::WaitingForVBlank { .. }));
    println!("single pass for consecutive pointer motion passed");
    h.renders = 0;
    h.state = QueueState::Idle;
    h.predict_cursor = false;
    h.trace = None;
    // Anchor the VRR test''')
if "fn post_flip_wait" in timings:
    harness = harness.replace('    h.predict_cursor = true;', """
    for force in [false, true] {
        h.state = QueueState::Idle;
        h.renders = 0;
        seed_history(&mut h, period);
        h.schedule_redraw(false, true);
        for _ in 0..100 { h.queue_redraw(false); }
        if force { h.queue_redraw(true); }
        ev.dispatch(ms(100), &mut h).unwrap();
        ev.dispatch(ms(10), &mut h).unwrap();
        assert_eq!(h.renders, 1);
        assert!(matches!(h.state, QueueState::WaitingForVBlank { redraw_needed: false }));
        assert_eq!(h.trace.as_ref().unwrap().frame.post_flip_ns > 0, !force);
    }
    println!("post-flip joins and forced replacement passed");
    h.state = QueueState::Idle;
    h.renders = 0;
    h.predict_cursor = true;""")
code = timings + state + harness + '''
#[derive(Default)] struct TestTrace { work: TestWork, frame: TestSample }
#[derive(Default)] struct TestSample { post_flip_ns: u64, cursor_pass_ns: u64, cursor_predicted: bool }
mod latency { pub fn ns(t: std::time::Duration) -> u64 { t.as_nanos() as u64 } }
'''
deps = Path('target/release/deps')
for name, text in [('queue', code), ('replay', Path('verification/cursor-merge/replay.rs').read_text()
                                    .replace('include!(env!("TIMINGS_RS"));', timings))]:
    path = out / (name + '.rs')
    path.write_text(text)
    cmd = ['rustc', '--edition=2024', '--cfg', 'candidate', '-Adead_code', '-Ctarget-cpu=native',
           '-Ldependency=' + str(deps), str(path), '-o', str(out / name)]
    for crate in ['smithay', 'tracing', 'anyhow']:
        lib = max(deps.glob(f'lib{crate}-*.rlib'), key=lambda p: p.stat().st_mtime_ns)
        cmd.extend(['--extern', f'{crate}={lib}'])
    subprocess.run(cmd, check=True)
subprocess.run([out / 'queue'], check=True)
print('Replay executable:', out / 'replay')

smithay = Path(sys.argv[1]).parent / 'smithay/src/backend/drm/compositor/mod.rs'
text = smithay.read_text()
start = text.index('    pub fn is_cursor_move(')
end = text.index('    pub fn discard_cursor_move(', start)
guard = text[start:text.index('\n    }', end) + 6]
planes = Path('verification/cursor-merge/planes.rs').read_text()
assert '// GUARD' in planes
(out / 'planes.rs').write_text(planes.replace('// GUARD', guard))
subprocess.run(['rustc', '--edition=2024', str(out / 'planes.rs'), '-o', str(out / 'planes')], check=True)
subprocess.run([out / 'planes'], check=True)
