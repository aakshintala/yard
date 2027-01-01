#!/usr/bin/env python3
"""The history boundary rejects new ticket readers, not other event streams."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent


class TicketHistoryCheck(unittest.TestCase):
    def test_source_boundary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / "yard/scripts"
            scripts.mkdir(parents=True)
            shutil.copyfile(SCRIPTS / "ticket-history.py", scripts / "ticket-history.py")
            design = root / "yard/docs/design"
            design.mkdir(parents=True)
            (design / "ticket-state.md").write_text(
                "<!-- ticket-history-allowlist -->\n<!-- end-ticket-history-allowlist -->\n"
            )
            source = root / "yard/src/new_reader.rs"
            source.parent.mkdir(parents=True)
            (root / "yard/store/src").mkdir(parents=True)
            (root / "yard/values/src").mkdir(parents=True)

            def check(text):
                source.write_text(text)
                return subprocess.run(
                    ["python3", "-B", str(scripts / "ticket-history.py")],
                    cwd=root, text=True, capture_output=True, check=False,
                )

            for text, kind in (
                ("use crate::ticket_state::fold as replay;\n", "fixture"),
                ("use crate::store::testing::TicketEvents as Rows;\n", "fixture"),
                ("use crate::store::testing::position as replay;\n", "fixture"),
                ("use crate::store::testing::*;\n", "fixture"),
                ('let q = "SELECT payload FROM main.events WHERE ticket_id = ?1";\n', "sql"),
                ("let rows = store.history(id)?;\n", "history"),
                ("let rows = store.ticket_events_after(id, 0)?;\n", "history"),
                ("let rows = reader.ticket_events_after(id, 42)?;\n", "history"),
                ("let rows = Store::ticket_events_after(&store, id, 0)?;\n", "history"),
            ):
                with self.subTest(text=text):
                    result = check(text)
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    self.assertIn(f"yard/src/new_reader.rs:1: ticket {kind}", result.stdout)
            result = check('let rows = stream.events(id);\nlet q = "SELECT * FROM session_events";\n')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            migration = source.with_suffix(".sql")
            migration.write_text("SELECT * FROM events;\n")
            result = check("// no ticket access here\n")
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn("yard/src/new_reader.sql:1: ticket sql", result.stdout)


if __name__ == "__main__":
    unittest.main()
