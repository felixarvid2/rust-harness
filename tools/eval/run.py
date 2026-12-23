#!/usr/bin/env python3
"""Lets real models do the jobs in tasks.py with Loriner, and counts.

  run.py -b target/release/loriner -m openscale/deepseek/deepseek-v4.1-flash [-m …]
         [-t tabs -t spec] [-n 2] [-j 6] [-o out.jsonl] [--config FILE]
  run.py --show out.jsonl [out2.jsonl …]      compare what was measured

It costs what the models cost. The commands that a model runs are kept in a
box (bubblewrap): no network, and only the task's own folder can be written.
Keys are taken from the environment, as Loriner does, or from a keys.json beside
the --config file.
"""

import argparse
import collections
import concurrent.futures as cf
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from textwrap import dedent

sys.path.insert(0, str(Path(__file__).parent))
from tasks import TASKS  # noqa: E402

# The model's `bash` is this one: the first in PATH.
BOX = """#!/bin/bash
exec {bwrap} --ro-bind / / --dev /dev --proc /proc --bind {tmp} /tmp --bind {home} {home} --bind {work} {work} --unshare-net --unshare-pid \\
  --die-with-parent --setenv PATH {path} --setenv HOME {home} --setenv GOFLAGS -mod=mod --chdir "$PWD" /bin/bash "$@"
"""


def one(binary, model, name, config, limit, keep):
    top = Path(tempfile.mkdtemp(prefix="loriner-eval-", dir=os.environ.get("EVAL_TMP")))
    work, home, box, data, tmp = (top / x for x in ("work", "home", "box", "data", "tmp"))
    for p in (work, home, box, data, tmp):
        p.mkdir()
    question, check = TASKS[name](work)
    path = os.environ["PATH"]
    (box / "bash").write_text(BOX.format(bwrap=shutil.which("bwrap"), home=home, work=work, tmp=tmp, path=path))
    (box / "bash").chmod(0o755)
    env = {**os.environ, "PATH": f"{box}:{path}", "HOME": str(home), "XDG_DATA_HOME": str(data), "XDG_CONFIG_HOME": str(data / "c"), "LANG": "C.UTF-8"}
    (data / "c/loriner").mkdir(parents=True)
    if config:
        shutil.copy(config, data / "c/loriner/config.toml")
        keys = Path(config).with_name("keys.json")
        if keys.exists():
            (data / "loriner").mkdir()
            shutil.copy(keys, data / "loriner/keys.json")
    began = time.time()
    with open(top / "out.txt", "wb") as out:
        try:
            status = subprocess.run([binary, "run", "--mode", "auto", "-m", model, "-C", work, "--", question], env=env, cwd=work, stdin=subprocess.DEVNULL,
                                    stdout=out, stderr=subprocess.STDOUT, timeout=limit).returncode
        except subprocess.TimeoutExpired:
            status = "time"
    took = time.time() - began
    r = {"task": name, "model": model, "took": round(took, 1), "status": status, **read(data / "loriner/sessions")}
    if status not in (0, "time") and r["rounds"] <= 1:
        r["lost"] = (top / "out.txt").read_text(errors="replace")[-300:]
    (work / ".check.py").write_text(dedent(check).strip() + "\n")
    try:
        p = subprocess.run([box / "bash", "-c", "python3 .check.py"], cwd=work, capture_output=True, text=True, timeout=120)
        r["ok"], r["why"] = p.returncode == 0, "" if p.returncode == 0 else (p.stderr or p.stdout)[-500:]
    except subprocess.TimeoutExpired:
        r["ok"], r["why"] = False, "the check took too long"
    if keep:
        r["at"] = str(top)
    else:
        shutil.rmtree(top, ignore_errors=True)
    return r


def read(folder):
    """What the saved conversation tells of how it went."""
    r = {"rounds": 0, "calls": {}, "failed": {}, "input": 0, "cached": 0, "output": 0, "faults": []}
    calls, failed = collections.Counter(), collections.Counter()
    for f in folder.glob("*.jsonl"):
        for line in f.read_bytes().splitlines():
            try:
                record = json.loads(line)
            except ValueError:
                continue
            for m in record.get("msgs", []):
                r["rounds"] += m["role"] == "assistant"
                for p in m["parts"]:
                    if "call" in p:
                        calls[p["call"]["name"]] += 1
                    if "result" in p and p["result"]["failed"]:
                        failed[p["result"]["name"]] += 1
                        if p["result"]["name"] != "bash":
                            r["faults"].append([p["result"]["name"], p["result"]["text"][:160]])
            if "totals" in record:
                u = record["totals"]["usage"]
                r |= {"input": u["input"], "cached": u["cached"], "output": u["output"], "cost": record["totals"].get("cost")}
    return r | {"calls": dict(calls), "failed": dict(failed)}


def show(files):
    for f in files:
        rows = [json.loads(x) for x in open(f)]
        rows = [r for r in rows if "lost" not in r]
        print(f"\n{f}: {len(rows)} runs")
        print(f"{'':42} solved      rounds   in k  cached  out k      s  tool faults")
        def line(name, rs):
            mean = lambda k: statistics.mean(r[k] for r in rs)
            faults = sum(sum(v for t, v in r["failed"].items() if t != "bash") for r in rs) / len(rs)
            cached = sum(r["cached"] for r in rs) / max(1, sum(r["input"] for r in rs))
            print(f"{name:42} {sum(r['ok'] for r in rs):3}/{len(rs):<3} {sum(r['ok'] for r in rs) / len(rs):4.0%} {mean('rounds'):6.1f} {mean('input') / 1000:6.0f} "
                  f"{cached:7.0%} {mean('output') / 1000:6.1f} {mean('took'):6.0f} {faults:6.2f}")
        for key in ("model", "task"):
            groups = collections.defaultdict(list)
            for r in rows:
                groups[r[key]].append(r)
            for name in sorted(groups):
                line(name, groups[name])
            print()
        line("all", rows)


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("-b", "--binary", default="target/release/loriner")
    a.add_argument("-m", "--model", action="append", default=[])
    a.add_argument("-t", "--task", action="append")
    a.add_argument("-n", "--times", type=int, default=1)
    a.add_argument("-j", "--jobs", type=int, default=4, help="at the same time, for each provider")
    a.add_argument("-o", "--out", default="eval.jsonl")
    a.add_argument("-l", "--limit", type=int, default=420, help="seconds for each job")
    a.add_argument("--config")
    a.add_argument("--keep", action="store_true", help="leave the folders where they are")
    a.add_argument("--show", nargs="+")
    a = a.parse_args()
    if a.show:
        return show(a.show)
    jobs = [(m, t) for _ in range(a.times) for t in a.task or TASKS for m in a.model]
    binary = str(Path(a.binary).resolve())
    # Providers allow only so many questions at once.
    doors = {m.split("/")[0]: threading.Semaphore(a.jobs) for m in a.model}

    def one_by_one(m, t):
        with doors[m.split("/")[0]]:
            return one(binary, m, t, a.config, a.limit, a.keep)

    with cf.ThreadPoolExecutor(len(jobs)) as pool, open(a.out, "a") as out:
        for f in cf.as_completed([pool.submit(one_by_one, m, t) for m, t in jobs]):
            r = f.result()
            out.write(json.dumps(r, ensure_ascii=False) + "\n")
            out.flush()
            print("ok  " if r["ok"] else "LOST" if "lost" in r else "NO  ", r["model"][-28:], r["task"], f"{r['took']}s", r["rounds"], r.get("lost", ""), flush=True)
    show([a.out])


if __name__ == "__main__":
    main()
