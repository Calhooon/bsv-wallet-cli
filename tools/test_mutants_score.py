#!/usr/bin/env python3
"""The planted cases of the Nightly's score in its two modes (#462),
.github/nightly/mutants_score.py with --plan and --record: an incremental
night scores the files it mutated and carries every other file's figure from
the last complete run, naming that run and sha in the table and in the record
it writes; it refuses a carried figure whose base is not the last complete
run (an older run's, or an incremental night's), a plan diffed against
another base, a floor moved on an incremental night (a complete night may
move one), an outcome outside the plan and a complete plan short of a floored
file; an empty plan carries everything and says so. A whole incremental
night re-bases (#559): its written record's base names itself (whole, with
its why), a night that judged a subset keeps the base it carried from, a
carry after a whole night reads the whole night's figures and names its run,
a carry after a subset night names that night's base; a whole base naming
another run, an incremental base naming the record's own run without
"whole", a whole record holding a carried figure, a plan diffed against
the base a whole record replaced and a whole write without --run are
refused. The count is the
dispatched matrix's (#460): a twenty-shard complete night is scored and its
record names its matrix, nineteen artifacts of twenty are refused naming the
absent shard, as are a shard without its success marker (cut at the job's
limit) and an artifact outside the matrix, by the score and by its
--shards-only gate; the shards' per-mutant logs (#510, log/ in each
artifact) change neither. A declared equivalent (#482, --equivalents) the night
missed is scored equivalent, outside the denominator and in its own column
and the written record; an entry the night caught, a stale entry (a name no
mutant of a mutated file carries) and a malformed entry are refused by name,
and an entry of a file the night carries is not judged. The committed record
names its base, by itself when complete or whole incremental (#559) or by
its base when a subset incremental, every figure the night's own or carried
from that base (a whole record carries nothing); a planted record of each
shape holds the rule whichever shape the tree's is in. Each committed
equivalent sits on its line (#175): the column of its name, in the tree's
file, carries the token its mutation names (the operator, the guard, the
match arm) inside the function it names, or, for a replaced body, the line
is inside that function; a name in a form the check does not read is a
fault, so a new form is taught here before it is recorded.
Each case writes its inputs under a directory of its own in $TMPDIR. Run by
the CI job ratchet: python3 tools/test_mutants_score.py
"""

import json
import os
import shutil
import subprocess
import sys
import re
import tempfile
import unittest

sys.dont_write_bytecode = True  # nothing in the tree
HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(os.path.dirname(HERE), ".github", "nightly", "mutants_score.py")

RUN_A = "https://github.com/Calhooon/bsv-wallet-cli/actions/runs/1000"
RUN_B = "https://github.com/Calhooon/bsv-wallet-cli/actions/runs/2000"
NIGHT = "https://github.com/Calhooon/bsv-wallet-cli/actions/runs/3000"
SHA_A = "a" * 40
SHA_B = "b" * 40
HEAD = "c" * 40
FLOORS = {"src/a.rs": 90, "src/b.rs": 75}


def entry(caught, missed, run=RUN_A, sha=SHA_A, source="night"):
    return {"score": round(100.0 * caught / (caught + missed), 1), "caught": caught, "missed": missed,
            "timeout": 0, "unviable": 1, "source": source, "run": run, "sha": sha}


def complete_record():
    return {"schema": 1, "mode": "complete", "commit": SHA_A, "run": RUN_A, "date": "2026-11-02",
            "floors": dict(FLOORS), "files": {"src/a.rs": entry(95, 5), "src/b.rs": entry(74, 26)}}


def plan(files, mode="incremental", base=None, shards=None):
    shards = (1 if files else 0) if shards is None else shards
    return {"mode": mode, "base": base or {"run": RUN_A, "commit": SHA_A}, "head": HEAD,
            "floored": sorted(FLOORS), "files": files, "whole": sorted(files) == sorted(FLOORS),
            "shards": shards, "matrix": list(range(shards)), "parallel": min(6, shards)}


WHY = "this run, the changed set the whole set (#559)"


def whole_record():
    """A whole incremental night's record (#559): run B at SHA_B judged both files, its base itself."""
    return {"schema": 1, "mode": "incremental", "commit": SHA_B, "run": RUN_B, "date": "2026-11-03",
            "base": {"run": RUN_B, "commit": SHA_B, "whole": True, "why": WHY}, "floors": dict(FLOORS),
            "files": {"src/a.rs": entry(96, 4, run=RUN_B, sha=SHA_B), "src/b.rs": entry(97, 3, run=RUN_B, sha=SHA_B)}}


def subset_record():
    """A subset incremental night's record: run B at SHA_B judged src/a.rs and carried src/b.rs from A."""
    return {"schema": 1, "mode": "incremental", "commit": SHA_B, "run": RUN_B, "date": "2026-11-03",
            "base": {"run": RUN_A, "commit": SHA_A}, "floors": dict(FLOORS),
            "files": {"src/a.rs": entry(96, 4, run=RUN_B, sha=SHA_B), "src/b.rs": entry(74, 26, source="carried")}}


def equivalent(file, i, pr=434):
    return {"name": f"{file}:{i}: a mutant", "file": file, "line": i, "pr": pr,
            "reason": "no behaviour can tell it from the original", "review": "VERDICT merge, confidence 0.9"}


def outcome(file, i, summary):
    return {"scenario": {"Mutant": {"name": f"{file}:{i}: a mutant", "file": file}}, "summary": summary}


class Night:
    def __init__(self):
        self.root = tempfile.mkdtemp(prefix="mutants-score-case.", dir=os.environ.get("TMPDIR"))

    def put(self, name, value):
        path = os.path.join(self.root, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(value if isinstance(value, str) else json.dumps(value))
        return path

    def shard(self, n, outcomes, sha=HEAD, marker=True):
        self.put(f"outcomes/mutants-{n}/outcomes.json", {"outcomes": outcomes})
        self.put(f"outcomes/mutants-{n}/sha", sha + "\n")
        if marker:
            self.put(f"outcomes/mutants-{n}/shard-ok", f"shard {n} exit 2; cargo test --locked --lib\n")

    def gate(self, the_plan):
        """The score job's gate: --shards-only over the cargo pass's directory."""
        r = subprocess.run([sys.executable, "-B", SCRIPT, "--shards-only", "--plan", self.put("plan.json", the_plan),
                            os.path.join(self.root, "outcomes")], capture_output=True, text=True,
                           env={k: v for k, v in os.environ.items() if k != "GITHUB_STEP_SUMMARY"})
        return r.returncode, (r.stdout + r.stderr).strip()

    def score(self, the_plan, record, floors=FLOORS, outcomes=True, equivalents=None):
        args = [sys.executable, "-B", SCRIPT, "--sha", HEAD,
                "--plan", self.put("plan.json", the_plan), "--record", self.put("record.json", record),
                "--run", NIGHT, "--write", os.path.join(self.root, "night.json")]
        if equivalents is not None:
            args += ["--equivalents", self.put("equivalents.json", {"schema": 1, "equivalents": equivalents})]
        if outcomes:
            args.append(os.path.join(self.root, "outcomes"))
        env = dict(os.environ, MUTANTS_FLOORS=json.dumps(floors))
        env.pop("GITHUB_STEP_SUMMARY", None)
        r = subprocess.run(args, capture_output=True, text=True, env=env)
        return r.returncode, (r.stdout + r.stderr).strip()

    def written(self):
        with open(os.path.join(self.root, "night.json")) as f:
            return json.load(f)

    def cleanup(self):
        shutil.rmtree(self.root, ignore_errors=True)


class Case(unittest.TestCase):
    def setUp(self):
        self.night = Night()

    def tearDown(self):
        self.night.cleanup()

    def a_night_on_a(self, caught=19, missed=1):
        self.night.shard(0, [outcome("src/a.rs", i, "CaughtMutant") for i in range(caught)]
                         + [outcome("src/a.rs", 100 + i, "MissedMutant") for i in range(missed)])

    def refused(self, needle, *args, **kw):
        code, out = self.night.score(*args, **kw)
        self.assertEqual(code, 1, out)
        self.assertIn(needle, out)
        self.assertNotIn("| file |", out)  # refused before any figure
        print(f"\n    exit 1: {[l for l in out.splitlines() if needle in l][0][:150]}", end=" ", file=sys.stderr)

    def test_an_incremental_night_scores_its_file_and_carries_the_rest(self):
        self.a_night_on_a()
        code, out = self.night.score(plan(["src/a.rs"]), complete_record())
        self.assertEqual(code, 0, out)
        self.assertIn("| `src/a.rs` | 19 | 0 | 1 | 0 | 95.0 | 90 | ok |", out)
        self.assertIn("| `src/b.rs` | 74 | 0 | 26 | 1 | 74.0 | 75 | carried from run 1000 at `aaaaaaa` |", out)
        rec = self.night.written()
        self.assertEqual(rec["mode"], "incremental")
        self.assertEqual(rec["base"], {"run": RUN_A, "commit": SHA_A})
        self.assertEqual({k: rec["files"]["src/a.rs"][k] for k in ("source", "run", "sha", "score")},
                         {"source": "night", "run": NIGHT, "sha": HEAD, "score": 95.0})
        self.assertEqual({k: rec["files"]["src/b.rs"][k] for k in ("source", "run", "sha", "score")},
                         {"source": "carried", "run": RUN_A, "sha": SHA_A, "score": 74.0})
        print("\n    exit 0: src/a.rs the night's 95.0, src/b.rs carried 74.0 from run 1000", end=" ", file=sys.stderr)

    def test_a_night_file_below_its_floor_fails_a_carried_one_is_not_judged_again(self):
        self.a_night_on_a(caught=17, missed=3)
        code, out = self.night.score(plan(["src/a.rs"]), complete_record())
        self.assertEqual(code, 1, out)
        self.assertIn("| `src/a.rs` | 17 | 0 | 3 | 0 | 85.0 | 90 | below the floor |", out)

    def test_an_empty_plan_carries_everything_and_says_so(self):
        code, out = self.night.score(plan([]), complete_record(), outcomes=False)
        self.assertEqual(code, 0, out)
        self.assertIn("the night mutated nothing and carries every file's figure", out)
        self.assertEqual({f: e["source"] for f, e in self.night.written()["files"].items()},
                         {"src/a.rs": "carried", "src/b.rs": "carried"})

    def test_a_carried_figure_from_an_older_run_is_refused(self):
        record = complete_record()
        record["files"]["src/b.rs"] = entry(74, 26, run=RUN_B, sha=SHA_B)
        self.a_night_on_a()
        self.refused("A carried figure's base is not the last base-setting run (#462)**: `src/b.rs` names run "
                     f"{RUN_B}", plan(["src/a.rs"]), record)

    def test_an_incremental_nights_figure_is_never_carried(self):
        # The record is an incremental night's (base A); src/b.rs is that
        # night's own figure, so tonight, not mutating it, may not carry it.
        record = complete_record()
        record.update(mode="incremental", commit=SHA_B, run=RUN_B, base={"run": RUN_A, "commit": SHA_A})
        record["files"]["src/b.rs"] = entry(80, 20, run=RUN_B, sha=SHA_B)
        record["files"]["src/a.rs"] = entry(95, 5, source="carried")
        self.a_night_on_a()
        self.refused("`src/b.rs` names run " + RUN_B, plan(["src/a.rs"]), record)

    def test_a_plan_against_a_stale_base_is_refused(self):
        self.a_night_on_a()
        self.refused("A stale base (#462)", plan(["src/a.rs"], base={"run": RUN_B, "commit": SHA_B}),
                     complete_record())

    def test_a_floor_moved_on_an_incremental_night_is_refused(self):
        self.a_night_on_a()
        self.refused("A floor moves only on a complete run (#462)**: on this incremental night `src/b.rs` is 70 against the record's 75",
                     plan(["src/a.rs"]), complete_record(), floors={"src/a.rs": 90, "src/b.rs": 70})

    def test_a_floor_moved_on_a_complete_night_is_scored(self):
        self.a_night_on_a()
        self.night.shard(1, [outcome("src/b.rs", i, "CaughtMutant") for i in range(9)]
                         + [outcome("src/b.rs", 50, "MissedMutant")])
        code, out = self.night.score(plan(["src/a.rs", "src/b.rs"], mode="complete", shards=2), complete_record(),
                                     floors={"src/a.rs": 90, "src/b.rs": 80})
        self.assertEqual(code, 0, out)
        self.assertNotIn("carried", out)
        self.assertEqual({f: e["source"] for f, e in self.night.written()["files"].items()},
                         {"src/a.rs": "night", "src/b.rs": "night"})

    def test_a_complete_plan_short_of_a_floored_file_is_refused(self):
        self.a_night_on_a()
        self.refused("A complete night mutates every floored file", plan(["src/a.rs"], mode="complete"),
                     complete_record())

    def test_an_outcome_outside_the_plan_is_refused(self):
        self.a_night_on_a()
        self.night.shard(1, [outcome("src/b.rs", 1, "CaughtMutant")])
        self.refused("An outcome outside the plan (#462)**: `src/b.rs`", plan(["src/a.rs"]), complete_record())

    def test_a_record_without_a_mode_carries_nothing(self):
        record = complete_record()
        del record["mode"]
        self.a_night_on_a()
        self.refused("No base (#462)", plan(["src/a.rs"]), record)

    def test_a_carried_file_keeps_its_verdict_clause(self):
        # #464's review: the written record lacked `verdict`, so committing it
        # lost tracker_host.rs's red-by-design exception and tools/scoreboard
        # --check exited 1. b (74.0 below its floor 75) is carried tonight and
        # keeps its clause, words and issue; a's clause (measured tonight) is
        # the owner's to give again.
        record = complete_record()
        record["verdict"] = ("red by design: src/a.rs 95.0 below its floor 96; its survivors are #1; "
                             "src/b.rs 74.0 below its floor 75; the floor does not move; its survivors are #175's")
        self.a_night_on_a()
        code, out = self.night.score(plan(["src/a.rs"]), record)
        self.assertEqual(code, 0, out)
        self.assertEqual(self.night.written()["verdict"],
                         "red by design: src/b.rs 74.0 below its floor 75; the floor does not move; "
                         "its survivors are #175's")
        # Nothing carried with a clause, or no verdict: none written.
        code, out = self.night.score(plan(["src/a.rs", "src/b.rs"], mode="complete"), record)
        self.assertNotIn("verdict", self.night.written())
        del record["verdict"]
        self.night.score(plan(["src/a.rs"]), record)
        self.assertNotIn("verdict", self.night.written())

    def twenty_shards(self, skip=()):
        # A complete night's twenty shards (#460), each 2 mutants of a and 2 of
        # b dealt round-robin: 40 of a (38 caught), 40 of b (32 caught).
        for k in range(20):
            if k in skip:
                continue
            self.night.shard(k, [outcome("src/a.rs", k, "CaughtMutant"),
                                 outcome("src/a.rs", 20 + k, "MissedMutant" if k < 2 else "CaughtMutant"),
                                 outcome("src/b.rs", k, "CaughtMutant"),
                                 outcome("src/b.rs", 20 + k, "MissedMutant" if k < 8 else "CaughtMutant")])

    def a_whole_night(self):
        self.a_night_on_a()
        self.night.shard(1, [outcome("src/b.rs", i, "CaughtMutant") for i in range(9)]
                         + [outcome("src/b.rs", 50, "MissedMutant")])

    def test_a_whole_incremental_night_rebases_on_itself(self):
        # The changed set is the whole set: every file judged at HEAD in the
        # night's own shards, so the record names this run as its base.
        self.a_whole_night()
        the_plan = plan(["src/a.rs", "src/b.rs"], shards=2)
        self.assertTrue(the_plan["whole"])
        code, out = self.night.score(the_plan, complete_record())
        self.assertEqual(code, 0, out)
        self.assertIn("the night's record re-bases on this run (base: this run, the changed set the whole set; #559)", out)
        self.assertNotIn("carried from", out)
        rec = self.night.written()
        self.assertEqual(rec["base"], {"run": NIGHT, "commit": HEAD, "whole": True, "why": WHY})
        self.assertEqual({f: (e["source"], e["run"], e["sha"]) for f, e in rec["files"].items()},
                         {f: ("night", NIGHT, HEAD) for f in FLOORS})
        self.assertEqual(last_complete_faults(rec), [])
        print("\n    exit 0: base {run 3000, ccccccc, whole}, every file the night's own", end=" ", file=sys.stderr)

    def test_a_subset_night_keeps_the_base_it_carried_from(self):
        # After a complete record and after a whole one: the written base is the record's, never this run.
        for record, base in ((complete_record(), {"run": RUN_A, "commit": SHA_A}),
                             (whole_record(), {"run": RUN_B, "commit": SHA_B})):
            self.a_night_on_a()
            code, out = self.night.score(plan(["src/a.rs"], base=base), record)
            self.assertEqual(code, 0, out)
            self.assertNotIn("re-bases", out)
            rec = self.night.written()
            self.assertEqual(rec["base"], base)
            self.assertEqual(last_complete_faults(rec), [])
        print("\n    exit 0: the base stays run 1000, then run 2000", end=" ", file=sys.stderr)

    def test_a_carry_after_a_whole_night_reads_its_figures_and_names_it(self):
        self.a_night_on_a()
        code, out = self.night.score(plan(["src/a.rs"], base={"run": RUN_B, "commit": SHA_B}), whole_record())
        self.assertEqual(code, 0, out)
        self.assertIn(f"the base: {RUN_B} at `{SHA_B}` (the record itself)", out)
        self.assertIn("| `src/b.rs` | 97 | 0 | 3 | 1 | 97.0 | 75 | carried from run 2000 at `bbbbbbb` |", out)
        rec = self.night.written()
        self.assertEqual({k: rec["files"]["src/b.rs"][k] for k in ("source", "run", "sha", "score", "caught")},
                         {"source": "carried", "run": RUN_B, "sha": SHA_B, "score": 97.0, "caught": 97})
        print("\n    exit 0: src/b.rs carried 97.0 from run 2000 at bbbbbbb, the whole night's", end=" ", file=sys.stderr)

    def test_a_carry_after_a_subset_night_names_that_nights_base(self):
        self.a_night_on_a()
        code, out = self.night.score(plan(["src/a.rs"]), subset_record())
        self.assertEqual(code, 0, out)
        self.assertIn(f"the base: {RUN_A} at `{SHA_A}` (the record's base)", out)
        self.assertIn("| `src/b.rs` | 74 | 0 | 26 | 1 | 74.0 | 75 | carried from run 1000 at `aaaaaaa` |", out)
        self.assertEqual(self.night.written()["base"], {"run": RUN_A, "commit": SHA_A})
        print("\n    exit 0: src/b.rs carried 74.0 from run 1000, the subset night's base", end=" ", file=sys.stderr)

    def test_a_plan_against_the_base_a_whole_record_replaced_is_refused(self):
        self.a_night_on_a()
        self.refused("A stale base (#462)", plan(["src/a.rs"]), whole_record())

    def test_a_whole_base_naming_another_run_is_refused(self):
        record = whole_record()
        record["base"].update(run=RUN_A, commit=SHA_A)
        self.a_night_on_a()
        self.refused("A whole base names its own run (#559)", plan(["src/a.rs"]), record)

    def test_an_unmarked_base_naming_its_own_run_is_refused(self):
        # changed_set.py refuses it in the plan job; the score refuses it by name too (#559's symmetry).
        record = whole_record()
        del record["base"]["whole"], record["base"]["why"]
        self.a_night_on_a()
        self.refused("An unmarked base names its own run (#559)",
                     plan(["src/a.rs"], base={"run": RUN_B, "commit": SHA_B}), record)

    def test_a_whole_record_holding_a_carried_figure_is_refused(self):
        record = whole_record()
        record["files"]["src/b.rs"] = entry(97, 3, run=RUN_B, sha=SHA_B, source="carried")
        self.a_night_on_a()
        self.refused("A whole record carries nothing (#559)**: its base is itself, and `src/b.rs` is carried",
                     plan(["src/a.rs"], base={"run": RUN_B, "commit": SHA_B}), record)

    def test_a_whole_write_without_its_run_is_refused(self):
        self.a_whole_night()
        r = subprocess.run([sys.executable, "-B", SCRIPT, "--sha", HEAD,
                            "--plan", self.night.put("plan.json", plan(["src/a.rs", "src/b.rs"], shards=2)),
                            "--record", self.night.put("record.json", complete_record()),
                            "--write", os.path.join(self.night.root, "night.json"),
                            os.path.join(self.night.root, "outcomes")],
                           capture_output=True, text=True, env=dict(os.environ, MUTANTS_FLOORS=json.dumps(FLOORS)))
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("--write on a whole incremental night needs --sha and --run", r.stderr)

    def test_a_twenty_shard_complete_night_is_scored(self):
        self.twenty_shards()
        the_plan = plan(["src/a.rs", "src/b.rs"], mode="complete", shards=20)
        self.assertEqual(self.night.gate(the_plan)[0], 0)
        code, out = self.night.score(the_plan, complete_record())
        self.assertEqual(code, 0, out)
        self.assertIn("| `src/a.rs` | 38 | 0 | 2 | 0 | 95.0 | 90 | ok |", out)
        self.assertIn("| `src/b.rs` | 32 | 0 | 8 | 0 | 80.0 | 75 | ok |", out)
        self.assertEqual(self.night.written()["matrix"], {"shards": 20, "parallel": 6})
        print("\n    exit 0: twenty shards of twenty, src/a.rs 95.0, src/b.rs 80.0, matrix 20, 6 at once (4 waves: 6, then 6, then 6, then 2)",
              end=" ", file=sys.stderr)

    def test_the_record_names_the_cap_and_the_projection(self):
        # #584: a plan at fourteen whose window refused nothing, and one whose
        # fourteen the window refused (six run, both projections), each named
        # in the night's record; a plan without the cap (above) writes neither.
        self.twenty_shards()
        projection = {"cap": 14, "shards": 20, "parallel": 14, "end": "2026-11-05T19:40:00Z"}
        the_plan = dict(plan(["src/a.rs", "src/b.rs"], mode="complete", shards=20), parallel=14, cap=14,
                        requested_cap=14, window_end="20:00Z", cap_why="cap 14: inside the window",
                        projection=projection)
        code, out = self.night.score(the_plan, complete_record())
        self.assertEqual(code, 0, out)
        written = self.night.written()
        self.assertEqual(written["matrix"], {"shards": 20, "parallel": 14, "cap": 14})
        self.assertEqual(written["cap"], {"requested_cap": 14, "window_end": "20:00Z",
                                          "cap_why": "cap 14: inside the window"})
        self.assertEqual(written["projection"], projection)
        self.assertNotIn("projection_refused", written)
        refused = dict(projection, end="2026-11-05T20:50:00Z")
        the_plan = dict(the_plan, parallel=6, cap=6, cap_why="cap 14 refused", projection=dict(projection, cap=6),
                        refused=refused)
        code, out = self.night.score(the_plan, complete_record())
        self.assertEqual(code, 0, out)
        written = self.night.written()
        self.assertEqual((written["matrix"]["cap"], written["cap"]["requested_cap"]), (6, 14))
        self.assertEqual(written["projection_refused"], refused)
        print("\n    exit 0: the record names matrix.cap 14 and the projection; refused, cap 6 asked 14 with both",
              end=" ", file=sys.stderr)

    def test_the_shards_logs_are_never_read_as_outcomes(self):
        # Each shard's artifact carries cargo-mutants' log/ (#510): the
        # baseline's, one a mutant, and a stray file; the gate and the score
        # read the same night as without them.
        self.twenty_shards()
        for k in range(20):
            self.night.put(f"outcomes/mutants-{k}/log/baseline.log", "test result: ok. 866 passed\n")
            self.night.put(f"outcomes/mutants-{k}/log/src__a.rs_line_{k}_col_1.log",
                           json.dumps({"outcomes": [outcome("src/a.rs", 900 + k, "MissedMutant")]}) + "\n")
            self.night.put(f"outcomes/mutants-{k}/log/stray", "not a log\n")
        the_plan = plan(["src/a.rs", "src/b.rs"], mode="complete", shards=20)
        self.assertEqual(self.night.gate(the_plan)[0], 0)
        code, out = self.night.score(the_plan, complete_record())
        self.assertEqual(code, 0, out)
        self.assertIn("| `src/a.rs` | 38 | 0 | 2 | 0 | 95.0 | 90 | ok |", out)
        self.assertIn("| `src/b.rs` | 32 | 0 | 8 | 0 | 80.0 | 75 | ok |", out)
        print("\n    exit 0: twenty shards with log/, src/a.rs 95.0, src/b.rs 80.0, as without", end=" ", file=sys.stderr)

    def test_a_complete_night_of_nineteen_shards_is_refused(self):
        # Twenty dispatched, nineteen artifacts: shard 13 never uploaded.
        self.twenty_shards(skip=(13,))
        the_plan = plan(["src/a.rs", "src/b.rs"], mode="complete", shards=20)
        self.refused("- shard 13: no artifact `mutants-13`", the_plan, complete_record())
        code, out = self.night.gate(the_plan)
        self.assertEqual(code, 1, out)
        self.assertIn("the dispatched matrix is 20 shard(s), 19 of them with an artifact and its success marker", out)
        # The same nineteen are whole against a plan of nineteen: the count is the plan's, never a constant.
        self.assertEqual(self.night.gate(plan(["src/a.rs", "src/b.rs"], mode="complete", shards=19))[0], 1)
        self.assertIn("`mutants-19`: an artifact outside the dispatched matrix",
                      self.night.gate(plan(["src/a.rs", "src/b.rs"], mode="complete", shards=19))[1])

    def test_a_shard_cut_at_the_job_limit_is_refused_by_name(self):
        # The shard's step never wrote its marker (the job's limit cut it);
        # its partial outcomes were uploaded under always().
        self.twenty_shards(skip=(7,))
        self.night.shard(7, [outcome("src/a.rs", 7, "CaughtMutant")], marker=False)
        the_plan = plan(["src/a.rs", "src/b.rs"], mode="complete", shards=20)
        self.refused("- shard 7: no success marker (cut at the job's limit", the_plan, complete_record())
        self.assertEqual(self.night.gate(the_plan)[0], 1)

    def test_a_plan_without_its_matrix_is_refused(self):
        self.a_night_on_a()
        the_plan = plan(["src/a.rs"])
        del the_plan["matrix"]
        self.refused("A plan without its matrix (#460)", the_plan, complete_record())

    def test_an_incremental_night_counts_its_own_shards(self):
        # The changed set's six shards (#462's sizing), all six whole.
        for k in range(6):
            self.night.shard(k, [outcome("src/a.rs", k, "CaughtMutant")])
        code, out = self.night.score(plan(["src/a.rs"], shards=6), complete_record())
        self.assertEqual(code, 0, out)
        self.assertEqual(self.night.written()["matrix"], {"shards": 6, "parallel": 6})

    def test_a_declared_equivalent_is_excluded_from_the_denominator(self):
        # 19 caught, 3 missed; 102 is declared equivalent: 19 / 21 = 90.5 at the floor 90,
        # where 19 / 22 = 86.4 would be below it.
        self.a_night_on_a(caught=19, missed=3)
        code, out = self.night.score(plan(["src/a.rs"]), complete_record(), equivalents=[equivalent("src/a.rs", 102)])
        self.assertEqual(code, 0, out)
        self.assertIn("| `src/a.rs` | 19 | 0 | 2 | 1 | 0 | 90.5 | 90 | ok |", out)
        self.assertIn("1 equivalent in <code>src/a.rs</code>", out)
        self.assertIn("- `src/a.rs:102: a mutant` (PR 434)", out)
        self.assertIn("2 missed in <code>src/a.rs</code>", out)
        a = self.night.written()["files"]["src/a.rs"]
        self.assertEqual((a["score"], a["caught"], a["missed"], a["equivalent"]), (90.5, 19, 2, 1))
        # The carried file's row reads its own count, 0 when its entry names none.
        self.assertIn("| `src/b.rs` | 74 | 0 | 26 | 0 | 1 | 74.0 | 75 | carried", out)
        self.assertNotIn("equivalent", self.night.written()["files"]["src/b.rs"])
        # Without --equivalents the same night is 86.4, below its floor, and has no column.
        code, out = self.night.score(plan(["src/a.rs"]), complete_record())
        self.assertEqual(code, 1, out)
        self.assertIn("| `src/a.rs` | 19 | 0 | 3 | 0 | 86.4 | 90 | below the floor |", out)
        print("\n    exit 0: src/a.rs 90.5 with 1 equivalent (86.4 and exit 1 without)", end=" ", file=sys.stderr)

    def test_a_caught_equivalent_is_refused_by_name(self):
        self.a_night_on_a(caught=19, missed=1)
        self.refused("- `src/a.rs:3: a mutant` (declared in PR 467)", plan(["src/a.rs"]), complete_record(),
                     equivalents=[equivalent("src/a.rs", 100), equivalent("src/a.rs", 3, pr=467)])
        self.assertIn("A declared equivalent was caught (#482)", self.night.score(
            plan(["src/a.rs"]), complete_record(), equivalents=[equivalent("src/a.rs", 3, pr=467)])[1])

    def test_a_stale_equivalent_is_refused_by_name(self):
        # The night mutated src/a.rs and lists no mutant at line 500: the entry moved.
        self.a_night_on_a()
        self.refused("- `src/a.rs:500: a mutant` (declared in PR 475)", plan(["src/a.rs"]), complete_record(),
                     equivalents=[equivalent("src/a.rs", 500, pr=475)])
        self.assertIn("A stale equivalent (#482)", self.night.score(
            plan(["src/a.rs"]), complete_record(), equivalents=[equivalent("src/a.rs", 500, pr=475)])[1])

    def test_an_equivalent_of_a_carried_file_is_not_judged(self):
        # src/b.rs is carried tonight: its entry names no mutant of the night and is not stale.
        self.a_night_on_a()
        code, out = self.night.score(plan(["src/a.rs"]), complete_record(),
                                     equivalents=[equivalent("src/b.rs", 7)])
        self.assertEqual(code, 0, out)

    def test_a_malformed_equivalent_is_refused(self):
        self.a_night_on_a()
        bad = dict(equivalent("src/a.rs", 100), line=99)
        self.refused("does not begin with its file and line, `src/a.rs:99:`", plan(["src/a.rs"]),
                     complete_record(), equivalents=[bad])
        self.refused("- `src/a.rs:100: a mutant`: named twice", plan(["src/a.rs"]), complete_record(),
                     equivalents=[equivalent("src/a.rs", 100)] * 2)
        no_review = {k: v for k, v in equivalent("src/a.rs", 100).items() if k != "review"}
        self.refused("- entry 0: `review` absent or empty", plan(["src/a.rs"]), complete_record(),
                     equivalents=[no_review])

    def test_the_committed_equivalents_read_whole(self):
        # The tree's own record: five entries, each from a batch PR with its review's verdict.
        sys.path.insert(0, os.path.dirname(SCRIPT))
        try:
            import mutants_score
        finally:
            sys.path.pop(0)
        entries, refusal = mutants_score.load_equivalents(
            os.path.join(os.path.dirname(HERE), "docs", "scoreboard", "equivalents.json"))
        self.assertEqual(refusal, [])
        self.assertEqual(len(entries), 5)
        self.assertEqual(sorted({e["pr"] for e in entries.values()}), [434, 467, 475])
        for name, e in entries.items():
            self.assertTrue(e["review"].startswith("VERDICT merge"), name)

    def test_each_committed_equivalent_sits_on_its_line(self):
        # The tree's own record against the tree's own files (#175): a file that moves under an
        # entry fails here, in the pull request's lint, not at the night's stale refusal.
        with open(os.path.join(ROOT, "docs", "scoreboard", "equivalents.json")) as f:
            entries = {e["name"]: e for e in json.load(f)["equivalents"]}
        self.assertEqual(equivalent_line_faults(entries, tree_lines), [])

    def test_an_equivalent_off_its_line_is_a_fault(self):
        src = [
            "impl Headers for NoHeaders {",
            "    fn tip_height(&self) -> Result<Height, HeaderError> {",
            "        Ok(0)",
            "    }",
            "}",
            "async fn moved_since(ring: Vec<u32>) {",
            "        } else if height > tip_height {",
            "                    Err(e) if offered => Err(e),",
            "                Ok(Some(header)) => Some(header.hash),",
            "}",
            "fn other() {",
            "    if a > b {}",
            "}",
        ]
        read = lambda f: src
        at = lambda line, col, what: {f"src/x.rs:{line}:{col}: {what}": {}}
        body = "replace <impl Headers for NoHeaders>::tip_height -> Result<Height, HeaderError> with Ok(Default::default())"
        held = {**at(3, 9, body), **at(7, 26, "replace > with >= in moved_since"),
                **at(8, 31, "replace match guard offered with false in read_creators".replace("read_creators", "moved_since")),
                **at(9, 17, "delete match arm Ok(Some(header)) in moved_since")}
        self.assertEqual(equivalent_line_faults(held, read), [])
        cases = [
            (at(7, 25, "replace > with >= in moved_since"), "column 25 reads ` `, not `>`"),
            (at(8, 26, "replace > with >= in moved_since"), "column 26 reads `)`, not `>`"),
            (at(12, 10, "replace > with >= in moved_since"), "sits in fn `other`, not `moved_since`"),
            (at(8, 31, "replace match guard deep with true in moved_since"), "reads `offe`, not `deep`"),
            (at(12, 1, body), "sits in fn `other`, not `tip_height`"),
            (at(3, 9, body.replace("NoHeaders", "NewBranch<'_, H>")),
             "sits in `impl Headers for NoHeaders {`, not an impl for `NewBranch`"),
            (at(40, 1, body), "has no line 40"),
            (at(3, 9, "replace tip_height with nothing"), "a mutation form this check does not read"),
        ]
        for entries, fault in cases:
            faults = equivalent_line_faults(entries, read)
            self.assertEqual(len(faults), 1, entries)
            self.assertIn(fault, faults[0])

    def test_the_committed_record_names_its_base_by_itself_or_by_its_base(self):
        # The tree's own record, in whichever mode the last night wrote it, then one planted
        # record per side: the rule holds on both, so the tree's mode never decides the case.
        with open(os.path.join(os.path.dirname(HERE), "docs", "scoreboard", "mutants.json")) as f:
            record = json.load(f)
        self.assertEqual(last_complete_faults(record), [])
        carrying = dict(complete_record(), mode="incremental", commit=SHA_B, run=RUN_B,
                        base={"run": RUN_A, "commit": SHA_A},
                        files={"src/a.rs": entry(95, 5, run=RUN_B, sha=SHA_B),
                               "src/b.rs": entry(74, 26, source="carried")})
        self.assertEqual(last_complete_faults(carrying), [])
        other = dict(carrying, files=dict(carrying["files"], **{
            "src/b.rs": entry(74, 26, run=NIGHT, sha=HEAD, source="carried")}))
        self.assertEqual(last_complete_faults(other), ["src/b.rs"])
        stray = dict(complete_record(), files=dict(complete_record()["files"], **{
            "src/b.rs": entry(74, 26, run=RUN_B, sha=SHA_B)}))
        self.assertEqual(last_complete_faults(stray), ["src/b.rs"])
        # A whole incremental record (#559) names itself as its base and carries nothing.
        self.assertEqual(last_complete_faults(whole_record()), [])
        self.assertEqual(last_complete_faults(subset_record()), [])
        whole_carrying = whole_record()
        whole_carrying["files"]["src/b.rs"] = entry(97, 3, run=RUN_B, sha=SHA_B, source="carried")
        self.assertEqual(last_complete_faults(whole_carrying), ["src/b.rs"])
        elsewhere = whole_record()
        elsewhere["base"].update(run=RUN_A, commit=SHA_A)
        with self.assertRaises(AssertionError):
            last_complete_faults(elsewhere)
        unmarked = dict(whole_record(), base={"run": RUN_B, "commit": SHA_B})
        with self.assertRaises(AssertionError):
            last_complete_faults(unmarked)


ROOT = os.path.dirname(HERE)
NAME = re.compile(r"^(?P<file>[^:]+):(?P<line>\d+):(?P<col>\d+): (?P<what>.+)$")
FORMS = [
    # (form, its pattern); a token form names the text at the column, a body form a function.
    ("guard", re.compile(r"^replace match guard (?P<token>.+) with (?:true|false) in (?P<fn>.+)$")),
    ("arm", re.compile(r"^delete match arm (?P<token>.+) in (?P<fn>.+)$")),
    ("operator", re.compile(r"^replace (?P<token>[^\w\s]+) with [^\w\s]+ in (?P<fn>.+)$")),
    ("body", re.compile(r"^replace (?P<fn>\S.*?) -> .+ with .+$")),
]
FN_DECL = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")
IMPL_DECL = re.compile(r"^\s*(?:unsafe\s+)?impl\b")


def equivalent_line_faults(entries, read_lines):
    """The faults of each declared equivalent whose name no longer sits on its line (#175), else [].

    The name begins `file:line:column:`; `read_lines(file)` is that file's lines. The
    column (1-based) must carry the token the mutation names (the operator, the guard,
    the arm), the nearest `fn` above the line must be the function the name ends with,
    and for `<impl Trait for Type>::f` the nearest `impl` above must name `for Type`.
    A body replacement (`replace f -> T with v`) names no token: its line must sit in
    f. A form none of FORMS reads is a fault: the check is taught it before it is recorded."""
    faults = []
    for name in sorted(entries):
        m = NAME.match(name)
        if not m:
            faults.append(f"{name}: not `file:line:column: mutation`")
            continue
        file, line, col, what = m["file"], int(m["line"]), int(m["col"]), m["what"]
        form = next(((k, f.match(what)) for k, f in FORMS if f.match(what)), None)
        if form is None:
            faults.append(f"{name}: a mutation form this check does not read")
            continue
        kind, mm = form
        try:
            lines = read_lines(file)
        except OSError as e:
            faults.append(f"{name}: {file} does not read ({e})")
            continue
        if not 1 <= line <= len(lines):
            faults.append(f"{name}: {file} has no line {line}")
            continue
        text = lines[line - 1]
        if kind != "body":
            token = mm["token"]
            if text[col - 1:col - 1 + len(token)] != token:
                faults.append(f"{name}: line {line} column {col} reads `{text[col - 1:col - 1 + len(token)]}`,"
                              f" not `{token}`")
                continue
        path = mm["fn"].strip()
        fn = re.sub(r"<[^<>]*>", "", re.sub(r"<[^<>]*>", "", path.rsplit("::", 1)[-1])).strip()
        above = next((FN_DECL.match(lines[i])[1] for i in range(line - 1, -1, -1) if FN_DECL.match(lines[i])), None)
        if above != fn:
            faults.append(f"{name}: line {line} sits in fn `{above}`, not `{fn}`")
            continue
        impl = re.match(r"^<impl .+? for (\w+)", path)
        if impl:
            decl = next((lines[i] for i in range(line - 1, -1, -1) if IMPL_DECL.match(lines[i])), "")
            if not re.search(rf"\bfor\s+{impl[1]}\b", decl):
                faults.append(f"{name}: line {line} sits in `{decl.strip()}`, not an impl for `{impl[1]}`")
    return faults


def tree_lines(file):
    with open(os.path.join(ROOT, file)) as f:
        return f.read().split("\n")


def last_complete_faults(record):
    """The files whose figure is not the base's or the record's own night's, [] when the record
    holds (#462, #559, mutants_score.py's night_record): a complete record's every file is its own
    night's (source night, the record's run and commit); a whole incremental record names itself
    as its base ({"run", "commit", "whole": true, "why"}, its own run and commit) and every file
    is its own night's, carrying nothing; a subset incremental record names its base
    {"run", "commit"}, another run, and each file is its own night's or carried from that base
    (source carried, the base's run and commit) and from no other run."""
    own = ("night", record["run"], record["commit"])
    if record["mode"] == "complete":
        allowed = {own}
    else:
        assert record["mode"] == "incremental", record["mode"]
        base = record["base"]
        if base.get("whole") is True:
            assert sorted(base) == ["commit", "run", "whole", "why"] and base["why"], base
            assert (base["run"], base["commit"]) == (record["run"], record["commit"]), base
            allowed = {own}
        else:
            assert sorted(base) == ["commit", "run"] and base["run"] and base["commit"], base
            assert base["run"] != record["run"], base
            allowed = {own, ("carried", base["run"], base["commit"])}
    return sorted(f for f, e in record["files"].items() if (e["source"], e["run"], e["sha"]) not in allowed)


if __name__ == "__main__":
    unittest.main(verbosity=2)
