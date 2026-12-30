# What has been checked, and against what

Look here before you plan to read or compare many functions:

```sh
python3 -I research/reading/checked.py 00401020 005deaa0
python3 -I research/reading/checked.py --new < addresses.txt
```

The first form says for each function what it was compared with. The second
prints only the functions that nobody has compared with the original, so a new
pass starts from those. In the plan, say what was checked before, against what,
and what the new pass adds.

| Pass | Covers | Compared with | Result |
| --- | --- | --- | --- |
| [Pure functions](../original-check/functions.tsv), before every engine change lands | 5,637 functions, 241,792 inputs | The original, run on the same inputs | The differences are in [pure-default.tsv](../original-check/pure-default.tsv) |
| Reading, 26 to 29 December 2026 | [4,303 files](read-at-6bc608f93.tsv) at `6bc608f93`, among them all 3,654 files with hand-written functions | **Our own translation**, not the original. The other files were only read | Part of the repairs is on `main` |
| Reading, 30 December 2026 | [4,987 functions](functions-2026-12-30.tsv) at `5657ecb22` that [exe-worlds](../exe-worlds/README.md) couldn't judge or found different ([#180](https://github.com/phase-1ne/mojave-ci/pull/180) lists them) | **The original's instructions**, both the translation and the hand-written version | 4,466 match, 425 differ on purpose, 72 differ, 24 were reported and not confirmed |
| [Batches for the community](../function-checks/README.md) | [Its list of functions](../function-checks/functions.tsv) | The original's instructions | In each batch's issue |

The results of a run of `exe-worlds` aren't on `main` yet, so `checked.py`
doesn't know them.

A fault that the translation and the hand-written version share doesn't show in a
comparison with our own translation. Of the 74 faults confirmed on 30 December,
48 were of that kind.

`match` means that one reader found no difference. It doesn't mean that the
function is correct. Each list gives the Git blob that was read. If the file's
blob is different today, it has changed since, and `checked.py` says so.

When a pass ends, add its row and its list here.
