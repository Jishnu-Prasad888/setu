# The window of `setu align`: one line runs over the tablet and the screen next
# to it, and follows the mouse on both. Holding the button moves the line on
# the screen under the mouse only; letting go says "these two spots meet".
#
# That is printed as "<screen> <side> <place along that screen> <place along
# the tablet>", both places from 0 to 1. setu moves the tablet's screen and
# answers with a line of JSON: a "note" if there is no room, or the "screens"
# as they are now.
import json
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

LINE = 5
# Less movement than this with the button held is a click, not a drag.
DRAG = 4
ARROWS = {
    Gdk.KEY_Left: "left",
    Gdk.KEY_Right: "right",
    Gdk.KEY_Up: "above",
    Gdk.KEY_Down: "below",
}
DONE = (Gdk.KEY_Escape, Gdk.KEY_Return, Gdk.KEY_KP_Enter)
# Plain widgets with colors: drawing by hand would need python3-gi-cairo.
CSS = b"""
.back { background: #081445; }
.line { background: #59ffd9; }
.title { color: white; font-size: 30px; font-weight: bold; }
.text { color: white; font-size: 19px; }
.note { color: #ffd959; font-size: 20px; font-weight: bold; }
"""
HELP = (
    "Hold the mouse button and move until the two green lines meet, then let go.\n"
    "Tablet on another side? Press that arrow key. Press Enter when done."
)


def styled(widget, name):
    widget.get_style_context().add_class(name)
    return widget


def clamp(value, low, high):
    return max(low, min(high, value))


def facing(screen, tablet):
    """The side of `screen` that the tablet's screen touches, or None."""
    if tablet["x"] == screen["x"] + screen["w"]:
        return "right"
    if tablet["x"] + tablet["w"] == screen["x"]:
        return "left"
    if tablet["y"] + tablet["h"] == screen["y"]:
        return "above"
    if tablet["y"] == screen["y"] + screen["h"]:
        return "below"
    return None


class View(Gtk.EventBox):
    """What one screen shows: the line, and on the computer some help."""

    def __init__(self):
        super().__init__()
        styled(self, "back")
        self.set_above_child(True)  # the labels must not swallow clicks
        self.fixed = Gtk.Fixed()
        self.add(self.fixed)
        self.line = styled(Gtk.Box(), "line")
        self.fixed.put(self.line, 0, 0)
        self.words = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        self.fixed.put(self.words, 0, 0)
        self.labels = [styled(Gtk.Label(), n) for n in ("title", "text", "note")]
        for label in self.labels:
            label.set_line_wrap(True)
            label.set_justify(Gtk.Justification.CENTER)
            self.words.pack_start(label, False, False, 0)

    def place(self, widget, x, y, w, h):
        widget.set_size_request(int(w), int(h))
        self.fixed.move(widget, int(x), int(y))

    def draw(self, w, h, level, at, messages):
        """The line `at` pixels into this screen; off if that is outside it."""
        length = h if level else w
        # Not hidden: a hidden widget keeps its old size.
        self.line.set_opacity(1 if 0 <= at < length else 0)
        start = clamp(at - LINE // 2, 0, length - LINE)
        self.place(self.line, *((0, start, w, LINE) if level else (start, 0, LINE, h)))
        for label, message in zip(self.labels, messages):
            label.set_text(message)
        # Keep the words clear of a level line.
        top = 0.62 if level and at < h * 0.5 else 0.2
        self.place(self.words, w * 0.1, h * top, w * 0.8, -1)


class Align:
    def __init__(self, screens):
        self.screens = {s["name"]: s for s in screens}
        self.tablet = next(s for s in screens if s["tablet"])
        others = [s for s in screens if not s["tablet"]]
        # The screen the tablet is next to, and on which side of it.
        self.beside = next((s for s in others if facing(s, self.tablet)), others[0])
        self.side = facing(self.beside, self.tablet) or "right"
        start, size = self.axis()
        # Where the line is on the desktop, and while dragging, where it is
        # on the screen that is being dragged.
        self.at = self.tablet[start] + self.tablet[size] / 2
        self.drag = None  # (screen, place, where the button went down)
        self.note = ""
        self.views = {}

    @property
    def level(self):
        return self.side in ("left", "right")

    def axis(self):
        return ("y", "h") if self.level else ("x", "w")

    def show(self):
        display = Gdk.Display.get_default()
        self.count = display.get_n_monitors()
        monitors = {}
        for i in range(self.count):
            g = display.get_monitor(i).get_geometry()
            monitors[(g.x, g.y)] = i
        for s in self.screens.values():
            index = monitors.get((s["x"], s["y"]))
            if index is None:
                sys.exit("could not find %s among the desktop's screens" % s["name"])
            window = Gtk.Window(title="Setu: line up screens")
            window.set_decorated(False)
            window.add(self.view(s))
            window.connect("key-press-event", self.key)
            window.connect("destroy", Gtk.main_quit)
            window.fullscreen_on_monitor(Gdk.Screen.get_default(), index)
            window.show_all()
        Gdk.Screen.get_default().connect("monitors-changed", self.monitors)

    def monitors(self, *_):
        # Moving the tablet's screen is expected; losing one is the end.
        if Gdk.Display.get_default().get_n_monitors() != self.count:
            Gtk.main_quit()

    def view(self, s):
        view = View()
        view.add_events(
            Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.BUTTON_RELEASE_MASK
        )
        view.connect("motion-notify-event", self.move, s)
        view.connect("button-press-event", self.press, s)
        view.connect("button-release-event", self.release, s)
        # Not from inside the layout that is still going on.
        view.connect("size-allocate", lambda *_: GLib.idle_add(self.update))
        self.views[s["name"]] = view
        return view

    def update(self):
        start, _ = self.axis()
        for name, view in self.views.items():
            s = self.screens[name]
            dragged = self.drag and self.drag[0] is s
            at = self.drag[1] if dragged else self.at - s[start]
            title = "Let go when the lines meet" if self.drag else "Is it one line?"
            words = ("", "", "") if s["tablet"] else (title, HELP, self.note)
            view.draw(s["w"], s["h"], self.level, at, words)
        return False

    def local(self, event, s):
        """How far into `s` the mouse is, along the edge the screens share."""
        _, size = self.axis()
        return clamp(event.y if self.level else event.x, 0, s[size] - 1)

    def move(self, _view, event, s):
        start, _ = self.axis()
        at = self.local(event, s)
        if self.drag:
            self.drag = (s, at, self.drag[2])
        else:
            self.at = s[start] + at
        self.update()

    def press(self, _view, event, s):
        if event.button != 1:
            return
        start, size = self.axis()
        at = self.local(event, s)
        self.at = s[start] + at
        self.drag = (s, at, at)
        if not s["tablet"]:
            self.beside = s
        # The line to meet has to be on the other screen.
        other = self.beside if s["tablet"] else self.tablet
        self.at = clamp(self.at, other[start], other[start] + other[size] - 1)
        self.update()

    def release(self, _view, event, s):
        if event.button != 1 or not self.drag:
            return
        start, size = self.axis()
        _, at, down = self.drag
        if abs(at - down) < DRAG:
            self.at = s[start] + at
            self.drag = None
            self.update()
            return
        other = self.beside if s["tablet"] else self.tablet
        spots = {s["name"]: at / s[size], other["name"]: (self.at - other[start]) / other[size]}
        self.submit(spots[self.beside["name"]], spots[self.tablet["name"]])

    def submit(self, along_screen, along_tablet):
        print(
            "%s %s %.5f %.5f" % (self.beside["name"], self.side, along_screen, along_tablet),
            flush=True,
        )
        # A moment at most; the line stays on meanwhile.
        answer = sys.stdin.readline()
        if not answer:
            Gtk.main_quit()
            return
        answer = json.loads(answer)
        self.drag = None
        self.note = answer.get("note", "")
        for s in answer.get("screens", []):
            if s["name"] in self.screens:
                self.screens[s["name"]].update(s)
        if not self.note:
            start, size = self.axis()
            self.at = self.beside[start] + self.beside[size] * along_screen
        self.update()

    def key(self, _window, event):
        if event.keyval in DONE:
            Gtk.main_quit()
        elif event.keyval in ARROWS and not self.drag:
            before, self.side = self.side, ARROWS[event.keyval]
            if self.side != before:
                self.submit(0.5, 0.5)
                if self.note:
                    self.side = before
                    self.update()


def load_style():
    css = Gtk.CssProvider()
    css.load_from_data(CSS)
    Gtk.StyleContext.add_provider_for_screen(
        Gdk.Screen.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    )


if __name__ == "__main__":
    # XWayland has its own idea of where screens are.
    Gdk.set_allowed_backends("wayland")
    if not Gtk.init_check([])[0]:
        sys.exit("needs a Wayland desktop session")
    load_style()
    align = Align(json.loads(sys.argv[1]))
    align.show()
    Gtk.main()
