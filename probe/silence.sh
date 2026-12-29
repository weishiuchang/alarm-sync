#!/usr/bin/env bash
# "Stop silences everything" test by hand: watches the given devices. When anything stops ringing
# on any of them (its count of ringing Google Clock notifications falls), silences everything still
# ringing everywhere: DISMISS_ALARM (search mode next) where an alarm rings, DISMISS_TIMER where a
# timer rings. One request per device per round, rounds 1 s apart: Google Clock drops a request that
# arrives while it is still handling the previous one. Repeats until all are quiet, then reports and
# watches again.
# Usage: silence.sh <seconds> <device>...
set -u
secs=$1; shift; devs=("$@")
dir=$(dirname "$0")
ts() { date '+%H:%M:%S.%3N'; }
kinds() {  # prints "alarm" or "timer" for each ringing Google Clock notification on device $1
  # Ringing = a Google Clock notification flagged FOREGROUND_SERVICE (group summaries excluded): Clock
  # runs a foreground service only while something rings. The channel is not reliable (a ringing timer
  # has appeared on "Timers v2" as well as "Firing"). Alarm vs timer: an alarm's has a Snooze button.
  adb -s "$1" shell dumpsys notification --noredact 2>/dev/null | awk -f "$dir/clocknotes.awk" | awk '
    function flush() { if (cand && fgs) print kind; cand = 0; fgs = 0 }
    /NotificationRecord\(/ { flush(); cand = ($0 ~ /pkg=com\.google\.android\.deskclock /); kind = "timer"; next }
    cand && /^ *flags=/ { fgs = ($0 ~ /FOREGROUND_SERVICE/ && $0 !~ /GROUP_SUMMARY/) }
    cand && /\[[0-9]+\] "Snooze"/ { kind = "alarm" }
    END { flush() }'
}
dismiss() {  # $1 device, $2 alarm|timer
  local extras=()
  if [[ $2 == alarm ]]; then act=DISMISS_ALARM; extras=(--es android.intent.extra.alarm.SEARCH_MODE android.next)
  else act=DISMISS_TIMER; fi
  echo "$(ts) $1: sending $act"
  adb -s "$1" shell am start -n com.google.android.deskclock/com.android.deskclock.HandleApiCalls \
    -a "android.intent.action.$act" "${extras[@]}" 2>&1 | grep -E 'Error|Warning' | sed "s/^/$(ts) $1: /"
}
declare -A prev
for d in "${devs[@]}"; do prev[$d]=0; done
end=$(( $(date +%s) + secs ))
while (( $(date +%s) < end )); do
  declare -A cur=() what=()
  trigger=""
  for d in "${devs[@]}"; do
    what[$d]=$(kinds "$d" | sort | tr '\n' ' ')
    cur[$d]=$(wc -w <<< "${what[$d]}")
    (( cur[$d] != prev[$d] )) && echo "$(ts) $d ringing: ${what[$d]:-nothing}"
    (( cur[$d] < prev[$d] )) && trigger=$d
  done
  if [[ -n $trigger ]]; then
    echo "$(ts) something stopped on $trigger: silencing everything"
    for attempt in 1 2 3 4 5 6 7 8; do
      quiet=1
      for d in "${devs[@]}"; do
        k=$(kinds "$d" | sort -u | head -1)
        [[ -n $k ]] && { quiet=0; dismiss "$d" "$k"; }
      done
      (( quiet )) && { echo "$(ts) all quiet (round $attempt)"; break; }
      sleep 1
    done
    (( quiet )) || echo "$(ts) STILL RINGING after 8 rounds"
    for d in "${devs[@]}"; do prev[$d]=$(kinds "$d" | wc -l); done
  else
    for d in "${devs[@]}"; do prev[$d]=${cur[$d]}; done
  fi
  sleep 0.2
done
echo "$(ts) finished"
