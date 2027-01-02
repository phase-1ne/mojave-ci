# What has been checked, and against what

Look here before you plan to read or compare many functions:

```sh
python3 -I research/reading/checked.py 00401020 005deaa0
python3 -I research/reading/checked.py --new < addresses.txt
```

The first form says for each function what it was compared with. The second
prints only the functions that nobody has compared with the original, so a new
pass starts from those. It also leaves out functions whose file has changed
since they were compared. The summary counts them. In the plan, say what was
checked before, against what, and what the new pass adds.

| Pass | Covers | Compared with | Result |
| --- | --- | --- | --- |
| [Pure functions](../original-check/functions.tsv), before every engine change lands | 5,637 functions, 241,792 inputs | The original, run on the same inputs | The differences are in [pure-default.tsv](../original-check/pure-default.tsv) |
| Reading, 26 to 28 December 2026 | [4,303 files](read-at-6bc608f93.tsv) at `6bc608f93`, among them 3,654 files of `crates/engine-typed` (every file with hand-written functions in that crate except `wrapped.rs`) | **Our own translation**, not the original. The files outside that crate, with 40 hand-written functions, were only read | Part of the repairs is on `main` |
| Reading, 30 December 2026 | [4,987 functions](functions-2026-12-30.tsv) at `5657ecb22` that [exe-worlds](../exe-worlds/README.md) couldn't judge or found different ([#180](https://github.com/phase-1ne/mojave-ci/pull/180) lists them) | **The original's instructions**, both the translation and the hand-written version | 4,466 match, 425 differ on purpose, 72 differ, 24 were reported and not confirmed |
| Check of the readers' open notes, 2 January 2027 | [3 functions](functions-2027-01-02.tsv) at `639560282` that a reader had reported for signaling NaNs: `0067b210`, `007312e0` and the getter it calls, `00a011b0`. Also the places the readers named in four `differs` rows of 30 December that aren't repaired: `004bc810`, `00569cb0`, `007d4ce0`, `0093c200` | **The original's instructions**, both the translation and the hand-written version | All 3 differ, and the four notes hold. No case in the plain game is known for any of the seven, so they are repaired with the work on mod support |
| [Batches for the community](../function-checks/README.md), open | [Its list of functions](../function-checks/functions.tsv) | To be compared with the original's instructions | In each batch's issue. `--new` doesn't leave these out |

The results of a run of `exe-worlds` aren't on `main` yet, so `checked.py`
doesn't know them.

A fault that the translation and the hand-written version share doesn't show in a
comparison with our own translation. Of the 74 faults confirmed on 30 December,
48 were of that kind.

The results in the list of 30 December:

- `match`: one reader found no difference. It doesn't mean that the function is
  correct.
- `deliberate`: it differs, and the code or its documentation says why.
- `differs`: a second reader confirmed the fault, at the commit above.
- `reported`: a reader reported a fault that wasn't confirmed. For most of them
  the second reader found no way to reach it in the game.

[repairs-2026-12-31.tsv](repairs-2026-12-31.tsv) lists what was repaired
afterwards: the function, others corrected with it, what the original does
there with the addresses of its instructions, and the tests. It has more
functions than the `differs` rows, because readers also noted differences
beside the function they were reading.

Where the original crashes or never returns and MCI goes on, the difference
stays on purpose, by the owner's decision of 2 January 2027. So far these are
`00e90b10` (`differs` in the list) and the walk over said-once entries in
`004103d0`. The source names both and
[CONTRIBUTING.md](../../CONTRIBUTING.md#known-exceptions) lists them, so a
later pass reports them as `deliberate`.

What the check of 2 January 2027 found:

- `0067b210` stores two of its arguments through the x87 stack (`0067b22b`,
  `0067b246`), which makes a signaling NaN quiet. Both of our versions store
  the bits as they are. Its caller hands it the words of a record's chunk as it
  read them (`00673eaf` and after).
- `00a011b0` loads the trait's float through the x87 stack (`00a011d1`) before
  it answers, and `007312e0` stores that answer the same way (`00731313`,
  `0073134c`). Our hand-written versions copy the bits as they are; the
  translation of `007312e0` quiets them. The game's own setter (`00a0a270`)
  can't store a signaling NaN.
- `004bc810` hands `005ae3d0` the address of the source list's node
  (`004bc8c7`), ours a temporary word with the same value. The game's own
  `005ae3d0` only reads through it. The original also calls `006815c0` twice
  for each node (`004bc8ba`, `004bc8c7`), ours once.
- `00569cb0` asks for the linked reference again after it has drawn
  (`00569d56`), ours uses the first answer.
- `007d4ce0` reads the option's type, value and count again after it has set
  the tile's trait `0x1004` (`007d4d82` and after), ours reads them once
  before.
- `0093c200` hands `004a0c90` the heading through the x87 stack (`0093c5e6`),
  ours the bits as they are. The game's own `004a0c90` loads it the same way
  at once.

Another pass on 30 December looked for calls that a plugin can replace and our
code goes around. It isn't in the list. It found faults in `0055f5f0`,
`0067ec40` and `00784710`, which are `match` here.

Each list gives the Git blob that was read. If the file's
blob is different today, it has changed since, and `checked.py` says so.

When a pass ends, add its row and its list here. `checked.py` reads every
`functions-<date>.tsv` with the columns of the list above.
