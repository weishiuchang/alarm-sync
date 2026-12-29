"""Summarises each watcher snapshot in one block: the Clock notifications (id, channel, flags, title,
text, actions, when, chronometer), whether alarm audio plays, the top activity. Prints a block only
when the summary changes.

Usage: python3 -I summary.py log-pixel.txt [from HH:MM:SS] [to HH:MM:SS]
"""
import gzip
import re
import sys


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


def summarise(lines):
    out, cur, in_actions, section = [], None, False, None
    for l in lines:
        if l.startswith("## "):
            section = l[3:]
            continue
        if section == "notifications":
            m = re.search(r"NotificationRecord\(\w+: pkg=(\S+) .*? id=(-?\d+) .*?channel=([^ ]+(?: v2)?) ", l)
            if m:
                cur = {"pkg": m.group(1).split(".")[-1], "id": m.group(2), "channel": m.group(3), "actions": []}
                out.append(cur)
                continue
            if cur is None:
                continue
            s = l.strip()
            if s.startswith("flags="):
                cur["flags"] = s[6:]
            elif s.startswith("actions={"):
                in_actions = True
            elif in_actions and s.startswith("}"):
                in_actions = False
            elif in_actions:
                a = re.match(r'\[\d+\] "([^"]*)" -> .*? (broadcastIntent|startActivity|startService|startForegroundService)', s)
                if a:
                    cur["actions"].append(f"{a.group(1)}({a.group(2).replace('Intent', '')})")
            elif s.startswith("android.title="):
                cur["title"] = s.split("=", 1)[1]
            elif s.startswith("android.text="):
                cur["text"] = s.split("=", 1)[1]
            elif s.startswith("android.chronometerCountDown="):
                cur["countdown"] = s.split("=", 1)[1]
            elif s.startswith("android.showChronometer="):
                cur["chrono"] = s.split("=", 1)[1]
            elif s.startswith("when="):
                cur["when"] = s[5:].split("/")[0]
            elif s.startswith("fullscreenIntent="):
                cur["fsi"] = "no" if s.endswith("null") else "yes"
            elif s.startswith("android.template="):
                cur["template"] = s.split("=", 1)[1]
        elif section == "next alarm clock":
            m = re.search(r"= (\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)", l)
            if m:
                out.append({"next_alarm": m.group(1)})
        elif section == "alarm audio":
            m = re.search(r"type:(\S+) .*?state:(\S+) .*?usage=(\S+)", l)
            if m:
                out.append({"audio": f"{m.group(1).split('.')[-1]} {m.group(2)} {m.group(3)}"})
        elif section == "top activity":
            m = re.search(r"u0 (\S+)", l)
            if m:
                out.append({"top": m.group(1)})
    text = []
    for d in out:
        if "pkg" in d:
            text.append(f"  [{d['pkg']} #{d['id']}] ch={d['channel']} flags={d.get('flags','')} fsi={d.get('fsi','')}"
                        f"\n      title={d.get('title')} | text={d.get('text')} | when={d.get('when')}"
                        f" chrono={d.get('chrono')} countdown={d.get('countdown')}"
                        f"\n      actions={', '.join(d['actions']) or '-'}")
        else:
            text.append("  " + " ".join(f"{k}={v}" for k, v in d.items()))
    return "\n".join(text)


def main():
    path = sys.argv[1]
    lo = sys.argv[2] if len(sys.argv) > 2 else "00"
    hi = sys.argv[3] if len(sys.argv) > 3 else "99"
    prev = None
    for stamp, lines in snapshots(path):
        s = summarise(lines)
        if s != prev and lo <= stamp <= hi:
            print(f"######## {stamp}\n{s}")
        prev = s


main()
