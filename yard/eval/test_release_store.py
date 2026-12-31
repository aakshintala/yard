"""Release-store archive and row-recording tests, run with unittest."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import sqlite3
import tarfile
import tempfile
import unittest

TRIAL = Path(__file__).parents[1] / "src/store/testdata/releases"
spec = importlib.util.spec_from_file_location("release_store", Path(__file__).with_name("release_store.py"))
release_store = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release_store)


class ReleaseStore(unittest.TestCase):
    def test_extracts_only_the_two_regular_release_binaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "release.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                for name, content in (("yard", b"yard"), ("yardd", b"yardd"), ("../escape", b"no")):
                    entry = tarfile.TarInfo(name)
                    entry.size = len(content)
                    tar.addfile(entry, io.BytesIO(content))
            release_store.unpack_binaries(archive, root / "bin")
            self.assertEqual((root / "bin/yard").read_bytes(), b"yard")
            self.assertEqual((root / "bin/yardd").read_bytes(), b"yardd")
            self.assertFalse((root / "escape").exists())

    def test_refuses_duplicate_binaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "release.tar"
            with tarfile.open(archive, "w") as tar:
                for name in ("yard", "yard", "yardd"):
                    tar.addfile(tarfile.TarInfo(name), io.BytesIO())
            with self.assertRaisesRegex(ValueError, "exactly one"):
                release_store.unpack_binaries(archive, root / "bin")
            self.assertEqual(list((root / "bin").iterdir()), [])

    def test_rows_include_nulls_and_blob_bytes_in_stable_order(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "store.db"
            with sqlite3.connect(path) as db:
                db.execute('CREATE TABLE "a table" (n INTEGER, data BLOB, text TEXT)')
                db.executemany('INSERT INTO "a table" VALUES (?, ?, ?)', [(2, b"\x00\xff", None), (1, b"x", "fiction")])
            self.assertEqual(json.loads(release_store.row_record(path)), {
                "a table": {"columns": ["n", "data", "text"], "rows": [
                    [1, {"blob": "78"}, "fiction"], [2, {"blob": "00ff"}, None],
                ]},
            })

    def test_a_table_short_of_rows_is_named_and_a_one_row_table_is_not(self):
        with contextlib.closing(sqlite3.connect(":memory:")) as db:
            db.execute("CREATE TABLE outage (id INTEGER PRIMARY KEY CHECK (id = 1), at INTEGER)")
            db.execute("CREATE TABLE widgets (id INTEGER PRIMARY KEY)")
            db.execute("INSERT INTO outage VALUES (1, 5)")
            db.execute("INSERT INTO widgets VALUES (1)")
            with self.assertRaisesRegex(SystemExit, "table widgets has 1 rows, not 2"):
                release_store.check_rows(db)
            db.execute("INSERT INTO widgets VALUES (2)")
            release_store.check_rows(db)

    def test_two_runs_differ_by_what_was_written_and_not_by_when(self):
        def record(at, clock, port, filing, text):
            return json.dumps({"posts": {"columns": ["at", "note", "from", "filing", "text"], "rows": [
                [at, "parked at " + clock, "net:127.0.0.1:%d" % port, filing, text]]}})
        one = record(1798687505564, "03:25", 40001, "0a" * 16, "Blue")
        self.assertEqual(release_store.differences(one, record(1798687999999, "03:33", 40002, "1b" * 16, "Blue")), [])
        self.assertEqual(release_store.differences(one, record(1798687505564, "03:25", 40001, "0a" * 16, "Green")), ["posts"])

    def test_the_committed_trial_is_full_and_its_text_holds_its_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(shutil.copy(TRIAL / "trial.db", tmp))
            self.assertEqual(release_store.row_record(store), (TRIAL / "trial.txt").read_text())
            with contextlib.closing(sqlite3.connect(store)) as db:
                release_store.check_rows(db)


if __name__ == "__main__":
    unittest.main()
