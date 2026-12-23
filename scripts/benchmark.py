"""Measure native, process-to-exit latency on a generated workspace, without a network."""

import argparse
import json
import math
import os
import platform
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def fixture(root, count, shared):
    (root / "gnosis.toml").write_text("[sources]\n[packs]\n")
    packs = []
    for i in range(min(count, 100)):
        pack = root / "gnosis" / f"team-{i:03}"
        pack.mkdir(parents=True)
        (pack / "index.md").write_text(
            f'---\nokf_version: "0.3"\nx-gnosis-owner: Team {i}\n---\n# Records\n'
        )
        packs.append(pack)
    for i in range(count):
        path = packs[i % len(packs)] / f"rule-{i:07}.md"
        if i == 0:
            target = path
            continue
        header = f"---\ntype: Rule\ntitle: Equipment{i}\nstatus: draft\n---\n# Equipment{i}\n\n"
        if shared:
            body = f"Inspect machine {i} before the shift. Record maintenance in the log. "
        else:
            body = f"Machine{i} Station{i} Check{i} Procedure{i} "
        copies = (1024 - len(header)) // len(body)
        path.write_bytes((header + body * copies).ljust(1024).encode())
    rule = b"---\ntype: Rule\n---\n# Retention\n\nKeep account records for 90 days.\n"
    (root / "draft.md").write_bytes(rule)
    target.write_bytes(rule.replace(b"90", b"60"))
    return target, rule


def benchmark(args, root):
    target, rule = fixture(root, args.documents, args.shared)
    env = dict(os.environ, GNOSIS_CACHE_DIR=str(root / "cache"))
    missed = []

    def measure(name, budget, command, runs=args.runs):
        samples = []
        if name in ("startup", "list", "structure"):
            subprocess.check_output([args.binary, *command], cwd=root, env=env)
        for i in range(runs):
            if name == "edit":
                days = b"30" if i % 2 == 0 else b"60"
                target.write_bytes(rule.replace(b"90", days))
            start = time.perf_counter_ns()
            data = subprocess.check_output([args.binary, *command], cwd=root, env=env)
            samples.append((time.perf_counter_ns() - start) / 1e6)
            if command[0] not in ("lint", "check"):
                continue
            report = json.loads(data)
            coverage = report["coverage"]
            if report["diagnostics"] or coverage["documents"] != args.documents + min(100, args.documents):
                raise RuntimeError("unexpected diagnostics or incomplete workspace")
            if name in ("cold", "candidate", "edit"):
                expected = {"cold": coverage["documents"], "candidate": 0, "edit": 1}[name]
                if coverage["reindexed"] != expected or coverage["compared"] > 32:
                    raise RuntimeError(f"unexpected reindex or comparison count: {coverage}")
                found = report["findings"][0]
                if found["relation"] != "possible_conflict" or found["other"]["text"] not in target.read_text():
                    raise RuntimeError("missed or stale threshold change")
        p95 = sorted(samples)[math.ceil(len(samples) * 0.95) - 1]
        if p95 >= budget:
            missed.append(name)
        print(f"{name:10} n={runs:3} p50={statistics.median(samples):8.1f} ms  p95={p95:8.1f} ms  target <{budget} ms", flush=True)
        if name == "overlap":
            print(f"  queries={coverage['queries']} truncated={coverage['truncated']}")
            if not args.shared and (coverage["truncated"] or coverage["queries"] != args.documents):
                missed.append("full audit coverage")

    print(platform.platform(), args.documents, "concepts, process launches, OS cache uncontrolled",
          "shared boilerplate" if args.shared else "disjoint terms")
    measure("startup", 20, ["--version"])
    measure("list", 50, ["list", "--json"])
    measure("structure", 250, ["lint", "--json"])
    if (root / "cache").exists():
        raise RuntimeError("a non-comparison command created an index")
    query = ["check", "--candidate", "draft.md", "--json"]
    measure("cold", 2000, query, 1)
    measure("candidate", 100, query)
    measure("edit", 100, query)
    measure("overlap", 200, ["check", "--json"])
    if missed:
        print("Not met:", ", ".join(missed))
        if args.check:
            raise SystemExit(1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--documents", type=int, default=10000)
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--shared", action="store_true", help="stress common terms and truncation rather than a full audit")
    parser.add_argument("--check", action="store_true", help="exit nonzero on a missed budget")
    options = parser.parse_args()
    if options.documents < 1 or options.runs < 1:
        parser.error("documents and runs must be positive")
    options.binary = options.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory() as directory:
        benchmark(options, Path(directory))
