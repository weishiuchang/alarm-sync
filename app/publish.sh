#!/usr/bin/env bash
# Gives the app's latest build (from app/build.sh) to the devices: puts it in kaylee's folder of
# builds, which kaylee's peer reads every 30 s. Each device hears of it with kaylee's next
# message, as when it pings, and its screen's update button then offers it; nothing is fetched
# until the owner taps the button, and the install waits until nothing rings or is about to.
# Usage: app/publish.sh. There is no undo: a device never goes back to an older build, so to
# replace a bad build, publish a newer one.
set -euo pipefail
cd "$(dirname "$0")"
out=build/outputs/apk/release
code=$(jq -er '.elements[0].versionCode' "$out/output-metadata.json")
dir=${XDG_DATA_HOME:-$HOME/.local/share}/alarm-sync/app
mkdir -p "$dir"
newest=$(find "$dir" -maxdepth 1 -name '*.apk' -printf '%f\n' | sed -n 's/^\([0-9]\+\)\.apk$/\1/p' | sort -n | tail -1)
if [[ -n $newest && $code -le $newest ]]; then
  echo "build $code is no newer than kaylee's $newest: build again first" >&2
  exit 1
fi
# Whole or not at all: the peer gives only a file named <build>.apk.
cp "$out/alarm-sync-release.apk" "$dir/$code.apk.part"
mv "$dir/$code.apk.part" "$dir/$code.apk"
echo "kaylee gives build $code ($(jq -r '.elements[0].versionName' "$out/output-metadata.json")) within 30 s"
