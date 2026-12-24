#!/usr/bin/env python3
"""Install Godot (MIT) for Jarvis's game studio, without root.

    python3 scripts/install_godot.py                 the engine and the Linux and web export templates
    python3 scripts/install_godot.py --list          names and sizes only
    python3 scripts/install_godot.py --dir FOLDER    another folder (default: ~/my-ai/studio/godot)

The official export templates are one archive of 1.35 GB; only the two that are needed are
read out of it. A file is kept only if its SHA-256 is right. Needs curl.
"""
import argparse
import hashlib
import io
import subprocess
import sys
import zipfile
from pathlib import Path

VERSION = "4.8-stable"
BASE = f"https://github.com/godotengine/godot/releases/download/{VERSION}/Godot_v{VERSION}_"
ENGINE, TEMPLATES = BASE + "linux.x86_64.zip", BASE + "export_templates.tpz"
#: where it lies in its archive -> (archive, the file here, bytes, SHA-256)
FILES = {
    f"Godot_v{VERSION}_linux.x86_64": (ENGINE, "godot", 138918352, "282e94c68452b889e85f8ce42bc08ddc3bab8fce0633c567ddd4856c02e1942a"),
    "templates/linux_release.x86_64": (TEMPLATES, "templates/linux_release.x86_64", 75827976, "b82e14a8372e07ac58abf333459175bbe2c156e2c66258390dcc7adb4900a535"),
    "templates/web_nothreads_release.zip": (TEMPLATES, "templates/web_nothreads_release.zip", 9705503, "db4f4b1b66353f7e33e0f190dc2e608e50970a1995e8ad9628e8d2852e57105a"),
}


def curl(url: str, *options: str) -> bytes:
    return subprocess.run(["curl", "-fsSL", "--retry", "5", *options, url], check=True, capture_output=True).stdout


class Remote(io.RawIOBase):
    """A file on a server that answers for parts of it, so one member of a big archive can be read."""

    def __init__(self, url: str):
        self.url, self.at = url, 0
        heads = curl(url, "-I").decode().lower().splitlines()
        self.size = int([h.split(":")[1] for h in heads if h.startswith("content-length:")][-1])

    def seekable(self):
        return True

    def readable(self):
        return True

    def tell(self):
        return self.at

    def seek(self, offset, whence=0):
        self.at = offset + (0, self.at, self.size)[whence]
        return self.at

    def readinto(self, buffer):
        end = min(self.at + len(buffer), self.size) - 1
        if end < self.at:
            return 0
        data = curl(self.url, "-r", f"{self.at}-{end}")
        if len(data) != end - self.at + 1:
            raise OSError("the server does not send parts of the file")
        buffer[: len(data)] = data
        self.at += len(data)
        return len(data)


def digest(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--dir", type=Path, default=Path.home() / "my-ai" / "studio" / "godot")
    args = parser.parse_args()
    if args.list:
        for _, name, size, _ in FILES.values():
            print(f"{name}  {size / 1e6:.0f} MB  MIT")
        return 0

    archives, failed = {}, 0
    for member, (url, name, _, right) in FILES.items():
        path = args.dir / name
        if path.is_file() and digest(path) == right:
            print(f"ok {name}")
            continue
        print(f"downloading {name}", flush=True)
        if url not in archives:
            archives[url] = zipfile.ZipFile(io.BufferedReader(Remote(url), 8 << 20))
        path.parent.mkdir(parents=True, exist_ok=True)
        part = path.with_name(path.name + ".part")
        part.write_bytes(archives[url].read(member))
        if right and digest(part) != right:
            part.unlink()
            print(f"failed {name}: wrong checksum, removed")
            failed += 1
            continue
        part.chmod(0o755 if not name.endswith(".zip") else 0o644)
        part.rename(path)
        print(f"ok {name}", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
