"""Tests of command_output_cap.py's failure check. Run: python3 -m unittest discover -s eval -p 'test_command_output_cap.py' (from yard/)."""
import importlib.util
import os
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("command_output_cap", os.path.join(HERE, "command_output_cap.py"))
cap_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cap_check)

EXPECTED = "".join(f"{i}\n" for i in range(1, 5001))
HEADER = "Exit code 3\n"


class FailureKeepsOnlyStart(unittest.TestCase):
    def test_start_only_cut_at_cap_is_accepted(self):
        fail = HEADER + EXPECTED[:8011]
        self.assertTrue(cap_check.failure_keeps_only_start(fail, 8000))

    def test_head_and_tail_ending_before_5000_is_rejected(self):
        head = "".join(f"{i}\n" for i in range(1, 2001))
        tail = "".join(f"{i}\n" for i in range(4000, 5000))
        self.assertFalse(cap_check.failure_keeps_only_start(HEADER + head + tail, 8000))

    def test_head_then_truncation_notice_is_rejected(self):
        fail = HEADER + EXPECTED[:8011] + "\n[Output truncated. Full output saved to: /tmp/x]"
        self.assertFalse(cap_check.failure_keeps_only_start(fail, 8000))

    def test_uncut_output_is_rejected(self):
        self.assertFalse(cap_check.failure_keeps_only_start(HEADER + EXPECTED, 8000))

    def test_missing_exit_header_is_rejected(self):
        self.assertFalse(cap_check.failure_keeps_only_start(EXPECTED[:8011], 8000))

    def test_empty_body_is_rejected(self):
        self.assertFalse(cap_check.failure_keeps_only_start(HEADER, 8000))


if __name__ == "__main__":
    unittest.main()
