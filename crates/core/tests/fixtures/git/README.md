# Git fixtures

Real output of git 2.54 on Windows, captured on 2026-12-12 with stdout redirected to a file, in a throwaway repository (`inventory`, a small Python package) with five commits on `main` and one merged feature branch. Author name and email are neutral placeholders. They feed the `git_*` contracts in `../../git.rs` and the CLI recovery test.

- `inventory-diff.stdout.txt`: `git diff HEAD~4 HEAD` (edits, new files, a deleted file, a file without a final newline).
- `inventory-log.stdout.txt`: `git log -n 6` (default layout, one merge commit).
- `inventory-log-patch.stdout.txt`: `git log -p -n 4 --first-parent`.
