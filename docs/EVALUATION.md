# Evaluation

All counts use exact `o200k_base` tokens and cover tool-output text only (not provider framing, caching or output tokens). Counting with one tokenizer is a proxy; other model families tokenize differently.

## Paired A/B test, run 2 (with the git-diff, git-log, trace, npm and pip formats)

Same method as run 1 below: the same 12 tasks on the same stored outputs (byte-identical fixtures), each compacted with the format `run` selects for its command, plus 7 new tasks from real runs (`git log`, `git diff` of a commit range and `git show` in this repository through `nikyu run`; a chained Python `requests` traceback; `npm install` at `--loglevel http` and at the default level; `pip install --no-cache-dir`). Tokens are exact `o200k_base` counts of the tool output; recovery calls count against Nikyu.

Original 12 tasks, run 1 (before the new formats) vs run 2:

| ID | Task | Format | Raw tokens (A) | Run 1 Nikyu incl. recovery | Run 1 net % | Run 2 Nikyu tokens (B) | Recovery tokens | Run 2 net | Run 2 net % | Grade A | Grade B |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|---|
| T01 | cargo test, all green (2 streams) | cargo | 4130 | 3446 | 16.6% | 1494 | 1948 | 688 | 16.7% | 4/4 | 4/4 |
| T02 | cargo test with failures | cargo | 1116 | 371 | 66.8% | 372 | 0 | 744 | 66.7% | 3/3 | 3/3 |
| T03 | cargo build error | cargo | 815 | 815 | 0.0% | 815 | 0 | 0 | 0.0% | 4/4 | 4/4 |
| T04 | pytest failure | pytest | 3404 | 731 | 78.5% | 726 | 0 | 2678 | 78.7% | 4/4 | 4/4 |
| T05 | git log of last 12 commits | git-log | 2303 | 2303 | 0.0% | 2043 | 0 | 260 | 11.3% | 4/4 | 4/4 |
| T06 | git diff of one commit | git-diff | 5440 | 5440 | 0.0% | 4962 | 0 | 478 | 8.8% | 3/3 | 3/3 |
| T07 | npm install log (--loglevel http) | npm | 5223 | 5223 | 0.0% | 89 | 0 | 5134 | 98.3% | 4/4 | 4/4 |
| T08 | pip install log | pip | 832 | 832 | 0.0% | 618 | 0 | 214 | 25.7% | 2/2 | 2/2 |
| T09 | Python traceback (chained) | raw (trace: same) | 416 | 416 | 0.0% | 416 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| T10 | Node stack trace with cause | raw (trace: same) | 342 | 342 | 0.0% | 342 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| T11 | API JSON (pretty-printed) | json | 7439 | 5965 | 19.8% | 5959 | 0 | 1480 | 19.9% | 4/4 | 4/4 |
| T12 | large tool log (DISM, 119 lines) | logs | 5744 | 5744 | 0.0% | 5744 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| **Total** | 12 tasks | | **37,204** | **31,628** | **15.0%** | **23,580** | **1,948** | **11,676** | **31.4%** | **41/41** | **41/41** |

- Original 12: net saving **15.0% -> 31.4%**, median task **0% -> 14.0%**, tasks changed 4 -> 8, net on the changed tasks 34.7% -> 39.1%.
- One task dominates the gain: T07 (npm at `--loglevel http`) saves 5,134 tokens. Without it the original set saves 20.5%. The git formats save 9-13% here, and the two short original stack traces are unchanged (`run` does not select `trace`; `--format trace` also leaves them unchanged).
- Run 1's T06 checklist said about 349 lines added; `git diff --numstat` gives 361 added and 5 removed. Both arms had the same information, so the comparison is unaffected.

New tasks (real runs):

| ID | Task | Format | Raw tokens (A) | Nikyu tokens (B) | Recovery tokens | Net saving | Net % | Grade A | Grade B |
|---|---|---|---:|---:|---:|---:|---:|---|---|
| N01 | git log -n 20 (live, nikyu run) | git-log | 3558 | 3098 | 0 | 460 | 12.9% | 4/4 | 4/4 |
| N02 | git diff of a range, 3 files (live, nikyu run) | git-diff | 3235 | 2648 | 0 | 587 | 18.1% | 3/3 | 3/3 |
| N03 | git show of one commit (live, nikyu run) | git-log (show) | 1885 | 1625 | 0 | 260 | 13.8% | 3/3 | 3/3 |
| N04 | Python requests traceback, --format trace | trace | 1685 | 1155 | 0 | 530 | 31.5% | 3/3 | 3/3 |
| N04r | same traceback, format that run detects | raw | 1685 | 1685 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| N05 | npm install --loglevel http (real) | npm | 4311 | 65 | 0 | 4246 | 98.5% | 3/3 | 3/3 |
| N06 | npm install, default loglevel (real) | npm | 26 | 26 | 0 | 0 | 0.0% | 2/2 | 2/2 |
| N07 | pip install --no-cache-dir (real venv) | pip | 690 | 504 | 0 | 186 | 27.0% | 2/2 | 2/2 |

- N04 is the same traceback twice: with `--format trace` (-31.5%) and with the format `run` selects for an arbitrary command (raw, 0%).
- New tasks with the format `run` selects: 15,390 -> 9,651 tokens, **37.3%** net, median 13.8% (40.7% with `--format trace` on N04).
- All 19 tasks: 52,594 -> 35,179 tokens, **33.1%** net, median 13.8% (34.1%, median 16.7%, with `--format trace` on N04).
- Per format: npm at http log level 98.4%, default-level npm 0%, pip 26.3%, git-diff 12.3%, git-log/show 12.7%, trace 31.5% on a deep library stack and 0% on short traces.
- Recovery: only T01 needed a `nikyu read` (one named passing test), as in run 1. All 15 changed output streams were recovered byte for byte (SHA-256).
- Quality: every checklist item was met in both arms (41/41 and 41/41 on the original tasks, 20/20 and 20/20 on the new ones). Run 2 was **self-graded**: the agent that wrote the answers graded them against the fixed checklists, with shuffled answer labels; no independent grader was used for run 2. Questions that need omitted details (far diff context, wheel sizes, collapsed library frames, single passing tests) would need recovery calls.

## Paired A/B test, run 1 (12 agent-style tasks, before the new formats)

Setup: each task has a fixed question and answer checklist written before running. Arm A shows the model the raw command output. Arm B shows the output after Nikyu (`run`, or `compact` with the format `run` selects). If arm B lacks information, a `nikyu read` recovery call is made and its tokens count against arm B. Net saving is A minus (B plus recovery).

| ID | Task | Format | Raw tokens (A) | Nikyu tokens (B) | Recovery tokens | Net saving | Net % | Grade A | Grade B |
|---|---|---|---:|---:|---:|---:|---:|---|---|
| T01 | cargo test, all green (real run, stdout+stderr as separate streams) | cargo | 4130 | 1498 | 1948 | 684 | 16.6% | 4/4 | 4/4 |
| T02 | cargo test with failures | cargo | 1116 | 371 | 0 | 745 | 66.8% | 3/3 | 3/3 |
| T03 | cargo build error | cargo | 815 | 815 | 0 | 0 | 0.0% | 4/4 | 4/4 |
| T04 | pytest failure | pytest | 3404 | 731 | 0 | 2673 | 78.5% | 4/4 | 4/4 |
| T05 | git log of last 12 commits | raw | 2303 | 2303 | 0 | 0 | 0.0% | 4/4 | 4/4 |
| T06 | git diff of one commit | raw | 5440 | 5440 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| T07 | npm install log | raw | 5223 | 5223 | 0 | 0 | 0.0% | 4/4 | 4/4 |
| T08 | pip install log | raw | 832 | 832 | 0 | 0 | 0.0% | 2/2 | 2/2 |
| T09 | Python traceback (chained) | raw | 416 | 416 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| T10 | Node stack trace with cause | raw | 342 | 342 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| T11 | API JSON (pretty-printed) | json | 7439 | 5965 | 0 | 1474 | 19.8% | 4/4 | 4/4 |
| T12 | large tool log (DISM, 119 lines) | logs | 5744 | 5744 | 0 | 0 | 0.0% | 3/3 | 3/3 |
| **Total** | 12 tasks | | **37,204** | **29,680** | **1,948** | **5,576** | **15.0%** | **41/41** | **41/41** |

- Token-weighted net saving 15.0%; median task 0.0%; the 4 tasks Nikyu changed saved 34.7% net.
- T01 recovery was counted conservatively (a full read of the stdout original, 1,948 tokens). A ranged read of 16 lines costs 170 tokens, which gives 19.8% in total.
- Recovered originals were byte-identical to the raw output (SHA-256) in all tested cases.
- With stdout and stderr merged into one stream (`2>&1`), the all-green `cargo test` summary does not apply (4,183 to 4,183 tokens). `nikyu run` captures the streams separately and avoids this.
- Quality: both arms met all checklist items. The answers were first graded by the agent that wrote them, then re-graded blind by an independent LLM grader: answers anonymized as X/Y in random order per task, the same fixed checklist, 41 of 41 points for each arm, no difference. One answer was edited before grading to remove the tool's name (`nikyu read`); the key was resolved after grading. Limits: 11 of the 12 answer pairs are character-identical (8 tasks had identical tool output in both arms, and the model answered the others the same way), so the grading shows that no answer lost a checklist item, not that the arms would differ on harder questions; 12 single-sample tasks; one grader.

## Earlier survey of 15 real outputs

On 15 real tool outputs (cargo, pytest, git, npm, pip, JSON, HTML, traces, a Windows log, a directory listing) Nikyu saved 3.2% token-weighted (median 0%). Cargo and pytest outputs saved about 60% token-weighted; 10 of 15 samples had no dedicated format and passed through unchanged. All changed outputs were recoverable byte for byte. Since then, an all-green `cargo test` run is summarized instead of listed.

## Not covered

Compiler errors, generic logs without exact repeats, default-level npm output, short stack traces and minified JSON are not reduced. `run` does not select `trace`; use `--format trace` for crash output. See the [roadmap](ROADMAP.md).
