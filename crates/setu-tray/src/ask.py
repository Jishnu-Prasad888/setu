# The tray's question about a tablet it hasn't seen before. The exit status is
# the answer: 10 yes, 11 no; anything else means it wasn't answered.
import sys

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk  # noqa: E402

name = sys.argv[1]
dialog = Gtk.MessageDialog(
    message_type=Gtk.MessageType.QUESTION,
    text="Turn on USB tethering automatically?",
)
dialog.format_secondary_text(
    "%s was plugged in.\n\nIf you choose Yes, Setu turns on USB tethering on it "
    "whenever you plug it into this computer." % name
)
dialog.add_button("No", Gtk.ResponseType.NO)
dialog.add_button("Yes", Gtk.ResponseType.YES)
dialog.set_title("Setu: new tablet")
dialog.set_position(Gtk.WindowPosition.CENTER)
dialog.set_keep_above(True)

answer = dialog.run()
sys.exit({Gtk.ResponseType.YES: 10, Gtk.ResponseType.NO: 11}.get(answer, 0))
