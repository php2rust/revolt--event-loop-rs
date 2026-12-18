#!/usr/bin/env python3
"""The port check: every gate a change must pass, in one command.

Standard library only; Windows and Linux; runs from any directory and
needs nothing outside this repository. It reuses `dev_check.py full`
(tool tests, clippy, the tests with `--all-features`,
sources/parity/classes checks) and formats with `cargo +nightly fmt
--check`, as rustfmt.toml has nightly-only options. The workspace has no
optional features, so one clippy run also covers `--all-features`. Every
check runs even after a failure; the failures are listed at the end and
the exit status is non-zero if any failed.
"""
from __future__ import annotations

import argparse
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

import dev_check  # noqa: E402

# rustfmt.toml's unstable options need a nightly rustfmt.
FMT_TOOLCHAIN = "nightly"


def commands(bash: str) -> list[tuple[str, ...]]:
    return dev_check.full_commands(bash, fmt_toolchain=FMT_TOOLCHAIN)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bash", help="Bash executable for source/parity checks (auto-detect Git Bash on Windows)")
    options = parser.parse_args()
    return dev_check.run_checks(commands(dev_check.bash_executable(options.bash)))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode or 1)
    except OSError as error:
        sys.exit(str(error))
