#!/usr/bin/env python3
"""Say what a function has already been compared with, before anyone reads it again.

Usage: python3 -I research/reading/checked.py [--new] [ADDRESS...]

Without addresses, reads them from standard input: the first word of each line, "#" starts a
comment. --new prints only the addresses that have no comparison with the original on record.
A summary goes to standard error.
"""

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ADDRESS = re.compile(r"(?:0x)?([0-9a-fA-F]{1,8})\Z")
MARKER = re.compile(r"^\s*// Typed from ([0-9a-f]{8})\b", re.M)


def rows(path):
    """The rows of a table, without comments and the header."""
    lines = path.read_text(encoding="utf-8").splitlines()
    table = [line.split("\t") for line in lines if line and not line.startswith("#")]
    return [row for row in table if row[0] not in ("address", "path")]


def blobs(root):
    """Each tracked file's blob, as HEAD has it."""
    listing = subprocess.run(
        ["git", "-C", str(root), "ls-tree", "-r", "-z", "HEAD"], check=True, capture_output=True
    ).stdout.decode()
    entries = (entry.split("\t", 1) for entry in listing.split("\0") if entry)
    return {path: meta.split()[2] for meta, path in entries}


def hand_written(root):
    """The file of each hand-written function."""
    source = root / "crates/engine-typed/src"
    return {
        address: path.relative_to(root).as_posix()
        for path in sorted(source.rglob("*.rs"))
        for address in MARKER.findall(path.read_text(encoding="utf-8"))
    }


def records(root=ROOT):
    """A function that gives, for an address, (what it was compared with, the result) pairs."""
    now = blobs(root)
    files = hand_written(root)
    run = {row[0] for row in rows(root / "research/original-check/functions.tsv")}
    translation = {row[0]: row[1] for row in rows(root / "research/reading/read-at-6bc608f93.tsv")}
    original = {row[0]: row[1:] for row in rows(root / "research/reading/functions-2026-12-30.tsv")}
    batches = {row[1]: row[0] for row in rows(root / "research/function-checks/functions.tsv")}

    def since(path, blob):
        return "" if now.get(path) == blob else ", file changed since"

    def lookup(address):
        found = []
        if address in run:
            found.append(("original", "run on the same inputs (research/original-check)"))
        if address in original:
            path, blob, result = original[address]
            found.append(("original", f"read on 30 December 2026: {result}{since(path, blob)}"))
        path = files.get(address)
        if path in translation:
            changed = since(path, translation[path])
            found.append(("our translation", f"read by 29 December 2026{changed}"))
        if address in batches:
            found.append(("batch", f"{batches[address]}, see its issue"))
        return found

    return lookup


def addresses(words):
    for word in words:
        match = ADDRESS.match(word)
        if not match:
            sys.exit(f"checked.py: {word} is not an address")
        yield match[1].lower().zfill(8)


def main(arguments):
    new = "--new" in arguments
    words = [word for word in arguments if word != "--new"]
    if not words:
        words = [line.split()[0] for line in sys.stdin if line.strip() and line[0] != "#"]
    lookup = records()
    count = Counter()
    for address in dict.fromkeys(addresses(words)):
        found = lookup(address)
        against = {what for what, _ in found}
        count["functions"] += 1
        count.update(against)
        if new:
            if "original" not in against:
                print(address)
        else:
            text = "; ".join(f"{what}: {result}" for what, result in found)
            print(f"{address}  {text or 'nothing on record'}")
    print(
        f"{count['functions']} functions: {count['original']} compared with the original, "
        f"{count['our translation']} read against our translation, "
        f"{count['batch']} in a batch for the community",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main(sys.argv[1:])
