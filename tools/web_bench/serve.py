#!/usr/bin/env python3
"""Serves web builds side by side with the measuring script in front, for comparisons on a busy machine.

    python3 tools/web_bench/serve.py now=dist before=/tmp/old_dist

Open http://127.0.0.1:8791/now/ and /before/ in turns, several rounds each, and run `await vtb.bench()` in the
console. The processor time per frame hardly depends on other programs; compare medians of the rounds.
"""

import http.server
import pathlib
import sys

HOOK = pathlib.Path(__file__).with_name("hook.js")
PORT = 8791


class Handler(http.server.SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    builds: dict[str, pathlib.Path] = {}

    def log_message(self, *args):
        pass

    def end_headers(self):
        # Lets the page use the sampling profiler of Chromium.
        self.send_header("Document-Policy", "js-profiling")
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def translate_path(self, path):
        name, _, rest = path.lstrip("/").partition("/")
        root = self.builds.get(name)
        if root is None:
            return str(HOOK.parent / "missing")
        self.directory = str(root)
        return super().translate_path("/" + rest)

    def do_GET(self):
        path = self.path.split("?")[0]
        root = self.builds.get(path.strip("/"))
        if path == "/hook.js":
            self.reply("text/javascript", HOOK.read_bytes())
        elif root is not None and path.endswith("/"):
            page = (root / "index.html").read_text(encoding="utf-8")
            self.reply("text/html; charset=utf-8", page.replace("<head>", '<head><script src="/hook.js"></script>', 1).encode())
        else:
            super().do_GET()

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    for arg in sys.argv[1:]:
        name, _, folder = arg.partition("=")
        root = pathlib.Path(folder).resolve()
        if not name or not (root / "index.html").is_file():
            sys.exit(f"'{arg}' is not <name>=<folder with index.html>")
        Handler.builds[name] = root
    if not Handler.builds:
        sys.exit(__doc__)
    for name in Handler.builds:
        print(f"http://127.0.0.1:{PORT}/{name}/", flush=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
