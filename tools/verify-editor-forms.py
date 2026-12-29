#!/usr/bin/env python3
import argparse
import contextlib
import copy
import ctypes
import ctypes.util
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import traceback
import zlib
from typing import NamedTuple
from xml.parsers import expat

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


NATIVE = load('forms_native_capture', 'tools/verify-editor-native-preview.py')
PEER = NATIVE.PEER
CMO = load('forms_container_oracle', 'tools/verify-cmo-source.py')
DONOR_SHA = 'c439042a960aa05fb009d92e90c469e668ac604fed4e260792f4a58fec72a4c3'
STATE = 'resource://soul2d/editor/state'
FIXTURES = ROOT / 'tools/fixtures/editor-forms'


def reference(name, *rects):
    """Label pixels from a recorded capture as (x0, x1, rows, offset from the control's top, RGB)."""
    case = next(c for c in json.loads((FIXTURES / 'manifest.json').read_text())['cases'] if c['file'] == name)
    rgb, width, top = zlib.decompress((FIXTURES / name).read_bytes()), case['width'], case['sourceTop']
    return tuple((x0, x1, rows, offset, crop(rgb, width, (x0, top + offset, x1, top + offset + rows)))
                 for x0, x1, rows, offset in rects)


class Fixture(NamedTuple):
    original: Path
    donor: Path
    saved: Path


class Anchor(NamedTuple):
    top: int
    screenshot: dict
    rgb: bytes


class KeyStroke(NamedTuple):
    keycode: int
    shift: bool


class XErrorEvent(ctypes.Structure):
    _fields_ = [('type', ctypes.c_int), ('display', ctypes.c_void_p), ('resourceid', ctypes.c_ulong),
                ('serial', ctypes.c_ulong), ('error_code', ctypes.c_ubyte),
                ('request_code', ctypes.c_ubyte), ('minor_code', ctypes.c_ubyte)]


def allowed_request(method, params):
    return ((method == 'initialize' and params == {})
            or (method == 'resources/read' and params == {'uri': STATE})
            or (method == 'tools/call' and params in [
                {'name': 'snapshot', 'arguments': {}}, {'name': 'editor_quit', 'arguments': {}}]))


class ObservationPeer(PEER.Mcp):
    def rpc(self, method, params):
        assert allowed_request(method, params), 'forbidden MCP action in GUI acceptance'
        return super().rpc(method, params)

    def initialize(self):
        return self.rpc('initialize', {})

    def document(self):
        return PEER.document(self)

    def state(self):
        return PEER.state(self)

    def quit(self):
        return self.op('editor_quit')


def crop(rgb, width, rect):
    x0, y0, x1, y1 = rect
    assert 0 <= x0 < x1 <= width and 0 <= y0 < y1 <= len(rgb) // (width * 3)
    return b''.join(rgb[(y * width + x0) * 3:(y * width + x1) * 3] for y in range(y0, y1))


def path_text_change(before, after):
    rect = (44, 28, 409, 43)
    first, second = crop(before, 1600, rect), crop(after, 1600, rect)
    # In the calibrated toolbar, text and background are grayscale. A blinking blue caret can cover either.
    changed = []
    for i in range(365 * 15):
        old, new = first[3 * i:3 * i + 3], second[3 * i:3 * i + 3]
        if old != new and old[0] == old[1] == old[2] and new[0] == new[1] == new[2]:
            changed.append((i % 365, i // 365))
    assert changed, 'toolbar destination text did not visibly change; refusing Save As'
    return dict(rect=rect, beforeSha256=hashlib.sha256(first).hexdigest(),
                afterSha256=hashlib.sha256(second).hexdigest(), changedPixels=len(changed),
                changedBounds=[min(x for x, _ in changed) + 44, min(y for _, y in changed) + 28,
                               max(x for x, _ in changed) + 45, max(y for _, y in changed) + 29],
                scope='grayscale text-interior no-op guard; exact destination checked after Save and fresh reopen')


def has_path_selection(rgb):
    # The entire long donor path is selected. Sample both halves for the locked egui dark selection fill.
    for rect in [(64, 28, 140, 43), (285, 28, 360, 43)]:
        area = crop(rgb, 1600, rect)
        if not any(area[i:i + 3] == bytes((0, 92, 128)) for i in range(0, len(area), 3)):
            return False
    return True


# "Clipping masks", "mesh2" and "mesh3" below Invert clipping mask, and the collapsed "Live2D source forms" header.
ANCHORS = reference('unchecked.rgb.zlib', (26, 130, 16, 22), (44, 100, 16, 63), (44, 100, 16, 84))
EXPANDER = reference('expander.rgb.zlib', (8, 230, 20, 0))


def same_label(found, expected):
    # Glow dithers the panel and then the glyphs on it by screen position. Each step moves a level by at most one, so
    # the same label differs by at most two wherever the panel stops. Any other text differs by far more.
    return all(-3 < a - b < 3 for a, b in zip(found, expected))


def source_top(rgb, width=1600, height=1000, anchors=ANCHORS):
    assert len(rgb) == width * height * 3
    tops = []
    for x0, x1, rows, offset, expected in anchors:
        size = (x1 - x0) * 3
        lines = [expected[i * size:(i + 1) * size] for i in range(rows)]
        # Most rows of the screen already differ in the line with the most contrast.
        first = max(range(rows), key=lambda i: max(lines[i]) - min(lines[i]))
        matches = [y for y in range(height - rows + 1)
                   if same_label(crop(rgb, width, (x0, y + first, x1, y + first + 1)), lines[first])
                   and same_label(crop(rgb, width, (x0, y, x1, y + rows)), expected)]
        assert len(matches) <= 1, 'ambiguous production text anchor'
        if not matches:
            return None
        tops.append(matches[0] - offset)
    assert len(set(tops)) == 1, 'production source controls changed relative positions'
    return tops[0]


def press_control(driver, capture, before, x, y, top=None):
    """Press a panel control once the editor has drawn the pointer on it; `before` shows the control without it.

    egui drags a scroll area by all pointer movement in the frame of the press, also the movement before it. A press
    that shares a frame with the movement to the control, but not with its release, scrolls the panel.
    """
    rect = (x - 7, y - 7, x + 8, y + 8)
    driver.move(x, y)
    deadline = time.monotonic() + 10
    while True:
        rgb = capture()
        if crop(rgb, 1600, rect) != crop(before, 1600, rect) and (top is None or source_top(rgb) == top):
            break
        assert time.monotonic() < deadline, 'the editor did not show the pointer on the control; refusing to press'
        time.sleep(.05)
    driver.click(x, y)


def settled_source_anchor(capture, observe, deadline):
    previous, repeats = None, 0
    while time.monotonic() < deadline:
        observe()
        rgb, image = capture()
        top = source_top(rgb)
        if top is None:
            return None
        if not (48 <= top and top + 125 <= 876):
            return None
        repeats = repeats + 1 if top == previous else 1
        if repeats == 3:
            return Anchor(top, image, rgb)
        previous = top
        time.sleep(.2)
    raise TimeoutError('production source controls did not settle')


def ascii_key_plan(text, lookup):
    assert text and text.isascii() and all(32 <= ord(c) < 127 for c in text), 'ASCII printable path required'
    plan = []
    for char in text:
        code, levels = lookup(ord(char))
        assert 0 < code < 256 and ord(char) in levels, f'unmapped ASCII character {char!r}'
        plan.append(KeyStroke(code, levels[0] != ord(char)))
    return tuple(plan)


def key_chord(send, codes):
    try:
        for code in codes:
            assert send(code, True), 'XTest key press failed'
    finally:
        errors = []
        for code in reversed(codes):
            try:
                assert send(code, False), 'XTest key release failed'
            except BaseException:
                errors.append(traceback.format_exc())
        if errors:
            raise AssertionError('\n'.join(errors))


def prepare_fixture(example, run):
    fixture = Fixture(run / 'four-color.cmo3', run / 'clipping-donor.cmo3', run / 'gui-saved.cmo3')
    producer = subprocess.run([str(example), str(fixture.original)], capture_output=True, text=True, timeout=30)
    (run / 'producer.json').write_text(json.dumps(dict(exit=producer.returncode, stdout=producer.stdout,
                                                    stderr=producer.stderr), indent=2) + '\n')
    assert producer.returncode == 0 and PEER.digest(fixture.original) == NATIVE.FIXTURE_SHA
    original = fixture.original.read_bytes()
    entries, xml = CMO.CAFF.decode(original)
    start = xml.index(b"<CArtMeshSource xs.id='mesh2'>")
    end = xml.index(b'</CArtMeshSource>', start) + len(b'</CArtMeshSource>')
    segment = xml[start:end]
    fields = (
        (b"<float-array xs.n='positions' count='6'>0 0 1 0 1 1</float-array>",
         b"<b xs.n='invertClippingMask'>false</b>"),
        (b"<int-array xs.n='indices' count='3'>0 1 2</int-array>",
         b"<carray_list xs.n='clipGuidList' count='1'><CArtMeshGuid uuid='mesh-guid-3'/></carray_list>"),
    )
    for before, field in fields:
        assert segment.count(before) == 1
        segment = segment.replace(before, before + field, 1)
    altered = xml[:start] + segment + xml[end:]
    fixture.donor.write_bytes(CMO.repack_main_xml(original, entries, altered))
    assert PEER.digest(fixture.donor) == DONOR_SHA
    actual, decoded = CMO.CAFF.decode(fixture.donor.read_bytes())
    assert decoded == altered and [e for e in actual if e[0][0] != 'main.xml'] == [
        e for e in entries if e[0][0] != 'main.xml']
    assert fixture.saved.parent == run and fixture.saved != fixture.donor and not fixture.saved.exists()
    return fixture


def without_target_insertions(xml):
    graph = CMO.XMLGraph(xml)
    target = graph.ids['mesh0']
    fields = {n.get('xs.n'): n for n in target if n.get('xs.n') in ('invertClippingMask', 'clipGuidList')}
    assert len(fields) == 2
    inverse, masks = fields['invertClippingMask'], fields['clipGuidList']
    assert inverse.tag == 'b' and inverse.attrib == {'xs.n': 'invertClippingMask'} and inverse.text == 'true'
    assert masks.tag == 'carray_list' and masks.attrib == {'xs.n': 'clipGuidList', 'count': '1'}
    assert len(masks) == 1 and masks[0].tag == 'CArtMeshGuid' and masks[0].attrib == {'uuid': 'mesh-guid-1'}
    parser, stack, ranges = expat.ParserCreate(), [], []
    owner_depth = None
    starts = {}

    def start(name, attrs):
        nonlocal owner_depth
        stack.append(name)
        if name == 'CArtMeshSource' and attrs.get('xs.id') == 'mesh0':
            assert owner_depth is None
            owner_depth = len(stack)
        if owner_depth is not None and len(stack) == owner_depth + 1 and attrs.get('xs.n') in fields:
            starts[len(stack)] = parser.CurrentByteIndex

    def end(name):
        nonlocal owner_depth
        if len(stack) in starts:
            ranges.append((starts.pop(len(stack)), xml.index(b'>', parser.CurrentByteIndex) + 1))
        if owner_depth == len(stack):
            owner_depth = None
        stack.pop()

    parser.StartElementHandler, parser.EndElementHandler = start, end
    parser.Parse(xml, True)
    assert len(ranges) == 2
    for start, end in sorted(ranges, reverse=True):
        xml = xml[:start] + xml[end:]
    return xml


def preserved_container(old_entries, old_xml, new_entries, new_xml):
    assert len(old_entries) == len(new_entries)
    for old, new in zip(old_entries, new_entries):
        assert old[:4] == new[:4], 'CAFF entry metadata changed'
        if old[0][0] != 'main.xml':
            assert old == new, 'opaque CAFF payload changed'
    assert without_target_insertions(new_xml) == old_xml, 'unrelated XML changed'


def expected_document(baseline, edited, revision, count, position, modified):
    expected = copy.deepcopy(baseline)
    if edited:
        source = next(s for s in expected['model']['sources'] if s['guid'] == 'mesh-guid-0')
        source['data'].update(clipGuids=['mesh-guid-1'], invertClippingMask=True)
    states = [dict(applied=True, current=position == 0, index=0, label='')]
    if count:
        assert count == 1
        states.append(dict(applied=position == 1, current=position == 1, index=1, label='live2d.source.set'))
    assert position in range(count + 1)
    expected.update(revision=revision, modified=modified,
                    history=dict(count=count, limit=baseline['history']['limit'], position=position,
                                 revision=revision, states=states))
    return expected


def assert_document(actual, expected):
    assert actual == expected, 'unexpected full document, values or history'


class OwnedXTest:
    def __init__(self, run, result):
        self.result, self.connection = result, None
        self.error_handler = None
        self.held_keys, self.held_buttons = set(), set()
        self.journal = (run / 'input-events.jsonl').open('w', encoding='utf-8')
        try:
            assert sys.platform.startswith('linux') and os.environ.get('GITHUB_ACTIONS') == 'true', 'hosted Linux CI only'
            assert os.environ.get('RUNNER_OS') == 'Linux' and os.environ.get('RUNNER_ARCH') == 'X64', 'Linux x64 only'
            display = os.environ.get('DISPLAY', '')
            assert re.fullmatch(r':\d+', display), 'owned local Xvfb required'
            pid = int(Path(f'/tmp/.X{display[1:]}-lock').read_text().strip())
            server = Path(f'/proc/{pid}')
            assert server.stat().st_uid == os.getuid()
            command = [v.decode() for v in (server / 'cmdline').read_bytes().split(b'\0') if v]
            assert Path(command[0]).name == 'Xvfb' and display in command
            authority = Path(command[command.index('-auth') + 1])
            assert authority.samefile(os.environ['XAUTHORITY'])
            result['display'] = dict(name=display, serverPid=pid, executable=command[0], authority=str(authority))
            x11_name, xtest_name = ctypes.util.find_library('X11'), ctypes.util.find_library('Xtst')
            assert x11_name and xtest_name
            self.x11, self.xtest = ctypes.CDLL(x11_name), ctypes.CDLL(xtest_name)
            self.x11.XOpenDisplay.argtypes, self.x11.XOpenDisplay.restype = [ctypes.c_char_p], ctypes.c_void_p
            self.x11.XCloseDisplay.argtypes, self.x11.XCloseDisplay.restype = [ctypes.c_void_p], ctypes.c_int
            self.x11.XSync.argtypes, self.x11.XSync.restype = [ctypes.c_void_p, ctypes.c_int], ctypes.c_int
            self.x11.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
            self.x11.XKeysymToKeycode.restype = ctypes.c_ubyte
            self.x11.XkbKeycodeToKeysym.argtypes = [ctypes.c_void_p, ctypes.c_ubyte, ctypes.c_int, ctypes.c_int]
            self.x11.XkbKeycodeToKeysym.restype = ctypes.c_ulong
            self.x11.XDefaultRootWindow.argtypes, self.x11.XDefaultRootWindow.restype = [ctypes.c_void_p], ctypes.c_ulong
            self.x11.XQueryPointer.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.POINTER(ctypes.c_ulong)] * 2 \
                + [ctypes.POINTER(ctypes.c_int)] * 4 + [ctypes.POINTER(ctypes.c_uint)]
            self.x11.XQueryPointer.restype = ctypes.c_int
            self.x11.XInternAtom.argtypes, self.x11.XInternAtom.restype = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int], ctypes.c_ulong
            self.x11.XGetWindowProperty.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_long,
                ctypes.c_long, ctypes.c_int, ctypes.c_ulong, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_int),
                ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_void_p)]
            self.x11.XGetWindowProperty.restype = ctypes.c_int
            self.x11.XGetGeometry.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.POINTER(ctypes.c_ulong)] \
                + [ctypes.POINTER(ctypes.c_int)] * 2 + [ctypes.POINTER(ctypes.c_uint)] * 4
            self.x11.XGetGeometry.restype = ctypes.c_int
            self.x11.XGetInputFocus.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_int)]
            self.x11.XGetInputFocus.restype = ctypes.c_int
            self.x11.XSetInputFocus.argtypes, self.x11.XSetInputFocus.restype = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong], ctypes.c_int
            self.x11.XSetErrorHandler.argtypes, self.x11.XSetErrorHandler.restype = [ctypes.c_void_p], ctypes.c_void_p
            self.x11.XFree.argtypes, self.x11.XFree.restype = [ctypes.c_void_p], ctypes.c_int
            self.xtest.XTestQueryExtension.argtypes = [ctypes.c_void_p] + [ctypes.POINTER(ctypes.c_int)] * 4
            self.xtest.XTestQueryExtension.restype = ctypes.c_int
            self.xtest.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
            self.xtest.XTestFakeButtonEvent.argtypes = self.xtest.XTestFakeKeyEvent.argtypes = [
                ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
            for name in ['XTestFakeMotionEvent', 'XTestFakeButtonEvent', 'XTestFakeKeyEvent']:
                getattr(self.xtest, name).restype = ctypes.c_int
            self.connection = self.x11.XOpenDisplay(display.encode())
            assert self.connection

            def collect_error(connection, event):
                error = event.contents
                self.result.setdefault('xErrors', []).append(dict(ownedConnection=connection == self.connection,
                    resource=error.resourceid, serial=error.serial, code=error.error_code,
                    request=error.request_code, minor=error.minor_code))
                return 0

            self.error_handler = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.POINTER(XErrorEvent))(collect_error)
            self.previous_error_handler = self.x11.XSetErrorHandler(ctypes.cast(self.error_handler, ctypes.c_void_p))
            event, error, major, minor = (ctypes.c_int() for _ in range(4))
            assert self.xtest.XTestQueryExtension(self.connection, ctypes.byref(event), ctypes.byref(error),
                                                  ctypes.byref(major), ctypes.byref(minor))
            result['xtest'] = dict(library=xtest_name, major=major.value, minor=minor.value)
        except BaseException:
            self.close()
            raise

    def record(self, value):
        if value.get('state') == 'attempt':
            self.result['inputInjection'] = 'ATTEMPTED'
        self.journal.write(json.dumps(dict(at=time.monotonic(), **value)) + '\n')
        self.journal.flush()

    def move(self, x, y):
        assert 0 <= x < 1600 and 0 <= y < 1000
        self.record(dict(kind='motion', x=x, y=y, state='attempt'))
        returned = self.xtest.XTestFakeMotionEvent(self.connection, -1, x, y, 0)
        self.x11.XSync(self.connection, 0)
        self.record(dict(kind='motion', x=x, y=y, returned=returned))
        assert returned

    def button(self, button, down):
        assert button in (1, 5)
        self.record(dict(kind='button', button=button, down=down, state='attempt'))
        if down:
            self.held_buttons.add(button)
        returned = self.xtest.XTestFakeButtonEvent(self.connection, button, int(down), 0)
        self.x11.XSync(self.connection, 0)
        if not down and returned:
            self.held_buttons.discard(button)
        self.record(dict(kind='button', button=button, down=down, returned=returned))
        return returned

    def click(self, x, y, button=1, settle=None):
        self.move(x, y)
        if settle:
            settle()
        try:
            assert self.button(button, True)
            if settle:
                settle()
        finally:
            assert self.button(button, False)
        time.sleep(.15)

    def key(self, code, down):
        assert 0 < code < 256
        self.record(dict(kind='key', code=code, down=down, state='attempt'))
        if down:
            self.held_keys.add(code)
        returned = self.xtest.XTestFakeKeyEvent(self.connection, code, int(down), 0)
        self.x11.XSync(self.connection, 0)
        if not down and returned:
            self.held_keys.discard(code)
        self.record(dict(kind='key', code=code, down=down, returned=returned))
        return returned

    def lookup(self, symbol):
        code = self.x11.XKeysymToKeycode(self.connection, symbol)
        return code, tuple(self.x11.XkbKeycodeToKeysym(self.connection, code, 0, level) for level in (0, 1))

    def path_plan(self, path):
        plan = ascii_key_plan(str(path), self.lookup)
        control, control_levels = self.lookup(0xffe3)
        shift, shift_levels = self.lookup(0xffe1)
        assert control and 0xffe3 in control_levels and shift and 0xffe1 in shift_levels
        letter_a, levels = self.lookup(ord('a'))
        assert letter_a and levels[0] == ord('a')
        return control, shift, letter_a, plan

    def require_focus(self, proc, window):
        assert proc.poll() is None, 'owned editor exited before keyboard input'
        focus, revert = ctypes.c_ulong(), ctypes.c_int()
        self.x11.XSync(self.connection, 0)
        self.x11.XGetInputFocus(self.connection, ctypes.byref(focus), ctypes.byref(revert))
        assert not self.result.get('xErrors'), 'native X11 error'
        assert focus.value == window, 'native keyboard focus does not target the owned editor'
        return focus.value

    def focus_at(self, proc, x, y):
        assert proc.poll() is None and not self.held_keys and not self.held_buttons
        root = self.x11.XDefaultRootWindow(self.connection)
        returned_root, child = ctypes.c_ulong(), ctypes.c_ulong()
        coordinates = [ctypes.c_int() for _ in range(4)]
        mask = ctypes.c_uint()
        assert self.x11.XQueryPointer(self.connection, root, ctypes.byref(returned_root), ctypes.byref(child),
                                     *(ctypes.byref(v) for v in coordinates), ctypes.byref(mask))
        assert returned_root.value == root and child.value not in (0, root)
        assert [v.value for v in coordinates] == [x, y, x, y] and mask.value == 0, 'grounded Path pointer changed'
        atom = self.x11.XInternAtom(self.connection, b'_NET_WM_PID', 1)
        assert atom, 'owned editor PID property missing'
        actual_type, count, remaining = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.c_ulong()
        actual_format, data = ctypes.c_int(), ctypes.c_void_p()
        try:
            status = self.x11.XGetWindowProperty(self.connection, child.value, atom, 0, 1, 0, 6,
                ctypes.byref(actual_type), ctypes.byref(actual_format), ctypes.byref(count),
                ctypes.byref(remaining), ctypes.byref(data))
            assert status == 0 and (actual_type.value, actual_format.value, count.value, remaining.value) == (6, 32, 1, 0)
            assert data and ctypes.cast(data, ctypes.POINTER(ctypes.c_ulong))[0] == proc.pid, 'pointer window is not the owned editor'
        finally:
            if data:
                self.x11.XFree(data)
        geometry_root = ctypes.c_ulong()
        origin = [ctypes.c_int(), ctypes.c_int()]
        dimensions = [ctypes.c_uint() for _ in range(4)]
        assert self.x11.XGetGeometry(self.connection, child.value, ctypes.byref(geometry_root),
                                    *(ctypes.byref(v) for v in origin + dimensions))
        geometry = [v.value for v in origin + dimensions]
        assert geometry_root.value == root and geometry[:5] == [0, 0, 1440, 900, 0] and geometry[5] > 0
        focus, revert = ctypes.c_ulong(), ctypes.c_int()
        self.x11.XGetInputFocus(self.connection, ctypes.byref(focus), ctypes.byref(revert))
        assert not self.result.get('xErrors') and proc.poll() is None
        receipt = dict(pid=proc.pid, root=root, window=child.value, pointer=[x, y], geometry=geometry,
                       focusBefore=focus.value)
        self.result.setdefault('nativeFocus', []).append(receipt)
        self.record(dict(kind='native-focus', state='attempt', **receipt))
        self.x11.XSetInputFocus(self.connection, child.value, 2, 0)
        receipt['focusAfter'] = self.require_focus(proc, child.value)
        self.record(dict(kind='native-focus', **receipt))
        time.sleep(.2)
        return child.value

    def type_path(self, shift, characters, settle):
        for char in characters:
            key_chord(self.key, (shift, char.keycode) if char.shift else (char.keycode,))
            # XSync only acknowledges the X server. Let the editor process the keystroke
            # before the next one, including the last character before focus moves away.
            settle()

    def close(self):
        errors = []
        try:
            if self.connection:
                for codes, release in [(self.held_keys.copy(), self.key), (self.held_buttons.copy(), self.button)]:
                    for code in codes:
                        try:
                            assert release(code, False)
                        except BaseException:
                            errors.append(traceback.format_exc())
                self.x11.XSync(self.connection, 0)
                if self.error_handler is not None:
                    self.x11.XSetErrorHandler(self.previous_error_handler)
                self.x11.XCloseDisplay(self.connection)
                self.connection = None
                if self.result.get('xErrors'):
                    errors.append(json.dumps(self.result['xErrors']))
        finally:
            self.result['inputCleanup'] = dict(heldKeys=sorted(self.held_keys), heldButtons=sorted(self.held_buttons),
                                               errors=errors, connectionClosed=self.connection is None)
            self.journal.close()
        assert not errors and not self.held_keys and not self.held_buttons, 'XTest input cleanup failed'


@contextlib.contextmanager
def editor_process(editor, project, run, label, result):
    directory = run / label
    directory.mkdir()
    env = PEER.HARNESS.editor_env(directory)
    env.pop('WAYLAND_DISPLAY', None)
    env.update(LIBGL_ALWAYS_SOFTWARE='1', WINIT_X11_SCALE_FACTOR='1')
    settings = directory / 'config/settings.json'
    settings.write_text(json.dumps(dict(json.loads(settings.read_text()), WinW=1440, WinH=900, WinMax=False)))
    record = dict(label=label, command=[str(editor), '--mcp', '--open', str(project)])
    result.setdefault('processes', []).append(record)
    proc = None
    try:
        with (directory / 'wire.jsonl').open('w', encoding='utf-8') as wire, (directory / 'editor.log').open('wb') as stderr:
            proc = subprocess.Popen(record['command'], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=stderr, env=env, bufsize=0)
            record['pid'] = proc.pid
            os.set_blocking(proc.stdin.fileno(), False)
            os.set_blocking(proc.stdout.fileno(), False)
            peer = ObservationPeer(proc, wire)
            peer.initialize()
            yield peer
            reply = peer.quit()
            record['quit'] = reply
            assert reply['quit']['state'] == 'accepted'
            assert reply['quit']['policy'] == 'close_after_reply_flush_and_final_safety_check'
            assert proc.wait(timeout=10) == 0
    except BaseException:
        record['error'] = traceback.format_exc()
        raise
    finally:
        if proc is not None:
            forced = proc.poll() is None
            try:
                if forced:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=5)
            except BaseException:
                record['cleanupError'] = traceback.format_exc()
                raise
            finally:
                record['cleanup'] = dict(forced=forced, exit=proc.returncode, running=proc.poll() is None)
                for stream in (proc.stdin, proc.stdout):
                    stream.close()


def verify(editor, example, out):
    out.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix='run-', dir=out))
    result = dict(status='FAIL', scope='synthetic ArtMesh-with-form Linux X11', formsEditing='NOT_RUN',
                  inputInjection='NOT_RUN', verifiedStages=[], screenshots=[],
                  notRun=['Windows/macOS native editing', 'Part/no-form cases', 'vendor compatibility',
                          'rendered-mask parity', 'formal proof', 'IME input'])
    driver = None
    try:
        driver = OwnedXTest(run, result)
        sources = set((ROOT / 'rust/src').rglob('*.rs')) | set(FIXTURES.iterdir()) | {
            Path(__file__).resolve(), ROOT / '.github/workflows/rust-core.yml', ROOT / 'rust/Cargo.toml',
            ROOT / 'rust/Cargo.lock', ROOT / 'rust/examples/four-color-cmo3.rs',
            ROOT / 'rust/tests/common/authoring_fixture.rs', ROOT / 'tools/verify-editor-native-preview.py',
            ROOT / 'tools/verify-editor-texture-cache.py', ROOT / 'tools/verify-animation-key-gui.py',
            ROOT / 'tools/verify-rust-core.py', ROOT / 'tools/verify-cmo-source.py', ROOT / 'tools/verify-caff-authoring.py'}
        result['sourceHashes'] = {str(p.relative_to(ROOT)): PEER.digest(p) for p in sorted(sources)}
        result['gitHead'] = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, timeout=5).decode().strip()
        result['binarySha256'], result['exampleSha256'] = PEER.digest(editor), PEER.digest(example)
        fixture = prepare_fixture(example, run)
        path_plan = driver.path_plan(fixture.saved)
        result['fixtureHashes'] = dict(original=NATIVE.FIXTURE_SHA, donor=DONOR_SHA)
        calibration = json.loads((FIXTURES / 'manifest.json').read_text())
        result['anchorProvenance'] = {
            case['file']: '{sourceCommit}/artifact{artifactId}'.format_map({**calibration, **case})
            for case in calibration['cases']}

        def screenshot(name, park=True):
            if park:
                driver.move(800, 500)
            rgb, meta = NATIVE.capture(run, f'{len(result["screenshots"]):03}-{name}', time.monotonic() + 10)
            result['screenshots'].append(meta)
            return rgb, meta

        def readback(peer, expected, name):
            deadline = time.monotonic() + 20
            while True:
                actual = peer.document()
                (run / f'{name}-document.json').write_text(json.dumps(actual, indent=2) + '\n')
                if actual == expected:
                    break
                if actual['revision'] > expected['revision'] or time.monotonic() >= deadline:
                    screenshot(name + '-mismatch')
                    assert actual['revision'] <= expected['revision'], f'{name}: unexpected document revision'
                    raise AssertionError(f'{name}: document/history readback mismatch')
                time.sleep(.1)
            state = peer.state()
            (run / f'{name}-state.json').write_text(json.dumps(state, indent=2) + '\n')
            result['verifiedStages'].append(name)
            screenshot(name)
            return state

        def source_anchor(peer, expected, dirty):
            def observe():
                assert_document(peer.document(), expected)
                deadline = time.monotonic() + 15
                while True:
                    state = peer.state()
                    (run / 'latest-input-state.json').write_text(json.dumps(state, indent=2) + '\n')
                    owners = state['live2dFormInputs']['owners']
                    assert not owners['main']['dirty'] and not owners['formSettings']['dirty'], 'sibling draft changed'
                    if all(v['retained'] and v['observation'] == 'current' and v['valid'] for v in owners.values()) \
                            and owners['sourceSettings']['dirty'] == dirty:
                        return
                    assert time.monotonic() < deadline, 'Forms owners did not reach expected clean/current draft state'
                    time.sleep(.1)

            for _ in range(12):
                anchor = settled_source_anchor(lambda: screenshot('source-anchor'), observe, time.monotonic() + 15)
                if anchor:
                    result.setdefault('sourceAnchors', []).append(dict(top=anchor.top, screenshot=anchor.screenshot))
                    return anchor
                for _ in range(3):
                    driver.click(350, 200, button=5)
            raise AssertionError('production source controls were not found')

        def press(before, x, y, top=None):
            press_control(driver, lambda: screenshot('pointer-on-control', park=False)[0], before, x, y, top)

        def toolbar(peer, expected, name, x):
            assert_document(peer.document(), expected)
            rgb, _ = screenshot(name + '-before')
            assert hashlib.sha256(crop(rgb, 1600, (543, 27, 591, 43))).hexdigest() == \
                'e078a374991bdde6de49ca605854949d75c89a069cd4db93eaa62e62d98ab04d', 'production toolbar changed'
            # Separate movement, press and release with replies from the actual editor. XSync alone
            # only confirms delivery to the X server. Never repeat an Undo, Redo or Save on timeout.
            driver.click(x, 35, settle=lambda: assert_document(peer.document(), expected))

        empty, _ = screenshot('empty-root')
        with editor_process(editor, fixture.donor, run, 'first', result) as peer:
            baseline = peer.document()
            assert baseline['documentFormat'] == 'live2d.cmo3'
            assert baseline == expected_document(baseline, False, 1, 0, 0, False)
            sources_by_guid = {s['guid']: s for s in baseline['model']['sources']}
            assert len(sources_by_guid) == 5 and sources_by_guid['mesh-guid-0']['data']['clipGuids'] == []
            assert not sources_by_guid['mesh-guid-0']['data']['invertClippingMask']
            assert sources_by_guid['mesh-guid-2']['data']['clipGuids'] == ['mesh-guid-3']
            for _ in range(20):
                rgb, image = screenshot('production')
                top = source_top(rgb, anchors=EXPANDER)
                if top is not None and 48 <= top <= 856:
                    result['expanderAnchor'] = dict(top=top, screenshot=image)
                    break
                time.sleep(.1)
            else:
                raise AssertionError('production Forms expander did not appear in the visible panel')
            press(rgb, 100, top + 10)
            anchor = source_anchor(peer, baseline, False)
            result['formsEditing'] = 'ATTEMPTED'
            press(anchor.rgb, 33, anchor.top + 50, anchor.top)
            anchor = source_anchor(peer, baseline, True)
            press(anchor.rgb, 33, anchor.top + 8, anchor.top)
            readback(peer, baseline, 'pending-source-draft')
            anchor = source_anchor(peer, baseline, True)
            press(anchor.rgb, 95, anchor.top + 113, anchor.top)
            applied = expected_document(baseline, True, 2, 1, 1, True)
            readback(peer, applied, 'applied')
            toolbar(peer, applied, 'undo', 680)
            undone = expected_document(baseline, False, 3, 1, 0, False)
            readback(peer, undone, 'undone')
            toolbar(peer, undone, 'redo', 728)
            redone = expected_document(baseline, True, 4, 1, 1, True)
            readback(peer, redone, 'redone')
            assert not fixture.saved.exists()
            toolbar(peer, redone, 'path-field', 180)
            window = driver.focus_at(peer.proc, 180, 35)
            assert_document(peer.document(), redone)
            driver.click(19, 35)
            before_path, before_image = screenshot('path-unfocused-before')
            toolbar(peer, redone, 'path-field-focused', 180)
            driver.require_focus(peer.proc, window)
            control, shift, letter_a, characters = path_plan
            key_chord(driver.key, (control, letter_a))
            deadline = time.monotonic() + 10
            while True:
                driver.require_focus(peer.proc, window)
                selected, image = screenshot('path-select-all')
                if has_path_selection(selected):
                    result['pathSelectionImage'] = image
                    break
                assert time.monotonic() < deadline, 'Ctrl+A did not visibly select the owned Path text'
                time.sleep(.1)

            def settle_path():
                assert_document(peer.document(), redone)
                driver.require_focus(peer.proc, window)

            driver.type_path(shift, characters, settle_path)
            focused_path, image = screenshot('path-focused-after')
            assert not has_path_selection(focused_path), 'destination text was not entered'
            result['pathEntry'] = dict(characters=len(characters), focusedImage=image)
            driver.click(19, 35, settle=settle_path)
            after_path, after_image = screenshot('path-unfocused-after')
            assert not has_path_selection(after_path), 'destination selection is still highlighted; refusing Save As'
            result['pathTextChange'] = dict(path_text_change(before_path, after_path),
                                           beforeImage=before_image, afterImage=after_image)
            readback(peer, redone, 'typed-save-path')
            driver.require_focus(peer.proc, window)
            toolbar(peer, redone, 'save-as', 568)
            saved = expected_document(baseline, True, 4, 1, 1, False)
            saved_state = readback(peer, saved, 'saved')
            assert saved_state['document']['path'] == str(fixture.saved)
            old, new = fixture.donor.read_bytes(), fixture.saved.read_bytes()
            assert old[:58] == new[:58] and old[-2:] == new[-2:], 'CAFF header/trailer changed'
            old_entries, old_xml = CMO.CAFF.decode(old)
            new_entries, new_xml = CMO.CAFF.decode(new)
            preserved_container(old_entries, old_xml, new_entries, new_xml)
            result['saved'] = dict(file=fixture.saved.name, sha256=PEER.digest(fixture.saved), bytes=len(new))
        assert screenshot('after-first-quit')[0] == empty, 'first editor window survived'
        with editor_process(editor, fixture.saved, run, 'reopened', result) as peer:
            fresh = expected_document(baseline, True, 1, 0, 0, False)
            reopened_state = readback(peer, fresh, 'fresh-process-reopened')
            assert reopened_state['document']['path'] == str(fixture.saved)
            for _ in range(20):
                if screenshot('fresh-process-window')[0] != empty:
                    break
                assert_document(peer.document(), fresh)
                time.sleep(.1)
            else:
                raise AssertionError('fresh editor window missing')
        assert screenshot('after-second-quit')[0] == empty, 'fresh editor window survived'
        assert all(p['cleanup'] == dict(forced=False, exit=0, running=False) for p in result['processes'])
        closing, driver = driver, None
        closing.close()
        assert PEER.digest(fixture.original) == NATIVE.FIXTURE_SHA and PEER.digest(fixture.donor) == DONOR_SHA
        assert PEER.digest(editor) == result['binarySha256'] and PEER.digest(example) == result['exampleSha256']
        assert all(PEER.digest(ROOT / f) == sha for f, sha in result['sourceHashes'].items())
        result.update(status='PASS', formsEditing='PASS', inputInjection='OS_EVENTS_SENT', immutableInputsFinal=True)
    except BaseException:
        result['error'] = traceback.format_exc()
        raise
    finally:
        try:
            if driver is not None:
                closing, driver = driver, None
                closing.close()
        except BaseException:
            result.update(status='FAIL', cleanupError=traceback.format_exc())
            raise
        finally:
            (run / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
            print(f"{result['status']}: {run}; scope={result['scope']}")


def self_test():
    from types import SimpleNamespace
    from unittest.mock import patch

    def refuses(call):
        try:
            call()
        except (AssertionError, KeyError, ValueError):
            return
        raise AssertionError('negative control was accepted')

    allowed = [('initialize', {}), ('resources/read', {'uri': STATE}),
               ('tools/call', {'name': 'snapshot', 'arguments': {}}),
               ('tools/call', {'name': 'editor_quit', 'arguments': {}})]
    assert all(allowed_request(*value) for value in allowed)
    for method, params in [('tools/call', {'name': 'save', 'arguments': {'path': '/tmp/no'}}),
                           ('tools/call', {'name': 'snapshot', 'arguments': {'extra': True}}),
                           ('resources/read', {'uri': 'resource://other'}), ('initialize', {'extra': True})]:
        peer = ObservationPeer(None, None)
        refuses(lambda: peer.rpc(method, params))

    for case in json.loads((FIXTURES / 'manifest.json').read_text())['cases']:
        compressed = (FIXTURES / case['file']).read_bytes()
        assert hashlib.sha256(compressed).hexdigest() == case['compressedSha256']
        rgb = zlib.decompress(compressed)
        assert hashlib.sha256(rgb).hexdigest() == case['rgbSha256']
        width, height, top = case['width'], case['height'], case['sourceTop']
        anchors = EXPANDER if case.get('anchor') == 'expander' else ANCHORS
        actual = source_top(rgb, width, height, anchors)
        assert actual == case['sourceTop'], f"recorded source anchor mismatch for {case['file']}: expected {case['sourceTop']}, got {actual}"
        assert source_top(rgb[width * 3:] + rgb[:width * 3], width, height, anchors) == top - 1
        refuses(lambda: source_top(rgb * 2, width, height * 2, anchors))
        for x0, x1, rows, offset, expected in anchors:
            for i in (0, len(expected) // 2, len(expected) - 1):
                row, column = divmod(i, (x1 - x0) * 3)
                at = ((top + offset + row) * width + x0) * 3 + column
                for change, found in ((-3, None), (-2, top), (2, top), (3, None)):
                    changed = bytearray(rgb)
                    changed[at] = expected[i] + change
                    assert source_top(changed, width, height, anchors) == found, 'only dithering may change a label'

    image = bytearray(3 * 6 * 3)
    image[(4 * 3 + 1) * 3:(4 * 3 + 2) * 3] = b'\x12\x34\x56'
    specs = ((1, 2, 1, 0, b'\x12\x34\x56'),)
    assert source_top(bytes(image), 3, 6, specs) == 4
    assert source_top(bytes(54), 3, 6, specs) is None
    image[(2 * 3 + 1) * 3:(2 * 3 + 2) * 3] = b'\x12\x34\x56'
    refuses(lambda: source_top(bytes(image), 3, 6, specs))
    with patch.dict(settled_source_anchor.__globals__, source_top=lambda _: 100):
        anchor = settled_source_anchor(lambda: (b'', {'file': 'stable'}), lambda: None, time.monotonic() + 2)
        assert anchor.top == 100
    from itertools import cycle
    moving = cycle((100, 101))
    with patch.dict(settled_source_anchor.__globals__, source_top=lambda _: next(moving)):
        try:
            settled_source_anchor(lambda: (b'', {}), lambda: None, time.monotonic() + .7)
        except TimeoutError as error:
            assert 'did not settle' in str(error)
        else:
            raise AssertionError('moving source controls were accepted')

    plain = bytes(1600 * 20 * 3)
    hovered = bytearray(plain)
    hovered[(10 * 1600 + 10) * 3] = 1

    def pressed(frames, top=None, tops=()):
        events, frames, tops = [], iter(frames), iter(tops)
        driver = SimpleNamespace(move=lambda x, y: events.append(('move', x, y)),
                                 click=lambda x, y: events.append(('click', x, y)))

        def capture():
            events.append('capture')
            return next(frames)

        # The deadline is reached after the third capture.
        with patch.object(time, 'monotonic', side_effect=(0, 4, 8, 12)), \
                patch.dict(press_control.__globals__, source_top=lambda _: next(tops)):
            try:
                press_control(driver, capture, plain, 10, 10, top)
            except AssertionError as error:
                assert 'refusing to press' in str(error)
        return events

    move, click = ('move', 10, 10), ('click', 10, 10)
    assert pressed([plain, plain, hovered]) == [move, 'capture', 'capture', 'capture', click]
    assert pressed([plain] * 3) == [move] + ['capture'] * 3
    assert pressed([hovered] * 2, 100, [None, 100]) == [move, 'capture', 'capture', click]
    assert pressed([hovered] * 3, 100, [61] * 3) == [move] + ['capture'] * 3

    def lookup(symbol):
        return {ord('a'): (38, (ord('a'), ord('A'))), ord('A'): (38, (ord('a'), ord('A'))),
                ord('_'): (20, (ord('-'), ord('_')))}.get(symbol, (0, (0, 0)))

    assert ascii_key_plan('aA_', lookup) == (KeyStroke(38, False), KeyStroke(38, True), KeyStroke(20, True))
    refuses(lambda: ascii_key_plan('?', lookup))
    refuses(lambda: ascii_key_plan('日本語', lookup))
    blank = bytes(1600 * 50 * 3)
    refuses(lambda: path_text_change(blank, blank))
    outside = bytearray(blank)
    outside[0:3] = b'\xff\xff\xff'
    refuses(lambda: path_text_change(blank, outside))
    inside = bytearray(blank)
    inside[(30 * 1600 + 60) * 3:(30 * 1600 + 60) * 3 + 3] = b'\xff\xff\xff'
    assert path_text_change(blank, inside)['changedBounds'] == [60, 30, 61, 31]
    caret = bytearray(inside)
    for y in range(28, 43):
        start = (y * 1600 + 60) * 3
        caret[start:start + 6] = bytes((192, 222, 255)) * 2
    refuses(lambda: path_text_change(inside, caret))
    refuses(lambda: path_text_change(caret, inside))
    assert not has_path_selection(caret)
    selected = bytearray(caret)
    for x in (80, 300):
        start = (30 * 1600 + x) * 3
        selected[start:start + 3] = bytes((0, 92, 128))
    assert has_path_selection(selected)

    class FocusServer:
        def __init__(self):
            self.pid = ctypes.c_ulong(321)
            self.child, self.pointer = 20, [180, 35, 180, 35, 0]
            self.property_shape, self.geometry = [6, 32, 1, 0], [10, 0, 0, 1440, 900, 0, 24]
            self.focus, self.ignore_focus, self.freed, self.focus_calls = 1, False, 0, []

        def XDefaultRootWindow(self, connection):
            return 10

        def XQueryPointer(self, connection, root, returned_root, child, *outputs):
            for output, value in zip((returned_root, child, *outputs), [10, self.child, *self.pointer]):
                output._obj.value = value
            return 1

        def XInternAtom(self, *args):
            return 99

        def XGetWindowProperty(self, *args):
            for output, value in zip(args[7:], [*self.property_shape, ctypes.addressof(self.pid)]):
                output._obj.value = value
            return 0

        def XFree(self, data):
            assert data.value == ctypes.addressof(self.pid)
            self.freed += 1

        def XGetGeometry(self, connection, window, *outputs):
            for output, value in zip(outputs, self.geometry):
                output._obj.value = value
            return 1

        def XGetInputFocus(self, connection, focus, revert):
            focus._obj.value = self.focus
            return 1

        def XSetInputFocus(self, connection, window, revert, timestamp):
            self.focus_calls.append(window)
            if not self.ignore_focus:
                self.focus = window
            return 1

        def XSync(self, *args):
            return 0

    proc = SimpleNamespace(pid=321, poll=lambda: None)
    for case in ['owned', 'wrong-pid', 'wrong-type', 'wrong-format', 'extra-item', 'trailing-data',
                 'root-child', 'missing-child', 'moved-pointer', 'wrong-geometry', 'focus-ignored', 'exited']:
        server = FocusServer()
        input_owner = object.__new__(OwnedXTest)
        input_owner.result, input_owner.connection, input_owner.x11 = {}, 1, server
        input_owner.held_keys, input_owner.held_buttons, input_owner.journal = set(), set(), io.StringIO()
        if case == 'wrong-pid':
            server.pid.value = 322
        if case in ['wrong-type', 'wrong-format', 'extra-item', 'trailing-data']:
            index, value = {'wrong-type': (0, 31), 'wrong-format': (1, 8), 'extra-item': (2, 2),
                            'trailing-data': (3, 4)}[case]
            server.property_shape[index] = value
        if case in ['root-child', 'missing-child']:
            server.child = 10 if case == 'root-child' else 0
        if case == 'moved-pointer':
            server.pointer[0] += 1
        if case == 'wrong-geometry':
            server.geometry[3] -= 1
        server.ignore_focus = case == 'focus-ignored'
        current_proc = SimpleNamespace(pid=321, poll=lambda: 0) if case == 'exited' else proc
        with patch('time.sleep', lambda _: None):
            if case == 'owned':
                assert input_owner.focus_at(current_proc, 180, 35) == 20
                assert server.focus_calls == [20] and server.freed == 1
                assert input_owner.result['nativeFocus'][0]['focusBefore'] == 1
            else:
                refuses(lambda: input_owner.focus_at(current_proc, 180, 35))
                assert server.focus_calls == ([20] if case == 'focus-ignored' else [])
                assert server.freed == (0 if case in ['root-child', 'missing-child', 'moved-pointer', 'exited'] else 1)
        input_owner.journal.close()

    def settle():
        events.append('reply')
        assert events.count('reply') < stop

    for stop in (1, 2, 3):
        events = []
        driver = object.__new__(OwnedXTest)
        driver.move = lambda x, y: events.append((x, y))
        driver.button = lambda button, down: events.append((button, down)) is None
        with patch('time.sleep', lambda _: None):
            if stop < 3:
                refuses(lambda: driver.click(568, 35, settle=settle))
            else:
                driver.click(568, 35, settle=settle)
        assert events == [(568, 35), 'reply'] + ([] if stop == 1 else [(1, True), 'reply', (1, False)])
    for stop in (1, 2, 3):
        events = []
        driver = object.__new__(OwnedXTest)
        driver.key = lambda code, down: events.append((code, down)) is None
        characters = [KeyStroke(38, True), KeyStroke(12, False)]
        if stop < 3:
            refuses(lambda: driver.type_path(50, characters, settle))
        else:
            driver.type_path(50, characters, settle)
        assert events == [(50, True), (38, True), (38, False), (50, False), 'reply'] + (
            [] if stop == 1 else [(12, True), (12, False), 'reply'])
    sent = []

    def failed_send(code, down):
        sent.append((code, down))
        return not (code == 38 and down)

    refuses(lambda: key_chord(failed_send, (37, 38)))
    assert sent == [(37, True), (38, True), (38, False), (37, False)]
    sent.clear()

    def failed_release(code, down):
        sent.append((code, down))
        return not (code == 38 and not down)

    refuses(lambda: key_chord(failed_release, (37, 38)))
    assert sent[-2:] == [(38, False), (37, False)]

    baseline = dict(model={'sources': [{'guid': 'mesh-guid-0', 'data': {'clipGuids': [], 'invertClippingMask': False}},
                                       {'guid': 'donor', 'data': {'clipGuids': ['untouched']}}]},
                    values={'parameter': 0}, documentFormat='live2d.cmo3', revision=1, modified=False,
                    history=dict(count=0, limit=100, position=0, revision=1,
                                 states=[dict(applied=True, current=True, index=0, label='')]))
    assert_document(baseline, expected_document(baseline, False, 1, 0, 0, False))
    applied = expected_document(baseline, True, 2, 1, 1, True)
    assert applied['model']['sources'][1] == baseline['model']['sources'][1]
    assert applied['model']['sources'][0]['data'] == dict(clipGuids=['mesh-guid-1'], invertClippingMask=True)
    assert applied['history'] == dict(count=1, limit=100, position=1, revision=2, states=[
        dict(applied=True, current=False, index=0, label=''),
        dict(applied=True, current=True, index=1, label='live2d.source.set')])
    for change in ['extra-model', 'two-edits', 'undo-position', 'fresh-history']:
        expected = expected_document(baseline, False, 3, 1, 0, False) if change == 'undo-position' else applied
        if change == 'fresh-history':
            expected = expected_document(baseline, True, 1, 0, 0, False)
        actual = copy.deepcopy(expected)
        if change == 'extra-model':
            actual['model']['sources'][1]['data']['clipGuids'] = []
        elif change == 'two-edits':
            actual['history']['count'] = 2
        elif change == 'undo-position':
            actual['history']['position'] = 1
        else:
            actual['history']['states'].append(dict(index=1, label='unexpected'))
        refuses(lambda: assert_document(actual, expected))

    xml = b"<root><CArtMeshSource xs.id='mesh0'><int-array xs.n='indices'>0 1 2</int-array></CArtMeshSource><Opaque>keep</Opaque></root>"
    inserted = b'''<b xs.n='invertClippingMask'>true</b><carray_list xs.n='clipGuidList' count='1'><CArtMeshGuid uuid="mesh-guid-1"/></carray_list>'''
    edited_xml = xml.replace(b'</CArtMeshSource>', inserted + b'</CArtMeshSource>')
    entries = [(['main.xml', 'main_xml'], 1, b'flags', b'reserved', b'compressed'),
               (['opaque.bin', ''], 2, b'flags', b'reserved', b'payload')]
    preserved_container(entries, xml, entries, edited_xml)
    refuses(lambda: preserved_container(entries, xml, entries, edited_xml.replace(b'mesh-guid-1', b'mesh-guid-3')))
    refuses(lambda: preserved_container(entries, xml, entries, edited_xml.replace(b'keep', b'changed')))
    damaged = copy.deepcopy(entries)
    damaged[1] = (*damaged[1][:-1], b'changed')
    refuses(lambda: preserved_container(entries, xml, damaged, edited_xml))
    donor_xml = xml.replace(b'<Opaque>', b"<CArtMeshSource xs.id='mesh2'><s>donor</s></CArtMeshSource><Opaque>")
    donor_edited = donor_xml.replace(b'</CArtMeshSource>', inserted + b'</CArtMeshSource>', 1).replace(b'donor', b'changed')
    refuses(lambda: preserved_container(entries, donor_xml, entries, donor_edited))

    with tempfile.TemporaryDirectory(prefix='forms-self-test-') as temporary:
        out = Path(temporary)
        with patch.dict(os.environ, {'GITHUB_ACTIONS': 'false'}), contextlib.redirect_stdout(io.StringIO()):
            refuses(lambda: verify(Path('not-launched'), Path('not-launched'), out))
        results = list(out.rglob('result.json'))
        assert len(results) == 1
        result = json.loads(results[0].read_text())
        assert result['status'] == 'FAIL' and result['formsEditing'] == result['inputInjection'] == 'NOT_RUN'
        assert 'hosted Linux CI only' in result['error'] and result['inputCleanup']['connectionClosed']
    print('PASS: Forms oracle, anchors, focus, path entry, key releases, read-only policy and setup failure self-checks')


def main():
    parser = argparse.ArgumentParser(description='Verify bounded production Forms editing through owned Linux XTest input.')
    parser.add_argument('--editor', type=Path)
    parser.add_argument('--example', type=Path)
    parser.add_argument('--out', type=Path)
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test:
        self_test()
    else:
        if not all((args.editor, args.example, args.out)):
            parser.error('--editor, --example and --out are required')
        verify(args.editor.resolve(), args.example.resolve(), args.out.resolve())


if __name__ == '__main__':
    main()
