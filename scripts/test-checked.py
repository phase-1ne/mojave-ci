#!/usr/bin/env python3
"""Tests of research/reading/checked.py and of the record it reads."""

import importlib.util
import re
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "research/reading/checked.py"
spec = importlib.util.spec_from_file_location("checked", SCRIPT)
checked = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checked)


class Lookup(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.git("init", "-q")
        self.write("crates/engine-typed/src/a.rs", "// Typed from 00401000\n// Typed from 00401010\n")
        self.write("crates/engine-typed/src/b.rs", "    // Typed from 00401020\n")
        blob = self.git("hash-object", "crates/engine-typed/src/a.rs").strip()
        self.write("research/original-check/functions.tsv", "# comment\n00401020\t9\tabc\n")
        self.write(
            "research/reading/read-at-6bc608f93.tsv",
            f"path\tread_blob\tstate\ncrates/engine-typed/src/a.rs\t{blob}\tread\n",
        )
        self.write(
            "research/reading/functions-2026-12-30.tsv",
            "address\tpath\tread_blob\tresult\n"
            f"00401010\tcrates/engine-typed/src/a.rs\t{blob}\tmatch\n",
        )
        self.write("research/function-checks/functions.tsv", "menus-01\t00401000\ta.rs\n")
        self.commit()

    def git(self, *arguments):
        command = ["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t@t.invalid"]
        return subprocess.run([*command, *arguments], check=True, capture_output=True, text=True).stdout

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "--no-gpg-sign", "-m", "x")

    def against(self, address):
        return [what for what, _ in checked.records(self.root)(address)]

    def test_each_kind_of_check_is_named(self):
        self.assertEqual(self.against("00401000"), ["our translation", "batch"])
        self.assertEqual(self.against("00401010"), ["original", "our translation"])
        self.assertEqual(self.against("00401020"), ["original"])
        self.assertEqual(self.against("00401030"), [])

    def test_a_changed_file_is_named(self):
        before = dict(checked.records(self.root)("00401010"))
        self.write("crates/engine-typed/src/a.rs", "// Typed from 00401010\nfn changed() {}\n")
        self.commit()
        after = dict(checked.records(self.root)("00401010"))
        for what in ("original", "our translation"):
            self.assertNotIn("changed", before[what])
            self.assertIn("file changed since", after[what])


class Command(unittest.TestCase):
    def run_script(self, *arguments, text=""):
        command = [sys.executable, "-I", str(SCRIPT), *arguments]
        return subprocess.run(command, input=text, capture_output=True, text=True)

    def test_new_leaves_out_what_was_compared_with_the_original(self):
        done = checked.rows(ROOT / "research/reading/functions-2026-12-30.tsv")[0][0]
        result = self.run_script("--new", text=f"# list\n{done}\tnote\n0xFFFFFFF0\n")
        self.assertEqual((result.returncode, result.stdout), (0, "fffffff0\n"))

    def test_a_wrong_address_stops(self):
        self.assertNotEqual(self.run_script("menus-01").returncode, 0)


class Record(unittest.TestCase):
    def test_the_overview_gives_the_lists_numbers(self):
        text = (ROOT / "research/reading/README.md").read_text(encoding="utf-8")
        functions = checked.rows(ROOT / "research/reading/functions-2026-12-30.tsv")
        files = checked.rows(ROOT / "research/reading/read-at-6bc608f93.tsv")
        self.assertEqual(len({row[0] for row in functions}), len(functions))
        result = Counter(row[3] for row in functions)
        self.assertEqual(set(result), {"match", "deliberate", "differs", "reported"})
        self.assertIn(f"[{len(functions):,} functions]", text)
        self.assertIn(f"[{len(files):,} files]", text)
        self.assertIn(
            f"{result['match']:,} match, {result['deliberate']} differ on purpose, "
            f"{result['differs']} differ, {result['reported']} were reported",
            text,
        )

    def test_every_list_is_in_the_overview(self):
        text = (ROOT / "research/reading/README.md").read_text(encoding="utf-8")
        linked = set(re.findall(r"\]\(([^)/]+\.tsv)\)", text))
        self.assertEqual(linked, {path.name for path in SCRIPT.parent.glob("*.tsv")})


if __name__ == "__main__":
    unittest.main()
