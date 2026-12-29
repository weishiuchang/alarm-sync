#!/bin/bash
# permloop.sh <device> <out file> <seconds>
# Every 1.5 s, records the text of any permission prompt on the device's screen, once per distinct
# prompt. Each uiautomator dump sets the probe's accessibility service aside while it runs, so don't
# run this during a test of the probe's Clock requests or screen reading (see LESSONS.md).
P=$1; OUT=$2; END=$(( $(date +%s) + $3 )); last=""
while [ $(date +%s) -lt $END ]; do
  x=$(adb -s $P exec-out sh -c 'uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 && cat /sdcard/ui.xml' 2>/dev/null)
  t=$(echo "$x" | grep -oE 'text="[^"]+"[^>]*package="com\.(google\.)?android\.permissioncontroller"' | grep -oE '^text="[^"]+"' | sed 's/^text="//;s/"$//' | paste -sd'|' -)
  if [ -n "$t" ] && [ "$t" != "$last" ]; then echo "$(date +%H:%M:%S) $t" >> $OUT; last=$t; fi
  sleep 1.5
done
adb -s $P shell rm -f /sdcard/ui.xml
