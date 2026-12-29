"""Prints the watcher snapshots that differ once volatile fields are normalised, as unified diffs.

Usage: python3 -I changes.py log-pixel.txt [from HH:MM:SS] [to HH:MM:SS]
"""
import gzip
import difflib
import re
import sys

VOLATILE = [
    (re.compile(r"= [+-]\S+$"), "= <rel>"),  # next alarm clock countdown
    (re.compile(r"\b(mRankingTimeMs|mCreationTimeMs|mUpdateTimeMs|mInterruptionTimeMs|mVisibleSinceMs|"
                r"mLastAudiblyAlertedMs|mLastRankingUpdate|seen|creationTime|postTime|mAppStandbyBucket)"
                r"=\S+"), r"\1=<t>"),
    (re.compile(r"(ActivityRecord\{)\w+"), r"\1<id>"),
    (re.compile(r"\bu/pid:\S+"), "u/pid:<p>"),
]


def norm(line):
    for pat, rep in VOLATILE:
        line = pat.sub(rep, line)
    return line


def snapshots(path):
    stamp, lines = None, []
    for raw in (gzip.open if path.endswith(".gz") else open)(path, "rt", encoding="utf-8", errors="replace"):
        raw = raw.rstrip("\n")
        if raw.startswith("==================== "):
            if stamp:
                yield stamp, lines
            stamp, lines = raw.split()[1], []
        else:
            lines.append(raw)
    if stamp:
        yield stamp, lines


def main():
    path = sys.argv[1]
    lo = sys.argv[2] if len(sys.argv) > 2 else "00"
    hi = sys.argv[3] if len(sys.argv) > 3 else "99"
    prev = None
    for stamp, lines in snapshots(path):
        n = [norm(l) for l in lines]
        if prev is None or n != prev:
            if lo <= stamp <= hi:
                print(f"######## {stamp}")
                if prev is None:
                    print("\n".join(lines))
                else:
                    diff = difflib.unified_diff(prev, n, lineterm="", n=1)
                    print("\n".join(list(diff)[2:]))
            prev = n


main()
