#!/usr/bin/env python3
"""Builds the session record from a Claude Code session transcript.

The record holds the owner's private data, so it is written outside the repository.

Keeps every Bash command with its output, and the user's own messages, including those sent while
a command ran. Replaces email addresses with <account-N>, and the given Wi-Fi names and hardware
addresses with fixed placeholders. Entries from --keep (an earlier record) whose headings say
"(background output" are carried over in time order, since the transcript holds only a pointer to
that output.

Usage: session_record.py <transcript.jsonl> <out.md> [--keep old.md] [--hide TEXT=PLACEHOLDER]...
"""
import argparse
import json
import re

HEADER = (
    "# alarm-sync: session record\n\n"
    "Every shell command run while investigating and testing, with its full output, and the "
    "user's own messages (their reports of what they did on the devices, including those sent "
    "while a command ran), in order. Extracted from the session transcript by "
    "`probe/session_record.py`. Times are UTC, which is UK time in December. Email addresses are "
    "replaced by `<account-N>`, the home Wi-Fi's name by `<wifi-name>` and its router's address "
    "by `<router-bssid>`. Bluetooth addresses are kept: they are random and change every few "
    "minutes. Index: `probe/data/README.md` in the alarm-sync repository.\n\n"
)


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(b.get("text", "") for b in content
                         if isinstance(b, dict) and b.get("type") == "text")
    return ""


def is_user_text(text):
    return bool(text) and not text.startswith("<") and "This session is being continued" not in text


def read_transcript(path):
    uses, entries, seen_results, seen_user = {}, [], set(), set()

    def add_user(ts, text):
        key = (ts[:16], text)
        if is_user_text(text) and key not in seen_user:
            seen_user.add(key)
            entries.append((ts, "user", "", "", text))

    for line in open(path):
        try:
            rec = json.loads(line)
        except ValueError:
            continue
        ts = (rec.get("timestamp") or "")[:19].replace("T", " ")
        msg = rec.get("message") or {}
        content = msg.get("content")
        kind = rec.get("type")
        if kind == "assistant" and isinstance(content, list):
            for b in content:
                if isinstance(b, dict) and b.get("type") == "tool_use" and b.get("name") == "Bash":
                    inp = b.get("input", {})
                    uses[b["id"]] = (ts, inp.get("description", ""), inp.get("command", ""))
        elif kind == "user" and not rec.get("isMeta"):
            blocks = content if isinstance(content, list) else (
                [{"type": "text", "text": content}] if isinstance(content, str) else [])
            for b in blocks:
                if not isinstance(b, dict):
                    continue
                if b.get("type") == "tool_result":
                    uid = b.get("tool_use_id")
                    if uid in uses and uid not in seen_results:
                        seen_results.add(uid)
                        t, desc, cmd = uses[uid]
                        entries.append((t, "bash", desc, cmd, text_of(b.get("content"))))
                elif b.get("type") == "text":
                    add_user(ts, b["text"].strip())
        elif kind == "attachment":
            att = rec.get("attachment") or {}
            if att.get("type") == "queued_command" and (att.get("origin") or {}).get("kind") == "human":
                t = (att.get("timestamp") or rec.get("timestamp") or "")[:19].replace("T", " ")
                add_user(t, str(att.get("prompt", "")).strip())
    return entries


def kept_entries(path):
    """Returns (time, text) for each '(background output' entry of an earlier record."""
    if not path:
        return []
    parts = re.split(r"(?m)^(?=## \d{4}-\d\d-\d\d \d\d:\d\d:\d\d UTC: )", open(path).read())
    out = []
    for p in parts:
        m = re.match(r"## (\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) UTC: \(background output", p)
        if m:
            out.append((m.group(1), p.rstrip() + "\n\n"))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("transcript")
    ap.add_argument("out")
    ap.add_argument("--keep")
    ap.add_argument("--hide", action="append", default=[], help="TEXT=PLACEHOLDER, case ignored")
    a = ap.parse_args()

    hides = [h.split("=", 1) for h in a.hide]
    emails = {}

    def redact(s):
        def email(m):
            e = m.group(0)
            emails.setdefault(e, f"<account-{len(emails) + 1}>")
            return emails[e]
        s = re.sub(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[a-z]{2,}", email, s)
        for text, placeholder in hides:
            s = re.sub(re.escape(text), placeholder, s, flags=re.I)
        return s

    blocks = []
    for ts, kind, desc, cmd, text in read_transcript(a.transcript):
        if kind == "user":
            blocks.append((ts, f"## {ts} UTC: user\n\n> " + redact(text).replace("\n", "\n> ") + "\n\n"))
        else:
            blocks.append((ts, f"## {ts} UTC: {redact(desc)}\n\n```bash\n{redact(cmd)}\n```\n\n"
                               f"```\n{redact(text.rstrip())}\n```\n\n"))
    blocks += [(ts, redact(text)) for ts, text in kept_entries(a.keep)]
    blocks.sort(key=lambda b: b[0])  # stable: same-second entries keep transcript order

    with open(a.out, "w") as w:
        w.write(HEADER)
        for _, text in blocks:
            w.write(text)
    users = sum(1 for _, t in blocks if t.split("\n", 1)[0].endswith(": user"))
    print(f"{len(blocks)} entries ({users} user messages), {blocks[0][0]} to {blocks[-1][0]}")


if __name__ == "__main__":
    main()
