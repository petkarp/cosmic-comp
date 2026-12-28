# SPDX-License-Identifier: GPL-3.0-only
"""Run the two candidates beneath identical GL kiosk hosts, without touching the live display."""
import argparse
import contextlib
import csv
import os
from pathlib import Path
import signal
import select
import subprocess as sp
import sys
import tempfile
import threading
import time

here = Path(__file__).resolve().parent
root = here.parents[1]
sys.path.insert(0, str(root / 'performance-dashboard'))
from metrics import utilization
from benchmark import snapshot
from power import READER


def weston(env, backend):
    lib = args.prefix / 'lib/x86_64-linux-gnu'
    modules = {name:lib/'libweston-13'/name for name in
               ['gl-renderer.so','headless-backend.so','wayland-backend.so']}
    modules['kiosk-shell.so'] = lib/'weston/kiosk-shell.so'
    env.update(LD_LIBRARY_PATH=f'{lib}:{lib}/weston',
               WESTON_MODULE_MAP=';'.join(f'{k}={v}' for k,v in modules.items())+';')
    return [args.prefix/'bin/weston','--no-config',f'--backend={backend}',
            '--renderer=gl','--shell=kiosk','--idle-time=0',
            '--width=3840','--height=2160', '--socket='+backend] + (
                ['--fullscreen'] if backend=='wayland' else [])


@contextlib.contextmanager
def process(cmd, env, **kw):
    p = sp.Popen(cmd,env=env,start_new_session=True,**kw)
    try:
        yield p
    finally:
        if p.poll() is None:
            os.killpg(p.pid,signal.SIGTERM)
            try:
                p.wait(timeout=3)
            except sp.TimeoutExpired:
                os.killpg(p.pid,signal.SIGKILL)
                p.wait()


def ready(p, path):
    for _ in range(150):
        if p.poll() is not None:
            raise RuntimeError(f'compositor exited {p.returncode}')
        sockets = [s for s in path.parent.glob(path.name) if s.is_socket()]
        if sockets:
            time.sleep(.3)
            return sockets[0].name
        time.sleep(.04)
    raise RuntimeError('missing compositor socket')


def run(name):
    out = args.output/name
    out.mkdir()
    with tempfile.TemporaryDirectory() as work, contextlib.ExitStack() as stack:
        tmp = Path(work)
        env = {k:v for k,v in os.environ.items() if not k.startswith(
            ('WAYLAND_', 'COSMIC_', 'DISPLAY','NOTIFY_SOCKET','DBUS_SESSION_BUS_ADDRESS','XDG_'))}
        for key in ['RUNTIME_DIR','CONFIG_HOME','DATA_HOME','CACHE_HOME','STATE_HOME']:
            path = tmp/key
            path.mkdir(mode=0o700)
            env['XDG_'+key] = str(path)
        runtime = Path(env['XDG_RUNTIME_DIR'])
        parent = dict(env,WAYLAND_DEBUG='server')
        host = stack.enter_context(process(weston(parent,'headless'),parent,stderr=sp.PIPE))
        def collect():
            with (out/'host.log').open('wb') as stream:
                for line in host.stderr:
                    stream.write(str(time.monotonic_ns()).encode()+b' '+line)
        thread = threading.Thread(target=collect,daemon=True)
        thread.start()
        child = dict(env,WAYLAND_DISPLAY=ready(host,runtime/'headless'))
        if name.startswith('weston'):
            cmd = weston(child,'wayland')
            socket = 'wayland'
        else:
            child.update(COSMIC_BACKEND='winit',COSMIC_HALF_RES_BLUR='1',RUST_LOG='error')
            cmd = ['dbus-run-session','--',args.cosmic,'--no-xwayland']
            socket = 'wayland-*'
        log = stack.enter_context((out/'child.log').open('wb'))
        comp = stack.enter_context(process(cmd,child,stderr=log,stdout=log))
        env['WAYLAND_DISPLAY'] = ready(comp,runtime/socket)
        pid = comp.pid
        if name.startswith('cosmic'):
            children = Path(f"/proc/{pid}/task/{pid}/children").read_text().split()
            pid, = [int(c) for c in children if Path(f"/proc/{c}/exe").resolve()==args.cosmic.resolve()]
        proc = Path('/proc')/str(pid)
        print(name, (proc/'exe').resolve(),flush=True)
        data = stack.enter_context((out/'frames.csv').open('w'))
        probe = stack.enter_context(process([sys.executable,here/'probe.py',str(args.frames)],
                                            env,stdout=data,stderr=sp.PIPE,text=True))
        stats = csv.writer(stack.enter_context((out/'stats.csv').open('w')))
        stats.writerow(['phase','start','end','cpu','xe'])
        files = None
        for line in probe.stderr:
            if line.endswith(' begin\n'):
                if files is None:
                    files = {}
                    for fd in (proc/'fd').iterdir():
                        try:
                            info = proc/'fdinfo'/fd.name
                            fields = dict(l.split(':',1) for l in info.read_text().splitlines() if ':' in l)
                            if fields.get('drm-driver','').strip() == 'xe':
                                files[fields.get('drm-pdev'),fields['drm-client-id']] = info
                        except (OSError, KeyError):
                            pass
                    if not files:
                        raise RuntimeError('no Xe compositor client')
                t,c,g = snapshot(proc,files)
            elif line.endswith(' end\n'):
                end,used,now = snapshot(proc,files)
                stats.writerow([line.split()[0],t,end,100*(used-c)/(end-t),utilization(g,now,'rcs')])
            else:
                print(line,end='')
        if probe.wait(timeout=3):
            raise RuntimeError('probe failed')
    thread.join(2)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('output',type=Path)
    parser.add_argument('--prefix',type=Path,default=root/'target/round4/tools/usr')
    parser.add_argument('--cosmic',type=Path,default=root/'target/animations/v53')
    parser.add_argument('--frames',type=int,default=90)
    parser.add_argument('--power',action='store_true')
    parser.add_argument('--order',nargs='+',default=['weston','cosmic','cosmic','weston'],choices=['cosmic','weston'])
    args = parser.parse_args()
    args.output.mkdir(mode=0o700)
    if args.frames < 10 or args.frames % 2:
        parser.error('use an even count of at least ten frames')
    with contextlib.ExitStack() as stack:
        if args.power:
            meter = stack.enter_context(sp.Popen(['pkexec','--disable-internal-agent','/usr/bin/python3',
                '-I','-S','-u','-c',READER,'--energy'],stdin=sp.PIPE,stdout=sp.PIPE,text=True))
            stack.callback(meter.stdin.close)
            if not select.select([meter.stdout],[],[],60)[0] or not meter.stdout.readline():
                raise RuntimeError('wattmeter unavailable')
            output = stack.enter_context((args.output/'power.txt').open('w'))
            def record():
                for line in meter.stdout:
                    output.write(line)
                    output.flush()
            reader = threading.Thread(target=record,daemon=True)
            reader.start()
            stack.callback(reader.join,3)
            stack.callback(meter.stdin.close)
        for i,comp in enumerate(args.order):
            run(comp+str(i))
