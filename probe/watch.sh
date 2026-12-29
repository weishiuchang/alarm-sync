#!/usr/bin/env bash
# Read-only watcher: every second, records the Clock apps' notifications, the next alarm clock,
# active alarm-usage audio players and the resumed activity on one device, appending a timestamped
# snapshot to log-<name>.txt whenever anything changes. Runs for $2 seconds.
set -u
dev=$1; secs=$2; name=$3
dir=$(dirname "$0"); log="$dir/log-$name.txt"; prev=""
end=$(( $(date +%s) + secs ))
while (( $(date +%s) < end )); do
  snap=$(
    echo "## notifications"
    adb -s "$dev" shell dumpsys notification --noredact 2>&1 | awk -f "$dir/clocknotes.awk" \
      | grep -vE '^\s*(mRankingTimeMs|mCreationTimeMs|mUpdateTimeMs|mInterruptionTimeMs|mVisibleSinceMs|mLastAudiblyAlertedMs|seen|mStats|mRecentlyIntrusive|mIntrusive|mSystemImportance|mLastRankingUpdate)'
    echo "## next alarm clock"
    adb -s "$dev" shell dumpsys alarm 2>&1 | sed -n '/Next alarm clock information:/,/^ *$/p'
    echo "## alarm audio"
    adb -s "$dev" shell dumpsys audio 2>&1 | grep -E 'AudioPlaybackConfiguration' | grep -E 'USAGE_ALARM|USAGE_NOTIFICATION_RINGTONE' | sed -E 's/piid:[0-9]+ //'
    echo "## top activity"
    adb -s "$dev" shell dumpsys activity activities 2>&1 | grep -m1 -E 'topResumedActivity|mResumedActivity'
  )
  if [[ "$snap" != "$prev" ]]; then
    { echo "==================== $(date '+%H:%M:%S.%N' | cut -c1-12)"; echo "$snap"; } >> "$log"
    prev=$snap
  fi
  sleep 1
done
echo "done $name"
