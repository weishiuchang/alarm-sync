#!/usr/bin/env bash
# Builds the probe APK in Docker (image: Dockerfile here). Output: build/outputs/apk/debug/app-debug.apk
set -euo pipefail
cd "$(dirname "$0")"
cache=~/.cache/alarm-sync
mkdir -p "$cache"/gradle "$cache"/android "$cache"/home
docker run --rm -u "$(id -u):$(id -g)" \
  -e HOME=/home/b -e GRADLE_USER_HOME=/gradle -e ANDROID_USER_HOME=/android \
  -v "$PWD":/src -v "$cache"/gradle:/gradle -v "$cache"/android:/android -v "$cache"/home:/home/b \
  alarm-sync-android:sdk37 gradle --no-daemon -q --console=plain assembleDebug "$@"
