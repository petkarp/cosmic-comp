#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
from collections import deque
from pathlib import Path
import subprocess
import threading
import time
import gi
gi.require_version('Gtk', '4.0')
from gi.repository import Gio, GLib, Gtk, Gdk, Pango
from metrics import Sensors, camera
from power import READER
from energy import battery, Recording

ROOT = Path(__file__).resolve().parent
APP_ID = 'io.github.petkarp.CosmicPerformance'
TEAL = '#60e0cd'
BLUE = '#89baff'
GOLD = '#ffc17a'
LILAC = '#c2a8ff'
CSS = '''
window.monitor { background: #10151c; color: #eff5fd; }
.monitor headerbar { background: #151c26; color: #e6edf7; box-shadow: none; }
.monitor label { font-family: "Noto Sans", sans-serif; font-feature-settings: "tnum"; }
.monitor .tile { background: #1c2531; border-radius: 13px; padding: 13px 15px; }
.monitor .title-text { font-size: 15px; font-weight: 700; }
.monitor .value { font-size: 25px; font-weight: 700; }
.monitor .detail { color: #b2c1d3; font-size: 12px; }
.monitor .head { color: #c9d8e9; font-size: 13px; font-weight: 600; }
.monitor .accent { color: #60e0cd; font-weight: 700; }
.monitor .warn { color: #ffc17a; }
.monitor .row-group { background: #18212b; border-radius: 12px; padding: 8px 15px; }
.monitor .action { background: #2b3c4b; color: #c7f7ef; border-radius: 9px; border: 0; padding: 7px 12px; }
.monitor switch:checked { background: #258678; }
'''


def label(text, style='detail'):
    obj = Gtk.Label(label=text, xalign=0)
    obj.add_css_class(style)
    return obj


def box(vertical=False, spacing=8, style=None):
    obj = Gtk.Box(orientation=Gtk.Orientation.VERTICAL if vertical else Gtk.Orientation.HORIZONTAL,
                  spacing=spacing)
    if style:
        obj.add_css_class(style)
    return obj


def row(left, right):
    obj = box()
    left.set_hexpand(True)
    obj.append(left)
    obj.append(right)
    return obj


def fmt(value, suffix='', digits=0):
    return '—' if value is None else f'{value:.{digits}f}{suffix}'


class Tile:
    def __init__(self, title, color, ceiling):
        self.widget = box(True, 3, 'tile')
        self.name = label(title, 'head')
        self.value = label('—', 'value')
        self.detail = label('Sampling…')
        self.graph = Gtk.DrawingArea(content_height=32, hexpand=True)
        self.graph.set_draw_func(self.draw)
        self.rgb = tuple(int(color[i:i+2],16)/255 for i in (1,3,5))
        self.ceiling = ceiling
        self.series = deque(maxlen=60)
        for child in (self.name, self.value, self.graph, self.detail):
            self.widget.append(child)

    def set(self, value, text, detail, warning=False):
        self.series.append(value)
        self.value.set_text(text)
        self.detail.set_text(detail)
        (self.value.add_css_class if warning else self.value.remove_css_class)('warn')
        self.graph.queue_draw()

    def draw(self, area, cr, width, height):
        cr.set_source_rgba(*self.rgb, .18)
        for y in (height*.5, height-1):
            cr.move_to(0,y)
            cr.line_to(width,y)
        cr.set_line_width(1)
        cr.stroke()
        cr.set_source_rgb(*self.rgb)
        cr.set_line_width(2)
        cr.set_line_join(1)
        end = None
        for i, v in enumerate(self.series):
            if v is None:
                end = None
                continue
            x = (60-len(self.series)+i) * (width-5)/59 + 2
            y = height-3 - max(0,min(1,v/self.ceiling))*(height-6)
            (cr.line_to if end else cr.move_to)(x,y)
            end = (x,y)
        cr.stroke()
        if end:
            cr.arc(*end, 2.4, 0, 6.284)
            cr.fill()


class Dashboard(Gtk.Application):
    def __init__(self):
        super().__init__(application_id=APP_ID)
        self.children = {}
        self.readings = {}
        self.displays = {}
        self.closing = False
        self.power_state = 'Off'
        self.sensors = Sensors()
        self.pending = False
        self.next_camera = 0
        self.recording = None
        self.on_battery = battery()['status'] == 'Discharging'
        self.ac_probe = True
        self.probe_timer = None
        self.probe_samples = {}

    def do_activate(self):
        if self.get_active_window():
            self.get_active_window().present()
            return
        css = Gtk.CssProvider()
        css.load_from_data(CSS.encode())
        Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), css, 600)
        self.win = Gtk.ApplicationWindow(application=self, title='COSMIC Performance',
                                         default_width=548, resizable=True)
        self.win.add_css_class('monitor')
        header = Gtk.HeaderBar()
        header.set_title_widget(label('COSMIC Performance','title-text'))
        self.win.set_titlebar(header)
        outer = box(True, 12)
        for side in ('top','bottom','start','end'):
            getattr(outer,'set_margin_'+side)(16)
        self.win.set_child(outer)
        self.switch = Gtk.Switch(active=not self.on_battery, valign=Gtk.Align.CENTER)
        self.switch.set_tooltip_text('A one-pixel surface on each output requests continuous frames. Switch off to measure idle power.')
        self.switch.connect('notify::active', self.toggle)
        self.burst = Gtk.Button(label='Check FPS for 15 s')
        self.burst.add_css_class('action')
        self.burst.connect('clicked', self.check_fps)
        controls = row(label('Display probe','head'),self.burst)
        controls.append(self.switch)
        outer.append(controls)
        self.outputs = box(False, 10)
        self.outputs.set_homogeneous(True)
        outer.append(self.outputs)
        self.waiting = label('Waiting for Wayland presentation feedback…')
        self.outputs.append(self.waiting)
        self.cpu = Tile('CPU load',BLUE,100)
        self.temp = Tile('Package temperature',GOLD,100)
        self.power = Tile('CPU package power',TEAL,40)
        self.gpu = Tile('GPU render engine',LILAC,100)
        for a,b in [(self.cpu,self.temp),(self.power,self.gpu)]:
            pair = box(False,10)
            pair.set_homogeneous(True)
            pair.append(a.widget)
            pair.append(b.widget)
            outer.append(pair)
        stats = box(True,7,'row-group')
        self.fields = {}
        for title in ['Camera input','Video engine','Fan speed','CPU throttle events','Platform power','Battery']:
            self.fields[title] = label('—','head')
            stats.append(row(label(title),self.fields[title]))
        self.fields['Camera input'].set_tooltip_text('Active PipeWire camera format. Actual transmitted resolution can differ.')
        self.fields['Video engine'].set_tooltip_text('Intel Xe codec activity across your apps. Includes both encode and decode.')
        self.fields['CPU throttle events'].set_tooltip_text('Largest increase in package event count across CPUs since the previous sample. Counts can overlap.')
        self.fields['Platform power'].set_tooltip_text('Intel PSys estimate where available. Overlaps package power. Not a wall meter.')
        outer.append(stats)
        self.button = Gtk.Button(label='Enable watts')
        self.button.add_css_class('action')
        self.button.connect('clicked',self.power_click)
        self.button.set_tooltip_text('Authorize read-only Intel energy counters for this session. No power settings are changed.')
        outer.append(row(label('60 s history  ·  1 s updates'), self.button))
        self.record_button = Gtk.Button(label='Record CSV')
        self.record_button.add_css_class('action')
        self.record_button.connect('clicked', self.record_click)
        self.summary = label('Battery logging needs no authorization')
        self.summary.set_ellipsize(Pango.EllipsizeMode.END)
        outer.append(row(self.summary, self.record_button))
        self.win.present()
        self.toggle(self.switch,None)
        self.tick()
        GLib.timeout_add(1000,self.tick)

    def record_click(self, button):
        try:
            if self.recording:
                session, self.recording = self.recording, None
                session.close()
                self.summary.set_text('Saved  ·  ' + Path(session.file.name).name)
            else:
                self.recording = Recording()
                self.summary.set_tooltip_text(self.recording.file.name)
                self.summary.set_text('Recording…')
        except OSError as error:
            self.summary.set_text(f'CSV error  ·  {error.strerror}')
        button.set_label('Stop recording' if self.recording else 'Record CSV')

    def check_fps(self, button):
        if self.switch.get_active():
            return
        self.probe_samples.clear()
        self.probe_timer = GLib.timeout_add_seconds(15, self.finish_check)
        self.switch.set_active(True)

    def finish_check(self):
        self.probe_timer = None
        self.switch.set_active(False)
        results = [f'{name}  {sum(values)/len(values):.1f} fps'
                   for name, values in self.probe_samples.items()]
        self.waiting.set_text('Probe off  ·  Last check  ·  ' +
                              ('  /  '.join(results) or 'No samples'))
        return GLib.SOURCE_REMOVE

    def cancel_check(self):
        if self.probe_timer is not None:
            GLib.source_remove(self.probe_timer)
            self.probe_timer = None

    def toggle(self, switch, _):
        self.burst.set_visible(not switch.get_active())
        if switch.get_active():
            self.waiting.set_text('Waiting for presentation feedback…')
            self.spawn('fps',[str(ROOT/'probe')])
        else:
            self.cancel_check()
            self.stop('fps')
            self.clear_outputs()
            self.waiting.set_text('Probe off  ·  no refresh requests')

    def clear_outputs(self):
        for tile in self.displays.values():
            self.outputs.remove(tile.widget)
        self.displays.clear()
        self.waiting.set_visible(True)

    def power_click(self, button):
        if 'watts' in self.children:
            self.stop('watts')
            self.power_state = 'Off'
            button.set_label('Enable watts')
            self.power.series.clear()
        else:
            self.power_state = 'Waiting for authorization'
            button.set_label('Cancel')
            self.spawn('watts',['pkexec','--disable-internal-agent','/usr/bin/python3',
                                '-I','-S','-u','-c',READER])

    def spawn(self, key, command):
        try:
            child = subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
        except OSError:
            self.ended(key,None)
            return
        self.children[key] = child

        def listen():
            with child.stdout:
                for line in child.stdout:
                    GLib.idle_add(self.receive,key,child,line)
            child.wait()
            GLib.idle_add(self.ended,key,child)
        threading.Thread(target=listen,daemon=True).start()

    def receive(self,key,child,line):
        if self.children.get(key) is not child or self.closing:
            return
        fields = line.split()
        if key == 'watts':
            self.readings['watts'] = (time.monotonic(),[None if v=='-' else float(v) for v in fields])
            self.power_state = 'Intel RAPL'
            self.button.set_label('Disable watts')
        else:
            name, fps, late, worst, hz = fields
            if self.probe_timer is not None:
                self.probe_samples.setdefault(name, []).append(float(fps))
            self.readings[name] = time.monotonic(),(float(fps),int(late),float(worst),float(hz))
            if name not in self.displays:
                self.waiting.set_visible(False)
                tile = Tile(name, TEAL, float(hz) or 60)
                self.displays[name] = tile
                self.outputs.append(tile.widget)

    def ended(self,key,child):
        if self.closing or self.children.get(key) is not child:
            return
        self.children.pop(key,None)
        if key=='watts':
            self.power_state='Authorization unavailable'
            self.readings.pop('watts',None)
            self.button.set_label('Retry watts')
        else:
            self.clear_outputs()
            if child and child.returncode==0 and self.switch.get_active():
                self.toggle(self.switch,None)
            else:
                self.switch.set_active(False)
                self.waiting.set_text('Probe unavailable  ·  Wayland required')

    def stop(self,key):
        child = self.children.pop(key,None)
        self.readings.pop(key,None)
        if child:
            child.stdin.close()
            if child.poll() is None:
                try:
                    child.terminate()
                except (ProcessLookupError, PermissionError):
                    pass

    def tick(self):
        if self.closing:
            return False
        if not self.pending:
            self.pending = True
            def collect():
                try:
                    bat = battery()
                    stamp = time.clock_gettime(time.CLOCK_BOOTTIME)
                    mobile = bat['status'] == 'Discharging'
                    result = self.sensors.sample(mobile)
                    cam = None
                    if time.monotonic() >= self.next_camera:
                        cam = camera()
                        self.next_camera = time.monotonic() + (15 if mobile else 5)
                    GLib.idle_add(self.update_ui,result,cam,bat,stamp)
                finally:
                    self.pending = False
            threading.Thread(target=collect,daemon=True).start()
        return True

    def update_ui(self,m,cam,bat,stamp_boot):
        if self.closing:
            return
        now = time.monotonic()
        mobile = bat['status'] == 'Discharging'
        if bat['status'] in ('Discharging','Charging','Full','Not charging') and mobile != self.on_battery:
            if self.probe_timer is not None:
                self.switch.set_active(False)
            if mobile:
                self.ac_probe = self.switch.get_active()
            self.on_battery = mobile
            self.switch.set_active(False if mobile else self.ac_probe)
        draw = fmt(bat['battery_W'],' W',2) if mobile else bat['status']
        self.fields['Battery'].set_text(draw + '  ·  ' + fmt(bat['remaining_Wh'],' Wh left',2))
        for name,tile in self.displays.items():
            stamp,(fps,late,worst,hz) = self.readings[name]
            if now-stamp>2.5:
                tile.set(None,'—','Waiting for display')
            else:
                tile.name.set_text(name+'  ·  '+fmt(hz,' Hz'))
                tile.set(fps,fmt(fps,' fps',1),f'{late} late  ·  {worst:.1f} ms worst', late>0)
        self.cpu.set(m['cpu'],fmt(m['cpu'],'%',1),'Fastest core  '+fmt(m['clock'],' MHz'))
        self.temp.set(m['temp'],fmt(m['temp'],'°C'),'60 s peak  '+fmt(max(
            (v for v in [*list(self.temp.series)[-59:],m['temp']] if v is not None),default=None),'°C'),
            (m['temp'] or 0)>=90)
        stamp,(watts,psys) = self.readings.get('watts',(0,(None,None)))
        if now-stamp>3:
            watts=psys=None
        self.power.set(watts,fmt(watts,' W',1),self.power_state)
        self.gpu.set(m['gpu'],fmt(m['gpu'],'%',1),fmt(m['gpu_clock'],' MHz')+
                     ('  ·  throttled' if m['gpu_throttle'] else '  ·  Intel Xe'),bool(m['gpu_throttle']))
        if cam is not None:
            self.fields['Camera input'].set_text(cam)
        self.fields['Platform power'].set_text(fmt(psys,' W',1))
        if self.recording:
            session = self.recording
            try:
                session.append(stamp_boot, bat, package_W=watts, platform_W=psys,
                               cpu_pct=m['cpu'], gpu_pct=m['gpu'], video_pct=m['video'],
                               temp_C=m['temp'], fan_rpm=m['fan'], throttle_events=m['throttle'],
                               probe=self.switch.get_active())
                if session.seconds:
                    self.summary.set_text(f'Battery  ·  {session.joules:.0f} J  ·  '
                        f'{session.joules/3600:.3f} Wh  ·  {session.joules/session.seconds:.2f} W avg')
                else:
                    self.summary.set_text('Recording  ·  waiting for discharge samples')
            except OSError as error:
                self.record_click(self.record_button)
                self.summary.set_text(f'CSV error  ·  {error.strerror}')
        self.fields['Video engine'].set_text(fmt(m['video'],'%',1))
        self.fields['Fan speed'].set_text(fmt(m['fan'],' rpm'))
        self.fields['CPU throttle events'].set_text(fmt(m['throttle'],' this sample'))
        (self.fields['CPU throttle events'].add_css_class if m['throttle'] else
         self.fields['CPU throttle events'].remove_css_class)('warn')

    def do_shutdown(self):
        self.closing=True
        self.cancel_check()
        if self.recording:
            self.record_click(self.record_button)
        for key in list(self.children):
            self.stop(key)
        Gtk.Application.do_shutdown(self)


if __name__ == '__main__':
    raise SystemExit(Dashboard().run())
