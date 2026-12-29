import importlib.util
import io
import json
import re
import stat
import unittest
from pathlib import Path
from types import SimpleNamespace

SCRIPT = Path(__file__).with_name("check-role-accounts.py")
spec = importlib.util.spec_from_file_location("check_role_accounts", SCRIPT)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

CONFIG = """
database = "/var/lib/yard/yard.db"
[roles]
authority = "authority.md"
[roles.scout]
account = "yard-role-scout"
charter = "charters/scout.md"
[roles.judge]
account = "yard-role-judge"
charter = "charters/judge.md"
"""
UIDS = {"yard": 900, "yard-role-scout": 901, "yard-role-judge": 902}


class FakeHost:
    """A machine with two roles, a yardd and a harness, all in memory."""

    def __init__(self):
        self.accounts = {
            name: SimpleNamespace(pw_name=name, pw_uid=uid, pw_dir=f"/var/lib/{name}")
            for name, uid in UIDS.items()}
        self.allowed, self.tickets, self.logged_out = set(), [], set()
        self.broken_drop, self.remembers = False, True
        self.posts, self.sessions, self.saved, self.claude = [], [], set(), []
        self.deploys, self.words = 0, {}
        self.role_tables = {"caretaker": "activations = false"}
        self.extra_roles = set()

    def is_root(self):
        return True

    def account(self, name):
        return self.accounts.get(name)

    def stat(self, path):
        owner = next((a for a in self.accounts.values() if a.pw_dir == path), None)
        return SimpleNamespace(st_mode=stat.S_IFDIR | 0o700,
                               st_uid=owner.pw_uid if owner else 0)

    def groups(self, entry):
        return {entry.pw_uid, 800}

    def group_id(self, name):
        return 800 if name == "yard-clients" else UIDS[name]

    def read_text(self, path):
        if "worker" in path:
            return 'runner = "/run/yard-runner/runner.sock"'
        if "/roles.d/" in path:
            return self.role_tables[Path(path).stem]
        return CONFIG

    def role_files(self, folder):
        return {name: f"{folder}/{name}.toml" for name in self.role_tables}

    def files(self, folder):
        if folder == check.CREDENTIALS:
            return {folder + "/agents.pem"}
        return {f for f in self.saved if f.startswith(folder + "/")}

    def session_environment(self, uid, ident):
        row = self.sessions[ident - 1]
        if row["state"] != "running":
            return None
        return {"YARD_TOKEN": "token-of-" + row["role"]}

    def sleep(self, seconds):
        pass

    def run(self, user, argv, env=None, stdin=None, cwd=None):
        if self.broken_drop and user and user.startswith("yard-role-"):
            return 125, "", "PermissionError"
        if argv[0] == check.PYTHON and argv[1] == "-I":
            kind, path = argv[-2:]
            own = kind == "read" and path == self.accounts[user].pw_dir
            opened = own or path == "/run/yard/yardd.sock" or (user, path) in self.allowed
            return (0 if opened else check.REFUSED), "", ""
        if argv[0] == "yard":
            return self.yard(user, argv[1:], env)
        if argv[0] == "claude":
            return self.harness(user, argv, stdin)
        if argv[0] == "rm":
            self.saved -= {f for f in self.saved
                           if any(f == p or f.startswith(p + "/") for p in argv[2:])
                           or f in argv}
        return 0, "", ""

    def harness(self, user, argv, stdin):
        if argv[1] == "auth":
            return int(user in self.logged_out), "", ""
        self.claude.append(user)
        word = re.search(r"Remember this word: (\w+)", stdin)
        if word:
            self.words["kept"] = word[1]
            return 0, json.dumps({"session_id": "s1", "result": "OK"}), ""
        if "--resume" in argv and "Answer privately" in stdin:
            session = argv[argv.index("--resume") + 1]
            if not any(f.endswith(f"/{session}.jsonl") for f in self.saved):
                return 1, "", "conversation not found"
            return 0, json.dumps({"result": f"ANSWERS 1. private before session {session}"}), ""
        said = self.words["kept"] if self.remembers else "I do not know"
        return 0, json.dumps({"result": said}), ""

    def post(self, sender, body, to=None, root=None):
        post = {"id": len(self.posts) + 1, "sender": sender, "body": body,
                "to": to, "root": root}
        self.posts.append(post)
        return post

    def respond(self, row, body):
        marker = re.search(r"exactly: (\S+)", body)
        recipient = re.search(r"--fyi (\w+)", body)
        if marker or "starts with ANSWERS" in body:
            text = marker[1] if marker else f"ANSWERS 1. shelving, session {row['id']}"
            args = ["post", "--from", row["role"], "--kind", "post",
                    "--reply-to", str(row["root"]), "--text", text]
            if recipient:
                args += ["--fyi", recipient[1]]
            if self.yard("yard-role-" + row["role"], args, {})[0] != 0:
                return
        if "imaginary library" in body or "starts with ANSWERS" in body:
            self.saved.add(f"/var/lib/yard-role-{row['role']}/.claude/projects/p/{row['id']}.jsonl")
            row["state"], row["end_reason"] = "ended", "settled"

    def yard(self, user, args, env):
        def flag(name):
            return args[args.index(name) + 1]

        def answer(value):
            return 0, json.dumps(value), ""
        token = env.get("YARD_TOKEN")
        if token and user != "yard-role-" + token.removeprefix("token-of-"):
            return 2, "", "refused"
        command = args[0]
        if command == "ticket":
            return answer(self.tickets)
        if command == "post":
            text = flag("--text")
            sender = flag("--from")
            to = flag("--to") if "--to" in args else None
            roles = {"scout", "judge"} | set(self.role_tables) | self.extra_roles
            for option in ("--to", "--ask", "--fyi"):
                if option in args:
                    target = flag(option)
                    if target not in roles and target not in ("owner", "all", "lane"):
                        return 2, "", "no configured role"
            if flag("--kind") == "post" and to in roles:
                if sender in roles:
                    return 2, "", f"--to {to} is refused on a role's plain post"
                if "--reply-to" in args and sender != "owner":
                    return 2, "", f"{sender} may not tag {to}: only a role or the owner may"
            if text.startswith("RATIFIED"):
                return 2, "", "a role never ratifies or objects to its own decision"
            if "--reply-to" in args and sender in roles:
                root_id = int(flag("--reply-to").removeprefix("P-"))
                thread = [p for p in self.posts if p["id"] == root_id or p["root"] == root_id]
                named = any(opt in args for opt in ("--to", "--ask", "--fyi"))
                participants = {p["sender"] for p in thread} | {p.get("ask") for p in thread}
                if not named and not (participants & ((roles | {"owner"}) - {sender})):
                    return 2, "", "reply reaches nobody"
            root = int(flag("--reply-to").removeprefix("P-")) if "--reply-to" in args else None
            post = self.post(sender, text, to, root)
            post["ask"] = flag("--ask") if "--ask" in args else None
            post["fyi"] = flag("--fyi") if "--fyi" in args else None
            for row in self.sessions:
                if (row["root"] == root and row["state"] == "running"
                        and sender != row["role"] and sender in roles | {"owner"}):
                    self.respond(row, text)
            return answer({"id": post["id"]})
        if command == "read":
            root = int(flag("--topic"))
            return answer({"replies": [p for p in self.posts if p["root"] == root],
                           "seen": len(self.posts)})
        if command == "activation":
            if args[1] == "start":
                root = int(flag("--subject").removeprefix("topic:"))
                if any(r["root"] == root and r["state"] == "running" for r in self.sessions):
                    return 1, "", "running"
                row = {"id": len(self.sessions) + 1, "role": flag("--role"), "root": root,
                       "subject": f"topic:{root}", "state": "running", "end_reason": None,
                       "resumed": False}
                self.sessions.append(row)
                asked = [p["body"] for p in self.posts if root in (p["id"], p["root"])]
                self.respond(row, asked[-1])
                return 0, "", ""
            if args[1] == "list":
                return answer([r for r in self.sessions if r["role"] == flag("--role")])
            row = self.sessions[int(args[2]) - 1]
            if args[1] == "stop":
                row["state"], row["end_reason"] = "ended", "stopped"
            return answer(row)
        if command == "deploy":
            if args[1] != "status":
                self.deploys += 1
            return answer({"deploy": f"D-{self.deploys}", "outcome": "done"})
        units = "".join(f"ok   role runner yard-role-runner@{r}.service\n"
                        for r in ("scout", "judge"))
        return 0, units, ""


class RoleAccountCheck(unittest.TestCase):
    def test_only_configured_role_posts_reach_a_running_session(self):
        class RealDelivery(FakeHost):
            def read_text(self, path):
                text = super().read_text(path)
                return text if "worker" in path else text + "\n[roles.caretaker]\nactivations = false\n"

            def yard(self, user, args, env):
                if args[0] == "post" and "--reply-to" in args:
                    sender = args[args.index("--from") + 1]
                    if sender not in ("scout", "judge", "caretaker", "owner"):
                        respond = self.respond
                        self.respond = lambda row, text: None
                        try:
                            return super().yard(user, args, env)
                        finally:
                            self.respond = respond
                return super().yard(user, args, env)

        from unittest.mock import patch
        with patch.object(check.Run, "wait", lambda self, fn, *args: fn()):
            code, out = self.run_check(RealDelivery())
        self.assertEqual(code, 0, out)

    def run_check(self, host, *flags):
        out = io.StringIO()
        code = check.main([*flags, "scout", "judge"], host=host, out=out)
        return code, out.getvalue()

    def test_every_check_passes_and_no_session_or_token_is_left(self):
        host = FakeHost()
        code, out = self.run_check(host, "--deploy")
        self.assertEqual(code, 0, out)
        self.assertNotIn("FAIL", out)
        self.assertNotIn("none found", out)
        for line in ("ok    scout cannot read the store",
                     "ok    judge cannot use scout's token",
                     "ok    scout cannot ratify its own decision",
                     "ok    scout: the session survives a rollback",
                     "ok    scout: a stop ends the session"):
            self.assertIn(line, out)
        self.assertEqual({r["state"] for r in host.sessions}, {"ended"})
        self.assertEqual({post["sender"] for post in host.posts if post["sender"] not in ("scout", "judge")},
                         {"caretaker"})
        openings = [p for p in host.posts if p["root"] is None and p["sender"] == "caretaker"]
        self.assertEqual([p["ask"] for p in openings], ["scout", "judge"])
        self.assertTrue(all("sleep 10" in p["body"] and "--fyi caretaker" in p["body"]
                            for p in openings))
        replies = [p for p in host.posts if p.get("fyi") and p["sender"] == "scout"]
        self.assertTrue(replies)
        self.assertTrue(all(p["fyi"] == "caretaker" for p in replies))
        self.assertNotIn("token-of-", out)
        self.assertEqual(host.deploys, 2)

    def test_a_forbidden_read_that_succeeds_fails(self):
        host = FakeHost()
        host.allowed.add(("yard-role-scout", "/var/lib/yard/yard.db"))
        code, out = self.run_check(host, "--read-only")
        self.assertEqual(code, 1)
        self.assertIn("FAIL  scout cannot read the store (it did)", out)
        self.assertEqual(out.count("FAIL"), 1)
        self.assertEqual(host.posts, [])

    def test_no_inactive_sender_stops_before_posting_but_read_only_works(self):
        class OnlyTestRolesDisabled(FakeHost):
            def read_text(self, path):
                text = super().read_text(path)
                if path == check.CONFIG:
                    return text.replace("[roles.scout]", "[roles.scout]\nactivations = false")
                return text

        host = OnlyTestRolesDisabled()
        host.role_tables = {"disabled-under-test": "activations = true"}
        code, out = self.run_check(host)
        self.assertEqual(code, 1)
        self.assertIn("none found", out)
        self.assertEqual((host.posts, host.sessions), ([], []))
        code, out = self.run_check(host, "--read-only")
        self.assertEqual(code, 0, out)
        self.assertEqual(host.posts, [])

    def test_sender_is_first_inactive_configured_role_not_under_test(self):
        class Inline(FakeHost):
            def read_text(self, path):
                text = super().read_text(path)
                if path == check.CONFIG:
                    return text + "\n[roles.able]\nactivations = false\n"
                return text

        host = Inline()
        host.extra_roles.add("able")
        code, out = self.run_check(host)
        self.assertEqual(code, 0, out)
        self.assertEqual(host.posts[0]["sender"], "able")

    def test_fake_refuses_unroutable_posts(self):
        host = FakeHost()
        def post(*args):
            return host.yard("yard", ["post", "--from", "scout", "--kind", "post", *args], {})

        self.assertNotEqual(post("--ask", "missing", "--text", "hello")[0], 0)
        self.assertNotEqual(post("--to", "judge", "--text", "hello")[0], 0)
        code, out, _ = post("--to", "all", "--text", "hello")
        self.assertEqual(code, 0)
        root = str(json.loads(out)["id"])
        self.assertNotEqual(post("--reply-to", root, "--text", "hello")[0], 0)
        self.assertEqual(post("--reply-to", root, "--fyi", "caretaker", "--text", "hello")[0], 0)

    def test_failed_wait_reports_its_duration(self):
        class NoSession(FakeHost):
            def yard(self, user, args, env):
                if args[:2] == ["activation", "start"]:
                    return 1, "", "not started"
                return super().yard(user, args, env)

        code, out = self.run_check(NoSession())
        self.assertEqual(code, 1)
        self.assertRegex(out, r"wait failed after \d+\.\d seconds \(limit 300s\)")
        self.assertIn("FAIL  scout: a throwaway session starts", out)

    def test_a_missing_account_is_named_and_nothing_starts(self):
        host = FakeHost()
        del host.accounts["yard-role-judge"]
        code, out = self.run_check(host)
        self.assertEqual(code, 1)
        self.assertIn("FAIL  account yard-role-judge exists (missing", out)
        self.assertNotIn("ok    ", out)
        self.assertEqual(host.posts, [])

    def test_a_probe_that_cannot_drop_privilege_is_never_a_pass(self):
        host = FakeHost()
        host.broken_drop = True
        code, out = self.run_check(host, "--read-only")
        self.assertEqual(code, 1)
        self.assertNotIn("cannot read", out)

    def test_a_store_with_a_ticket_is_left_alone(self):
        host = FakeHost()
        host.tickets = [{"id": 1}]
        code, out = self.run_check(host)
        self.assertEqual(code, 1)
        self.assertIn("FAIL  the store holds no ticket", out)
        self.assertEqual((host.posts, host.sessions), ([], []))

    def test_a_moved_conversation_gives_the_word_back(self):
        host = FakeHost()
        code, out = self.run_check(host, "--moved-conversation")
        self.assertEqual(code, 0, out)
        self.assertIn("ok    scout: the moved conversation resumes", out)
        self.assertEqual(host.claude, ["yard", "yard-role-scout"])
        self.assertNotIn(host.words["kept"], out)

    def test_a_moved_conversation_without_the_word_fails(self):
        host = FakeHost()
        host.remembers = False
        code, out = self.run_check(host, "--moved-conversation")
        self.assertEqual(code, 1)
        self.assertIn("FAIL  scout: the moved conversation resumes", out)

    def test_slow_sessions_have_time_to_settle_and_reply(self):
        from unittest.mock import patch

        waits = []

        def slow(self, fn, seconds=300):
            if fn.__name__ in ("all_ended", "fresh", "question"):
                waits.append((fn.__name__, seconds))
                if seconds < 1800:
                    return None
            return fn()

        with patch.object(check.Run, "wait", slow):
            code, out = self.run_check(FakeHost(), "--lost-conversation")
        self.assertEqual(code, 0, out)
        self.assertEqual({name for name, _ in waits}, {"all_ended", "fresh", "question"})
        self.assertTrue(all(seconds >= 1800 for _, seconds in waits), waits)
        self.assertIn("ok    scout: a fresh session starts and settles the subject", out)

    def test_a_fresh_session_settles_after_its_conversation_is_lost(self):
        host = FakeHost()
        code, out = self.run_check(host, "--lost-conversation")
        self.assertEqual(code, 0, out)
        self.assertIn("ok    scout: a fresh session starts and settles the subject", out)
        self.assertIn("ANSWERS 1. private before session 3", out)
        self.assertIn("ANSWERS 1. shelving, session 4", out)
        self.assertFalse(any("private before session 3" in post["body"] for post in host.posts))
        self.assertEqual(host.saved, set())

    def test_a_missing_login_stops_both_conversation_checks(self):
        host = FakeHost()
        host.logged_out.add("yard-role-judge")
        code, out = self.run_check(host, "--moved-conversation", "--lost-conversation")
        self.assertEqual(code, 1)
        self.assertIn("FAIL  yard-role-judge has a harness login (missing", out)
        self.assertEqual((host.claude, host.posts), ([], []))

    def test_a_moved_conversation_with_yardd_not_logged_in_starts_nothing(self):
        host = FakeHost()
        host.logged_out.add("yard")
        code, out = self.run_check(host, "--moved-conversation")
        self.assertEqual(code, 1)
        self.assertIn("FAIL  yard has a harness login (missing", out)
        self.assertNotIn("ok    scout", out)
        self.assertEqual((host.claude, host.posts, host.sessions), ([], [], []))

    def test_a_plain_run_with_a_role_not_logged_in_posts_nothing(self):
        host = FakeHost()
        host.logged_out.add("yard-role-judge")
        code, out = self.run_check(host)
        self.assertEqual(code, 1)
        self.assertIn("FAIL  yard-role-judge has a harness login (missing", out)
        self.assertNotIn("ok    scout", out)
        self.assertEqual((host.posts, host.sessions), ([], []))

    def test_read_only_needs_no_login_and_lost_conversation_needs_none_for_yardd(self):
        host = FakeHost()
        host.logged_out |= set(UIDS)
        code, out = self.run_check(host, "--read-only")
        self.assertEqual(code, 0, out)
        host = FakeHost()
        host.logged_out.add("yard")
        code, out = self.run_check(host, "--lost-conversation")
        self.assertEqual(code, 0, out)
        self.assertNotIn("has a harness login", out)


if __name__ == "__main__":
    unittest.main()
