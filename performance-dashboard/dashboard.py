#!/usr/bin/python3
# SPDX-License-Identifier: GPL-3.0-only
from collections import deque
from pathlib import Path
import os
import sqlite3
import history
from attribution import Attribution, snapshot
import subprocess
import threading
import time
import gi
gi.require_version('Gtk', '4.0')
from gi.repository import Gio, GLib, Gtk, Gdk, Pango
from metrics import Sensors, camera, pacing_summary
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


class HistoryChart:
    names = ('Platform', 'Package', 'Cores', 'Uncore', 'Memory', 'Health')

    def __init__(self):
        self.widget = box(True, 7, 'row-group')
        self.domain = Gtk.DropDown.new_from_strings(
            [history.LABELS.get(n, n) for n in self.names[:-1]] + ['Battery health'])
        self.period = Gtk.DropDown.new_from_strings(['1 hour', '24 hours', '7 days'])
        self.period.set_selected(2)
        self.widget.append(row(self.domain, self.period))
        self.info = label('', 'head')
        self.widget.append(self.info)
        self.graph = Gtk.DrawingArea(content_height=126)
        self.graph.set_draw_func(self.draw)
        self.widget.append(self.graph)
        self.left, self.right = label(''), label('')
        self.widget.append(row(self.left, self.right))
        for menu in (self.period, self.domain):
            menu.connect('notify::selected', self.refresh)
        self.refresh()

    def refresh(self, *_):
        name = self.names[self.domain.get_selected()]
        hours = (1, 24, 168)[self.period.get_selected()]
        self.unit = '%' if name == 'Health' else ' W'
        try:
            start, step, self.values = history.series(name, hours)
        except (OSError, sqlite3.Error):
            self.values = []
            self.info.set_text('Could not read local history.')
            self.left.set_text('')
            self.right.set_text('')
        else:
            observed = [v for v in self.values if v is not None]
            self.ceiling = max([.01, *observed])
            self.info.set_text(
                f'Latest {observed[-1]:.2f}{self.unit}    ·    Peak {max(observed):.2f}{self.unit}'
                if observed else 'No saved samples in this period')
            self.left.set_text(time.strftime('%d %b %H:%M', time.localtime(start)))
            self.right.set_text(f'{step//60} min averages   ·   gaps are unsampled   ·   now')
        self.graph.queue_draw()

    def draw(self, area, cr, width, height):
        if not self.values or all(v is None for v in self.values):
            return
        stride = (width-54)/len(self.values)
        for frac in (0, .5, 1):
            y = height-9 - frac*(height-18)
            cr.set_source_rgb(.19,.25,.32)
            cr.move_to(54, y)
            cr.line_to(width, y)
            cr.stroke()
            cr.set_source_rgb(.69,.76,.83)
            cr.move_to(0, y+4)
            cr.show_text(f'{self.ceiling*frac:.2f}{self.unit}')
        cr.set_source_rgb(.38,.88,.8)
        for i, value in enumerate(self.values):
            if value is not None:
                h = max(1, (height-18)*value/self.ceiling)
                cr.rectangle(54+i*stride, height-9-h, max(1, stride*.8), h)
        cr.fill()


class Dashboard(Gtk.Application):
    def __init__(self):
        super().__init__(application_id=APP_ID)
        self.children = {}
        self.readings = {}
        self.displays = {}
        self.closing = False
        self.health_pct = None
        self.power_state = 'Off'
        self.sensors = Sensors()
        self.pending = False
        self.next_camera = 0
        self.recording = None
        self.on_battery = battery()['status'] == 'Discharging'
        self.ac_probe = False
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
        scroll = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER,
                                    propagate_natural_height=True, max_content_height=850)
        scroll.set_child(outer)
        self.win.set_child(scroll)
        self.component_watts = (None,) * 3
        self.save_history = threading.Event()
        self.switch = Gtk.Switch(active=False, valign=Gtk.Align.CENTER)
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
        self.waiting.set_wrap(True)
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
        for title in ['Camera input','Video engine','Fan speed','CPU throttle events','Platform power','Battery','Battery health']:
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
        self.parts = box(True, 5, 'row-group')
        self.parts.set_visible(False)
        self.components = label('', 'head')
        self.components.set_tooltip_text('GPU is Intel graphics uncore (PP1). It overlaps package power.')
        self.parts.append(self.components)
        grid = Gtk.Grid(column_spacing=16, row_spacing=2)
        self.process_rows = []
        for i in range(6):
            cells = []
            for j, title in enumerate(('Process · PID', 'Est. core W', 'Session Wh')):
                cell = label(title if not i else '—', 'head' if not i else 'detail')
                cell.set_xalign(1 if j else 0)
                if not j:
                    cell.set_hexpand(True)
                    cell.set_ellipsize(Pango.EllipsizeMode.END)
                grid.attach(cell, j, i, 1, 1)
                cells.append(cell)
            if i:
                self.process_rows.append(cells)
        self.parts.append(grid)
        self.note = label('')
        self.note.set_wrap(True)
        self.parts.append(self.note)
        self.save = Gtk.CheckButton(label='Save 7 days of power and app names')
        self.save.connect('toggled', self.history_toggle)
        self.parts.append(self.save)
        outer.append(self.parts)
        self.history_status = label('Local SQLite history · off')
        self.history_status.set_ellipsize(Pango.EllipsizeMode.END)
        show = Gtk.Button(label='Last 7 days')
        show.add_css_class('action')
        show.connect('clicked', self.show_history)
        outer.append(row(self.history_status, show))
        self.win.present()
        if os.environ.pop('COSMIC_PERFORMANCE_ENABLE_WATTS', '') == '1':
            GLib.idle_add(self.power_click, self.button)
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
        self.waiting.set_text('Probe off  ·  Last check\n' + pacing_summary(self.probe_samples))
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

    def history_toggle(self, button):
        if button.get_active() and 'watts' in self.children:
            self.save_history.set()
            self.history_status.set_text('Saving locally · updates each minute')
        else:
            self.save_history.clear()
            self.history_status.set_text('Local SQLite history · off')

    def history_error(self, child):
        if self.children.get('watts') is child:
            self.save.set_active(False)
            self.history_status.set_text('Could not save history · check disk access')

    def show_history(self, button):
        try:
            text = history.summary()
        except (OSError, sqlite3.Error):
            text = 'Could not read local history.'
        popup = Gtk.Window(transient_for=self.win, title='Last 7 days · saved intervals')
        body = box(True, 10, 'tile')
        popup.add_css_class('monitor')
        body.append(HistoryChart().widget)
        body.append(label('Seven-day totals', 'accent'))
        body.append(label(text, 'head'))
        body.append(label('Updated each minute and when saving stops.'))
        scroll = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER,
                                    propagate_natural_height=True, max_content_height=720)
        scroll.set_child(body)
        popup.set_default_size(540, 660)
        popup.set_child(scroll)
        popup.present()

    def clear_parts(self):
        self.parts.set_visible(False)
        self.component_watts = (None,) * 3

    def show_parts(self, fields, rows):
        self.component_watts = tuple(None if v == '-' else float(v) for v in fields[5:8])
        self.components.set_text('     '.join(history.LABELS.get(name, name) + '  ' + fmt(value, ' W', 2)
            for name, value in zip(history.DOMAINS[2:], self.component_watts)))
        for i, cells in enumerate(self.process_rows):
            values = ('—', '—', '—')
            if i < len(rows):
                name, pid, watts, wh = rows[i]
                values = (f'{name} · {pid}', f'{watts:.3f}', f'{wh:.6f}')
            for cell, value in zip(cells, values):
                cell.set_text(value)
        self.note.set_text('CPU time share since enabling watts. GPU and memory excluded. Counters overlap.'
                           if self.component_watts[0] is not None else
                           'Waiting for CPU core readings · — means unavailable.')
        self.parts.set_visible(True)

    def power_click(self, button):
        if 'watts' in self.children:
            self.stop('watts')
            self.save.set_active(False)
            self.clear_parts()
            self.power_state = 'Off'
            button.set_label('Enable watts')
            self.power.series.clear()
        else:
            self.power_state = 'Waiting for authorization'
            button.set_label('Cancel')
            self.spawn('watts',['pkexec','--disable-internal-agent','/usr/bin/python3',
                                '-I','-S','-u','-c',READER,'--parts'])

    def spawn(self, key, command):
        try:
            child = subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
        except OSError:
            self.ended(key,None)
            return
        self.children[key] = child

        def listen():
            with child.stdout:
                if key == 'watts':
                    self.listen_power(child)
                else:
                    for line in child.stdout:
                        GLib.idle_add(self.receive,key,child,line)
            child.wait()
            GLib.idle_add(self.ended,key,child)
        threading.Thread(target=listen, daemon=key != 'watts').start()

    def listen_power(self, child):
        meter = Attribution()
        previous = db = None
        saving = False
        reported = False
        for line in child.stdout:
            fields = line.split()
            end = float(fields[2])
            if previous is not None and not reported:
                available = [n for n, v in zip(history.DOMAINS, fields[:2]+fields[5:8]) if v != "-"]
                print("Active counters", ", ".join(available), flush=True)
                reported = True
            try:
                rows = meter.sample(snapshot(), fields[8], end)
            except (OSError, ValueError, IndexError):
                meter, rows = Attribution(), []
            GLib.idle_add(self.receive, 'watts', child, line, rows)
            enabled = self.save_history.is_set() and self.children.get('watts') is child
            try:
                if enabled and saving:
                    if db is None:
                        db = history.History()
                    values = [None if v == '-' else float(v) for v in fields[:2]+fields[5:8]]
                    db.add(time.time(), end-previous, values, meter.shares,
                           self.health_pct)
                elif db is not None:
                    db.close()
                    db = None
            except (OSError, sqlite3.Error):
                if db is not None:
                    db.db.close()
                    db = None
                GLib.idle_add(self.history_error, child)
            previous, saving = end, enabled
        if db is not None:
            try:
                db.close()
            except sqlite3.Error:
                GLib.idle_add(self.history_error, child)

    def receive(self,key,child,line,rows=()):
        if self.children.get(key) is not child or self.closing:
            return
        fields = line.split()
        if key == 'watts':
            self.readings['watts'] = (time.monotonic(),[None if v=='-' else float(v) for v in fields[:2]])
            if len(fields) == 9:
                self.show_parts(fields, rows)
            if self.recording and len(fields) >= 5:
                self.recording.add_counters(float(fields[2]), fields[3], fields[4])
            self.power_state = 'Intel RAPL'
            self.button.set_label('Disable watts')
        else:
            name, fps, late, worst, hz = fields
            if self.probe_timer is not None:
                self.probe_samples.setdefault(name, []).append((float(fps), int(late), float(worst)))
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
            self.save.set_active(False)
            self.clear_parts()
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
        self.health_pct = bat.get('health_pct')
        self.fields['Battery health'].set_text(
            fmt(self.health_pct, '%', 1) + '  ·  ' + fmt(bat.get('full_Wh'), '', 2) +
            ' / ' + fmt(bat.get('design_Wh'), ' Wh', 2) + '  ·  ' + fmt(bat.get('cycles'), ' cycles'))
        self.fields['Battery health'].set_tooltip_text('Full charge capacity divided by original design capacity.')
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
            self.clear_parts()
        self.power.set(watts,fmt(watts,' W',1),self.power_state)
        detail = 'Compositor ' + fmt(m.get('compositor_gpu'), '%', 1)
        if m['gpu_throttle']:
            detail += '  ·  throttled'
        self.gpu.set(m['gpu'],fmt(m['gpu'],'%',1),fmt(m['gpu_clock'],' MHz') +
                     '  ·  ' + detail, bool(m['gpu_throttle']))
        if cam is not None:
            self.fields['Camera input'].set_text(cam)
        self.fields['Platform power'].set_text(fmt(psys,' W',1))
        if self.recording:
            session = self.recording
            try:
                session.append(stamp_boot, bat, package_W=watts, platform_W=psys,
                               core_W=self.component_watts[0], uncore_W=self.component_watts[1],
                               dram_W=self.component_watts[2], cpu_pct=m['cpu'], gpu_pct=m['gpu'], video_pct=m['video'],
                               compositor_gpu_pct=m.get('compositor_gpu'),
                               temp_C=m['temp'], fan_rpm=m['fan'], throttle_events=m['throttle'],
                               probe=self.switch.get_active())
                self.summary.set_text(session.summary())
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
