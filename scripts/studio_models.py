#!/usr/bin/env python3
"""The local studio's models (models/studio/models.json): list, download and check them.

    python3 scripts/studio_models.py                 download what is missing
    python3 scripts/studio_models.py --list          names, sizes, licences and links only
    python3 scripts/studio_models.py --check         check the files already here
    python3 scripts/studio_models.py --only image    only the image (or video, or sound) models
    python3 scripts/studio_models.py --dir FOLDER    another folder (default: ~/my-ai/studio/models)

Each file comes from a fixed revision and is kept only if its SHA-256 is right. A download
that was cut continues where it stopped. Needs curl.
"""
import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

MANIFEST = Path(__file__).resolve().parent.parent / "models" / "studio" / "models.json"


def right(path: Path, model: dict) -> bool:
    if not path.is_file() or path.stat().st_size != model["bytes"]:
        return False
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest() == model["sha256"]


def download(model: dict, folder: Path) -> str:
    """Empty when the file is in place, else what went wrong."""
    part = folder / (model["file"] + ".part")
    part.parent.mkdir(parents=True, exist_ok=True)
    if not part.exists() or part.stat().st_size < model["bytes"]:
        done = subprocess.run(["curl", "-fL", "--progress-bar", "--retry", "5", "-C", "-", "-o", str(part), model["url"]])
        if done.returncode != 0:
            return f"curl stopped with {done.returncode}; run this again to continue"
    if not right(part, model):
        part.unlink()
        return "wrong checksum, removed"
    part.rename(folder / model["file"])
    return ""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    what = parser.add_mutually_exclusive_group()
    what.add_argument("--list", action="store_true")
    what.add_argument("--check", action="store_true")
    parser.add_argument("--only", choices=["image", "video", "sound"])
    parser.add_argument("--dir", type=Path, default=Path.home() / "my-ai" / "studio" / "models")
    args = parser.parse_args()
    models = [m for m in json.loads(MANIFEST.read_text())["models"] if args.only in (None, m["kind"])]

    if args.list:
        for m in models:
            print(f"{m['file']}  {m['bytes'] / 1e9:.2f} GB  {m['license']}\n    {m['use']}\n    {m['url']}")
        print(f"total: {sum(m['bytes'] for m in models) / 1e9:.2f} GB")
        return 0

    missing = [m for m in models if not right(args.dir / m["file"], m)]
    for m in models:
        if m not in missing:
            print(f"ok {m['file']}")
    if args.check:
        for m in missing:
            print(f"missing or damaged: {m['file']}")
        return 1 if missing else 0

    args.dir.mkdir(parents=True, exist_ok=True)
    needed = sum(m["bytes"] for m in missing)
    if shutil.disk_usage(args.dir).free < needed:
        print(f"not enough space in {args.dir}: {needed / 1e9:.1f} GB needed")
        return 1
    failed = 0
    for m in missing:
        print(f"downloading {m['file']} ({m['bytes'] / 1e9:.2f} GB)", flush=True)
        problem = download(m, args.dir)
        print(f"failed {m['file']}: {problem}" if problem else f"ok {m['file']}", flush=True)
        failed += bool(problem)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
