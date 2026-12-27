import json
import sqlite3
import unittest

import help_use


class HelpUse(unittest.TestCase):
    def test_counts_role_sessions_that_open_help(self):
        db = sqlite3.connect(":memory:")
        db.execute("CREATE TABLE session_runs (id INTEGER, kind TEXT, started_at INTEGER, pruned_at INTEGER)")
        db.execute("CREATE TABLE session_events (run INTEGER, kind TEXT, text TEXT, meta TEXT)")
        db.executemany(
            "INSERT INTO session_runs (id, kind, started_at) VALUES (?, ?, ?)",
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
        db.execute("INSERT INTO session_runs VALUES (5, 'activation', 10, 20)")
        found = help_use.measure(db, 0, 50)
        self.assertEqual(found["sessions_pruned"], 1)
        self.assertEqual(found["sessions"], 2)
        self.assertEqual(found["sessions_with_help"], 1)
        self.assertEqual(found["help_calls"], 2)
        self.assertGreater(found["help_share"], 0.3)

    def test_counts_only_yard_commands_that_run(self):
        for ran in [
            "'/usr/local/bin/yard' unpark --help",
            "cd x && timeout 5 yard help | head",
            "echo $(yard post -h)",
        ]:
            self.assertTrue(any(map(help_use.asks_help, help_use.simple_commands(ran))), ran)
        for ran in [
            "echo yard unpark --help",
            "yard slot run -- cargo --help",
            "yard post --body 'run yard help'",
            "cat <<'EOF' > f\nyard help\nEOF",
        ]:
            self.assertFalse(any(map(help_use.asks_help, help_use.simple_commands(ran))), ran)

    def test_a_cut_input_is_not_counted_as_the_help_page(self):
        db = sqlite3.connect(":memory:")
        db.execute("CREATE TABLE session_runs (id INTEGER, kind TEXT, started_at INTEGER, pruned_at INTEGER)")
        db.execute("CREATE TABLE session_events (run INTEGER, kind TEXT, text TEXT, meta TEXT)")
        db.execute("INSERT INTO session_runs VALUES (1, 'activation', 10, NULL)")
        cut = '{"command":"yard help; echo aaa'
        meta = json.dumps({"result": "x" * 10, "left_out": 1000})
        db.execute("INSERT INTO session_events VALUES (1, 'tool', ?, ?)", (cut, meta))
        found = help_use.measure(db)
        self.assertEqual(found["help_calls"], 1)
        # 10 bytes of the page, over the 31 kept, 10 of result and 1000 cut.
        self.assertEqual(found["help_share"], round(10 / (len(cut) + 1010), 4))


if __name__ == "__main__":
    unittest.main()
