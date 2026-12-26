#!/usr/bin/env python3
"""Export the explicit Docker inputs or compare them with a saved image."""

import argparse
import io
import json
import re
import sys
import tarfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[1]


def inputs():
    rules = [line for line in (ROOT / ".dockerignore").read_text().splitlines()
             if line and not line.startswith("#")]
    if not rules or rules[0] != "**":
        raise SystemExit("The first Docker rule must exclude everything")
    files = {}
    for rule in rules[1:]:
        if not re.fullmatch(r"![A-Za-z0-9_./-]+", rule):
            raise SystemExit(f"Expected one exact file inclusion, got {rule!r}")
        name = rule[1:]
        path = ROOT / name
        if (name in files or path.resolve() != path or not path.is_file()
                or path.relative_to(ROOT).as_posix() != name):
            raise SystemExit(f"Not a unique regular project file: {name}")
        files[name] = path.read_bytes()
    return files


def export(files):
    # Construct headers explicitly so host metadata and unlisted siblings
    # never reach the builder, even in a checkout without Git.
    with tarfile.open(fileobj=sys.stdout.buffer, mode="w|", format=tarfile.USTAR_FORMAT) as archive:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            if name.endswith((".sh", ".py")):
                info.mode = 0o755
            archive.addfile(info, io.BytesIO(data))


def audit(image, files):
    # Inspect every layer, including files that later layers might remove.
    seen = set()
    with tarfile.open(image) as archive:
        (manifest,) = json.load(archive.extractfile("manifest.json"))
        for layer in manifest["Layers"]:
            with tarfile.open(fileobj=archive.extractfile(layer), mode="r|*") as contents:
                for item in contents:
                    path = PurePosixPath(item.name)
                    if ".git" in path.parts or path.name in {".netrc", ".env", "credentials.toml"}:
                        raise SystemExit(f"Unexpected image entry: {path}")
                    if path.name == "credentials" and ".cargo" in path.parts:
                        raise SystemExit(f"Unexpected image entry: {path}")
                    if not path.parts or path.parts[0] != "workspace" or item.isdir():
                        continue
                    name = path.relative_to("workspace").as_posix()
                    if name not in files or not item.isfile() or name in seen:
                        raise SystemExit(f"Unexpected workspace layer entry: {name}")
                    if contents.extractfile(item).read() != files[name]:
                        raise SystemExit(f"Image differs from input: {name}")
                    seen.add(name)
    if seen != files.keys():
        raise SystemExit(f"Missing image files: {sorted(files.keys() - seen)}")
    print(f"Verified {len(seen)} workspace files across {len(manifest['Layers'])} image layers")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-image", type=Path, help="archive from docker image save")
    args = parser.parse_args()
    if args.check_image:
        audit(args.check_image, inputs())
    else:
        export(inputs())
