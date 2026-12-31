"""Tests for split_docs.py: what reflow keeps, and split, verify and carry."""
import contextlib
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("split_docs", SCRIPTS / "split_docs.py")
split_docs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(split_docs)

DOC = "yard/docs/big.md"
OTHER = "yard/docs/design/other.md"
TABLE = {DOC: [("one", "## One"), (split_docs.KEEP, "## Kept"), ("two", "## Two")]}
TEXT = """# Big

Opening. It stays.

## One

First line. Second line. See [two](#two) and [other](design/other.md).

```sh
echo a.  Not split.
```

[far]: https://example.test/far

## Kept

- The address. Its second sentence.

## Two

| a | b. C |
|---|---|
| 1 | [one](#one) |

```md
[x](old)
```

The last word, [cited][far] and [Far].
"""


class Reflow(unittest.TestCase):
    def test_install_guide_links_to_unix_users_section(self):
        install = SCRIPTS.parent / "deploy/INSTALL.md"
        link = "../docs/design/identities/unix-users.md#3-unix-users-and-what-protects-what"
        self.assertIn(f"[identities.md section 3]({link})", install.read_text())
        self.assertIn("## 3. Unix users and what protects what\n", (install.parent / link.split("#")[0]).read_text())

    def test_formerly_deferred_document_is_split_and_incoming_links_follow(self):
        path = "yard/docs/design/pipeline.md"
        text = "# Pipeline\n\n## Steps\n\nFirst sentence. Second sentence.\n"
        with mock.patch.object(split_docs, "TABLE", {path: [("steps", "## Steps")]}):
            result = split_docs.transform({path: text, OTHER: "[Steps](pipeline.md#steps)\n"})
        self.assertIn("[pipeline/steps.md](pipeline/steps.md): Steps", result[path])
        self.assertIn("First sentence.\nSecond sentence.", result["yard/docs/design/pipeline/steps.md"])
        self.assertIn("[Steps](pipeline/steps.md#steps)", result[OTHER])

    def check(self, before, after):
        self.assertEqual(split_docs.reflow(before), after)
        self.assertEqual(split_docs.reflow(after), after)

    def test_list_items_keep_their_continuation_inside_the_item(self):
        self.check("- One. Two\n  goes on. Three.\n  - Nested. Again.\n10. Ten. More.\n",
                   "- One.\n  Two goes on.\n  Three.\n  - Nested.\n    Again.\n10. Ten.\n    More.\n")

    def test_abbreviations_and_versions_do_not_end_a_sentence(self):
        self.check("Use a tool, e.g. `gh`, i.e. One of 1.2.0 or etc. and so on. Next.\n",
                   "Use a tool, e.g. `gh`, i.e. One of 1.2.0 or etc. and so on.\nNext.\n")

    def test_sentences_end_inside_code_quotes_and_brackets(self):
        self.check('Run `a.` Then "stop." Also (see this.) yardd waits. `x. Y` stays.\n',
                   'Run `a.`\nThen "stop."\nAlso (see this.)\nyardd waits.\n`x. Y` stays.\n')

    def test_no_new_line_opens_a_block(self):
        self.check("Counted. 2. Then. - not a list.\n", "Counted. 2.\nThen. - not a list.\n")

    def test_other_blocks_are_unchanged(self):
        text = ("## A. B\n\n| x. Y |\n|---|\n\n```\nA. B\n```\n\n<p>\nA. B\n</p>\n\n"
                "[a]: https://x.test/A. B\n\n> A. B\n")
        self.check(text, text)


class Split(unittest.TestCase):
    def setUp(self):
        patch = mock.patch.object(split_docs, "TABLE", TABLE)
        patch.start()
        self.addCleanup(patch.stop)
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "test@example.invalid")
        split_docs.write(self.root, DOC, TEXT)
        split_docs.write(self.root, OTHER, "Back to [one](../big.md#one). Done.\n")
        self.commit("unsplit")

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.root), *args], check=True,
                              capture_output=True, text=True).stdout

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", message)

    def run_script(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = split_docs.main(["--root", str(self.root), *args])
        return code, out.getvalue()

    def read(self, path):
        return (self.root / path).read_text()

    def test_split_indexes_the_parts_and_a_second_run_changes_nothing(self):
        self.run_script("split")
        index = self.read(DOC)
        self.assertTrue(index.startswith(split_docs.MARKER + "\n\n# Big\n\nOpening.\nIt stays.\n"))
        self.assertIn("- [big/one.md](big/one.md): One\n\n## Kept\n\n- The address.\n  Its second sentence.\n\n"
                      "- [big/two.md](big/two.md): Two\n", index)
        one = self.read("yard/docs/big/one.md")
        self.assertIn("[two](two.md#two) and [other](../design/other.md).", one)
        self.assertIn("echo a.  Not split.", one)
        self.assertIn("[one](../big/one.md#one)", self.read(OTHER))
        two = self.read("yard/docs/big/two.md")
        self.assertIn("| 1 | [one](one.md#one) |", two)
        self.assertTrue(two.endswith("\n[far]: https://example.test/far\n"), two)
        self.assertEqual(self.run_script("split"), (0, ""))

    def test_verify_passes_a_split_and_fails_a_changed_word(self):
        self.run_script("split")
        code, out = self.run_script("verify", "HEAD")
        self.assertEqual(code, 0, out)
        part = "yard/docs/big/two.md"
        split_docs.write(self.root, part, self.read(part).replace("last word", "final word"))
        code, out = self.run_script("verify", "HEAD")
        self.assertEqual(code, 1, out)
        self.assertIn("words differ", out)

    def test_verify_fails_a_changed_link_target_in_a_kept_block_or_a_copy(self):
        self.run_script("split")
        part = "yard/docs/big/two.md"
        text = self.read(part)
        for change in (("[x](old)", "[x](new)"), ("(one.md#one) |", "(one.md#other) |"),
                       ("test/far", "test/near")):
            split_docs.write(self.root, part, text.replace(*change))
            code, out = self.run_script("verify", "HEAD")
            self.assertEqual(code, 1, f"{change}: {out}")

    def carry(self, branch_edit, main_edit=None):
        """Splits on main, edits the old file on a branch, merges main and carries."""
        self.git("checkout", "-q", "-b", "work")
        split_docs.write(self.root, DOC, TEXT.replace(*branch_edit))
        self.commit("branch edit")
        self.git("checkout", "-q", "main")
        self.run_script("split")
        self.commit("split")
        if main_edit:
            part = "yard/docs/big/two.md"
            split_docs.write(self.root, part, self.read(part).replace(*main_edit))
            self.commit("main edit")
        self.git("checkout", "-q", "work")
        subprocess.run(["git", "-C", str(self.root), "merge", "--no-commit", "main"], capture_output=True)
        return self.run_script("carry")

    def test_carry_moves_a_branch_edit_into_its_part(self):
        code, out = self.carry(("The last word,", "A branch sentence. The last word,"))
        self.assertEqual(code, 0, out)
        self.assertIn("A branch sentence.\nThe last word,", self.read("yard/docs/big/two.md"))
        self.assertEqual(self.read(DOC), self.git("show", f"main:{DOC}"))
        self.assertEqual(self.git("diff", "--name-only", "--diff-filter=U"), "")

    def test_carry_leaves_a_clash_as_conflict_markers(self):
        code, out = self.carry(("The last word,", "The branch word,"), ("The last word,", "The main word,"))
        self.assertEqual(code, 1, out)
        part = self.read("yard/docs/big/two.md")
        self.assertIn("<<<<<<< main\nThe main word, [cited][far] and [Far].\n=======\nThe branch word, [cited][far] and [Far].\n>>>>>>> branch\n", part)


if __name__ == "__main__":
    unittest.main()
