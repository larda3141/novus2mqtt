#!/usr/bin/env python3
"""Analyse a novus2mqtt BUS_DUMP_FILE capture against config/registers.yaml.

Usage: analyze_dump.py [--yaml config/registers.yaml] DUMP [DUMP ...]

Reports, per register address seen in data frames (0x85 write, 0x83 dump
response, 0x00 clock): how often it was seen, how many distinct values, the
first/last value and when it last changed. Flags:
  - addresses not in registers.yaml (UNKNOWN)
  - frames whose payload does not split cleanly into [addr, 0x00, value] blocks
  - registers marked UNCONFIRMED in the yaml
"""
import argparse
import collections
import datetime
import re
import sys

HEADER = 6
DATA_CMDS = {0x85, 0x83, 0x00}


def load_map(path):
    text = open(path).read()
    regs = {}
    for block in re.split(r"(?m)^(?=- address:)", text):
        m = re.match(r"- address: '?0x([0-9a-fA-F]+)'?", block)
        if not m:
            continue
        addr = int(m.group(1), 16)
        length = re.search(r"(?m)^    length: (\d+)", block)
        uid = re.search(r"(?m)^  unique_id: (\S+)", block)
        regs[addr] = {
            "len": int(length.group(1)) if length else 0,
            "uid": uid.group(1) if uid else "?",
            "tbc": "UNCONFIRMED" in block,
        }
    return regs


def split(data, regs):
    """Return (blocks, problems). blocks = [(addr, value_bytes)]."""
    blocks, problems = [], []
    i = 0
    while i < len(data):
        addr = data[i]
        info = regs.get(addr)
        if info is None or info["len"] == 0:
            # Unknown: take bytes up to the next plausible known block start
            j = i + 2
            while j < len(data) - 1:
                nxt = regs.get(data[j])
                if nxt and nxt["len"] and data[j + 1] == 0x00 and j + 2 + nxt["len"] <= len(data):
                    break
                j += 1
            else:
                j = len(data)
            problems.append(("unknown", addr, bytes(data[i:j])))
            blocks.append((addr, bytes(data[i + 2:j]) if i + 1 < len(data) and data[i + 1] == 0 else bytes(data[i + 1:j])))
            i = j
            continue
        end = i + 2 + info["len"]
        if end > len(data):
            problems.append(("short", addr, bytes(data[i:])))
            break
        if data[i + 1] != 0x00:
            problems.append(("no-sep", addr, bytes(data[i:end])))
        blocks.append((addr, bytes(data[i + 2:end])))
        i = end
    return blocks, problems


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--yaml", default="config/registers.yaml")
    ap.add_argument("--all", action="store_true", help="list every register, not only interesting ones")
    ap.add_argument("dumps", nargs="+")
    a = ap.parse_args()
    regs = load_map(a.yaml)

    seen = collections.defaultdict(lambda: {"n": 0, "vals": collections.Counter(), "first": None,
                                            "last": None, "changed": None, "prev": None, "ts0": None})
    cmd_count = collections.Counter()
    problems = collections.Counter()
    problem_examples = {}
    frames = 0
    t_first = t_last = None

    for path in a.dumps:
        for line in open(path, errors="replace"):
            parts = line.split()
            if len(parts) < 3 or parts[1] != "<":
                continue
            try:
                ts = float(parts[0])
                raw = bytes(int(x, 16) for x in parts[2:])
            except ValueError:
                continue
            if len(raw) < HEADER:
                continue
            frames += 1
            t_first = t_first or ts
            t_last = ts
            cmd = raw[2]
            cmd_count[cmd] += 1
            data = raw[HEADER:]
            if cmd not in DATA_CMDS or len(data) < 3:
                continue
            blocks, probs = split(data, regs)
            for kind, addr, chunk in probs:
                problems[(kind, addr)] += 1
                problem_examples.setdefault((kind, addr), (cmd, chunk.hex(" ")))
            for addr, val in blocks:
                s = seen[addr]
                s["n"] += 1
                s["vals"][val] += 1
                if s["first"] is None:
                    s["first"], s["ts0"] = val, ts
                if s["prev"] is not None and val != s["prev"]:
                    s["changed"] = ts
                s["prev"] = s["last"] = val

    fmt = lambda t: datetime.datetime.fromtimestamp(t).strftime("%Y-%m-%d %H:%M:%S") if t else "-"
    print(f"Frames: {frames}  from {fmt(t_first)} to {fmt(t_last)}")
    print("Commands: " + ", ".join(f"0x{c:02x}={n}" for c, n in cmd_count.most_common()))
    print()

    if problems:
        print("PARSE PROBLEMS (kind, addr, count, first example):")
        for (kind, addr), n in problems.most_common():
            cmd, ex = problem_examples[(kind, addr)]
            print(f"  {kind:8} 0x{addr:02x}  x{n:<6} cmd 0x{cmd:02x}: {ex[:120]}")
        print()

    defined = set(regs)
    print(f"Registers seen: {len(seen)} of {len(defined)} defined")
    never = sorted(defined - set(seen))
    print("Defined but never seen: " + " ".join(f"0x{x:02x}" for x in never))
    print()

    print(f"{'addr':5} {'uid':34} {'seen':>6} {'dist':>4}  {'last change':19}  values (most common first)")
    for addr in sorted(seen):
        s = seen[addr]
        info = regs.get(addr, {"uid": "UNKNOWN", "tbc": False})
        dist = len(s["vals"])
        interesting = info["uid"] == "UNKNOWN" or info["tbc"] or dist > 1
        if not (interesting or a.all):
            continue
        tag = " [TBC]" if info["tbc"] else ""
        vals = ", ".join(v.hex(" ") or "-" for v, _ in s["vals"].most_common(4))
        if dist > 4:
            vals += f", … (+{dist - 4})"
        print(f"0x{addr:02x}  {(info['uid'] + tag)[:34]:34} {s['n']:>6} {dist:>4}  {fmt(s['changed']):19}  {vals[:110]}")


if __name__ == "__main__":
    sys.exit(main())
