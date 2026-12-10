#!/usr/bin/env python3
"""One Twring turn: the owner's words on stdin, Jarvis's answer streamed to stdout.

The Twring connector runs this once per turn (``--command``) and speaks stdout as it arrives.
It only forwards to the running Jarvis dashboard (``POST /api/twring/turn``), so calls share
Jarvis's models, tools, memory and permissions. Standard library only, for a fast start.

Where Jarvis is: JARVIS_URL (+ JARVIS_RS_SERVER_TOKEN) when set, else what the running
Jarvis wrote in <data>/server.json (the desktop app takes a new port each run; data is
JARVIS_RS_DATA or ~/.local/share/jarvis-rs), else http://127.0.0.1:8766 with the token
from the project's .env.
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OFFLINE = "Jarvis isn't running on the computer right now. Start it, then call again."


def env_file_value(name: str) -> str:
    try:
        for line in (ROOT / ".env").read_text(encoding="utf-8").splitlines():
            key, _, value = line.partition("=")
            if key.strip() == name:
                return value.strip().strip("'\"")
    except OSError:
        pass
    return ""


def running_server() -> tuple[str, str]:
    """(url, token) the running Jarvis wrote for us; empty when there is none."""
    data = Path(os.environ.get("JARVIS_RS_DATA") or Path.home() / ".local/share/jarvis-rs")
    try:
        found = json.loads((data / "server.json").read_text(encoding="utf-8"))
        return str(found.get("url") or ""), str(found.get("token") or "")
    except (OSError, ValueError, AttributeError):
        return "", ""


def where() -> tuple[str, str]:
    token = os.environ.get("JARVIS_RS_SERVER_TOKEN") or env_file_value("JARVIS_RS_SERVER_TOKEN")
    if os.environ.get("JARVIS_URL"):
        return os.environ["JARVIS_URL"], token
    url, written = running_server()
    if url:
        return url, written
    port = os.environ.get("JARVIS_PORT") or "8766"
    return f"http://127.0.0.1:{port}", token


def main() -> int:
    text = sys.stdin.read().strip()
    if not text:
        return 0
    url, token = where()
    url = url.rstrip("/")
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(
        f"{url}/api/twring/turn",
        data=json.dumps({"text": text}).encode("utf-8"),
        headers=headers,
        method="POST",
    )
    out = sys.stdout.buffer
    try:
        # Long tool runs are fine: the connector keeps the call alive and caps a turn itself.
        with urllib.request.urlopen(request, timeout=600) as response:
            while chunk := response.read1(4096):
                out.write(chunk)
                out.flush()
    except urllib.error.HTTPError as exc:
        print(f"Jarvis refused the call turn (HTTP {exc.code}).", file=sys.stderr)
        out.write(b"Jarvis couldn't take that turn. Check the dashboard on the computer.")
        return 0
    except (urllib.error.URLError, ConnectionError, TimeoutError) as exc:
        print(f"Jarvis unreachable at {url}: {exc}", file=sys.stderr)
        out.write(OFFLINE.encode())
        return 0
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:  # Twring stopped the turn (the caller talked over Jarvis)
        sys.exit(0)
