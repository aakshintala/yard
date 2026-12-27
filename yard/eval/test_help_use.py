import json
import sqlite3
import unittest

import help_use


class HelpUse(unittest.TestCase):
    def test_counts_role_sessions_that_open_help(self):
        db = sqlite3.connect(":memory:")
        db.execute("CREATE TABLE session_runs (id INTEGER, kind TEXT, started_at INTEGER)")
        db.execute("CREATE TABLE session_events (run INTEGER, kind TEXT, text TEXT, meta TEXT)")
        db.executemany(
            "INSERT INTO session_runs VALUES (?, ?, ?)",
            [(1, "activation", 10), (2, "activation", 10), (3, "build", 10), (4, "activation", 99)],
        )

        def tool(run, command, result="", left_out=0):
            meta = json.dumps({"result": result, "left_out": left_out})
            db.execute(
                "INSERT INTO session_events VALUES (?, 'tool', ?, ?)",
                (run, json.dumps({"command": command}), meta),
            )

        tool(1, "yard unpark --help", "x" * 10, 90)
        tool(1, "yard help ticket edit")
        tool(2, "yard post --body 'see the help'; grep -h x f")
        tool(3, "yard unpark --help")
        tool(4, "yard unpark -h")
        found = help_use.measure(db, 0, 50)
        self.assertEqual(found["sessions"], 2)
        self.assertEqual(found["sessions_with_help"], 1)
        self.assertEqual(found["help_calls"], 2)
        self.assertGreater(found["help_share"], 0.3)


if __name__ == "__main__":
    unittest.main()
