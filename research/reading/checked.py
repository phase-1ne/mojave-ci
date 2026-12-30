#!/usr/bin/env python3
"""Say what a function has already been compared with, before anyone reads it again.

Usage: python3 -I research/reading/checked.py [--new] [ADDRESS...]

Without addresses, reads them from standard input: the first word of each line, "#" starts a
comment, a heading "address" is passed over. --new prints only the addresses that have no
comparison with the original on record. A summary goes to standard error.

Every functions-<date>.tsv beside this file is a reading against the original.
"""

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ADDRESS = re.compile(r"(?:0[xX])?([0-9a-fA-F]{1,8})\Z")
MARKER = "// Typed from "
MARKED = re.compile(r"([^:]+):\s*" + MARKER + r"([0-9a-f]{8})\b")


def rows(path):
    """The rows of a table, without comments and the header."""
    lines = path.read_text(encoding="utf-8").splitlines()
    table = [line.split("\t") for line in lines if line and not line.startswith("#")]
    return [row for row in table if row[0] not in ("address", "path")]


def blobs(root):
    """Each tracked file's blob, as HEAD has it."""
    listing = subprocess.run(
        ["git", "-C", str(root), "ls-tree", "-r", "-z", "HEAD"], check=True, capture_output=True
    ).stdout.decode("utf-8")
    entries = (entry.split("\t", 1) for entry in listing.split("\0") if entry)
    return {path: meta.split()[2] for meta, path in entries}


def hand_written(root):
    """The file of each hand-written function."""
    found = subprocess.run(
        ["git", "-C", str(root), "grep", "-F", MARKER, "--", "crates/*.rs"], check=True, capture_output=True
    ).stdout.decode("utf-8")
    return {match[2]: match[1] for match in map(MARKED.match, found.splitlines()) if match}


def records(root=ROOT):
    """A function that gives, for an address, (what it was compared with, the result) pairs."""
    now = blobs(root)
    files = hand_written(root)
    run = {row[0] for row in rows(root / "research/original-check/functions.tsv")}
    translation = {row[0]: row[1] for row in rows(root / "research/reading/read-at-6bc608f93.tsv")}
    original = {
        path.stem.removeprefix("functions-"): {row[0]: row[1:] for row in rows(path)}
        for path in sorted((root / "research/reading").glob("functions-*.tsv"))
    }
    batches = {row[1]: row[0] for row in rows(root / "research/function-checks/functions.tsv")}

    def since(path, blob):
        return "" if now.get(path) == blob else ", file changed since"

    def lookup(address):
        found = []
        if address in run:
            found.append(("original", "run on the same inputs (research/original-check)"))
        for date, functions in original.items():
            if address in functions:
                path, blob, result = functions[address]
                found.append(("original", f"read {date}: {result}{since(path, blob)}"))
        path = files.get(address)
        if path in translation:
            changed = since(path, translation[path])
            # Outside this crate the readers had no translation beside the file.
            against = "our translation" if path.startswith("crates/engine-typed/") else "nothing"
            found.append((against, f"read by 28 December 2026{changed}"))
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
        first = [line.split()[0] for line in sys.stdin if line.strip()]
        words = [word for word in first if word[0] != "#" and word != "address"]
    asked = dict.fromkeys(addresses(words))
    lookup = records()
    count = Counter()
    for address in asked:
        found = lookup(address)
        results = [result for what, result in found if what == "original"]
        count["changed"] += bool(results) and all("changed since" in result for result in results)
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
        f"{count['functions']} functions: {count['original']} compared with the original "
        f"({count['changed']} of them in files that changed since), "
        f"{count['our translation']} read against our translation, "
        f"{count['batch']} in a batch for the community",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main(sys.argv[1:])
