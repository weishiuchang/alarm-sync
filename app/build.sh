#!/usr/bin/env bash
# Builds the app in Docker (image: Dockerfile here): the Rust core for arm64 phones, its Kotlin
# bindings, then the APK, shrunk and signed with the key of every build before. Output:
# build/outputs/apk/release/alarm-sync-release.apk
# Gradle tasks given run too: `app/build.sh testDebugUnitTest` also runs the unit tests (of the
# debug variant: the same code, unshrunk).
# The build's version code is the minutes since 1970 when it starts; app/publish.sh gives it to
# the devices through kaylee.
set -euo pipefail
cd "$(dirname "$0")"
code=$(( $(date -u +%s) / 60 ))
name=$(date -u -d @$(( code * 60 )) "+%Y-%m-%d %H:%M UTC")
# Named by the Dockerfile's hash, so that a change to it builds a new image.
img=alarm-sync-app:$(sha256sum Dockerfile | cut -c1-12)
docker image inspect "$img" > /dev/null 2>&1 || docker build -t "$img" .
cache=~/.cache/alarm-sync
mkdir -p "$cache"/gradle "$cache"/home "$cache"/cargo-registry "$cache"/cargo-target
# The key every build is signed with, Gradle's debug key, kept out of the cache and the repo:
# Android installs an update only if it is signed with the key of the app it replaces, and the
# devices' ids depend on it. Back it up; a lost key means reinstalling on every device.
keys=${XDG_DATA_HOME:-$HOME/.local/share}/alarm-sync-signing
[[ -f $keys/debug.keystore ]] || { echo "no signing key in $keys" >&2; exit 1; }
docker run --rm -u "$(id -u):$(id -g)" \
  -e HOME=/home/b -e GRADLE_USER_HOME=/gradle -e ANDROID_USER_HOME=/android -e CARGO_TARGET_DIR=/target \
  -v "$PWD/..":/src -v "$cache"/gradle:/gradle -v "$keys":/android -v "$cache"/home:/home/b \
  -v "$cache"/cargo-registry:/opt/cargo/registry -v "$cache"/cargo-target:/target \
  -e VERSION_CODE="$code" -e VERSION_NAME="$name" \
  "$img" bash -euo pipefail -c '
    cargo ndk -t arm64-v8a --platform 37 -o app/src/main/jniLibs \
      rustc --profile android -p alarm-sync-core --crate-type cdylib
    cargo run -q --release -p uniffi-bindgen -- generate --no-format --language kotlin \
      --library /target/aarch64-linux-android/android/libalarm_sync_core.so --out-dir app/src/main/java
    cd app && gradle --no-daemon -q --console=plain -PversionCode="$VERSION_CODE" -PversionName="$VERSION_NAME" \
      assembleRelease "$@"' bash "$@"
echo "build $code ($name)"
