#!/usr/bin/env python3
"""Quarantine the unused, standalone Microsoft feed on Ubuntu 24.04 CI."""

import argparse
from pathlib import Path
import re
import shutil


FEED = "packages.microsoft.com/ubuntu/24.04/prod"
URI = rf"https?://{re.escape(FEED)}/?"
LIST_ENTRY = re.compile(rf"deb(?:-src)?\s+(?:\[[^\]]+\]\s+)?{URI}\s+noble(?:\s+\S+)+")


def is_unused_feed(name, contents):
    """Never move a source file that also configures another repository."""
    lines = [line.strip() for line in contents.splitlines()]
    active = [line for line in lines if line and not line.startswith("#")]
    if name.endswith(".list"):
        return bool(active) and all(LIST_ENTRY.fullmatch(line.split("#", 1)[0].strip()) for line in active)
    if name.endswith(".sources"):
        stanzas = re.split(r"\n[ \t]*\n", contents)
        seen = False
        for stanza in stanzas:
            fields = [
                line for line in stanza.splitlines()
                if line.strip() and not line.lstrip().startswith("#")
            ]
            if not fields:
                continue
            uris = [line for line in fields if re.match(r"^URIs:\s*", line, re.IGNORECASE)]
            if len(uris) != 1 or not re.fullmatch(rf"URIs:\s*{URI}\s*", uris[0], re.IGNORECASE):
                return False
            # A continuation could carry an extra URI. Multiline stanzas
            # are uncommon for this feed; leave them unchanged.
            if any(line[:1].isspace() for line in fields):
                return False
            seen = True
        return seen
    return False


def quarantine(source, destination):
    for path in sorted(source.iterdir()):
        if path.is_symlink() or not path.is_file() or path.suffix not in {".list", ".sources"}:
            continue
        if not is_unused_feed(path.name, path.read_text(encoding="utf-8")):
            continue
        destination.mkdir(parents=True, exist_ok=True)
        target = destination / path.name
        if target.exists() or target.is_symlink():
            raise FileExistsError(target)
        shutil.move(path, target)
        print(f"Quarantined unused Microsoft Ubuntu feed: {path.name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", type=Path, default=Path("/etc/apt/sources.list.d"))
    parser.add_argument("--quarantine", type=Path, required=True)
    options = parser.parse_args()
    quarantine(options.sources, options.quarantine)
