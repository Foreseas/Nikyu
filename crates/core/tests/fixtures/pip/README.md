# pip fixtures

Real pip 26.1.2 output on Windows with Python 3.14.5 (2026-12-12). Paths name a neutral user. They feed the contracts in `../../installers.rs` and the CLI recovery test.

- `install.txt`: `pip install requests rich pyyaml` into a fresh environment, stdout and stderr together (one progress bar, the upgrade notice).
- `download.stdout.txt`: `pip download rich requests -d <dir>` with a partly filled cache (`Using cached` and `Downloading`, `Saved` lines).
