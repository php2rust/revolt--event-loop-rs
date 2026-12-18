import json
import sys
import unittest
from unittest.mock import patch

import dev_check
import port_check

METADATA = {
    "workspace_members": ["a"],
    "packages": [{"id": "a", "name": "a", "targets": [{"src_path": "a/src/lib.rs"}]}],
}


class PortCheckTest(unittest.TestCase):
    def test_runs_dev_check_full_with_nightly_fmt(self):
        with patch.object(sys, "argv", ["port_check.py", "--bash", "/chosen/bash"]), \
                patch.object(dev_check, "capture", return_value=json.dumps(METADATA).encode()), \
                patch.object(dev_check, "run") as run:
            self.assertEqual(port_check.main(), 0)
        commands = [args.args for args in run.call_args_list]
        self.assertEqual(commands, [
            (sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"),
            ("cargo", "+nightly", "fmt", "--check", "-p", "a"),
            ("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"),
            ("cargo", "test", "--locked", "--workspace", "--all-features", "--no-fail-fast"),
            ("/chosen/bash", "scripts/sources.sh", "--check"),
            ("/chosen/bash", "scripts/parity-check.sh"),
            (sys.executable, "scripts/classes.py", "check"),
        ])

    def test_failures_do_not_stop_later_checks(self):
        error = dev_check.subprocess.CalledProcessError(1, "x")
        with patch.object(sys, "argv", ["port_check.py", "--bash", "b"]), \
                patch.object(dev_check, "capture", return_value=json.dumps(METADATA).encode()), \
                patch.object(dev_check, "run", side_effect=error) as run:
            self.assertEqual(port_check.main(), 1)
        self.assertEqual(run.call_count, 7)


if __name__ == "__main__":
    unittest.main()
