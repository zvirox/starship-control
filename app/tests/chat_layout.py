"""After npm run build, run xvfb-run -a python3 tests/chat_layout.py 1024 640.

Uses system PyGObject and WebKitGTK 4.1. The isolated webview loads the built
frontend with test IPC, never a real model, app, or desktop user profile.
"""

import functools
import http.server
from pathlib import Path
import sys
import threading

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2

HERE = Path(__file__).resolve().parent


def run(width, height):
    handler = functools.partial(http.server.SimpleHTTPRequestHandler,
                                directory=str(HERE.parent / "dist"))
    manager = WebKit2.UserContentManager()
    manager.add_script(WebKit2.UserScript.new(
        (HERE / "chat_layout.js").read_text(),
        WebKit2.UserContentInjectedFrames.TOP_FRAME,
        WebKit2.UserScriptInjectionTime.START, None, None,
    ))
    window = Gtk.Window()
    view = WebKit2.WebView(user_content_manager=manager,
                           web_context=WebKit2.WebContext.new_ephemeral())
    window.set_default_size(width, height)
    window.add(view)
    window.show_all()
    result = "FAIL timed out waiting for the chat test"

    def on_title(page, _):
        nonlocal result
        title = page.get_title() or ""
        if title.startswith(("FAIL ", "PASS ")):
            result = title
            Gtk.main_quit()

    view.connect("notify::title", on_title)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        view.load_uri(f"http://127.0.0.1:{server.server_port}/?window=main")
        GLib.timeout_add_seconds(25, Gtk.main_quit)
        Gtk.main()
        server.shutdown()
    print(result)
    return result.startswith(f"PASS {width} {height} ")


if __name__ == "__main__":
    sys.exit(0 if run(*map(int, sys.argv[1:])) else 1)
