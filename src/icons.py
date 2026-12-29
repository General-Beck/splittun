"""Optional GTK bridge. Input comes from the local .desktop catalog, not HTTP paths."""
import json
import os
from pathlib import Path
import sys
import gi

gi.require_version("GdkPixbuf", "2.0")
from gi.repository import GdkPixbuf

theme = None
try:
    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk, Gdk
    display = Gdk.Display.get_default()
    if display:
        theme = Gtk.IconTheme.get_for_display(display)
except (ImportError, ValueError, RuntimeError):
    pass


def resolve(name):
    if os.path.isabs(name):
        return Path(name)
    if "/" in name or name in ("", ".", ".."):
        return None
    if theme and theme.has_icon(name):
        icon = theme.lookup_icon(name, None, 32, 1, Gtk.TextDirection.NONE, Gtk.IconLookupFlags(0))
        file = icon.get_file()
        if file and file.get_path():
            return Path(file.get_path())
    for root in (Path.home() / ".local/share", Path("/usr/local/share"), Path("/usr/share")):
        for size in ("32x32", "scalable", "48x48", "64x64", "128x128", "256x256", "512x512", "24x24", "16x16"):
            for ext in (".png", ".svg"):
                p = root / "icons/hicolor" / size / "apps" / (name + ext)
                if p.is_file():
                    return p
        for ext in (".png", ".svg", ".xpm"):
            p = root / "pixmaps" / (name + ext)
            if p.is_file():
                return p


result = {}
for app, name in json.load(sys.stdin).items():
    try:
        path = resolve(name)
        if not path or path.suffix.lower() not in (".png", ".svg", ".svgz", ".xpm", ".webp", ".ico"):
            continue
        if not path.is_file() or path.stat().st_size > 8388608:
            continue
        pix = GdkPixbuf.Pixbuf.new_from_file_at_scale(str(path), 32, 32, True)
        ok, png = pix.save_to_bufferv("png", [], [])
        if ok and len(png) <= 8192:
            result[app] = list(png)
    except Exception:
        continue
json.dump(result, sys.stdout, separators=(",", ":"))
