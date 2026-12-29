#!/usr/bin/env bash
# Stop-everywhere test by hand, both directions, no labels: watches devices $1 and $2. When Google
# Clock stops ringing on one of them (its "Firing" notifications go from some to none) while the
# other still rings, sends the other the dismiss request $4 (DISMISS_TIMER or DISMISS_ALARM; a blind
# DISMISS_ALARM can open Clock's alarm picker when several alarms are on). Further arguments are
# passed to `am start` as extras, e.g. --es android.intent.extra.alarm.SEARCH_MODE android.next
# (stops what is ringing; with nothing ringing it skips the next alarm). Runs for $3 seconds.
set -u
a=$1; b=$2; secs=$3; act=$4; shift 4; extras=("$@")
dir=$(dirname "$0")
ts() { date '+%H:%M:%S.%3N'; }
firing() {  # number of ringing Google Clock notifications on device $1 (group summaries excluded)
  adb -s "$1" shell dumpsys notification --noredact 2>/dev/null | awk -f "$dir/clocknotes.awk" |
    grep -E 'NotificationRecord\(' | grep -E 'channel=Firing ' | grep -vcE ' id=0 '
}
stop() {  # sends the dismiss request to device $1
  adb -s "$1" shell am start -n com.google.android.deskclock/com.android.deskclock.HandleApiCalls \
    -a "android.intent.action.$act" "${extras[@]}" 2>&1 | grep -E 'Error|Warning' | sed "s/^/$(ts) $act: /"
}
end=$(( $(date +%s) + secs )); pa=0; pb=0
while (( $(date +%s) < end )); do
  na=$(firing "$a"); nb=$(firing "$b")
  (( na != pa )) && echo "$(ts) $a ringing=$na"
  (( nb != pb )) && echo "$(ts) $b ringing=$nb"
  if (( pa > 0 && na == 0 && nb > 0 )); then echo "$(ts) $a stopped: stopping $b"; stop "$b"; fi
  if (( pb > 0 && nb == 0 && na > 0 )); then echo "$(ts) $b stopped: stopping $a"; stop "$a"; fi
  pa=$na; pb=$nb
  sleep 0.2
done
echo "$(ts) finished"
