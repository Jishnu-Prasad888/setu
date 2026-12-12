# The tray's "Tablet volume" window. A tray menu cannot hold a slider, so this
# is a small GTK window. While a tablet is connected with sound, setu sends
# what is written to the file to it, and writes what is changed on the tablet.
import os
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk  # noqa: E402

path = sys.argv[1]


def load():
    try:
        with open(path) as f:
            return max(0, min(100, int(f.read().strip())))
    except (OSError, ValueError):
        return 100


start = load()
# What the file held when last read or written here.
known = start


def show(value):
    label.set_text("Tablet volume: %d%%" % round(value))


def save(scale):
    global known
    show(scale.get_value())
    if round(scale.get_value()) == known:
        return  # moved by follow(), not by the user
    known = round(scale.get_value())
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path + ".new", "w") as f:
        f.write("%d\n" % known)
    os.replace(path + ".new", path)


def follow():
    global known
    now = load()
    if now != known:
        known = now
        scale.set_value(now)
    return True


window = Gtk.Window(title="Setu: tablet volume")
window.set_default_size(360, -1)
window.set_border_width(18)
window.set_position(Gtk.WindowPosition.CENTER)
window.set_icon_name("audio-volume-high")

box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
label = Gtk.Label(xalign=0)
show(start)
box.pack_start(label, False, False, 0)
scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
scale.set_value(start)
scale.set_digits(0)
scale.set_draw_value(False)
scale.connect("value-changed", save)
box.pack_start(scale, False, False, 0)
window.add(box)

GLib.timeout_add(300, follow)
window.connect("destroy", Gtk.main_quit)
window.show_all()
Gtk.main()
