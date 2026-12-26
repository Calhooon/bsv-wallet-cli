#!/usr/bin/env python3
"""tools/differential's own tests (#70): each planted case of the cold review.

    python3 tools/test_differential.py        # every case
    python3 tools/test_differential.py -v     # each by name

Synthetic recordings, built here, stand for the suite's: the comparison is the
tool's own code (tools/differential loaded as a module), and the recording
side is tests/e2e/lib/record.js run under node against a stand-in binary.
The standard library only, like the tool.
"""

import importlib.machinery
import importlib.util
from contextlib import ExitStack
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

# The tool has no .py name; loading it must leave no __pycache__ in tools/.
sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parent.parent
_loader = importlib.machinery.SourceFileLoader("differential", str(ROOT / "tools" / "differential"))
_spec = importlib.util.spec_from_loader("differential", _loader)
D = importlib.util.module_from_spec(_spec)
_loader.exec_module(D)

KEYS = ["11" * 32, "22" * 32, "33" * 32, "44" * 32, "55" * 32]
SCENARIOS = D.scenario_names()


def varint(n):
    return bytes([n]) if n < 0xFD else b"\xfd" + n.to_bytes(2, "little")


def push(data):
    return varint(len(data)) + data if len(data) <= 0x4B else b"\x4c" + bytes([len(data)]) + data


def der(r=None, s=None):
    """A strict DER signature of a random r (its high bit set or not) and a low s."""
    # No leading zero byte in either draw: strict DER has no excess padding.
    r = r if r is not None else bytes([os.urandom(1)[0] | 0x01]) + os.urandom(31)
    s = s if s is not None else bytes([(os.urandom(1)[0] & 0x3F) | 0x01]) + os.urandom(31)
    r = b"\x00" + r if r[0] & 0x80 else r
    body = b"\x02" + bytes([len(r)]) + r + b"\x02" + bytes([len(s)]) + s
    return b"\x30" + bytes([len(body)]) + body


def pubkey():
    return b"\x02" + os.urandom(32)


def raw_tx(inputs, outputs):
    """inputs: (prev txid display bytes, vout, scriptSig); outputs: (satoshis, script)."""
    b = (1).to_bytes(4, "little") + varint(len(inputs))
    for prev, vout, script in inputs:
        b += prev[::-1] + vout.to_bytes(4, "little") + varint(len(script)) + script + b"\xff\xff\xff\xff"
    b += varint(len(outputs))
    for sats, script in outputs:
        b += sats.to_bytes(8, "little") + varint(len(script)) + script
    return b + bytes(4)


def p2pkh():
    return b"\x76\xa9\x14" + os.urandom(20) + b"\x88\xac"


def signed_tx(sighash=0x41, extra=b"", key=None):
    """A one-input P2PKH spend over a random change coin, as a run draws it."""
    sig = push(der() + bytes([sighash])) + push(key or pubkey()) + extra
    return raw_tx([(os.urandom(32), 1, sig)], [(1000, p2pkh()), (4321, p2pkh())]).hex()


def recording(response=None, request=None):
    """A complete recording: four wallets and each phase's calls; the planted value in the first scenario."""
    ev = []

    def add(**e):
        ev.append({"seq": len(ev), **e})

    for seat in ("funder", "A", "B", "C"):
        add(kind="wallet", phase="setup", seat=seat, dir=f"/w/{seat}-{os.urandom(3).hex()}", port=1, identityKey="02" * 33)
        add(kind="cli", phase="setup", seat=seat, argv=["init", "--key", f"<root-key:{seat}>"], exit=0, signal=None, stdout="", stderr="")
    for name in SCENARIOS + ["sweep"]:
        add(kind="http", phase=name, seat="A", method="POST", path="/createAction",
            request=request if name == SCENARIOS[0] else {"description": name}, status=200,
            response=response if name == SCENARIOS[0] else {"ok": True})
        add(kind="cli", phase=name, seat="A", argv=["balance"], exit=0, signal=None, stdout="1000\n", stderr="")
    return ev


def compare(a, b):
    """The tool's comparison of two recordings in memory: (report lines, differences)."""
    lines, count, _, *_, gaps = D.compare_events([D._hexify(e) for e in a], [D._hexify(e) for e in b], SCENARIOS)
    assert not gaps, gaps
    return lines, count


def run_compare(a, b):
    """`tools/differential --compare` on two recordings written as files: (exit code, stdout)."""
    with tempfile.TemporaryDirectory() as tmp:
        files = []
        for name, events in (("a", a), ("b", b)):
            f = Path(tmp) / f"{name}.jsonl"
            f.write_text(events if isinstance(events, str) else "".join(json.dumps(e) + "\n" for e in events))
            files.append(str(f))
        r = subprocess.run([sys.executable, str(ROOT / "tools" / "differential"), "--compare", *files],
                           capture_output=True, text=True)
        return r.returncode, r.stdout


class RecordingHoldsNoKey(unittest.TestCase):
    """Finding 1: no root key reaches a recording."""

    def test_init_key_is_named_by_seat(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            # A stand-in binary that echoes its argv to stdout and stderr, as
            # a careless one might; and fails when asked to.
            bin_ = tmp / "bsv-wallet"
            bin_.write_text('#!/bin/sh\necho "args: $*"\necho "args: $*" >&2\n[ "$1" = fail ] && exit 3\nexit 0\n')
            bin_.chmod(0o755)
            rec = tmp / "rec.jsonl"
            wallet = tmp / "w"
            wallet.mkdir()
            script = f"""
const record = require({json.dumps(str(ROOT / 'tests/e2e/lib/record.js'))});
record.install({json.dumps(str(bin_))});
const {{ execSync }} = require('child_process');
const dir = {json.dumps(str(wallet))};
record.walletDir('wallet-A', dir);
for (const seat of ['wallet-A', 'wallet-B', 'wallet-C', 'funder', 'wallet-D-no-origin']) {{
  execSync(`cd "${{dir}}" && "{bin_}" init --key ${{record.rootKeyFor(seat)}}`, {{ stdio: 'pipe' }});
}}
try {{ execSync(`cd "${{dir}}" && "{bin_}" fail --key ${{record.rootKeyFor('wallet-A')}}`, {{ stdio: 'pipe' }}); }}
catch (e) {{ if (e.message.includes({json.dumps(KEYS[0])})) {{ console.log('LEAK in error'); process.exit(1); }} }}
"""
            env = {**os.environ, "DIFF_RECORD": str(rec), "DIFF_ROOT_KEYS": ",".join(KEYS), "E2E_HERMETIC": "1"}
            r = subprocess.run(["node", "-e", script], env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            text = rec.read_text()
            for k in KEYS:
                self.assertNotIn(k, text)
            events = [json.loads(line) for line in text.splitlines()]
            self.assertEqual(events[0]["argv"], ["init", "--key", "<root-key:A>"])
            self.assertEqual([e["argv"][2] for e in events[:5]],
                             ["<root-key:A>", "<root-key:B>", "<root-key:C>", "<root-key:funder>", "<root-key:D>"])


# The files of the harness that start a wallet, and the name each starts it by.
SCENARIO_FILES = sorted((ROOT / "tests" / "e2e" / "scenarios").glob("*.js"))
STARTS_RE = re.compile(r"\b(?:startWallet\([^,()]+, *|scene\()'([^']+)'")


def wallets_started():
    """Every wallet name the suite starts, from the harness's own source."""
    names = []
    for f in [ROOT / "tests" / "e2e" / "run.js", *SCENARIO_FILES]:
        names += STARTS_RE.findall(f.read_text())
    return names


def root_keys(names, env=None):
    """record.js's key for each name, in a node process of its own."""
    script = (f"const r = require({json.dumps(str(ROOT / 'tests/e2e/lib/record.js'))});"
              f"console.log(JSON.stringify({json.dumps(names)}.map(n => [r.seatOf(n), r.rootKeyFor(n)])))")
    env = {**os.environ, "DIFF_ROOT_KEYS": ",".join(KEYS), "E2E_HERMETIC": "1", **(env or {})}
    return subprocess.run(["node", "-e", script], env=env, capture_output=True, text=True)


class EveryWalletIsSeeded(unittest.TestCase):
    """#797: a wallet the suite starts takes its key from DIFF_ROOT_KEYS; one that drew its own differs at every run."""

    def test_every_wallet_the_suite_starts_has_its_seat_s_key(self):
        names = wallets_started()
        # Each call that starts a wallet is read, or this test proves nothing of it.
        calls = sum(len(re.findall(r"await startWallet\(|\bg\.scene\(", f.read_text()))
                    for f in [ROOT / "tests" / "e2e" / "run.js", *SCENARIO_FILES])
        self.assertEqual(len(names), calls, names)
        r = root_keys(names)
        self.assertEqual(r.returncode, 0, r.stderr)
        by_seat = dict(zip(D.KEY_SEATS, KEYS))
        for name, (seat, key) in zip(names, json.loads(r.stdout)):
            self.assertEqual(key, by_seat[seat], name)
        self.assertEqual({seat for seat, _ in json.loads(r.stdout)}, set(D.KEY_SEATS))

    def test_planted_a_wallet_without_a_key_is_refused_by_name(self):
        r = root_keys(["wallet-E"])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("wallet-E: its seat has no key in DIFF_ROOT_KEYS", r.stderr)

    def test_the_keys_are_refused_outside_the_hermetic_run_and_when_one_is_missing(self):
        r = root_keys(["wallet-D-no-origin"], {"E2E_HERMETIC": ""})
        self.assertIn("DIFF_ROOT_KEYS is set outside E2E_HERMETIC=1", r.stderr)
        r = root_keys(["wallet-A"], {"DIFF_ROOT_KEYS": ",".join(KEYS[:4])})
        self.assertIn("DIFF_ROOT_KEYS must be 5 64-digit", r.stderr)


class NoPassByTheClock(unittest.TestCase):
    """#797: a recorded wallet's served pass falls in no phase; a run that records nothing keeps its own interval."""

    def test_only_a_recording_puts_the_pass_past_the_run(self):
        script = (f"require({json.dumps(str(ROOT / 'tests/e2e/lib/record.js'))});"
                  "console.log(process.env.BROADCAST_RECONCILE_INTERVAL_SECS || 'unset')")
        env = {k: v for k, v in os.environ.items()
               if k not in ("DIFF_RECORD", "DIFF_ROOT_KEYS", "BROADCAST_RECONCILE_INTERVAL_SECS")}
        for extra, want in (({"DIFF_RECORD": os.devnull}, "3600"), ({}, "unset")):
            r = subprocess.run(["node", "-e", script], env={**env, **extra}, capture_output=True, text=True)
            self.assertEqual(r.stdout.strip(), want, r.stderr)


# The phases whose scenario starts a browser gate's wallet D, and the refusal hold's.
GATE_PHASES = [n for n, f in zip(SCENARIOS, SCENARIO_FILES) if "g.scene(" in f.read_text()]
HOLD_PHASE = "refusal-hold"


def suite_recording(now):
    """A recording of the suite's own list at the second `now`: each gate scene starts
    its wallet D under D's key, and scenario 36 reads its open hold from GET /health."""
    out = []
    for e in recording({"ok": True}):
        out.append(e)
        if e["kind"] != "http":
            continue
        if e["phase"] in GATE_PHASES:
            at = {"phase": e["phase"], "seat": "D"}
            out += [
                {**at, "kind": "cli", "argv": ["init", "--key", "<root-key:D>"], "exit": 0, "signal": None,
                 "stdout": "Identity key: 02" + "dd" * 32, "stderr": ""},
                {**at, "kind": "wallet", "dir": f"/w/D-{os.urandom(3).hex()}", "port": 3374, "identityKey": "02" + "dd" * 32},
                {**at, "kind": "http", "method": "POST", "path": "/createSignature", "request": {"keyID": "1"},
                 "status": 200, "response": {"signature": [48, 69, 2, 33]}},
            ]
        if e["phase"] == HOLD_PHASE:
            out.append({"phase": HOLD_PHASE, "seat": "C", "kind": "http", "method": "GET", "path": "/health",
                        "request": None, "status": 200, "response": {"healthy": True, "refusalHolds": {
                            "open": 1, "satoshis": 6000,
                            "holds": [{"txid": "ab" * 32, "road": "reconcile-broadcasts", "since": now}]}}})
    return [{**e, "seq": i} for i, e in enumerate(out)]


class OneBinaryTwice(unittest.TestCase):
    """#797: two recordings of one binary are equal over the suite's own list, and a real
    difference inside the two places the cure touched is still one. The suite itself,
    recorded twice, is differential.yml's own first comparison (a pair takes minutes)."""

    NOW = 1798275161

    def pair(self):
        return suite_recording(self.NOW), suite_recording(self.NOW + 138)

    def one(self, events, phase, **match):
        found = [e for e in events if e["phase"] == phase and all(e.get(k) == v for k, v in match.items())]
        self.assertEqual(len(found), 1, (phase, match))
        return found[0]

    def health(self, events):
        return self.one(events, HOLD_PHASE, path="/health")["response"]["refusalHolds"]

    def assertOneDifference(self, a, b, phase, where):
        code, out = run_compare(a, b)
        self.assertEqual(code, 1, out)
        self.assertIn(f"[{phase}]", out)
        self.assertIn(where, out)
        self.assertIn("DIFFERENTIAL: 1 difference in 1 field over", out)

    def test_two_recordings_of_one_binary_are_equal(self):
        self.assertTrue(GATE_PHASES)
        self.assertIn(HOLD_PHASE, SCENARIOS)
        code, out = run_compare(*self.pair())
        self.assertEqual(code, 0, out)
        self.assertIn("DIFFERENTIAL: 0 differences", out)

    def test_planted_a_change_inside_each_of_wallet_d_s_scenes_is_caught(self):
        for phase in GATE_PHASES:
            with self.subTest(phase=phase):
                a, b = self.pair()
                self.one(b, phase, path="/createSignature")["response"]["signature"][3] = 32
                self.assertOneDifference(a, b, phase, "POST /createSignature (seat D): .response.signature[3]")

    def test_planted_another_identity_of_wallet_d_is_caught(self):
        a, b = self.pair()
        self.one(b, GATE_PHASES[0], kind="wallet")["identityKey"] = "03" + "dd" * 32
        self.assertOneDifference(a, b, GATE_PHASES[0], "wallet (seat D): .identityKey")

    def test_planted_a_change_inside_scenario_36_is_caught(self):
        for field, value in (("road", "ticker"), ("txid", "cd" * 32), ("since", (self.NOW + 138) * 1000),
                             ("since", 0), ("since", str(self.NOW)), ("since", None)):
            with self.subTest(field=field, value=value):
                a, b = self.pair()
                self.health(b)["holds"][0][field] = value
                self.assertOneDifference(a, b, HOLD_PHASE, f"GET /health (seat C): .response.refusalHolds.holds[0].{field}")
        a, b = self.pair()
        self.health(b)["satoshis"] = 5999
        self.assertOneDifference(a, b, HOLD_PHASE, ".response.refusalHolds.satoshis")

    def test_planted_a_since_of_another_answer_is_caught(self):
        a, b = self.pair()
        for events in (a, b):
            self.one(events, HOLD_PHASE, path="/health")["path"] = "/tx/" + "ab" * 32
        self.assertOneDifference(a, b, HOLD_PHASE, "holds[0].since")


class OwnerClocks(unittest.TestCase):
    """#802: the owner's rows and the hold's commands are recorded; their stamps alone are the clock's."""

    NOW = 1798275161
    SEEN = "2026-12-26T14:{}Z"

    def events(self, now, minute):
        """The owner's route, its text and JSON commands, the hold's commands and a held payment's answer."""
        rows = {"grants": [{"originator": "app.example", "key": "[]", "amount": 1500, "grantedAt": now,
                            "expiry": now + 2, "revokedAt": None}],
                "pending": [{"pendingId": 1, "firstSeen": now, "answeredAt": None, "abandonedAt": now + 1,
                             "abandonedUntil": now + 11}],
                "probes": [{"door": "getVersion", "count": 2, "firstSeen": now, "lastSeen": now + 1}]}
        held = {"held": [{"txid": "ab" * 32, "since": now, "ageSeconds": now % 7, "heldSatoshis": 6000}]}
        at = self.SEEN.format(minute)
        posted = f"release-held refused: WoC received it at 2026-12-26T14:{minute}:0{now % 7}Z and never answered"
        when = {"broadcast": {"status": "sending", "hint": {"when": f"2026-12-26T14:{minute}:01.5{now}+00:00"}}}

        def cli(argv, out, code=0):
            return {"kind": "cli", "argv": argv, "exit": code, "signal": None, "stdout": out, "stderr": ""}

        def http(method, path, response):
            return {"kind": "http", "method": method, "path": path, "request": None, "status": 200, "response": response}

        extra = [
            http("GET", "/origins", rows), http("POST", "/origins/answer", json.loads(json.dumps(rows))),
            http("POST", "/internalizeAction", when),
            cli(["origins", "--json", "--all"], json.dumps(rows) + "\n"),
            cli(["origin-grant", "app.example"], f"granted  app.example  []  since {at}  expires never\n"),
            cli(["--json", "actions", "--held"], json.dumps(held)),
            cli(["release-held", "ab" * 32], f"hold: x since {now % 7}s (road daemon): refused; 6000 sats\n"),
            cli(["--json", "release-held", "ab" * 32, "--execute"], json.dumps({"holds": [{"message": posted}]}), 1),
        ]
        out = recording({"ok": True})
        i = next(i for i, e in enumerate(out) if e["phase"] == HOLD_PHASE)
        out[i:i] = [{**e, "phase": HOLD_PHASE, "seat": "C"} for e in extra]
        return [{**e, "seq": i} for i, e in enumerate(out)]

    def pair(self):
        return self.events(self.NOW, "16"), self.events(self.NOW + 138, "18")

    def test_two_recordings_of_one_binary_are_equal(self):
        self.assertEqual(compare(*self.pair()), ([], 0))

    def one_difference(self, find, change, where):
        a, b = self.pair()
        change(next(e for e in b if find(e)))
        lines, count = compare(a, b)
        self.assertEqual(count, 1, lines)
        self.assertIn(where, "\n".join(lines))

    def test_planted_changes_of_an_owner_s_row_are_caught(self):
        def listing(e):
            return e.get("path") == "/origins"

        for key, field, value in (("grants", "expiry", self.NOW + 138 + 3), ("grants", "expiry", 0),
                                  ("grants", "revokedAt", self.NOW), ("grants", "grantedAt", None),
                                  ("grants", "amount", 1501), ("pending", "abandonedUntil", self.NOW + 138 + 12),
                                  ("pending", "answeredAt", self.NOW), ("probes", "count", 3),
                                  ("probes", "lastSeen", (self.NOW + 138) * 1000)):
            with self.subTest(key=key, field=field, value=value):
                self.one_difference(listing, lambda e, k=key, f=field, v=value: e["response"][k][0].__setitem__(f, v),
                                    f".response.{key}[0].")

    def test_planted_changes_of_a_command_s_words_are_caught(self):
        for word, old, new in (("origin-grant", "expires never", "expires 2026-12-26T14:18Z"),
                               ("origin-grant", "granted ", "expired "), ("release-held", "6000 sats", "5999 sats"),
                               ("--execute", "never answered", "refused it"), ("--held", "6000", "5999")):
            with self.subTest(word=word, new=new):
                def change(e, old=old, new=new):
                    self.assertIn(old, e["stdout"])
                    e["stdout"] = e["stdout"].replace(old, new)

                self.one_difference(lambda e, w=word: w in (e.get("argv") or []), change, ".stdout")


class WhatTheBaseDoesNotKnow(unittest.TestCase):
    """#802: a base older than the suite. A scenario that stopped at something the base says it
    does not have is NEW, named and never red; one the base knows and breaks is FAILED, and red."""

    AT = SCENARIOS[3]
    GRANT = {"kind": "cli", "argv": ["origin-grant", "e2e-test"], "exit": 2, "signal": None, "stdout": "",
             "stderr": "error: unrecognized subcommand 'origin-grant'\n\nUsage: bsv-wallet [OPTIONS] <COMMAND>\n"}
    HEALTH = {"kind": "http", "method": "GET", "path": "/health", "request": None, "status": 404, "response": None}
    SEND_WITH = {"kind": "http", "method": "POST", "path": "/createAction", "status": 501,
                 "request": {"options": {"sendWith": ["ab" * 32]}},
                 "response": {"code": "SEND_WITH_NOT_SUPPORTED", "message":
                              "createAction: sendWith is not supported: this wallet cannot yet send a prepared payment. Nothing"}}
    TOOLS = {"kind": "mcp", "listed": ["balance"], "needs": ["balance", "list_origins"]}
    # Each scenario's failure in the harness's own words, as a run records them.
    GRANT_SAYS = f"Command failed: bsv-wallet origin-grant e2e-test\n{GRANT['stderr']}"
    HEALTH_SAYS = "wallet-C /health 404: HTTP 404"
    SEND_WITH_SAYS = json.dumps({"call": "createAction", "message": SEND_WITH["response"]["message"]})
    TOOLS_SAYS = "MCP should expose 37 tools, got 1"

    def base(self, *calls, status="FAIL", more=(), error="an assertion\nand more"):
        """The base's own run of the suite: every scenario passes but AT, whose calls are `calls`."""
        out = []
        for name in SCENARIOS:
            here = [*calls] if name == self.AT else [{"kind": "cli", "argv": ["balance"], "exit": 0, "stdout": "1\n"}, *more]
            here.append({"kind": "scenario", "status": status if name == self.AT else "PASS", "error": error})
            out += [{"phase": name, "seat": "A", **e} for e in here]
        return [{**e, "seq": i} for i, e in enumerate(out)]

    def judged(self, *calls, **kw):
        new, failed = D.judge(self.base(*calls, **kw), SCENARIOS)
        return [n for n, _ in new], [n for n, _ in failed], "".join(w for _, w in new + failed)

    def test_each_word_of_the_binary_that_counts_is_new_with_its_evidence(self):
        flag = {**self.GRANT, "argv": ["actions", "--held"], "stderr": "error: unexpected argument '--held' found\n"}
        for call, error, says in (
            (self.GRANT, self.GRANT_SAYS, "error: unrecognized subcommand 'origin-grant'"),
            (flag, f"Command failed: bsv-wallet actions --held\n{flag['stderr']}", "error: unexpected argument '--held'"),
            (self.HEALTH, self.HEALTH_SAYS, "GET /health answers 404 with an empty body: no such route"),
            (self.SEND_WITH, self.SEND_WITH_SAYS, "sendWith is not supported"),
            (self.TOOLS, self.TOOLS_SAYS, "tools/list has no list_origins"),
            (self.TOOLS, "MCP should have tool 'list_origins', missing from: balance", "tools/list has no list_origins"),
        ):
            with self.subTest(error=error):
                new, failed, why = self.judged(call, error=error)
                self.assertEqual((new, failed), ([self.AT], []))
                self.assertIn(says, why)

    def test_planted_a_scenario_the_base_knows_and_breaks_is_failed(self):
        balance = {"kind": "cli", "argv": ["balance"], "exit": 0, "stdout": "999\n"}
        for what, calls in (
            ("a wrong answer", [balance]),
            ("no call at all", []),
            ("an unknown answer it went on from", [self.HEALTH, balance]),
            ("a 404 that looked and found nothing", [{**self.HEALTH, "response": {"code": "NOT_FOUND"}}]),
            ("a 404 from a door that answers elsewhere", [{**self.HEALTH, "status": 200, "response": {}}, self.HEALTH]),
            ("a 500", [{**self.HEALTH, "status": 500}]),
            ("a command that fails", [{**self.GRANT, "exit": 1, "stderr": "Error: no store"}]),
            ("a command that crashes", [{**self.GRANT, "exit": 101}]),
            ("another usage error", [{**self.GRANT, "stderr": "error: the following required arguments were not provided"}]),
            ("a word the scenario did not write", [{**self.GRANT, "stderr": "error: unrecognized subcommand 'x'"}]),
            ("a refusal of a member it did not send", [{**self.SEND_WITH, "request": {"options": {}}}]),
            ("another refusal", [{**self.SEND_WITH, "response": {"message": "createAction: sendWith is malformed"}}]),
            ("the same words under another status", [{**self.SEND_WITH, "status": 400}]),
            ("an MCP server that lists nothing", [{**self.TOOLS, "listed": []}]),
            ("an MCP server that lists them all", [{**self.TOOLS, "listed": self.TOOLS["needs"]}]),
        ):
            with self.subTest(what=what):
                # The failure names every answer it could, so what the answer is decides alone.
                named = [self.HEALTH_SAYS, self.GRANT_SAYS, self.SEND_WITH_SAYS]
                named += [c.get("stderr") or f"MCP tools, got {len(c.get('listed', ''))}" for c in calls]
                self.assertEqual(self.judged(*calls, error="\n".join(["an assertion", *named])),
                                 ([], [self.AT], "an assertion"))

    def test_planted_an_unknown_answer_the_scenario_expected_is_not_why_it_failed(self):
        """It expects a bare 404 (or clap's word, a 501, a short list), then fails elsewhere, with no
        recorded call between: the answer is the last one, and the failure does not name it."""
        for call, own in ((self.HEALTH, self.HEALTH_SAYS), (self.GRANT, self.GRANT_SAYS),
                          (self.SEND_WITH, self.SEND_WITH_SAYS), (self.TOOLS, self.TOOLS_SAYS)):
            others = [w for w in (self.HEALTH_SAYS, self.GRANT_SAYS, self.SEND_WITH_SAYS, self.TOOLS_SAYS) if w != own]
            for error in ("the store holds 2 rows, wanted 1", "wallet-C /healthy 404: HTTP 404", "got 404", *others):
                with self.subTest(call=call["kind"], error=error):
                    self.assertEqual(self.judged(call, error=error)[:2], ([], [self.AT]))

    def test_the_client_refuses_a_missing_route_in_the_words_the_tool_reads(self):
        """WalletClient's own error for a bare 404 is the one `names_answer` takes; a 404 with a body is an answer."""
        script = (f"const {{ WalletClient }} = require({json.dumps(str(ROOT / 'tests/e2e/lib/wallet-client.js'))});"
                  "const say = p => p.then(v => console.log(JSON.stringify(v)), e => console.log(e.message));"
                  "(async () => { const c = new WalletClient(1, 'wallet-C');"
                  "globalThis.fetch = async () => new Response(null, { status: 404 });"
                  "await say(c.get('health')); await say(c.post('health'));"
                  "globalThis.fetch = async () => new Response('{\"code\":\"NOT_FOUND\"}', { status: 404 });"
                  "await say(c.get('tx/ab')); })()")
        env = {k: v for k, v in os.environ.items() if k not in ("DIFF_RECORD", "DIFF_ROOT_KEYS")}
        r = subprocess.run(["node", "-e", script], env=env, capture_output=True, text=True, check=True)
        self.assertEqual(r.stdout.splitlines(), [self.HEALTH_SAYS, self.HEALTH_SAYS, '{"code":"NOT_FOUND"}'])

    def test_a_scenario_that_passes_past_an_unknown_answer_is_compared(self):
        self.assertEqual(self.judged(self.GRANT, status="PASS"), ([], [], ""))

    def test_a_run_that_ended_early_is_judged_by_nobody(self):
        whole = self.base()
        with self.assertRaisesRegex(D.Failure, f"no result for {re.escape(SCENARIOS[-1])}"):
            D.judge([e for e in whole if e["phase"] != SCENARIOS[-1]], SCENARIOS)

    def pair(self, new, failed, head=None):
        """The pair recorded without `new` and `failed`, each recording saying so."""
        gone = {n for n, _ in new + failed}
        out = []
        for response in ({"ok": 1}, head or {"ok": 1}):
            meta = {"kind": "ports", "seq": -1, "phase": "setup", "ports": {}, "leftOut": {"new": new, "failed": failed}}
            out.append([meta] + [e for e in recording(response) if e["phase"] not in gone])
        return out

    def test_new_is_printed_first_and_never_red(self):
        code, out = run_compare(*self.pair([[self.AT, "no such route"]], []))
        self.assertEqual(code, 0, out)
        self.assertTrue(out.startswith(f"NEW at the head, not compared: 1 of {len(SCENARIOS)} scenarios"), out)
        self.assertIn(f"\n  {self.AT}: no such route\n", out)
        self.assertIn(f"COMPARED: {len(SCENARIOS) - 1} of {len(SCENARIOS)} scenarios", out)
        self.assertRegex(out, r"DIFFERENTIAL: 0 differences over \d+ calls and \d+ commands; .* 1 new, 0 failed")
        code, out = run_compare(recording({"ok": 1}), recording({"ok": 1}))
        self.assertTrue(out.startswith("NEW at the head, not compared: 0 of"), out)

    def test_a_difference_beside_a_new_scenario_is_still_one(self):
        code, out = run_compare(*self.pair([[self.AT, "no such route"]], [], head={"ok": 2}))
        self.assertEqual(code, 1, out)
        self.assertIn("DIFFERENTIAL: 1 difference in 1 field over", out)

    def test_failed_is_red_whatever_the_rest_reads(self):
        code, out = run_compare(*self.pair([], [[self.AT, "an assertion"]]))
        self.assertEqual(code, 2, out)
        self.assertIn(f"FAILED under the base, not compared: 1 of {len(SCENARIOS)} scenarios", out)

    def test_planted_a_scenario_missing_that_no_list_names_is_incomplete(self):
        a, b = self.pair([[self.AT, "no such route"]], [])
        gone = [e for e in b if e["phase"] != SCENARIOS[5]]
        self.assertEqual(run_compare(a, gone)[0], 3)
        b[0] = {**b[0], "leftOut": {"new": [], "failed": []}}
        code, out = run_compare(a, b)
        self.assertEqual(code, 3, out)
        self.assertIn("were not recorded without the same scenarios", out)

    def test_the_pair_is_recorded_again_without_them_and_only_then(self):
        ports = D.parse_ports("50000,50001,50002,50003,50004")
        for base_exit, same, want in ((1, False, ["base", "base-compared", "head"]), (0, False, ["base", "head"]),
                                      (1, True, ["run1", "run2"])):
            with self.subTest(base_exit=base_exit, same=same), tempfile.TemporaryDirectory() as tmp:
                calls = []

                def record(binary, keys, out, name, chosen, leave_out=None):
                    calls.append(name)
                    self.assertEqual(leave_out, {"new": [[self.AT, mock.ANY]], "failed": []} if len(want) == 3 and len(calls) > 1 else None)
                    (out / f"{name}.jsonl").write_text("".join(json.dumps(e) + "\n" for e in self.base(self.HEALTH, error=self.HEALTH_SAYS)))
                    return out / f"{name}.jsonl", base_exit if len(calls) == 1 else 0, "Passed: ?"

                argv = ["differential", "--head-bin", "h", "--out", tmp, *(["--same"] if same else ["--base-bin", "b"])]
                with mock.patch.object(sys, "argv", argv), mock.patch.object(sys, "stdout"), \
                        mock.patch.object(sys, "stderr"), mock.patch.object(D, "choose_ports", return_value=ports), \
                        mock.patch.object(D, "record", side_effect=record):
                    D.main()
                self.assertEqual(calls, want)

    def test_a_host_the_wall_refused_is_the_base_s_difference_and_the_head_s_fault(self):
        """run.js's exit 3: every scenario passed, a host the harness does not list was refused."""
        for codes, same, want in (((3, 0), False, 1), ((0, 3), False, 2), ((1, 0), False, 2), ((3, 0), True, 2)):
            with self.subTest(codes=codes, same=same), tempfile.TemporaryDirectory() as tmp:
                left = list(codes)

                def record(binary, keys, out, name, chosen, leave_out=None):
                    code = left.pop(0)
                    host = {"CONNECT arc.example:443": 44} if code == 3 else {}
                    events = [*recording({"ok": 1})]
                    events += [{"phase": n, "kind": "scenario", "status": "PASS"} for n in SCENARIOS]
                    events.append({"phase": "sweep", "kind": "stub", "calls": {}, "walled": host})
                    order = {n: i for i, n in enumerate(["setup", *SCENARIOS, "sweep"])}
                    events.sort(key=lambda e: order[e["phase"]])
                    rec = out / f"{name}.jsonl"
                    rec.write_text("".join(json.dumps({**e, "seq": i}) + "\n" for i, e in enumerate(events)))
                    return rec, code, "Passed: ?"

                argv = ["differential", "--head-bin", "h", "--out", tmp, *(["--same"] if same else ["--base-bin", "b"])]
                with mock.patch.object(sys, "argv", argv), mock.patch.object(sys, "stdout"), \
                        mock.patch.object(sys, "stderr"), mock.patch.object(D, "record", side_effect=record):
                    self.assertEqual(D.main(), want)
                report = (Path(tmp) / "report.txt").read_text()
                self.assertEqual("alone asks, refused by the wall" in report, 3 in codes, report[:600])

    def test_the_harness_leaves_out_only_under_a_recording_and_only_its_own(self):
        script = (f"const r = require({json.dumps(str(ROOT / 'tests/e2e/lib/record.js'))});"
                  "console.log(JSON.stringify(r.leftOut(['one', 'two'])))")
        env = {k: v for k, v in os.environ.items() if k not in ("DIFF_RECORD", "DIFF_ROOT_KEYS", "DIFF_LEAVE_OUT")}
        for extra, want in (({}, "[]"), ({"DIFF_RECORD": os.devnull, "DIFF_LEAVE_OUT": '["two"]'}, '["two"]'),
                            ({"DIFF_LEAVE_OUT": '["two"]'}, "DIFF_LEAVE_OUT is set without DIFF_RECORD"),
                            ({"DIFF_RECORD": os.devnull, "DIFF_LEAVE_OUT": '["six"]'}, "names no scenario of the suite: six")):
            with self.subTest(extra=extra):
                r = subprocess.run(["node", "-e", script], env={**env, **extra}, capture_output=True, text=True)
                self.assertIn(want, r.stdout + r.stderr)
                self.assertEqual(r.returncode == 0, want.startswith("["))


class EveryDifferingField(unittest.TestCase):
    """#802: a call that differs in several fields names each; the first hides none of the rest."""

    AT = SCENARIOS[2]

    def pair(self, kind, **fields):
        a, b = recording(), recording()
        next(e for e in b if e["phase"] == self.AT and e["kind"] == kind).update(fields)
        return a, b

    def differs(self, a, b, summary, *paths):
        code, out = run_compare(a, b)
        self.assertEqual(code, 1, out)
        self.assertIn(f"DIFFERENTIAL: {summary} over", out)
        found = re.findall(r"^  #\d+ .* \(seat A\): (\S+)$", out, re.M)
        self.assertEqual(found, list(paths), out)

    def test_planted_a_command_that_differs_in_stdout_and_stderr_names_both(self):
        self.differs(*self.pair("cli", stdout="999\n", stderr=" INFO bsv_wallet_cli::x: y\n"),
                     "1 difference in 2 fields", ".stdout", ".stderr")

    def test_planted_the_outcome_is_named_before_the_words(self):
        self.differs(*self.pair("cli", exit=1, stdout="", stderr="Error: x\n"),
                     "1 difference in 3 fields", ".exit", ".stdout", ".stderr")
        self.differs(*self.pair("http", status=500, response={"code": "X"}),
                     "1 difference in 2 fields", ".status", ".response.ok", ".response.code")

    def test_planted_each_member_of_a_json_answer_is_named(self):
        a, b = self.pair("cli", stdout='{"kept": 1, "sum": 6, "txid": "x"}\n')
        for e in a:
            if e["kind"] == "cli" and e["phase"] == self.AT:
                e["stdout"] = '{"sum": 5, "txid": "x", "was": 1}\n'
        self.differs(a, b, "1 difference in 1 field", ".stdout.$json.sum", ".stdout.$json.was", ".stdout.$json.kept")

    def test_two_calls_count_as_two_and_a_call_one_side_made_holds_no_field(self):
        a, b = self.pair("cli", stdout="999\n", stderr="x")
        next(e for e in b if e["phase"] == self.AT and e["kind"] == "http")["status"] = 500
        self.differs(a, b, "2 differences in 3 fields", ".status", ".stdout", ".stderr")
        b.append({"kind": "cli", "seq": len(b), "phase": "sweep", "seat": "A", "argv": ["x"], "exit": 0, "stdout": ""})
        self.assertIn("3 differences in 3 fields over", run_compare(a, b)[1])


class ScriptSigPushes(unittest.TestCase):
    """Finding 2: an input script is its pushes, not one opaque atom."""

    def test_floor_two_draws_are_equal(self):
        lines, count = compare(recording({"tx": signed_tx()}), recording({"tx": signed_tx()}))
        self.assertEqual(count, 0, lines)

    def test_planted_sighash_c1_is_caught(self):
        # The review's plant: every input signed with sighash 0xC1 against a 0x41 preimage.
        lines, count = compare(recording({"tx": signed_tx(0x41)}), recording({"tx": signed_tx(0xC1)}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".script.pushes[0].sighash", lines[1])
        self.assertIn('base "41"', lines[1])
        self.assertIn('head "c1"', lines[1])

    def test_planted_push_count_is_caught(self):
        lines, count = compare(recording({"tx": signed_tx()}), recording({"tx": signed_tx(extra=push(b"\x01"))}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".script.pushes.length", lines[1])

    def test_planted_pubkey_length_is_caught(self):
        long_key = b"\x04" + os.urandom(64)
        lines, count = compare(recording({"tx": signed_tx()}), recording({"tx": signed_tx(key=long_key)}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".script.pushes[1].", lines[1])

    def test_planted_high_s_is_caught(self):
        high = signed_tx()
        # The same draw with s = n - 1 (high, still strict DER).
        s = (D.SECP256K1_N - 1).to_bytes(32, "big")
        sig = push(der(s=b"\x00" + s) + b"\x41") + push(pubkey())
        high = raw_tx([(os.urandom(32), 1, sig)], [(1000, p2pkh()), (4321, p2pkh())]).hex()
        lines, count = compare(recording({"tx": signed_tx()}), recording({"tx": high}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".lowS", lines[1])


class LengthsInPlaceholders(unittest.TestCase):
    """Finding 3: a renamed reference, derivation or ciphertext keeps its decoded length."""

    def b64(self, n):
        import base64
        return base64.b64encode(os.urandom(n)).decode()

    def test_seeded_reference_and_derivation_are_literal(self):
        ref, derivation = self.b64(12), self.b64(16)
        a = recording({"reference": ref, "ciphertext": os.urandom(80).hex()}, {"derivationPrefix": derivation})
        b = recording({"reference": ref, "ciphertext": os.urandom(80).hex()}, {"derivationPrefix": derivation})
        lines, count = compare(a, b)
        self.assertEqual(count, 0, lines)
        lines, count = compare(a, recording({"reference": self.b64(12), "ciphertext": os.urandom(80).hex()}, {"derivationPrefix": self.b64(16)}))
        self.assertEqual(count, 1, lines)
        self.assertIn("derivationPrefix", lines[1])
        lines, count = compare(a, recording({"reference": self.b64(12), "ciphertext": os.urandom(80).hex()}, {"derivationPrefix": derivation}))
        self.assertEqual(count, 1, lines)
        self.assertIn("reference", lines[1])

    def test_planted_reference_grown_by_four_characters_is_caught(self):
        ref = self.b64(12)
        grown = ref + self.b64(3)  # four characters more, three bytes
        self.assertEqual(len(grown), len(ref) + 4)
        lines, count = compare(recording({"reference": ref}), recording({"reference": grown}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".response.reference", lines[1])
        self.assertIn(ref, lines[1])
        self.assertIn(grown, lines[1])

    def test_planted_derivation_length_is_caught(self):
        lines, count = compare(recording(None, {"derivationPrefix": self.b64(16)}),
                               recording(None, {"derivationPrefix": self.b64(32)}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".request.derivationPrefix", lines[1])

    def test_planted_ciphertext_length_is_caught(self):
        lines, count = compare(recording({"ciphertext": os.urandom(80).hex()}),
                               recording({"ciphertext": os.urandom(81).hex()}))
        self.assertEqual(count, 1, lines)
        self.assertIn("/80B>", lines[1])


class BroadcasterWallCounts(unittest.TestCase):
    def test_promise_all_provider_attempts_are_compared(self):
        a, b = recording({"ok": True}), recording({"ok": True})
        for events, count in [(a, 1), (b, 2)]:
            events.append({"kind": "stub", "seq": len(events), "phase": SCENARIOS[0],
                           "calls": {}, "walled": {"CONNECT api.bitails.io:443": count}})
        lines, count = compare(a, b)
        self.assertEqual(count, 1, lines)
        self.assertIn("walled", lines[1])


def without(events, drop):
    return [e for e in events if not drop(e)]


class FailClosed(unittest.TestCase):
    """Finding 4: a recording that is not a whole run is exit 3, never 0 and never 1."""

    def assertIncomplete(self, a, b, why):
        code, out = run_compare(a, b)
        self.assertEqual(code, 3, out)
        self.assertIn("DIFFERENTIAL: INCOMPLETE recording", out)
        self.assertIn(why, out)

    def test_whole_and_equal_is_0(self):
        code, out = run_compare(recording({"ok": 1}), recording({"ok": 1}))
        self.assertEqual(code, 0, out)

    def test_whole_with_a_difference_is_1(self):
        code, out = run_compare(recording({"ok": 1}), recording({"ok": 2}))
        self.assertEqual(code, 1, out)

    def test_planted_two_empty_recordings(self):
        self.assertIncomplete("", "", "base: no events")

    def test_planted_no_commands(self):
        r = without(recording(), lambda e: e["kind"] == "cli")
        self.assertIncomplete(r, r, "no commands")

    def test_planted_no_http_calls(self):
        r = without(recording(), lambda e: e["kind"] == "http")
        self.assertIncomplete(r, r, "no HTTP calls")

    def test_planted_no_wallet_events(self):
        r = without(recording(), lambda e: e["kind"] == "wallet")
        self.assertIncomplete(r, r, "no wallet events")

    def test_planted_truncated_mid_line(self):
        text = "".join(json.dumps(e) + "\n" for e in recording())
        self.assertIncomplete(recording(), text[: len(text) - 40], "head: line")

    def test_planted_truncated_at_a_line(self):
        r = recording()
        self.assertIncomplete(r, r[: len(r) // 2], "head: no sweep phase")

    def test_planted_one_call_fewer(self):
        r = recording()
        fewer = [e for i, e in enumerate(r) if not (e["phase"] == SCENARIOS[5] and e["kind"] == "cli")]
        self.assertIncomplete(r, fewer, f"phase {SCENARIOS[5]}: base 2 calls and commands, head 1")

    def test_planted_no_setup_phase(self):
        r = without(recording(), lambda e: e["phase"] == "setup")
        self.assertIncomplete(r, r, "no setup phase")

    def test_planted_no_sweep_phase(self):
        r = without(recording(), lambda e: e["phase"] == "sweep")
        self.assertIncomplete(r, r, "no sweep phase")

    def test_planted_a_scenario_missing(self):
        gone = SCENARIOS[len(SCENARIOS) // 2]
        r = without(recording(), lambda e: e["phase"] == gone)
        self.assertIncomplete(r, r, f"{len(SCENARIOS) - 1} scenario phases, the suite has {len(SCENARIOS)}")
        self.assertIncomplete(r, r, f"no {gone} phase")

    def test_planted_a_phase_the_suite_lacks(self):
        r = recording()
        r.append({**r[-1], "seq": len(r), "phase": "a-planted-scenario"})
        self.assertIncomplete(r, r, "a phase the suite does not have: a-planted-scenario")

    def test_the_suite_is_the_harness_s_own_list(self):
        """One name per scenario file, in the files' order: no count is written here."""
        files = sorted((ROOT / "tests" / "e2e" / "scenarios").glob("*.js"))
        self.assertTrue(files, "the harness has no scenario file")
        self.assertEqual(len(SCENARIOS), len(files))
        self.assertEqual(len(set(SCENARIOS)), len(files), f"a name twice: {SCENARIOS}")
        for name, file in zip(SCENARIOS, files):
            self.assertRegex(file.read_text(), rf"name: *'{re.escape(name)}'", file.name)


class LogRulesOnlyOnStderr(unittest.TestCase):
    """Finding 7: the clock and length rules of cli.stderr touch nothing else; revelationTime is its own."""

    def test_floor_stderr_clock_and_lengths(self):
        a, b = recording(), recording()
        a[-1]["stderr"] = "2026-10-24T03:45:52.008Z  INFO explorer_call ms=12 bytes=4021\n"
        b[-1]["stderr"] = "2026-10-24T03:46:01.311Z  INFO explorer_call ms=9 bytes=4022\n"
        lines, count = compare(a, b)
        self.assertEqual(count, 0, lines)

    def test_planted_a_time_in_a_response_is_caught(self):
        lines, count = compare(recording({"createdAt": "2026-10-24T03:45:52.008Z"}),
                               recording({"createdAt": "2026-10-24T03:46:52.008Z"}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".response.createdAt", lines[1])

    def test_planted_ms_in_stdout_is_caught(self):
        a, b = recording(), recording()
        a[-1]["stdout"], b[-1]["stdout"] = "took ms=12 bytes=40\n", "took ms=13 bytes=41\n"
        lines, count = compare(a, b)
        self.assertEqual(count, 1, lines)
        self.assertIn(".stdout", lines[1])

    def test_revelation_time_is_its_own_entry(self):
        lines, count = compare(recording({"revelationTime": "2026-10-24T03:45:52.008Z"}),
                               recording({"revelationTime": "2026-10-24T03:47:00.100Z"}))
        self.assertEqual(count, 0, lines)
        self.assertTrue(any("revelationTime" in field for field, _ in D.EXCLUSIONS))

    def test_planted_revelation_time_form_is_caught(self):
        lines, count = compare(recording({"revelationTime": "2026-10-24T03:45:52.008Z"}),
                               recording({"revelationTime": "1761277552008"}))
        self.assertEqual(count, 1, lines)
        self.assertIn(".response.revelationTime", lines[1])


def with_polls(events, seat, n):
    """The recording in setup.js's order for `seat` (init, `n` refused readiness polls, its wallet event)."""
    out = list(events)
    wallet = out.pop(next(i for i, e in enumerate(out) if e["kind"] == "wallet" and e["seat"] == seat))
    init = next(i for i, e in enumerate(out) if e["kind"] == "cli" and e["seat"] == seat and e["argv"][0] == "init")
    poll = {"kind": "http", "phase": "setup", "seat": seat, "method": "GET", "path": "/isAuthenticated",
            "request": None, "status": None, "response": None, "error": "fetch failed"}
    out[init + 1 : init + 1] = [dict(poll) for _ in range(n)] + [wallet]
    return [{**e, "seq": i} for i, e in enumerate(out)]


class ReadinessPollsOnly(unittest.TestCase):
    """Finding 8: only the polls before a wallet's start go; an unanswered call elsewhere stays."""

    def test_floor_poll_counts_differ(self):
        lines, count = compare(with_polls(recording(), "A", 1), with_polls(recording(), "A", 4))
        self.assertEqual(count, 0, lines)

    def test_planted_a_wallet_that_stops_answering_mid_run_is_caught(self):
        a, b = recording(), recording()
        dead = {"kind": "http", "seq": len(b), "phase": SCENARIOS[3], "seat": "A", "method": "GET",
                "path": "/isAuthenticated", "request": None, "status": None, "response": None, "error": "fetch failed"}
        b.append(dead)
        code, out = run_compare(a, b)
        self.assertNotEqual(code, 0, out)
        self.assertIn("GET /isAuthenticated (seat A): only the head made this call", out)


class StubCounts(unittest.TestCase):
    """Finding 9: the stub's per-provider counts are in the recording, so a ladder change shows."""

    def with_stub(self, calls):
        r = recording()
        r.append({"kind": "stub", "seq": len(r), "phase": "sweep", "calls": calls})
        return r

    def test_floor_same_counts(self):
        calls = {"woc": {"GET /tx/{id}/hex 200": 2}, "bitails": {"GET /tx/{id} 200": 1}}
        lines, count = compare(self.with_stub(calls), self.with_stub(json.loads(json.dumps(calls))))
        self.assertEqual(count, 0, lines)

    def test_planted_the_ladder_asks_another_rung(self):
        lines, count = compare(self.with_stub({"woc": {"GET /tx/{id}/hex 200": 2}}),
                               self.with_stub({"woc": {"GET /tx/{id}/hex 200": 1}, "bananablocks": {"GET /tx/{id}/hex 200": 1}}))
        self.assertEqual(count, 1, lines)
        self.assertIn("the stub's calls at the phase's end", lines[1])
        self.assertIn(".calls.woc", lines[1])


class RunIsolation(unittest.TestCase):
    """#192: another run owns its scratch paths and its listening ports."""

    def test_chosen_ports_are_distinct_off_registry_and_held_ports(self):
        with ExitStack() as stack:
            held = set()
            for _ in range(5):
                sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
                sock.bind(("127.0.0.1", 0))
                sock.listen()
                held.add(sock.getsockname()[1])
            ports = D.choose_ports()
            chosen = set(map(int, ports.values()))
            self.assertEqual(list(ports), list(D.PORT_SEATS))
            self.assertEqual(len(chosen), 5)
            self.assertFalse(chosen & D.FORBIDDEN_PORTS)
            self.assertFalse(chosen & held)

    def test_chooser_retries_registry_duplicate_and_answering_ports(self):
        candidates = iter([3320, 50100, 50100, 50101, 50102, 50103, 50104, 50105])
        sock = mock.MagicMock()
        sock.__enter__.return_value = sock
        sock.getsockname.side_effect = lambda: ("127.0.0.1", next(candidates))

        def connect(address, **kwargs):
            self.assertNotIn(address[1], D.FORBIDDEN_PORTS)
            if address[1] == 50101:
                return mock.MagicMock()
            raise ConnectionRefusedError()

        with mock.patch.object(D.socket, "socket", return_value=sock), \
                mock.patch.object(D.socket, "create_connection", side_effect=connect):
            self.assertEqual(list(D.choose_ports().values()), ["50100", "50102", "50103", "50104", "50105"])
        self.assertEqual(sock.bind.call_args_list, [mock.call(("127.0.0.1", 0))] * 8)

    def test_output_paths_in_the_same_second_have_random_suffixes(self):
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(D, "scratch_root", return_value=Path(tmp) / "scratch"), \
                mock.patch.object(D.time, "strftime", return_value="run-20261026T010203-"):
            a, b = D.default_out(), D.default_out()
            self.assertNotEqual(a, b)
            for path in (a, b):
                self.assertTrue(path.is_dir())
                self.assertTrue(path.name.startswith("run-20261026T010203-"))
                self.assertGreater(len(path.name), len("run-20261026T010203-"))

    def test_second_base_cleanup_preserves_the_first_worktree(self):
        sha = "a" * 40
        trees, targets, removed = [], [], []
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)

            def git(cmd, **kwargs):
                tree = Path(cmd[-2] if cmd[2] == "add" else cmd[-1])
                if cmd[2] == "add":
                    trees.append(tree)
                    (tree / "owned").write_text("this run")
                    if len(trees) == 1:
                        D.build_base("same-rev", destination=root / "run-b")
                        self.assertTrue((tree / "owned").is_file())
                        self.assertFalse(trees[1].exists())
                else:
                    removed.append(tree)
                    shutil.rmtree(tree)

            def build(tree, target):
                targets.append(target)
                self.assertTrue((tree / "owned").is_file())
                self.assertTrue(tree.name.startswith(f"base-{sha[:12]}-"))
                self.assertGreater(len(tree.name), len(f"base-{sha[:12]}-"))
                (target / "release").mkdir(exist_ok=True)
                for name in ("bsv-wallet", "bsv-wallet-mcp"):
                    (target / "release" / name).write_bytes(b"built")
                return target / "release" / "bsv-wallet"

            with mock.patch.object(D, "scratch_root", return_value=root), \
                    mock.patch.object(D.subprocess, "run", return_value=mock.Mock(stdout=sha)), \
                    mock.patch.object(D, "run", side_effect=git), \
                    mock.patch.object(D, "build", side_effect=build):
                D.build_base("same-rev", destination=root / "run-a")
            self.assertNotEqual(*trees)
            self.assertEqual(removed, list(reversed(trees)))
            self.assertEqual(targets, [root / f"target-base-{sha[:12]}"] * 2)
            self.assertFalse(any(tree.exists() for tree in trees))

    def test_failed_base_build_removes_only_its_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            other = root / ("base-" + "a" * 12)
            other.mkdir()
            (other / "owned").write_text("another run")

            def git(cmd, **kwargs):
                if cmd[2] == "remove":
                    shutil.rmtree(cmd[-1])

            with mock.patch.object(D, "scratch_root", return_value=root), \
                    mock.patch.object(D.subprocess, "run", return_value=mock.Mock(stdout="a" * 40)), \
                    mock.patch.object(D, "run", side_effect=git), \
                    mock.patch.object(D, "build", side_effect=D.Failure("planted build failure")):
                with self.assertRaisesRegex(D.Failure, "planted build failure"):
                    D.build_base("same-rev", root / "explicit-target", destination=root / "run")
            self.assertEqual(set(root.iterdir()), {other, root / "explicit-target"})
            self.assertTrue((other / "owned").is_file())
            with (root / "explicit-target" / ".differential.lock").open("a") as probe:
                D.fcntl.flock(probe, D.fcntl.LOCK_EX | D.fcntl.LOCK_NB)

    def test_planted_cache_replacement_keeps_copied_binaries_under_one_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "cache"
            generation = 0

            def assert_locked():
                with (target / ".differential.lock").open("a") as probe:
                    with self.assertRaises(BlockingIOError):
                        D.fcntl.flock(probe, D.fcntl.LOCK_EX | D.fcntl.LOCK_NB)

            def git(cmd, **kwargs):
                if cmd[2] == "remove":
                    shutil.rmtree(cmd[-1])

            def build(tree, cache):
                nonlocal generation
                assert_locked()
                generation += 1
                (cache / "release").mkdir(exist_ok=True)
                for name in ("bsv-wallet", "bsv-wallet-mcp"):
                    replacement = cache / "release" / (name + ".new")
                    replacement.write_bytes(f"{name}: build {generation}".encode())
                    replacement.chmod(0o755)
                    replacement.replace(cache / "release" / name)
                return cache / "release" / "bsv-wallet"

            copy2 = shutil.copy2

            def copy(source, destination):
                assert_locked()
                return copy2(source, destination)

            with mock.patch.object(D, "scratch_root", return_value=root / "scratch"), \
                    mock.patch.object(D.subprocess, "run", return_value=mock.Mock(stdout="a" * 40)), \
                    mock.patch.object(D, "run", side_effect=git), \
                    mock.patch.object(D, "build", side_effect=build), \
                    mock.patch.object(D.shutil, "copy2", side_effect=copy) as copies:
                binary_a, _ = D.build_base("same-rev", target, destination=root / "run-a")
                before = {p.name: p.read_bytes() for p in binary_a.parent.iterdir()}
                cache_inode = (target / "release" / "bsv-wallet").stat().st_ino
                binary_b, _ = D.build_base("same-rev", target, destination=root / "run-b")
                self.assertEqual(copies.call_count, 4)
            self.assertNotEqual(cache_inode, (target / "release" / "bsv-wallet").stat().st_ino)
            for name, content in before.items():
                self.assertEqual((binary_a.parent / name).read_bytes(), content)
                self.assertNotEqual((target / "release" / name).read_bytes(), content)
                self.assertEqual((binary_b.parent / name).read_bytes(),
                                 (target / "release" / name).read_bytes())
                self.assertTrue(os.access(binary_a.parent / name, os.X_OK))
            with (target / ".differential.lock").open("a") as probe:
                D.fcntl.flock(probe, D.fcntl.LOCK_EX | D.fcntl.LOCK_NB)

    def test_failed_copy_releases_lock_and_removes_its_worktree(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "cache"

            def git(cmd, **kwargs):
                if cmd[2] == "remove":
                    shutil.rmtree(cmd[-1])

            with mock.patch.object(D, "scratch_root", return_value=root / "scratch"), \
                    mock.patch.object(D.subprocess, "run", return_value=mock.Mock(stdout="a" * 40)), \
                    mock.patch.object(D, "run", side_effect=git), \
                    mock.patch.object(D, "build", return_value=target / "release" / "bsv-wallet"), \
                    mock.patch.object(D, "copy_binaries", side_effect=OSError("planted copy failure")):
                with self.assertRaisesRegex(OSError, "planted copy failure"):
                    D.build_base("same-rev", target, destination=root / "run")
            self.assertEqual(list((root / "scratch").iterdir()), [])
            with (target / ".differential.lock").open("a") as probe:
                D.fcntl.flock(probe, D.fcntl.LOCK_EX | D.fcntl.LOCK_NB)

    def test_built_head_is_copied_and_ports_chosen_after_both_builds(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "head-target"
            target.mkdir()
            out = root / "run"
            before = {name: f"{name}: head build".encode()
                      for name in ("bsv-wallet", "bsv-wallet-mcp")}
            for name, content in before.items():
                (target / name).write_bytes(content)
            calls = []
            ports = D.parse_ports("50000,50001,50002,50003,50004")

            def build(*args):
                calls.append("head build")
                return target / "bsv-wallet"

            def base(*args, **kwargs):
                calls.append("base build")
                return out / "bin-base" / "bsv-wallet", "a" * 40

            def choose():
                calls.append("ports")
                return ports

            def record(binary, keys, run_out, name, chosen, leave_out=None):
                calls.append(name)
                self.assertEqual(chosen, ports)
                if name == "base":
                    for binary_name in before:
                        (target / binary_name).write_bytes(b"planted later head build")
                else:
                    self.assertEqual(binary, out / "bin-head" / "bsv-wallet")
                    for binary_name, content in before.items():
                        self.assertEqual((binary.parent / binary_name).read_bytes(), content)
                return out / f"{name}.jsonl", 0, f"Passed: {len(SCENARIOS)}/{len(SCENARIOS)}"

            with mock.patch.object(sys, "argv", ["differential", "--base", "base-rev", "--out", str(out)]), \
                    mock.patch.object(sys, "stdout"), mock.patch.object(sys, "stderr"), \
                    mock.patch.object(D, "head_target", return_value=target), \
                    mock.patch.object(D, "build", side_effect=build), \
                    mock.patch.object(D, "build_base", side_effect=base), \
                    mock.patch.object(D, "choose_ports", side_effect=choose), \
                    mock.patch.object(D, "record", side_effect=record), \
                    mock.patch.object(D, "compare", return_value=("DIFFERENTIAL: 0 differences", 0, [], [])):
                self.assertEqual(D.main(), 0)
            self.assertEqual(calls, ["head build", "base build", "ports", "base", "head"])

    def test_explicit_ports_refuse_each_registry_port_by_name_before_building(self):
        for index, name in enumerate(D.PORT_SEATS):
            for port in D.FORBIDDEN_PORTS:
                values = [3370, 3371, 3372, 3373, 3380]
                values[index] = port
                with self.subTest(name=name, port=port):
                    result = subprocess.run(
                        [sys.executable, str(ROOT / "tools/differential"), "--ports", ",".join(map(str, values))],
                        capture_output=True, text=True,
                    )
                    self.assertEqual(result.returncode, 2)
                    self.assertIn(f"{name} port {port} belongs to the registry", result.stderr)
                    self.assertNotIn("+ cargo", result.stderr)

    def test_explicit_ports_keep_the_requested_order_and_validate_shape(self):
        self.assertEqual(list(D.parse_ports("3370,3371,3372,3373,3380").values()),
                         ["3370", "3371", "3372", "3373", "3380"])
        for invalid in ("1,2,3,4", "1,2,3,4,5,6", "a,2,3,4,5", "1,2,3,4,4", "0,2,3,4,5", "65536,2,3,4,5"):
            with self.subTest(invalid=invalid), self.assertRaises(D.argparse.ArgumentTypeError):
                D.parse_ports(invalid)


class RecordedPorts(unittest.TestCase):
    """#192: --compare across invocations renames only recorded run ports."""

    def at_ports(self, start):
        ports = dict(zip(D.PORT_SEATS, map(str, range(start, start + 5))))
        events = recording({"ok": True})
        for event in events:
            if event["kind"] == "wallet":
                name = next(name for name, seat in D.PORT_SEATS.items() if seat == event["seat"])
                event["port"] = int(ports[name])
        events[-1]["argv"] += ["--port", ports["WALLET_A_PORT"], "--url", f"http://localhost:{start}/isAuthenticated"]
        events[-1]["stdout"] = json.dumps({"stub": f"http://127.0.0.1:{start + 4}/arc", "amount": 50000})
        return [{"kind": "ports", "seq": -1, "phase": "setup", "ports": ports}] + events

    def test_separate_runs_compare_equal_with_different_ports(self):
        a, b = self.at_ports(50000), self.at_ports(51000)
        code, out = run_compare(a, b)
        self.assertEqual(code, 0, out)
        self.assertIn("DIFFERENTIAL: 0 differences", out)
        self.assertTrue(any("wallet.port" in field for field, _ in D.EXCLUSIONS))

    def test_separate_root_keys_still_differ_after_port_normalization(self):
        a, b = self.at_ports(50000), self.at_ports(51000)
        b[1]["identityKey"] = "03" * 33
        code, out = run_compare(a, b)
        self.assertEqual(code, 1, out)
        self.assertIn(".identityKey", out)
        self.assertIn("DIFFERENTIAL: 1 difference", out)

    def test_planted_amount_and_unknown_url_ports_stay_compared(self):
        a, b = self.at_ports(50000), self.at_ports(51000)
        b[-1]["stdout"] = json.dumps({"stub": "http://127.0.0.1:51004/arc", "amount": 51000})
        lines, count = compare(a, b)
        self.assertEqual(count, 1, lines)
        self.assertIn("amount", lines[1])
        for events, port in ((a, 52000), (b, 52001)):
            events[-1]["stdout"] = f"http://localhost:{port}/unexpected"
        lines, count = compare(a, b)
        self.assertEqual(count, 1, lines)
        self.assertIn("52000", lines[1])
        self.assertIn("52001", lines[1])

    def test_legacy_recordings_name_wallet_ports_without_metadata(self):
        a, b = self.at_ports(50000)[1:], self.at_ports(51000)[1:]
        a[-1]["stdout"] = b[-1]["stdout"] = "1000\n"
        lines, count = compare(a, b)
        self.assertEqual(count, 0, lines)


def plant_sighash(events, old=0x41, new=0xC1):
    """The events with every input signature's sighash byte `old` rewritten `new`, as a
    build signing with the wrong byte would: each transaction's txid recomputed and
    every reference to it (a child's input, a txid field, a merkle leaf, either byte
    order) rewritten to the new one, so only the sighash byte tells the two apart."""
    raws = {}  # old txid (display hex) -> old raw tx

    def walk(v, fn):
        if isinstance(v, dict):
            return {k: walk(x, fn) for k, x in v.items()}
        if isinstance(v, list):
            return [walk(x, fn) for x in v]
        return fn(v) if isinstance(v, str) else v

    def gather(v):
        for m in D.HEX_RE.finditer(v):
            h = m.group(0)[: len(m.group(0)) // 2 * 2]
            c = D.parse_container(bytes.fromhex(h))
            if c is None:
                continue
            raw = bytes.fromhex(h)
            for t in [c["tx"]] if c["form"] == "raw" else [t["tx"] for t in c["txs"] if "tx" in t]:
                raws[t["txid"].hex()] = raw[t["span"][0] : t["span"][1]]
        return v

    walk(events, gather)
    planted = 0
    new_raw, new_id = {}, {}

    def replant(txid):
        nonlocal planted
        if txid in new_id:
            return new_id[txid]
        raw = bytearray(raws[txid])
        tx, _ = D._parse_tx(bytes(raw), 0)
        for x in tx["inputs"]:
            prev = x["prev"].hex()
            if prev in raws:
                raw[x["prev_at"] : x["prev_at"] + 32] = bytes.fromhex(replant(prev))[::-1]
            pushes = D._pushes(x["script"])
            if pushes and D._sig(pushes[0][1]) and pushes[0][1][-1] == old:
                raw[x["at"] + len(pushes[0][0]) + len(pushes[0][1]) - 1] = new
                planted += 1
        new_raw[txid] = bytes(raw).hex()
        new_id[txid] = D._sha256d(bytes(raw))[::-1].hex()
        return new_id[txid]

    for t in list(raws):
        replant(t)
    swaps = {raws[t].hex(): new_raw[t] for t in raws}
    for t in raws:
        swaps[t] = new_id[t]
        swaps[bytes.fromhex(t)[::-1].hex()] = bytes.fromhex(new_id[t])[::-1].hex()
    pattern = D.re.compile("|".join(D.re.escape(k) for k in sorted(swaps, key=len, reverse=True)))
    return walk(events, lambda v: pattern.sub(lambda m: swaps[m.group(0)], v)), planted


@unittest.skipUnless(os.environ.get("DIFFERENTIAL_RECORDING"), "DIFFERENTIAL_RECORDING=<a recording of the suite>")
class PlantedOnARealRecording(unittest.TestCase):
    """Finding 2 on the suite's own transactions: a recording post-processed, its scriptSigs' sighash 0x41 to 0xC1."""

    def test_sighash_c1_on_the_suite(self):
        a = D.load(os.environ["DIFFERENTIAL_RECORDING"])
        b, planted = plant_sighash(a)
        self.assertGreater(planted, 0)
        lines, count, *_ = D.compare_events(a, b)
        print(f"\n  planted {planted} signatures; {count} differences; earliest: {lines[1].strip()}", file=sys.stderr)
        self.assertGreater(count, 0)
        self.assertTrue(any(".sighash" in line for line in lines))


if __name__ == "__main__":
    unittest.main()
