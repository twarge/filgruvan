"""Run the sharing UI against controlled responses in a fresh Chromium profile."""
import os
import shutil
import subprocess
import tempfile
import threading
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

browser = (os.environ.get("CHROME") or shutil.which("chromium") or shutil.which("google-chrome")
           or "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
# A browser asks for all modules at once, and more than this wait is refused.
ThreadingHTTPServer.request_queue_size = 64
root = Path(__file__).resolve().parents[1] / "server"
with tempfile.TemporaryDirectory() as staging, tempfile.TemporaryDirectory() as profile:
    site = Path(staging)
    shutil.copytree(root / "web", site / "assets")
    shutil.copy(root / "tests/sharing.html", site)
    handler = partial(SimpleHTTPRequestHandler, directory=site)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            result = subprocess.run([
                browser, "--headless", "--no-first-run", "--disable-background-networking",
                f"--user-data-dir={profile}", "--virtual-time-budget=8000", "--dump-dom",
                f"http://127.0.0.1:{server.server_port}/sharing.html",
            ], capture_output=True, text=True, timeout=40)
        finally:
            server.shutdown()
        if result.returncode or "<body>PASS sharing and reconnect</body>" not in result.stdout:
            raise SystemExit(result.stderr + result.stdout)
        print("PASS sharing and reconnect")
