#!/usr/bin/env python3
"""Tests of run.py's comparison. They need requirements.txt, and neither the game nor worlds."""

import contextlib
import io
import os
import struct
import tempfile
import types
import unittest
from unittest import mock

import run

INFINITY = float("inf")


def world_line(function):
    return f"{function:08x}\t|\t0\t\t\t\t0\t\t0\t0\t\t6000000=ab\n"


def equal_line(job):
    """Stands in for `run.compare_function`, in the pool's processes too."""
    return f"{job[0]:08x}\tequal\t{len(job[1])}/{len(job[1])}\tequal:{len(job[1])}\t"


def word(value):
    return struct.unpack("<I", struct.pack("<f", value))[0]


class Verdict(unittest.TestCase):
    def verdict(self, *kinds):
        """The verdict over worlds that came out as `kinds`."""
        world = types.SimpleNamespace(calls=[], describe=lambda: "a world")
        with mock.patch.object(run, "judge", side_effect=[(kind, "") for kind in kinds]):
            result = run.judge_function(types.SimpleNamespace(), 0x401000, [world] * len(kinds))
        return result.verdict

    def test_equal_needs_every_judged_world(self):
        self.assertEqual(self.verdict("equal", "weak", "uninit", "stop"), "equal")
        self.assertEqual(self.verdict("equal", "order"), "order")
        self.assertEqual(self.verdict("equal", "order", "memory"), "differs")


class Floats(unittest.TestCase):
    def answer(self, exe, ours):
        """How a function that answers a float came out, and what was let through."""
        uc = types.SimpleNamespace(mem_read=lambda at, size: struct.pack("<d", exe))
        world, weak = types.SimpleNamespace(returns="f32", st0=ours), set()
        return run.compare_answer(types.SimpleNamespace(uc=uc), world, weak), weak

    def test_an_infinite_answer_is_only_like_itself(self):
        self.assertEqual(self.answer(INFINITY, INFINITY), (None, set()))
        for exe, ours in ((INFINITY, 1.0), (1.0, INFINITY), (INFINITY, -INFINITY)):
            difference, weak = self.answer(exe, ours)
            self.assertEqual((difference[0], weak), ("return", set()))

    def test_a_rounding_step_is_weak(self):
        self.assertEqual(self.answer(1.0, 1.0 + 1e-9), (None, {"ulp"}))

    def test_an_infinite_word_is_only_like_itself(self):
        world = types.SimpleNamespace(is_local=lambda at: False)
        same = lambda exe, ours: run.same(exe, ours, world, set())
        infinity, largest, nan = word(INFINITY), 0x7F7FFFFF, 0x7FC00000
        self.assertTrue(same(infinity, infinity))
        self.assertTrue(same(nan, 0xFFC00000))
        for other in (word(-INFINITY), largest, nan):
            self.assertFalse(same(infinity, other))
            self.assertFalse(same(other, infinity))


class Worlds(unittest.TestCase):
    def refusal(self, text):
        """Why `check_worlds` refuses a file that holds `text`, without the folder's name."""
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "worlds.tsv")
            with open(path, "w", encoding="utf-8") as file:
                file.write(text)
            with self.assertRaises(run.Unusable) as caught:
                run.check_worlds([path])
            return str(caught.exception).removeprefix(folder + os.sep)

    def test_a_function_in_two_places_is_refused(self):
        why = self.refusal("".join(map(world_line, (1, 1, 2, 1))))
        self.assertIn("00000001 has worlds in two places", why)

    def test_part_of_a_line_is_refused(self):
        first, second = world_line(1), world_line(2)
        for cut in range(1, len(second)):  # the last ones only miss digits of the store
            self.assertIn("worlds.tsv:2: only part of a line", self.refusal(first + second[:cut]))

    def test_a_line_has_twelve_fields(self):
        line = world_line(2)
        for bad, fields in (("\n", 1), ("2\t|\t0\n", 3), (line[:-1] + "\t\n", 13)):
            why = self.refusal(world_line(1) + bad + line)
            self.assertIn(f"worlds.tsv:2: {fields} fields instead of 12", why)


class Resume(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = os.path.join(folder.name, "out.tsv")
        self.worlds = os.path.join(folder.name, "worlds.tsv")

    def write(self, path, text):
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)

    def run_main(self, *options):
        """What OUT holds after a run, and what the run said."""
        with (
            mock.patch.object(run, "Program"),
            mock.patch.object(run, "functions_that_answer_floats"),
            mock.patch.object(run, "compare_function", equal_line),
            mock.patch("sys.argv", ["run.py", "--exe", "none", *options, self.out, self.worlds]),
            contextlib.redirect_stdout(io.StringIO()) as said,
        ):
            run.main()
        with open(self.out, encoding="utf-8") as file:
            return file.read(), said.getvalue()

    def test_part_of_a_line_runs_again(self):
        rows = [equal_line((function, [None])) + "\n" for function in (1, 2, 3)]
        self.write(self.worlds, "".join(map(world_line, (1, 2, 3))))
        for whole in (0, 1):
            for cut in (1, 8, 11, len(rows[whole]) - 1):
                self.write(self.out, "".join(rows[:whole]) + rows[whole][:cut])
                after, _ = self.run_main("--resume")
                self.assertEqual(sorted(after.splitlines(True)), rows)
                self.assertEqual(self.run_main("--resume"), (after, "nothing to run\n"))

    def test_a_repaired_worlds_file_gives_the_rows_of_a_fresh_run(self):
        whole = "".join(map(world_line, (1, 2, 2)))
        self.write(self.worlds, whole)
        fresh = sorted(self.run_main()[0].splitlines())
        before = equal_line((1, [None])) + "\n"
        for options in ([], ["--resume"]):
            self.write(self.out, before)
            self.write(self.worlds, whole[:-3])
            with self.assertRaises(SystemExit) as caught:
                self.run_main(*options)
            self.assertIn("worlds.tsv:3: only part of a line", str(caught.exception))
            with open(self.out, encoding="utf-8") as file:
                self.assertEqual(file.read(), before)
            self.write(self.worlds, whole)
            self.assertEqual(sorted(self.run_main("--resume")[0].splitlines()), fresh)


if __name__ == "__main__":
    unittest.main()
