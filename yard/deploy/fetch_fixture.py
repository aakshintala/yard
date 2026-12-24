"""One run of the real helper on a `fetch` yardd or a worker wrote, for the
Rust end-to-end test (src/worker/tests/deploys/token.rs): a temporary root and
GitHub served on localhost, so the token goes through the helper's own request
check and HTTP client. Usage: fetch_fixture.py <root holding request/request.json>.
Prints the helper's result and each Authorization header GitHub was sent."""

import http.server
import json
import os
from pathlib import Path
import sys
import threading
import urllib.parse

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_yard_update as fixtures  # noqa: E402

update = fixtures.update


def serve(github, sent):
    lists = {"/actions/runs": "workflow_runs", "/check-runs": "check_runs",
             "/status": "statuses", "/artifacts": "artifacts"}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            sent.add(self.headers.get("Authorization"))
            path = urllib.parse.urlsplit(self.path).path.removeprefix("/repos/owner/repo")
            key = next((key for end, key in lists.items() if path.endswith(end)), None)
            if path.endswith("/zip"):
                body = github.data
            elif key:
                items = github.pages(path, key)
                body = json.dumps({"total_count": len(items), key: items}).encode()
            else:
                body = json.dumps(github.get("/commits?" if path == "/commits" else path)).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main(root):
    os.umask(0o022)
    root = Path(root)
    (root / "builds").mkdir()
    commit = json.loads((root / "request/request.json").read_text())["commit"]
    github = fixtures.FakeGitHub(fixtures.archive(version=commit[:12]))
    github.commits = [{"sha": commit}]
    github.runs[0]["head_sha"] = commit
    github.artifacts[0]["workflow_run"]["head_sha"] = commit
    sent = set()
    server = serve(github, sent)

    def client(repo, token):
        real = update.GitHub(repo, token)
        real.base = f"http://127.0.0.1:{server.server_port}/repos/{repo}"
        return real

    fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
    settings = {"repo": "owner/repo", "platform": "linux", "request_uid": os.getuid()}
    update.Helper(fd, settings, uid=os.getuid()).run(client)
    server.shutdown()
    print(json.dumps({"result": json.loads((root / "result.json").read_text()),
                      "sent": sorted(sent)}))


if __name__ == "__main__":
    main(sys.argv[1])
