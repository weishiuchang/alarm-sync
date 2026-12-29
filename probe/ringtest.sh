#!/bin/bash
# Rings a one-time alarm on both devices at once and records what happens when the user stops it on the Tab.
#   ringtest.sh set           sets the alarm about 4 minutes ahead and prints its epoch
#   ringtest.sh watch EPOCH   captures packets, then samples both devices while they ring
# The devices' adb serials (wireless debugging ip:port) and a folder for the capture.
P=${PIXEL:?set PIXEL to the Pixel's adb serial}; T=${TAB:?set TAB to the Tab's adb serial}
SP=${SP:-${TMPDIR:-/tmp}}
LABEL=ring-test
state() {  # One line per device: Clock's ringing notifications, and the app's notification title and count.
  for d in "$P Pixel" "$T Tab"; do set -- $d
    adb -s $1 shell dumpsys notification --noredact 2>/dev/null | awk -v who=$2 '
      /NotificationRecord\(/ { if (pkg != "") out(); pkg=""; if ($0 ~ /pkg=com.google.android.deskclock/ && $0 ~ /FOREGROUND_SERVICE/) firing++; if ($0 ~ /pkg=alarmsync\.app/) pkg="a"; title=""; num="" }
      pkg=="a" && /android.title=/ { sub(/.*android.title=String \(/, ""); sub(/\)$/, ""); title=$0 }
      pkg=="a" && /number=/ { match($0, /number=[0-9]+/); num=substr($0, RSTART, RLENGTH) }
      function out() { app=title " " num }
      END { if (pkg != "") out(); printf "%s firing=%d app=[%s]\n", who, firing, app }'
  done
}
case $1 in
set)
  now=$(adb -s $P shell date +%s); ring=$(( (now + 240) / 60 * 60 + 60 ))
  H=$(date -u -d @$ring +%-H); M=$(date -u -d @$ring +%-M)
  for d in $P $T; do
    adb -s $d shell am start -W -n com.google.android.deskclock/com.android.deskclock.HandleSetApiCalls -a android.intent.action.SET_ALARM \
      --ei android.intent.extra.alarm.HOUR $H --ei android.intent.extra.alarm.MINUTES $M \
      --es android.intent.extra.alarm.MESSAGE $LABEL --ez android.intent.extra.alarm.SKIP_UI true 2>&1 | grep -E 'Status|Error'
    adb -s $d shell dumpsys alarm 2>/dev/null | grep -m1 -A1 -iE "next alarm clock" | tail -1 | sed 's/^ */  next alarm: /'
  done
  echo "RING $ring $(date -u -d @$ring +%H:%M)"
  ;;
watch)
  ring=$2
  sudo -n timeout 900 tcpdump -n -i any -s 0 -U -w $SP/ringtest.pcap 'udp port 47800 or udp port 47803 or tcp port 47801' 2>/dev/null &
  echo "== capture from $(date -u +%T.%N | cut -c1-12) (kaylee, UTC); ring due $(date -u -d @$ring +%T)"
  while [ "$(date -u +%s)" -lt $((ring - 4)) ]; do sleep 1; done
  rang=0; quiet=0
  while [ "$(date -u +%s)" -lt $((ring + 300)) ]; do
    s=$(state); echo "$(date -u +%T.%N | cut -c1-12) $(echo "$s" | paste -sd' ' | sed 's/  */ /g')"
    if echo "$s" | grep -q "firing=[1-9]"; then rang=1; quiet=0; elif [ $rang = 1 ]; then quiet=$((quiet + 1)); fi
    [ $quiet -ge 5 ] && break
    sleep 1
  done
  sleep 20; echo "== 20 s later"; state
  sudo -n pkill -INT -f "tcpdump -n -i any -s 0 -U -w $SP/ringtest.pcap"; sleep 1; sudo -n chown $USER $SP/ringtest.pcap
  for d in "$P Pixel" "$T Tab"; do set -- $d; echo "== $2 next alarm"; adb -s $1 shell dumpsys alarm 2>/dev/null | grep -m1 -A1 -iE "next alarm clock" | tail -1; done
  ;;
esac
