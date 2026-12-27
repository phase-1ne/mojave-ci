#!/usr/bin/env python3
"""Tests of run.py's comparison. They need requirements.txt, and neither the game nor worlds."""

import os
import struct
import tempfile
import threading
import types
import unittest
from unittest import mock

import run

INFINITY = float("inf")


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
    def functions(self, *names):
        """The functions `jobs` gives of a file with a world for each of `names`."""
        worlds = [types.SimpleNamespace(function=name) for name in names]
        with mock.patch.object(run, "read_worlds", side_effect=lambda path: iter(worlds)):
            found = run.jobs(["worlds.tsv"], set(), 32, set(), threading.Semaphore(9))
            return [(function, len(group)) for function, group in found]

    def test_a_function_in_two_places_is_refused(self):
        self.assertEqual(self.functions(1, 1, 2), [(1, 2), (2, 1)])
        with self.assertRaises(run.Repeated):
            self.functions(1, 1, 2, 1, 1)

    def test_half_a_line_is_no_world(self):
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "worlds.tsv")
            with open(path, "w", encoding="utf-8") as file:
                file.write("00401000\t1\t")
            self.assertEqual(list(run.read_worlds(path)), [])


if __name__ == "__main__":
    unittest.main()
