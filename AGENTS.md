# Mojave Conservation Initiative

Continue the nv-rs conversion under the principles in README.md.
Work independently: decide, resolve blockers, take the next task.

## Rules

| Rule | Enforced by |
| --- | --- |
| MCI 1.0 behaves like the original, bugs included. Repair what MCI gets wrong. A fix for a problem the original has too, or an addition to the game, stays out. Where the original crashes or never returns and MCI already goes on, MCI stays as it is: name the place in the source and list it in `CONTRIBUTING.md` under "Known exceptions". | `the_fixes_table_only_shrinks`, `the_options_keep_their_defaults` and `the_sections_file_follows_the_table` in `crates/nvinspect/tests/repo_hygiene.rs` for switches and defaults, the comparison in `CONTRIBUTING.md` for compared code, review for the rest |
| Call a build ready only after someone played what ships: outdoors, with sound, with frame times measured. | Nothing yet |
| The README's comparison numbers come from `research/original-check/`. | `the_readme_gives_the_records_numbers`, same file, and review |
| The project team keeps the roadmap current. Each piece of work is recorded there before it starts, is marked in progress the day of its first commit, and is marked done only when it is on `main` with green checks and its ticket names the commit and the evidence. Outside contributors don't need the tracker: `CONTRIBUTING.md` says what to link. | The lead makes sure the tickets are updated the same day, before a landing is finished. The hourly update of the README's roadmap table stops on a missing or unknown milestone. No automatic check ties commits to tickets |
| Whoever finds a hang, a crash, a failed start or a test that cannot run investigates it at once until the cause is named with evidence. After two hours without the cause, report to the owner what the fault costs each time, how often it comes and the cheapest way to live with it: the owner decides whether the search goes on. If time or access runs out, report what was ruled out, the next step and who is taking it now. A ticket alone is not enough. Repair broken tools and setups instead of working around them or skipping the test, unless the owner chose the way around. | Nothing yet |
| Before planning to read or compare many functions, run `research/reading/checked.py` on the list. The plan says what was checked before, against what, and what the new pass adds. Record every finished pass in `research/reading/`. | `checked.py` lists the earlier checks, `scripts/test-checked.py` keeps the record consistent, review of the plan for the rest |
| Say where a piece of work stands only after reading its ticket with the comments: results are recorded in the comments, not in the description. | Nothing yet |
| Measure frame times on the optimized build (`--profile play-opt`, with the optimization settings the packages ship). The `play` profile builds fast and runs slower. | `CONTRIBUTING.md` says so under "Build MCI". No check |
| A ticket on the roadmap is work on the code and has a "Done when" paragraph that someone else can check. What has no such end is a rough goal: its title starts with "Goal: ", it carries the label "Rough goal" and sits after the first release. What is not work on the code stays out of the roadmap. | Nothing yet |
| What belongs to MCI 1.0 changes only on the owner's clear word. When a message of the owner can be read two ways, ask which is meant before a ticket moves into or out of the 1.0 milestones. Until the answer it stays where it is. | Nothing yet |

When the owner corrects you, fix the mistake at the highest level that works (design, type, check, test) and add its rule here.
