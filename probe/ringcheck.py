"""Checks a ringing rule against watcher logs: for each snapshot, counts Google Clock notifications
flagged FOREGROUND_SERVICE (group summaries excluded) and compares that with whether alarm-usage audio
plays. Prints the snapshots where the two disagree, plus totals.

Usage: python3 -I ringcheck.py log-*.txt
"""
import re
import sys

from summary import snapshots  # same folder


def check(path):
    agree = disagree = 0
    for stamp, lines in snapshots(path):
        fgs, chans, audio, section = 0, [], False, None
        rec = None
        for l in lines:
            if l.startswith("## "):
                section = l[3:]
                continue
            if section == "notifications":
                m = re.search(r"NotificationRecord\(\w+: pkg=com\.google\.android\.deskclock .*? id=(-?\d+) .*?channel=(\S+(?: v2)?) ", l)
                if m:
                    rec = (m.group(1), m.group(2))
                elif rec and l.strip().startswith("flags="):
                    if "FOREGROUND_SERVICE" in l and "GROUP_SUMMARY" not in l:
                        fgs += 1
                        chans.append(rec[1])
                    rec = None
            elif section == "alarm audio" and "state:started" in l and "USAGE_ALARM" in l:
                audio = True
        if (fgs > 0) == audio:
            agree += 1
        else:
            disagree += 1
            print(f"  {path} {stamp}: ringing-flag notifications={fgs} {chans} alarm audio={'on' if audio else 'off'}")
    print(f"{path}: {agree} snapshots agree, {disagree} disagree")


for p in sys.argv[1:]:
    check(p)
