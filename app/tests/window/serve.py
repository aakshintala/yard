"""A console for the real-window replay: serves yard/console/fixtures over plain HTTP.

    python3 serve.py PORT

Reads answer from the fixtures, a thread (`/api/topics/<n>`) from `threads/<n>.json`; writes
and anything else get 404 with `{}`.
"""
import http.server
import os
import re
import sys

FIXTURES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../yard/console/fixtures")


class Console(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?")[0]
        thread = re.fullmatch(r"/api/topics/(\d+)", path)
        if thread:
            file = f"{FIXTURES}/threads/{thread.group(1)}.json"
        elif path.startswith("/api/"):
            file = f"{FIXTURES}/{path[5:]}.json"
        else:
            file = ""
        found = os.path.isfile(file)
        body = open(file, "rb").read() if found else b"{}"
        self.send_response(200 if found else 404)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_POST = do_PUT = do_DELETE = do_GET

    def log_message(self, *_):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Console).serve_forever()
