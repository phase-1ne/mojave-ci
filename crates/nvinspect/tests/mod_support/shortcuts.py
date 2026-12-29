"""Typed code that does a function's work in place asks first whether a mod replaced it.

It knows the function by comparing an address with the original's. Such a comparison takes the
address from `slot_target` or `unhooked` (crates/engine-typed/src/lib.rs), which answer 0 for a
replaced function, or it leads to a call of that function that finds a replacement. The other
comparisons are in research/mod-support/address-tests.tsv with the reason why no mod is missed;
`*` stands for every function compared there.
"""
from collections import Counter
from pathlib import Path
import re
import sys

import calls
from registration import MARK, TYPED
from rust import clean, end_group

TABLE = Path("research/mod-support/address-tests.tsv")
CONST = re.compile(r"\bconst\s+(\w+)\s*:\s*u32\s*=\s*(0x[\da-fA-F_]+|\d+)\s*;")
VALUE = r"(?:0x[\da-fA-F_]{6,}|(?![a-z]\w*::M(?:AX|IN)\b)(?:\w+::)*[A-Z][A-Z\d_]*)"
COMPARED = re.compile(rf"[=!]=\s*({VALUE})\b(?!\s*(?:\(|::|\.))")
FLIPPED = re.compile(rf"(?<![\w.:])(?<![^&]& )({VALUE})\s*[=!]=\s*([^;{{}}&|]*)")
ARM = re.compile(rf"(?<=[{{,}}|\n])\s*({VALUE}(?:\s*\|\s*{VALUE})*)\s*(?:if\b[^=]*(?:=[^>][^=]*)*)?=>")
MATCH = re.compile(r"\bmatch\s+([^{};]*?)\s*\{")
MATCHES = re.compile(r"\bmatches!\s*\(")
CALLED = re.compile(rf"(?:\btyped_call!\s*[(\[{{]\s*(?:[^,(){{}}]+,\s*)?|\be\.call\(\s*)({VALUE})\s*,")
ASKED = re.compile(r"\b(?:slot_target|unhooked)\(")


def constants(files):
    """Each constant's values, by name: a name may stand for another number in another file."""
    named = {}
    for text in files:
        for name, number in CONST.findall(text):
            named.setdefault(name, set()).add(int(number, 0))
    return named


def operand(code, end):
    """The expression that ends at `end`, back to an operator, a keyword or the block's start."""
    depth, i = 0, end
    while i > 0:
        c = code[i - 1]
        if c in ")]":
            depth += 1
        elif c in "([" and depth:
            depth -= 1
        elif not depth and (c in "([{};,|&=<>!"
                            or re.search(r"\b(?:if|while|return|match|in)\s$", code[max(0, i - 7):i])):
            break
        i -= 1
    return code[i:end].strip()


def asked(code, start, at, expression):
    """Whether the address comes from the check, here or in the `let` that made it."""
    if ASKED.search(expression):
        return True
    name = re.fullmatch(r"[*&]?(\w+)", expression)
    made = name and [*re.finditer(rf"\blet\s+(?:mut\s+)?{name[1]}\b[^=;]*=([^;]*);", code[start:at])]
    return bool(made and ASKED.search(made[-1][1]))


def findings(text, functions, named):
    code = clean(text)
    for cfg in reversed([*calls.TEST.finditer(code)]):
        end = end_group(code, cfg.end() - 1)
        code = code[:cfg.start()] + "\n" * code.count("\n", cfg.start(), end) + code[end:]
    own = constants([code])
    # A constant of another type hides the others of its name.
    declared = set(re.findall(r"\bconst\s+(\w+)\s*:", code))

    def known(value, body):
        if value.startswith("0x"):
            return {int(value, 16)} & functions
        found = (own if value in declared else named).get(value.split("::")[-1], set()) & functions
        if found and value in declared and re.search(rf"\bconst\s+{value}\s*:", body()):
            # The function's own constant before the file's.
            found = constants([body()]).get(value, set()) & functions
        return found

    owners = []
    for fn in calls.FUNCTION.finditer(code):
        brace = re.compile(r"[;{\[]").search(code, end_group(code, fn.end() - 1))
        while brace and brace[0] == "[":
            brace = re.compile(r"[;{\[]").search(code, end_group(code, brace.start()))
        if brace and brace[0] == "{":
            owners.append((fn.start(), end_group(code, brace.start()), fn[1]))

    def report(at, values, expression, follows=None):
        """`expression` finds what is compared; `follows`: where the code for the match starts."""
        start, stop, owner = next((o for o in reversed(owners) if o[0] <= at < o[1]), (0, len(code), "-"))
        found = {addr for value in values for addr in known(value, lambda: code[start:stop])}
        if not found or asked(code, start, at, expression()):
            return
        # A call of the function by address finds a replacement.
        opened = re.compile(r"[({\[,;]" if follows else r"[{;]").search(code, follows or at)
        branch = opened and code[at:end_group(code, opened.start())] if opened and opened[0] in "({[" else ""
        called = {addr for value in CALLED.findall(branch) for addr in known(value, lambda: code[start:stop])}
        for addr in sorted(found - called):
            yield code.count("\n", 0, at) + 1, owner, f"{addr:08x}"

    for m in COMPARED.finditer(code):
        yield from report(m.start(1), [m[1]], lambda: operand(code, m.start()))
    for m in FLIPPED.finditer(code):
        yield from report(m.start(1), [m[1]], m[2].strip)
    for m in MATCHES.finditer(code):
        end = end_group(code, m.end() - 1) - 1
        comma, depth = m.end(), 0
        while comma < end and (depth or code[comma] != ","):
            depth += (code[comma] in "([{") - (code[comma] in ")]}")
            comma += 1
        yield from report(m.start(), re.findall(rf"(?<![\w:]){VALUE}", code[comma:end]),
                          code[m.end():comma].strip)
    for m in MATCH.finditer(code):
        body = code[m.end() - 1:end_group(code, m.end() - 1)]
        for arm in ARM.finditer(body):
            # An arm of a match inside this one is that one's.
            before = body[1:arm.start(1)]
            if before.count("{") == before.count("}"):
                yield from report(m.end() - 1 + arm.start(1), re.split(r"\s*\|\s*", arm[1]),
                                  m[1].strip, m.end() - 1 + arm.end())


def sources():
    return {path: path.read_text(encoding="utf-8") for path in sorted(TYPED.rglob("*.rs"))
            if not path.stem.endswith("tests")}


def init(*known):
    global KNOWN
    KNOWN = known


def inspect(file):
    path, text = file
    return [((path.as_posix(), owner, addr), line) for line, owner, addr in findings(text, *KNOWN)]


def scan(files):
    from multiprocessing import Pool
    functions = {int(mark[1].replace("_", ""), 16) for text in files.values() for mark in MARK.finditer(text)}
    with Pool(4, init, (functions, constants(files.values()))) as pool:
        for rows in pool.imap(inspect, files.items(), 8):
            yield from rows


def entry_points(text):
    """`slot_target` gives no address that `unhooked` has not passed."""
    code = clean(text)
    for name, asks in [("slot_target", r"\bunhooked\("), ("unhooked", r"\.is_replaced\(")]:
        fn = re.search(rf"\bfn {name}\(", code)
        body = fn and code[code.index("{", fn.end()):]
        if not body or not re.search(asks, body[:end_group(body, 0)]):
            yield f"{name} no longer asks whether the function is replaced"


def check():
    files = sources()
    yield from entry_points(files[TYPED / "lib.rs"])
    listed = Counter()
    for row in TABLE.read_text(encoding="utf-8").splitlines()[1:]:
        path, owner, addr, reason = row.split("\t")
        if not reason.strip():
            yield f"{TABLE.as_posix()}: explain {path} {owner} {addr}"
        listed[path, owner, addr] += 1
    whole = {key: 0 for key in listed if key[2] == "*"}
    for key, line in scan(files):
        path, owner, addr = key
        if (path, owner, "*") in whole:
            whole[path, owner, "*"] += 1
        elif listed[key]:
            listed[key] -= 1
        else:
            yield (f"{path}:{line}: {owner} compares with the function {addr}. Take the address from "
                   "slot_target or unhooked, or a mod's hook on it is missed (docs/mod-support.md).")
    for key, count in listed.items():
        if not whole[key] if key in whole else count:
            yield f"Remove the repaired comparison {key} from {TABLE.name}"


if __name__ == "__main__":
    errors = list(check())
    if errors:
        sys.exit("\n".join(errors))
    print("Every shortcut asks for replacements")
