#!/usr/bin/python3 -I
"""Use the compositor's screenshot portal on Wayland and scrot on X11."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from gi.repository import Gio, GLib


def portal():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    service = "org.freedesktop.portal.Desktop"
    loop = GLib.MainLoop()
    result = []

    def response(connection, sender, path, interface, signal, params):
        if path == request:
            result.append(params.unpack())
            loop.quit()

    bus.signal_subscribe(service, "org.freedesktop.portal.Request", "Response",
                         None, None, Gio.DBusSignalFlags.NONE, response)
    request, = bus.call_sync(
        service, "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot", "Screenshot",
        GLib.Variant("(sa{sv})", ("", {"interactive": GLib.Variant("b", True)})),
        GLib.VariantType.new("(o)"), Gio.DBusCallFlags.NONE, 15000, None
    ).unpack()
    GLib.timeout_add_seconds(180, loop.quit)
    loop.run()
    if not result or result[0][0] == 1:
        sys.exit(2)
    code, values = result[0]
    if code:
        sys.exit("El portal no pudo realizar la captura.")
    path = Gio.File.new_for_uri(values["uri"]).get_path()
    if not path or not Path(path).is_file():
        sys.exit("El portal no entregó una imagen local.")
    return path


def x11():
    folder = Path(GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_PICTURES)
                  or Path.home() / "Pictures") / "KGen"
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=folder, prefix="KGen-", suffix=".png",
                                     delete=False) as output:
        path = Path(output.name)
    try:
        # scrot draws the pointer only with --pointer, which we never pass.
        result = subprocess.run(["scrot", "-o", "-s", path.name], cwd=folder,
                                capture_output=True, text=True)
        if result.returncode and result.stderr.strip() and "cancel" not in result.stderr.lower():
            sys.exit(result.stderr.strip())
        if result.returncode or not path.exists() or not path.stat().st_size:
            sys.exit(2)
        return path
    finally:
        if path.exists() and not path.stat().st_size:
            path.unlink()


print(portal() if os.environ.get("WAYLAND_DISPLAY") else x11())
