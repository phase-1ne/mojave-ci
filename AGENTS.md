# Mojave Conservation Initiative

Continue `nv-rs` under [README.md](README.md). Work independently: decide, resolve blockers, take the next task.

## Rules

| Rule | Enforced by |
| --- | --- |
| MCI 1.0 matches vanilla New Vegas (1.4.0.525), bugs included. Repair what MCI gets wrong; keep original-game fixes and features out. Where original crashes/hangs and MCI already continues, keep MCI, name the place in the source, and list it under `CONTRIBUTING.md#known-exceptions`. | `repo_hygiene.rs` (`the_fixes_table_only_shrinks`, `the_options_keep_their_defaults`, `the_sections_file_follows_the_table`), `CONTRIBUTING.md` comparison, review |
| Call a build ready only after playing what ships: outdoors, with sound, frame times measured. | Nothing yet |
| README comparison numbers come from `research/original-check/`. | `the_readme_gives_the_records_numbers` (`repo_hygiene.rs`), review |
| Keep the Linear roadmap current: ticket before work starts, In Progress on first commit, Done only on green `main` with commit + evidence comment. Outside contributors don't need the tracker (`CONTRIBUTING.md` says what to link). | Lead same-day check; hourly README sync stops on unknown milestone; no automatic check ties commits to tickets |
| Investigate hangs, crashes, failed starts, or broken tests immediately to root-cause evidence; fix broken tools instead of working around them or skipping the test (unless the owner chose the workaround). After 2h unsolved, report cost, frequency, and cheapest workaround so the owner decides whether to continue. If time/access runs out, report what was ruled out, next step, and who takes it (a ticket alone isn't enough). | Nothing yet |
| Run `research/reading/checked.py` before multi-function passes; state what prior passes checked and what the new pass adds; record finished passes in `research/reading/`. | `checked.py`, `scripts/test-checked.py`, plan review |
| Read ticket comments before reporting status (results live in comments, not descriptions). | Nothing yet |
| Measure frame times on `--profile play-opt`, never `--profile play`. | `CONTRIBUTING.md#build-mci`; no check |
| Roadmap tickets are code work with a checkable "Done when". Open-ended items are titled `Goal: ...`, labelled `Rough goal`, post-1.0. Non-code work stays off the roadmap. | Nothing yet |
| MCI 1.0 scope changes only on the owner's unambiguous word; ask if unclear before moving tickets. | Nothing yet |

On any owner correction, fix it at the highest enforceable level (design, type, check, test) and add the rule here.
