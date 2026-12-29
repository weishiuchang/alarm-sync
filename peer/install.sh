#!/usr/bin/env bash
# Builds kaylee's peer as a static binary, installs it as ~/.local/bin/alarm-sync, and runs it as
# the systemd user service alarm-sync. Usage: ./install.sh "Home Alarms"
# The group is the one a new peer starts in: a peer installed before keeps its own, which
# `alarm-sync group NAME` changes.
# Undo: systemctl --user disable --now alarm-sync; rm ~/.config/systemd/user/alarm-sync.service
set -euo pipefail
cd "$(dirname "$0")/.."
group=${1:?usage: $0 GROUP-NAME}
if [[ $group == *[[:cntrl:]]* ]]; then
  echo "a group name has no control characters" >&2
  exit 2
fi
cargo build --release --target x86_64-unknown-linux-musl -p alarm-sync
install -D -m 755 target/x86_64-unknown-linux-musl/release/alarm-sync ~/.local/bin/alarm-sync
mkdir -p ~/.config/systemd/user
# The name as systemd reads it between double quotes: \ and " escaped, % and $ doubled.
quoted=${group//\\/\\\\}
quoted=${quoted//\"/\\\"}
quoted=${quoted//%/%%}
quoted=${quoted//\$/\$\$}
unit=$(< peer/alarm-sync.service)
printf '%s\n' "${unit//@GROUP@/"$quoted"}" > ~/.config/systemd/user/alarm-sync.service
systemctl --user daemon-reload
systemctl --user enable alarm-sync
systemctl --user restart alarm-sync
systemctl --user --no-pager status alarm-sync | head -5
sleep 1
echo "in group: $(~/.local/bin/alarm-sync group)"
