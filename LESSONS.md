# Lessons learned

What we have found out about making Google Clock's alarms and timers act as one across devices:
what Android allows, what Google Clock actually does, and the mistakes made while testing. Each
lesson says where its truth lives, so it can be checked again. The raw data behind them (every
command and output, the snapshot and app logs, device snapshots) is in
[probe/data/](probe/data/README.md), indexed by test. Re-check a device lesson whenever
Google Clock or Android updates; the versions it was seen on are given.

Devices: Pixel 7 Pro and Galaxy Tab S9, both Android 17 (API 37), both Google Clock 9.3. Samsung
Clock is not supported (the user's decision, 2026-12-27), though it is installed on the Tab.
Bluetooth is left out of the app for now (the user's decision, 2026-12-27); its results below
stay for when it comes back. The app does include a Clock-only accessibility service (the user's
decision, 2026-12-27; see "Seeing and setting alarms and timers").

## The rules this project lives by

1. **Stop on one device silences everything ringing on every device.** No matching of which alarm
   is which, so a wrong match can never leave a device ringing. (Decided 2026-12-27.)
2. **Recognise ringing by the `FOREGROUND_SERVICE` flag on a Google Clock notification**: Clock
   runs a foreground service only while something rings. Never use the label or text: a ringing
   timer's notification has none, and an alarm's text changes with locale and the 12/24-hour
   setting. Never use the channel either: a ringing timer has appeared on `Timers v2` as well as
   `Firing`. Both mistakes cost a failed test (see Mistakes). The flag rule matched 1,138 of 1,139
   recorded snapshots; the odd one was the moment between a timer's sound starting and its
   notification appearing (`probe/ringcheck.py`).
3. **Always confirm the other devices went quiet.** A stop that fails is silent from where you are:
   the first relay failed and nothing said so until the user heard the Tab still ringing.
4. **Always address Google Clock explicitly** (`com.google.android.deskclock`). On the Tab, Samsung
   Clock answers the same requests, so an implicit request asks the user to choose.
5. **One request at a time to Google Clock.** It drops a request that arrives while it is still
   handling the previous one. Wait for each to take effect (about a second), or confirm and retry.
   Its notification buttons are broadcasts and are not affected.

## What Android allows another app

- **A sleeping phone runs none of the app's own timers.** With the screen off, the processor
  suspends for minutes or hours; `uptimeMillis` stops, and with it every timer and wait the app
  keeps ([SystemClock]). Only an incoming packet addressed to the device, a broadcast it is
  allowed to hear, or an Android alarm (AlarmManager) wakes it. So a device can't keep a schedule
  of its own, and every message it receives costs a wake.
- **No app can read Google Clock's alarm list.** Another app sees only:
  - the next alarm of any app, with its owner ([AlarmManager.getNextAlarmClock], announced by
    `ACTION_NEXT_ALARM_CLOCK_CHANGED`);
  - Google Clock's notifications, with notification access ([NotificationListenerService]).
- **Requests to Google Clock are the standard [AlarmClock] intents.** On Google Clock 9.3,
  SET_ALARM and SET_TIMER require the caller to hold `com.android.alarm.permission.SET_ALARM`;
  DISMISS_ALARM, DISMISS_TIMER and SNOOZE_ALARM require nothing. Check with
  `adb shell cmd package query-activities -a android.intent.action.SET_TIMER` (look for
  `permission=`).
- **Nothing turns an alarm off or deletes it.** DISMISS_ALARM only skips the next ring, and only
  within 24 h of it; with several alarms on and no search mode, it opens Clock's picker instead.
  Source: [HandleApiCalls.kt] in AOSP DeskClock, Google Clock's open-source ancestor.
- **SET_ALARM doesn't duplicate.** It switches back on an existing alarm with the same hour,
  minutes, days and label (when one is given). A silent one-time alarm is deleted after it rings or
  is dismissed. SET_TIMER reuses a reset timer with the same length and label. Source:
  [HandleApiCalls.kt], [AlarmStateManager.kt].
- **These requests start an activity**, so from the background the app needs "Display over other
  apps" or an accessibility service ([background starts]). The buttons on Clock's notifications are
  broadcasts, which another app can press without that.
- **Sideloaded apps** need "Allow restricted settings" on their App info page before notification
  access (or accessibility) can be turned on ([restricted settings]).
- **A sideloaded app is allowed full-screen alarm pages and exact alarms** (both devices,
  2026-12-27, the probe declaring the permissions). The app's ledger wakes the device with exact
  alarms (see "Building step 2"); full-screen pages would matter only if the project ever became
  its own alarm app.
  - `NotificationManager.canUseFullScreenIntent()` and `AlarmManager.canScheduleExactAlarms()`
    were both true.
  - `USE_FULL_SCREEN_INTENT`, `USE_EXACT_ALARM`, `RECEIVE_BOOT_COMPLETED` and
    `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` were granted at install.
  - **Samsung shows the page too**, despite reports that it doesn't for sideloaded apps. With both
    devices locked and screens off, a silent notification with a full-screen intent (probe
    command `fsi`) turned the screen on and showed the page over the lock screen: 0.48 s after
    posting on the Pixel, 0.57 s on the Tab.
  - Caveat: the probe was installed over adb, not opened as a downloaded APK.
- **Volume can't stop an alarm:** Android never lets alarm volume go below 1
  (`MIN_STREAM_VOLUME` for `STREAM_ALARM` in [AudioService.java]).
- **Wi-Fi Aware's `attach` needs `CHANGE_WIFI_STATE`**, besides `NEARBY_WIFI_DEVICES` (the app,
  both devices, 2026-12-27 14:42). Without it, `attach` throws a `SecurityException` from
  `WifiAwareServiceImpl.enforceChangePermission`, which ended the app until the permission was
  declared. It is a normal permission, granted at install.
- **A notification listener can start a foreground service from the background** (the app, both
  devices locked and dozing, 2026-12-27 14:42). Granting notification access over adb
  (`cmd notification allow_listener alarmsync.app/alarmsync.app.ClockWatcher`) bound the
  listener, whose `onListenerConnected` started the `connectedDevice` service; it came up in the
  foreground on both (`dumpsys activity services alarmsync.app`: `isForeground=true`; nothing
  else could have started it on a fresh install; the allowance's own log line had rotated out).
  So after a crash Android rebinding the listener is enough.
  - After an update, the app's `MY_PACKAGE_REPLACED` receiver starts it too: "Background started
    FGS: Allowed … reasonCode:PACKAGE_REPLACED, duration:20000" (the Tab, 14:43:41,
    `probe/data/app-logs/step1-tab.log`).

## What Google Clock 9.3 does (seen over adb, 2026-12-27)

Seen with the probe kit below, on both devices unless a device is named.

- **Google Clock's notification channels** (`probe/data/devices/*/google-clock-channels.txt`):
  `Firing` (importance 4, high), and at importance 3 `Timers v2`, `Upcoming Alarms v2`,
  `Snoozed Alarms v2`, `Missed Alarms v2`, `Stopwatch v2`, `Bedtime`, `Workflows v2`. Channels
  carry no sound: Clock plays its own.
- **Silent creation works,** within limits. SET_ALARM and SET_TIMER with `SKIP_UI` show none of
  Clock's screens, and the next alarm updates at once. But the request is an activity, so the app
  in front is paused while it runs, which shows as a flash (see "A delete that waits for the
  devices").
- **Upcoming alarm:** posted as soon as an alarm is under 2 h away, on channel
  `Upcoming Alarms v2`, text `Sun 08:21 - <label>` (Tab: `Sun 8:23 AM - <label>`), with one button,
  "Dismiss alarm".
- **Ringing alarm:** a notification on channel `Firing`, flags `FOREGROUND_SERVICE|NO_CLEAR|…`, a
  full-screen intent, title = the label, text `Sun 08:21 • Swipe to stop`, buttons **Snooze** and
  **Stop** (both broadcast PendingIntents). A MediaPlayer with `USAGE_ALARM` plays. With the
  screen on and unlocked it showed as a heads-up notification; Clock's full-screen page did not
  open.
- **Locked, Clock opens its full-screen alarm page** (`alarms.gastown.ui.GastownAlarmActivity`;
  Pixel, 2026-12-27, three rings):
  - Clock takes audio focus 0.19–0.24 s into the minute and posts `Firing` 0.37–0.43 s in. The
    page starts 0.05 s after that, and the accessibility service read it about 1 s into the
    minute: `#title` = the label, `#button_tap_snooze` "Snooze", `#button_tap_dismiss` "Stop",
    `#auto_sizing_text_clock`.
  - After a press the page reads `#title "Snoozed"` and `#subtitle "10 min"`, or `#title "Alarm
    off"`.
  - **The notification listener hears the press first:** `Firing` is removed (reason 8) 29–65 ms
    before the accessibility service reports the tap. Clock gives up audio focus 25–50 ms after
    the removal.
  - Stopping or snoozing on the page looks the same to the notification listener as on the
    heads-up notification, so the listener alone covers both.
- **Clock's "Silence after" ends an alarm by itself, and to the listener that looks like a press**
  (Pixel, 2026-12-27). The setting is in Clock → Settings; it was "Never" on the Pixel. Set to 1
  minute:
  - `Firing` was removed at 13:03:00.16, exactly a minute after the ring, with reason 8 like any
    press. Clock gave up audio focus 0.04 s later.
  - 0.24 s later came a notification on `Missed Alarms v2`: title `13:02 alarm automatically
    silenced`, text `Your alarm went off and was automatically silenced after the duration you
    set.`, one button, "Change silence time", which opens an activity.
  - There was no "Snoozed alarm", and the next alarm became none.

  The app can tell a silenced ring from a person's Stop only by that notification arriving
  afterwards.
- **Timers ignore "Silence after"**: with it at 1 minute, timer `probe-e1` rang from 13:04:17 until
  the probe pressed Stop at 13:06:21.
  - Locked, Clock showed `timer.gastown.ui.GastownExpiredTimersActivity`: `#timer_label`,
    `#timer_text "−00:01"` counting up each second (`cd="Timer expired. 1 second since it
    expired."`), `#add_one_min_button "+1:00"` and `#reset_button "Stop"`.
  - The timer's `Firing` notification (flags `0x401ea`) was posted twice, 0.5 s apart.
  - After the app pressed Stop, **the sound stopped first**: Clock gave up audio focus 72 ms after
    the press but removed the notification only after 444 ms. For alarms the order is the other
    way round.
- **Snooze:** the `Firing` notification is replaced by "Snoozed alarm" (channel `Snoozed`, text
  `Sun 08:31 - <label>`, button "Dismiss alarm"), and the next alarm moves to the snooze time (10
  minutes later). Stop and snooze can therefore always be told apart.
  - **The snooze ends 10 minutes after the press, with the seconds dropped**: pressed at 12:49:10
    gave 12:59:00, and pressed at 12:52:05 gave 13:02:00. "Snoozed alarm" follows the removal of
    `Firing` by 0.25 s, and the next alarm moves 0.4 s after the press.
  - **Pressing "Dismiss alarm" on "Snoozed alarm" ends the snooze**: the notification went within
    0.2 s, the next alarm became none within 0.6 s, and the one-time alarm was gone (twice,
    2026-12-27).
- **Running timers share one notification**: channel `Timers v2`, `MetricStyle`, promoted ongoing
  (a Live Update), no title or text. Buttons: "Reset both timers" while two run; "Pause" and
  "Add 1 min" once one is left. `android.metrics` holds one bundle per timer with `label` and
  `zeroElapsedRealtime` (the elapsed-realtime moment it reaches zero, `countDown=true`). The Tab's
  dump showed the bundles' contents; the Pixel's showed them still packed, but a notification
  listener receives them unpacked.
- **Ringing timer:** channel `Firing`, **no title and no text**, buttons **Stop** and "Add 1 min".
  The Tab also showed an automatic group summary on channel `Firing` (id 0, flag
  `AUTOGROUP_SUMMARY`) while two timers rang: exclude group summaries when counting what rings.
- **Each Clock rings by its own clock, so ringing needs no network**, but the devices don't ring
  at exactly the same instant. Alarms ring when each device's clock reaches the minute, so they are
  as far apart as the clocks are: about 0.3 s on 2026-12-27, the Pixel ringing first. Timers ring
  as far apart as they were started (about 0.2 s over adb). Measured from each device's audio focus
  request in logcat; an earlier "within 30 ms" came from the watcher's timestamps, which can't show
  this (see Mistakes).
- **DISMISS_TIMER with no data** silenced the Tab's ringing timer within about 1 s
  (`am start -n com.google.android.deskclock/com.android.deskclock.HandleApiCalls -a
  android.intent.action.DISMISS_TIMER`).
- **Stop everywhere works (retest, timer `probe-t3`, 2026-12-27):** the user stopped only the
  Pixel. `probe/relay.sh` saw it over adb and sent the Tab DISMISS_TIMER. By the devices' own logs,
  the Tab went quiet under a second after the Pixel:
  - the Pixel gave up its alarm audio focus at 08:35:22.90 (Pixel clock);
  - the request reached the Tab at 08:35:23.13, and its audio stopped at 08:35:23.26 (Tab clock);
  - the Pixel's clock ran about 0.4 s ahead of the Tab's.

  Most of that delay was the relay checking over adb about every half second.
- **Stop everywhere works for an alarm on a locked tablet with its screen off** (alarm `probe-a1`,
  2026-12-27). The Tab woke and showed Clock's full-screen alarm page
  (`com.android.deskclock.alarms.gastown.ui.GastownAlarmActivity`) over the lock screen. The user
  stopped only the Pixel, and the relay sent the Tab DISMISS_ALARM with
  `--es android.intent.extra.alarm.SEARCH_MODE android.next`. In kaylee time:
  - the Pixel's alarm audio stopped at 08:44:08.19;
  - the request reached the Tab at 08:44:08.71;
  - the Tab's audio stopped at 08:44:09.02: 0.83 s after the Pixel, and 0.3 s after the request.

  The Tab closed the alarm page, turned its screen off again and stayed locked. Neither device was
  left with an alarm scheduled.
- **An alarm and a timer ringing at once** (alarm `probe-a2` and timer `probe-t4`, both at
  08:53:00, 2026-12-27; the Pixel locked with its screen off):
  - Each device shows two ringing notifications, both flagged `FOREGROUND_SERVICE`: the alarm's
    (id 2147483645, Snooze and Stop) and the timer's (id 2147483640, Stop and "Add 1 min").
  - On the Pixel both were on `Firing`. On the Tab the timer's was on **`Timers v2`**, without
    `HIGH_PRIORITY` or a full-screen intent.
  - Only one sound plays at a time. Stopping one item hands the sound to the other: audio focus is
    given up and taken again within about 50 ms.
  - The locked Pixel showed the full-screen alarm page, then the expired-timers page
    (`…timer.gastown.ui.GastownExpiredTimersActivity`) once the alarm was dismissed.
- **Stop silences everything: passed** (rerun, alarm `probe-a3` and timer `probe-t5`, both at
  09:00:00, 2026-12-27; the Pixel locked with its screen off; `probe/silence.sh` using the
  `FOREGROUND_SERVICE` rule). The user stopped only the Tab's timer. In Tab time (the Pixel's clock
  ran 0.37 s ahead, measured directly):
  - 09:00:19.47: the Tab's timer stopped, and the Tab's alarm took over the sound;
  - 09:00:20.25: the Tab was quiet after DISMISS_ALARM, 0.8 s after the stop;
  - 09:00:21.45: the Pixel was quiet, 2.0 s after the stop. Its DISMISS_ALARM (19.91) stopped its
    alarm, its timer took over the sound, and the DISMISS_TIMER a round later stopped that.

  The one-request-per-round spacing cost the Pixel's timer about 1.5 s. Pressing every ringing
  notification's Stop button (broadcasts) has no such limit, so the app can press them together.
  The ringing rule agreed with alarm audio in all 281 of this run's snapshots.
- **Google Clock drops back-to-back requests.** On the Pixel, DISMISS_TIMER sent 55 ms after
  DISMISS_ALARM was logged as started, but `am` warned "Activity not started, its current task has
  been brought to the front" and the timer kept ringing. The same request a second later worked.
  HandleApiCalls is single-instance: the second request reached it while it was still busy with the
  first.
- **DISMISS_ALARM with search mode `android.next`** stops every alarm that is ringing; with
  several ringing, it opens a picker. With nothing ringing, it skips the next scheduled alarm (if
  under 24 h away) instead. Source: [FetchMatchingAlarmsAction.kt]. Send it only while the target
  is seen ringing, and prefer pressing Stop on the notification, which can only stop that ring.

## Seeing and setting alarms and timers (probe app, 2026-12-27)

Seen with the probe app's notification listener, next-alarm watcher, Clock-only accessibility
service (`Access`) and Clock requests (`ClockCtl`), while the user set things by hand on the
Pixel and the app acted on both devices.

- **Clock 9.3 sets an alarm's label and repeat days inside its card.** Creating an alarm by hand
  asks only for a time; the user found no label or days there. Tapping the card opens its editor,
  read by the accessibility service on 2026-12-27:
  - day buttons S M T W T F S (`#day_button_0`–`6`, checkable);
  - "Alarm name" (`#alarm_label`), "Sound", "Vibrate", "Weather forecast", "Routines";
  - **"Pause alarm"** (`#pause_alarm_detail_1`), and "Schedule alarm" when the alarm is off. What
    pausing does is untested;
  - "Delete" (`#delete_button`) and "Save".
- **Without accessibility, an alarm set by hand is visible only once it is the next one due.**
  `ACTION_NEXT_ALARM_CLOCK_CHANGED` fired within 0.5 s of every switch, creation or change, but
  `getNextAlarmClock()` gives only the earliest alarm's time: no label, no days, no identity, and
  `getShowIntent().getCreatorPackage()` was sometimes null. Arming 07:15 while 06:45 was on fired
  the broadcast with the next alarm unchanged. Clock posts nothing for alarms over 2 h away.
- **With the Clock-only accessibility service, every hand change is seen as it happens.** A tap on
  an alarm's switch arrives as `cd="06:45 alarm"` with its new state. Each card's description
  holds the label (if any), the day and the state: `Alarm probe-arm3. Tomorrow 07:05 Alarm is
  currently enabled.` or `Alarm Not scheduled 06:45 Alarm is currently disabled.`. A repeating
  alarm names its repeat days: `Alarm probe-rep1. Monday 11:11 Alarm is currently enabled.` is an
  alarm set for Mondays only (this was first misread as its next day; see "Step 2's reading of
  Clock"). Clock's confirmation also shows: `Alarm set for 19 hours and 19 minutes from now.`
- **The app can read Clock's whole alarm list by scrolling it itself**: `ACTION_SCROLL_FORWARD` on
  `#alarm_recycler_view` (probe command `a11y-scroll`). It took 6 scrolls, about 1.5 s each, for
  the Pixel's 32 cards. It needs Clock on screen and the phone unlocked. The tree also holds the
  other tabs' contents (the timer keypad, the stopwatch), so filter by view id.
- **The app can do anything to an alarm on Clock's screen** (probe command `a11y-click`, Pixel
  unlocked, 2026-12-27). It can:
  - switch an alarm off with its `#onoff` switch, even a repeating one, which no request can do;
  - open its editor by clicking the card;
  - delete it with `#delete_button` (Clock says "Alarm deleted", with Undo);
  - cancel Clock's picker.

  The next alarm updated within 0.5 s each time.
- **Timers handled entirely inside Clock never reach the notification listener**: while Clock is
  on screen it posts no timer notification (as in AOSP DeskClock, which hides it while the app is
  open). The accessibility service saw them (`timer_label "10m Timer"`, Pause, `+1:00`, Delete).
  **Once Clock leaves the screen, the notification follows within 1.5 s.** A timer started by hand
  with no name is labelled by its length, `10m Timer`, in the notification's metrics too.
- **Several timers share one notification** with a single button: "Reset both timers" for two,
  "Reset all 3 timers" for three. Its metrics list each running timer's label and end.
  - Pausing one of several is possible only on Clock's screen: its own `#play_pause_button`
    (`cd="Pause probe-m2"`), which the app can click.
  - In the notification, a paused timer appears last as `label=Timer paused` with
    `pausedDuration`, without its own label. The app can identify it only by which label went
    missing.
  - "Reset all" removes the notification, but **reset timers stay in Clock's list** at their full
    length. Deleting them needs Clock's screen (`cd="Delete <label>"`).
  - **A timer made by SET_TIMER with `SKIP_UI` deletes itself once stopped after ringing**
    (step1-t on the Tab, 2026-12-27 15:10). Only a timer that has expired or gone missed is
    deleted; one reset while running or paused stays, as the probe's timers did. Source:
    `handleSetTimer` passes `skipUi` as `addTimer`'s `deleteAfterUse`, and `doResetOrDeleteTimer`
    deletes only `(timer.isExpired || timer.isMissed) && timer.deleteAfterUse`
    ([HandleApiCalls.kt], [TimerModel.kt]). A reused reset timer keeps its own flag.
- **The stopwatch's notification never looks like a ring**: channel `Stopwatch v2`, flags
  `0x40102` running and `0x40112` paused, never `FOREGROUND_SERVICE`. Its buttons are Pause and
  Lap (paused: Start and Reset). Its metric is labelled `Stopwatch`, with `countDown=false`.
- **A running timer's notification carries what syncing needs**: `android.metrics` is a `List` of
  `Bundle`s, e.g. `label=probe-t9 value={zeroElapsedRealtime=951325744 countDown=true}`, i.e. the
  label and the device-uptime moment it reaches zero. **Paused**, the label becomes "Timer paused"
  and the value holds `pausedDuration` (ms left) instead.
- **Clock's "Alarm sync" setting is for a Pixel Watch** ("Can't pair with a watch"), not other
  phones or tablets.
- **Starting Clock requests from the background needs an exemption** (Android's
  [background starts] rules). Notification access alone was not enough ("Background activity launch
  blocked!" in logcat, nothing happened). Either of these was: the app's accessibility service
  being on, or "Display over other apps" (`appops set alarmsync.probe SYSTEM_ALERT_WINDOW allow`).
  **The accessibility exemption survives the app being killed:** after `quit` (12:54:33), Android
  restarted the process and rebound the service by itself within 4 s. A SET_ALARM at 12:55:27 then
  went through, 25 s after the probe's launcher activity had closed, so not on Android's 10 s grace
  period for recently visible apps. It holds only while the service is bound; see the
  `uiautomator` mistake below.
- **Removing an alarm from another app works two ways** (Tab and Pixel, from the background):
  - pressing "Dismiss alarm" on its "Upcoming alarm" notification (only exists under 2 h before);
  - DISMISS_ALARM with search mode `android.label` and the label, for an alarm 19.5 h away.

  Either way, **a one-time alarm is deleted outright**, not left switched off in the list.
- **Label search matches exactly:** removing `probe-x` left `probe-xy` alone.
- **DISMISS_ALARM on a repeating alarm** (Pixel, 2026-12-27):
  - under 24 h before its ring, it skipped only that ring: the next alarm moved to the following
    occurrence, and the card still read enabled;
  - over 24 h away, it did nothing.
- **DISMISS_ALARM with no search mode** removed the only alarm that was on. With two on, it opened
  Clock's "Dismiss alarm" picker listing both, which waits for a person. Never send it without a
  search mode.
- **Timers from another app:** SET_TIMER starts one (its notification appears 0.2 s later).
  Pressing **Pause** on its notification pauses it (buttons become Resume and Reset); **Reset**
  removes it. **DISMISS_TIMER leaves a running timer alone**: it only stops ringing ones.

## Getting a stop from one device to the others (probe app, 2026-12-27)

Seen with the probe app (`probe/app/`, see Probe kit) on both devices, with screens off unless
said. Times are round trips (rtt) or one-way delays converted to one clock using offsets the app
measured itself.

- **Pressing Stop from a notification listener works, and is the way to silence.** Alarm and timer
  alike: the app calls `send()` on the ringing notification's Stop button, and Clock removes the
  notification 48–69 ms later and stops the sound. No "Display over other apps" needed; the
  buttons are broadcast PendingIntents.
  - The buttons carry no semantic action (`getSemanticAction()` = 0), so the app must find Stop by
    its title (which is translated) or its position: alarm [Snooze, Stop], timer [Stop, Add 1 min].
  - Ringing flags: alarm `0x1e8`, timer `0x401ea`. Both include `FOREGROUND_SERVICE` (0x40).
  - Clock removes the notification with reason 8 (`REASON_APP_CANCEL`) whether the user pressed
    Stop or the app did. The app must remember its own presses to tell them apart.
- **End to end, every route at once** (alarm `probe-a4`, 09:42; the user stopped only the Pixel):
  the Tab's sound stopped **0.14 s after the Pixel's** (audio focus in each device's log). The
  stop reached the Tab first by Wi-Fi Aware (about 0.10 s), then directly over the LAN and through
  kaylee (about 0.12 s each), and by Bluetooth 1.7 s later.
- **End to end, Bluetooth only** (timer `probe-t6`, 10:22; the user stopped only the Tab): the
  Pixel's sound stopped **0.21 s after the Tab's**; the stop reached it 0.11 s after the press.
  The app scans at full speed (`SCAN_MODE_LOW_LATENCY`) while anything rings there and returns to
  balanced when quiet; at balanced speed, delivery took 1.7 s in the previous test.

| Route | Works? | Measured |
|---|---|---|
| LAN, UDP and TCP between devices | yes, with `ACCESS_LOCAL_NETWORK` | rtt 6–20 ms when awake; first packets to an idle device up to 3 s |
| LAN broadcast and multicast | to the Tab always; to the Pixel only with a multicast lock | — |
| mDNS discovery (`NsdManager`) | the Tab finds the Pixel always; the Pixel finds the Tab only with a multicast lock | 0.5–1.4 s |
| TCP link to kaylee, pushed from kaylee | yes (Pixel via Tailscale, Tab via LAN) | rtt 6–35 ms; 56–109 ms in deep sleep |
| Wi-Fi Aware (no access point) | yes, both devices, with or without the router | discovery 1.2–4.2 s; rtt median 0.37–0.44 s, max 0.9 s in a 15-min run; earlier spot tests up to 4.8–6.9 s |
| Bluetooth LE advertisements | yes, no pairing | rtt 0.5–1.1 s at balanced scan; one-way 0.1 s at full speed |
| Bluetooth L2CAP channel, unpaired (`listenUsingInsecureL2capChannel`) | yes | connect 0.2 s; rtt 21–96 ms |

- **Wi-Fi Aware with no router works steadily** (2026-12-27, 11:55–12:00; the user disconnected
  both devices from the router with Wi-Fi left on). The probe's `aware-auto` run (pinging every
  2 s, logging to `files/auto.log`, read with `adb shell run-as alarmsync.probe cat files/auto.log`)
  got every ping answered: 146 round trips, median 0.42–0.44 s, 90% under 0.56 s, max 0.71 s.
  With the router connected, the same run gave median 0.37–0.43 s, max 0.92 s. The Aware session
  survived the router connection going away and coming back. Meanwhile the Pixel fell back to
  mobile data, and NordVPN connected, displacing Tailscale (see "only one VPN" below); the Tab had
  no network.
  - The Pixel logged a failed send on almost every tick: it held a second, stale handle for the
    Tab from an earlier discovery. The app must drop handles that fail.
  - Leaving the router turns wireless debugging off; turning it back on gives a new port (find it
    with `avahi-browse`). Pairing is kept.
- **Android 17 blocks the LAN without `ACCESS_LOCAL_NETWORK`.** Every LAN send failed with
  `EPERM`, in both directions and to kaylee's LAN address, for an app targeting API 37. It is a
  runtime permission (`dangerous`); granting it took effect at once, without restarting the app.
  The Pixel reached kaylee anyway without it, because that goes over Tailscale (`100.x`), which
  doesn't count as the local network. Source: [local network permission] (best guess at the page).
- **A phone with its screen off filters broadcast and multicast.** The Pixel ignored the Tab's
  broadcasts and multicast and never found it by mDNS, until the app held a [MulticastLock]; then
  it found the Tab in 41 ms. The Tab received everything without one.
- **Deep sleep (Doze) didn't cut the app off**, because it runs a foreground service (type
  `connectedDevice`). Forced with `adb shell dumpsys battery unplug; adb shell dumpsys deviceidle
  force-idle`, undone with `deviceidle unforce; battery reset`. Everything still arrived; the
  Pixel was slower (TCP connect 1.0 s, rtt up to 0.9 s, Bluetooth rtt 1.5 s). Caveat: wireless adb
  keeps the Wi-Fi link busy, so real sleep may be slower still. During a stop it matters less:
  every device that rings is awake. Source: [Doze].
- **A Bluetooth scan the system runs for the app revives a dead app** (2026-12-27).
  - Setup: the Pixel started `startScan` with a PendingIntent (`SCAN_MODE_LOW_POWER`, probe command
    `ble-pi`), then the probe's process was killed (`quit`: stopSelf, then killProcess; no
    notification or accessibility access, so nothing else restarted it).
  - When the Tab advertised, Android started the process for the receiver ("Start proc … for
    broadcast …BleRx") and delivered 4 results.
  - It took about 6 s from the Tab's first advertisement (12:32:14.40 Tab clock; the process
    started at 12:32:20.77 Pixel clock, the Pixel about 0.45 s ahead), at low-power scanning.
- **Both devices support everything on the Bluetooth wish list**: extended advertising (1,650-byte
  payloads), periodic advertising, 2M and coded (long-range) PHY, and filtering in the Bluetooth
  chip. Seen with `BluetoothAdapter` `isLe…Supported()`.
- **The Pixel's clock runs about 0.45 s fast** (0.43–0.48 s ahead of kaylee, which is within 1.3 ms
  of NTP per `timedatectl timesync-status`). The Tab was 0.04–0.09 s ahead. Both sync from
  `time.android.com`, but the Pixel corrects its clock only when it is more than **2 s** off; the
  Tab corrects at 100 ms (`mSystemClockUpdateThresholdMillis` in `adb shell dumpsys
  time_detector`). Design for device clocks up to about 2 s apart.
- **A work VPN on the Tab doesn't affect the app.** With it connected (`tun0`, 100.96.x), LAN
  addresses, kaylee's included, stay on Wi-Fi, and only internet traffic goes through the tunnel.
  Everything above worked the same. But when the tunnel came up, Android cut the app's open
  connection to kaylee ("Software caused connection abort"), and it reconnected 3 s later. The app
  must reconnect after any network change. On the Pixel, the work VPN covers only the work
  profile (user 10) and doesn't touch a personal app. Check with `adb shell ip route get <ip> uid
  <app uid>`.
- **Google Calendar sync is far too slow for stopping, and unreliable for arming** (2026-12-27,
  the shared account's main calendar; events dated 1 January 2000, deleted afterwards). Each device
  wrote an event and asked for an expedited sync (`ContentResolver.requestSync` with `MANUAL` and
  `EXPEDITED`); the other device watched the calendar provider:
  - Pixel → Tab: the Pixel took 202 s to upload it, and the Tab saw it 316 s after it was written,
    and only when its own sync ran (for its own event): no push arrived in the 2 minutes after the
    upload.
  - Tab → Pixel: the Tab uploaded in 6 s; the Pixel saw it after 494 s (8 min).
  It needs no keys or server, and works anywhere with internet, but only as a minutes-late
  fallback. Deleting through the provider marks events `deleted=1, dirty=1` until the next sync
  removes them.
- **Six runtime permissions take two prompts** (Pixel, 2026-12-27). The probe asked for all at once
  (`am start -n alarmsync.probe/.Main --ez ask true`, after `pm revoke` and `pm
  clear-permission-flags … user-set user-fixed`), and the screen was recorded with `uiautomator
  dump` (`permloop.sh`):
  1. "Allow Alarm Sync probe to find, connect to, and determine the relative position of nearby
     devices?" This one prompt granted `NEARBY_WIFI_DEVICES`, `ACCESS_LOCAL_NETWORK` and all three
     Bluetooth permissions.
  2. "Allow Alarm Sync probe to send you notifications?"

  `pm list permissions -g` can't show this grouping: it puts them all under `UNDEFINED`.
- **On the Pixel, kaylee is reached only through Tailscale while Tailscale is its VPN**, even its
  LAN address 192.168.0.10 (routed via `tun2`). The Tab has no Tailscale and reaches kaylee over
  the LAN.
- **Android runs only one VPN per profile, so another VPN silently takes Tailscale's place**
  (2026-12-27). NordVPN connected on the Pixel by itself (the user confirmed) at 11:50:57, as the
  Pixel left the router for the Wi-Fi Aware test. No always-on VPN was set. At 12:34 it was still connected and Tailscale was down, so the Pixel had
  no route to kaylee from away. Check with `adb shell dumpsys connectivity | grep 'VPN CONNECTED'`.
  - NordVPN leaves 192.168.0.0/16 out of its tunnel, so kaylee's LAN address was then reached over
    Wi-Fi directly: connected in 10 ms, rtt 3–16 ms, from 192.168.0.160.
  - **A VPN that isn't bypassable stops an app from going around it.** Binding a socket to the
    Wi-Fi network (`Network.bindSocket`, probe command `tcp-wifi`) failed with `EPERM` under
    NordVPN, whose `VpnTransportInfo` says `bypassable=false`. The work VPN (work profile only)
    says the same, and so does **Tailscale**: with it back on (12:36), binding to Wi-Fi failed the
    same way.
  - **Tailscale on the Pixel carries only kaylee's LAN address (192.168.0.10/32) and the tailnet**
    (`dumpsys connectivity`, the Tailscale network's routes). The Tab (192.168.0.13), broadcast and
    multicast still go over `wlan0`. So hearing the Tab, a broadcast or mDNS proves the Pixel is on
    the home Wi-Fi; reaching 192.168.0.10 doesn't, since that works from anywhere.

## Mistakes, and what to do instead

- **Matching the label in the ringing notification** (2026-12-27): the relay looked for the
  timer's label in the title and text, found nothing because ringing timers have neither, never
  acted, and the Tab rang on for 40 s. Do instead: count `Firing` notifications of
  `com.google.android.deskclock` (group summaries excluded) and act when the count falls to zero.
- **Recognising ringing by channel** (2026-12-27, alarm and timer at once): `silence.sh` counted
  `Firing` notifications only. On the Tab the ringing timer was on `Timers v2`, so the user's first
  stop (the timer, at 08:53:13) went unseen. The Pixel kept ringing until the user stopped the
  alarm at 08:53:22, about 11 s too long. Do instead: the `FOREGROUND_SERVICE` flag. Before
  trusting any ringing rule, run it against every recorded snapshot (`probe/ringcheck.py`).
- **Sending two requests to one device at once:** the second was dropped, and only the script's
  retry a second later silenced the Pixel's timer. Do instead: one request per device per round,
  rounds a second apart, until it is quiet (`probe/silence.sh`).
- **Snapshots that never stop changing:** `dumpsys alarm` prints the next alarm with a live
  countdown (`= +3m39s`), so every snapshot differed. Do instead: normalise volatile fields before
  comparing (`probe/changes.py`, `probe/summary.py`).
- **Privacy:** `dumpsys notification --noredact` prints every app's notifications in full. Filter
  to the Clock package before anything is printed or saved (`probe/clocknotes.awk`).
- **Reading a timeline across devices by kaylee's clock:** the relay's own timestamps put the
  Tab's stop before the request that caused it. kaylee's clock and the devices' clocks disagree
  (on 2026-12-27 the Pixel ran +0.44 s ahead of kaylee and the Tab +0.06 s), and the watcher stamps
  each snapshot when it is written, after a second or more of sampling. Do instead: take the
  sequence from each device's own log (`adb logcat -d -v time -t '<MM-DD HH:MM:SS.mmm>'`, filtered
  to `deskclock`; audio focus requests and abandons mark sound starting and stopping). Measure the
  clock offsets first. Compare the devices with each other directly, not by way of kaylee:
  `adb -s <pixel> shell 'date +%s.%N'`, then the Tab, then the Pixel again, and average the two
  Pixel readings. The same mistake gave the claim that timers "rang within 30 ms" on both devices,
  when the devices' logs show about 0.2 s.
- **Leaving a test relay running** would also stop the user's real timers. Stop the relay and the
  watcher as soon as a test is over.
- **Asking `sdkmanager` for `platforms;android-37`**: no such package (Android now has minor
  versions; the platform is `platforms;android-37.0`), and the Docker build carried on without a
  platform. Do instead: list with `sdkmanager --list | grep platforms/`, and check that
  `$ANDROID_HOME/platforms` exists after installing.
- **Reading the Pixel's log afterwards:** its main log buffer holds only about 40 s, so part of a
  test's output was gone. Do instead: stream the app's log to a file before each test
  (`adb logcat -v time -T 1 -s ASP:* >> asp-pixel.log`).
- **Assuming `quit` or `am force-stop` stops the probe app:** Android restarted it each time
  (`START_STICKY`, then the system rebinding the notification listener). Do instead: withdraw
  notification access first (`adb shell cmd notification disallow_listener
  alarmsync.probe/alarmsync.probe.Listener`), then `am force-stop alarmsync.probe`.
- **Running `uiautomator dump` while testing the app** (2026-12-27): each dump registers Android's
  test automation, which sets every other accessibility service aside until it's done. A loop
  dumping every 1.5 s made the probe's service reconnect every 3.9 s (12:44:49–12:49:50). Two
  SET_ALARM requests landed in the gaps and were blocked as background starts (12:46:25,
  12:47:12), and the probe saw none of Clock's screens during the 12:49 ring. Do instead: read the
  screen through the app's own accessibility service (`a11y-dump`). Use `uiautomator` only for
  screens outside Clock, such as permission prompts, and never during a test of the app's
  background requests or screen reading.
- **Trusting a simulation that skipped the network code** (2026-12-27): the scenario tests drive
  the core's rules on a simulated network, not the runtime. A wait computed from `i64::MIN`
  wrapped around in release builds, so the runtime never read its own addresses (no links to
  kaylee) and could sleep 60 s past a retry. Do instead: the runtime has its own tests on real
  sockets on this machine (`runtime::live`), run with `cargo test --release` too.
- **Believing the devices were left clean after the probe tests** (2026-12-27): the Tab still
  had three reset timers, `probe-t7` to `probe-t9`, found and deleted after the step 1 test. Do
  instead: after any test that makes timers, look at Clock's Timers tab on each device.
- **Opening Clock's timers with `am start -a android.intent.action.SHOW_TIMERS`** on the Tab
  brings up Samsung's app chooser, since Samsung Clock answers it too. Don't pick "Always": add
  `-p com.google.android.deskclock`.
- **`uiautomator dump` on Clock** fails with "could not get idle state", every try: on the
  Timers tab (the Tab, 2026-12-27) and on the alarm list (21:00 the same day). Then
  `cat /sdcard/ui.xml` prints the previous dump, which looks like a real answer. Do instead: read
  the screen with the probe app's accessibility service (`a11y-dump`, `a11y-click`), or delete the
  old file first and read a screenshot (`adb exec-out screencap -p`), tapping by its coordinates.
- **`adb shell date '+%H:%M:%S %Z'`** fails ("Max 1 argument"): the device shell splits the
  quoted format. Quote the whole command: `adb shell "date +%H:%M:%S%z"`.
- **Taking "together since" from the last tick** (found 2026-12-27, before it bit): a device asleep
  for an hour runs no tick, so a device that left and came back in that hour looked together the
  whole time. Do instead: work out who has parted (time alone only parts devices) before handling
  each message, as well as in each tick. The scenario test
  `a_device_asleep_while_another_was_away_knows_they_parted` failed with 1229 s of false
  "together" before the fix. (The minimal-wake rebuild dropped "together since": each message now
  proves or doesn't by how it arrives.)
- **`alarm-sync status` woke the phones** (2026-12-27, first run of the quiet design): the command's
  runtime reads its own addresses as it starts, which counts as a network change, and a network
  change started a check, which kaylee's peer passed on to the group. Do instead: a client asks for
  a check only by `ping`. Caught by kaylee's log ("checking who is here" at the moment `status`
  connected). (Since 2026-12-28 the command joins nothing: it asks kaylee's peer over a socket,
  so looking sends nothing at all.)
- **Reporting at once on each answer** (2026-12-27): kaylee sent its peer reports twice per check,
  once per phone answering, and the first set was already stale (the Tab "33 s ago", 144 ms before
  the Tab answered). Do instead: wait `GATHER_MS` (0.5 s) after contact comes back, so one report
  covers every answer. (The minimal-wake rebuild has no reports after a check: answers say
  themselves whether the ask arrived directly, and kaylee's list goes only to a device that joins
  or links.)
- **A body field named like an envelope field** (2026-12-27): kaylee's list entries carried each
  device's addresses as `a`, the same key as the message's own addresses. With serde's
  `#[serde(flatten)]`, the decoder read that key into the envelope, so the Tab took its own address
  for kaylee's and tried to link to itself. The round-trip test passed, since it tried only a
  stop. Do instead: no body field shares a name with an envelope field (the entries' addresses
  are `pa`), and a test round-trips every kind with different values in every field
  (`msg::tests::every_kind_round_trips_first_hand_and_passed_on`).
- **A simulation that batched what the runtime doesn't** (2026-12-27): the scenario tests
  delivered kaylee's link hello and its list together, with no tick between, but the runtime
  ticks after every event. A client noted the hello before it knew kaylee was the link host, so
  kaylee's entry looked never heard, and the tick in between dropped it as 30 days stale. Only
  the test on real sockets caught it. Do instead: the simulation ticks after each delivery, as the
  runtime does.
- **Measuring a message's size with `encode`** (2026-12-27): fitting three rings' labels tried
  each length with `msg::encode`, whose debug-build check panics on an oversized message before
  the labels can be cut. Do instead: measure with `msg::encoded_len`, and encode once it fits.

## Building the app (2026-12-27)

- **The NDK r30 ships `clang-21` executable by its owner only** (`-rwxr--r--`, root). A build
  that runs as the host user (`docker run -u`) can't link: "Failed to spawn … clang as linker:
  Permission denied". `app/Dockerfile` runs `chmod -R a+rX` on the SDK in the same step that
  installs it (a later step would copy every changed file into a new layer).
- **UniFFI's bindings are generated from the library's symbols**, so a stripped library gives "No
  UniFFI metadata found". The Android library is built with the unstripped profile `android`;
  the APK build strips it (`ndkVersion` set), from 5.6 MB to 0.9 MB.
- **Compose 1.13 (BOM 2026.12.00) needs compile SDK 37.1 or later**; the AGP 9 form is
  `compileSdk { version = release(37) { minorApiLevel = 2 } }`, with `platforms;android-37.2`
  installed. Target SDK stays 37.
- **Checking that Google Clock is installed needs a `<queries>` entry** (2026-12-27, the Pixel
  said "Google Clock isn't installed"). Since Android 11, `getPackageInfo` fails for any package
  the app doesn't name in its manifest's `<queries>`, as if it were missing ([package
  visibility]). Notification access is unaffected: the listener sees Clock's notifications without
  it.
- **AGP 9 names the APK after the project**: `build/outputs/apk/debug/alarm-sync-debug.apk`.
- **`app/build.sh` runs Gradle with `-q`, which hides the Kotlin compiler's warnings** (2026-12-27:
  a deprecated call showed only this way). `app/build.sh -w compileDebugKotlin` shows them; the
  tasks given are added to `assembleDebug`.
- **AGP 9.3.1 brings Kotlin 2.2.10**; a newer Kotlin goes on the build script's classpath
  (`kotlin-gradle-plugin` 2.4.21), with the Compose compiler plugin of the same version.

## Building step 2 (2026-12-27)

Found while building alarms in sync, in the core's scenarios and from sources; none of it is
tested on the devices yet.

- **A device's unicasts can't show it apart.** In the scenarios, a phone coming home was proved
  here by its broadcast hello, then shown apart again on every device by its next message, an
  `applied` sent by unicast. On the Pixel, a unicast to kaylee goes through Tailscale and arrives
  from its Tailscale address, and presence follows the latest message. (Until 2026-12-28 this
  read "every unicast to a home address … arrives from kaylee", and the simulator sent the Pixel's
  unicasts to the Tab that way too. No test ever showed it, and the Pixel's routes say otherwise:
  see the correction under "Updates through kaylee alone".) Now only a message for the whole group, or an answer to an ask, can
  show a device apart; any other message only proves it here, when it arrives directly
  (`Peer::note_seq` in `core/src/node.rs`). An answer says how the ask arrived (`h`: directly,
  another way, or absent when the hello answers nothing).
- **An inexact Android alarm may come long after its time.** AOSP's `AlarmManagerService` lets an
  inexact alarm (`set`, `setAndAllowWhileIdle`) go off as late as three quarters of the time
  until it was due (`INEXACT_WINDOW_FRACTION` 0.75, in `maxTriggerTime`; source,
  [AlarmManagerService], not tested). So a wake set five days ahead for a copy could come after
  the ring. The app wakes itself with `setExactAndAllowWhileIdle`, under `USE_EXACT_ALARM`,
  which both devices grant at install (above, "What Android allows another app").
- **`AccessibilityNodeInfo.isChecked` is deprecated in Android 16** (API 36) for `getChecked()`,
  which gives `CHECKED_STATE_TRUE`, `_FALSE` or `_PARTIAL` ([AccessibilityNodeInfo]). The app uses
  `getChecked()` from API 36 and `isChecked` before.
- **An old repeating alarm was forgotten after one skip** (found in a unit test, 2026-12-27, after
  the days came from the cards). When an edit made elsewhere replaced an own alarm, the old one
  went on a list to switch off; with Clock closed, a repeating one can only skip its next ring,
  and that skip took it off the list, so it would have rung again a week on. The list now keeps
  the ring each old alarm last skipped, and drops it only once it is switched off (`Book::stale`
  in `core/src/items.rs`). The same test showed the old alarm's card, still on, being taken for a
  new alarm; cards an old alarm may be showing are now ignored.
- **Two alarms with the same time and label can't be told apart** by the app once both are in
  Clock (worked through 2026-12-27, from the findings above). DISMISS_ALARM matches by label or by
  time, so it can't skip just one of them; two cards that are off both say "Not scheduled", so
  switching one off can't be told from switching the other. That ruled out setting a second
  alarm when only an alarm's days change elsewhere. The app keeps the one alarm and changes its
  days in its editor, on Clock's screen. Meanwhile it skips the rings that alarm shouldn't make,
  and makes copies of the rings it doesn't. The same holds, unsolved, for a label given elsewhere
  to an unlabelled alarm: the old one is set aside, at the same time.
- **Days ticked in a copy's editor were lost** (found while planning the above, 2026-12-27). The
  copy's edit was taken only as a change of time, so the item never learned the days. And the
  copy, now repeating, couldn't have been removed by a request, which only skips a repeating
  alarm's next ring. Now a copy's edit changes the item's time, label and days. A copy with
  ticked days is made one-time again on Clock's screen, which is open at that moment.
- **An item may skip a ring and be paused, but a one-time alarm has neither a pause nor days**,
  which keeps an item message within Wi-Fi Aware's 255 bytes. The longest is a repeating alarm
  with a 32-byte label, a skip and a pause (`worst_cases_fit_wifi_aware` in `core/src/msg.rs`).
- **A label can hold times and full stops**, as one of the owner's alarms does (a label starting
  with two times, in `probe/data/app-logs/asp-pixel-afternoon.log`). Reading a card's description
  takes the label as everything before the last ". " that comes before the day, so the app's
  pattern is anchored on the day and time at the end (`ClockText.kt`, with tests).

## Building steps 3, 4 and 5 (2026-12-27 to 28, overnight)

Found while building timers in sync, the `alarm-sync` command and snoozing everywhere, in the
core's scenarios and from earlier findings; none of it is tested on the devices yet.

- **A timer copy was stopped as stray at its own ring** (a scenario, 2026-12-27). A copy counted
  as wanted only while its timer was still to ring, so the moment it reached zero it looked like
  a timer nobody wanted, and the app pressed Stop. A ringing copy now counts as held while its
  owner is together with this device (`must_silence` in `core/src/timers.rs`).
- **"Reset all" can't be undone for a paused timer.** With several timers in Clock, the
  notification has only "Reset all", which resets paused timers too, and no request makes a
  paused timer. So the app presses it only when every timer in Clock is a copy, whose times it
  knows. With one of the person's own among them, a wrong copy is left to ring and stopped then,
  beside a right one (`core/src/timers.rs`, its module doc).
- **Clock's timers notification can't be read as Clock leaves.** It is missing while Clock is on
  screen and comes back about 1.5 s after (above, "What Google Clock 9.3 does"). Read in that
  gap, every timer would look reset, and reset everywhere. The app waits 2.5 s after Clock leaves,
  and longer, up to 10 s, if Clock's screen showed timers that run, are paused or ring
  (`ClockWatcher.reportTimers`).
- **Tomorrow's copy of a snoozed alarm went out before Clock said it was snoozed** (a scenario,
  2026-12-27). A ring ended by hand is followed 0.25 s later by "Snoozed alarm", when it was a
  snooze. But the ledger saw the ring done at once, and sent SET_ALARM for the next copy, whose
  label and time match the snoozed alarm, ending the snooze. Now, for 5 s after a ring ends by
  hand, no request goes out that matches it by label or time (`Node::may_end_a_snooze` in
  `core/src/node.rs`). Commenting out the snooze guard in `Book::ops` made that scenario fail,
  so both are needed.
- **A one-time alarm's ring is done with before its snooze is named.** The book marks a one-time
  alarm off as its ring ends, and "Snoozed alarm" comes 0.25 s later. So the snooze couldn't
  find the alarm it snoozed, and switching that alarm off elsewhere left the snooze to ring. Each
  ring that ends is now kept for 5 s with the item it rang for (`Rung` in `core/src/items.rs`).
  A snooze names that item (`of`), and disarming the item ends the snooze, as Clock does on one
  device.
- **A snooze item fits in one message only because a snooze is one-time.** With a repeating
  alarm's skip and pause as well as the snooze's fields, a 32-byte label went over Wi-Fi Aware's
  255 bytes. A snooze has a ring, and nothing to skip or pause, so it has its own worst case in
  `worst_cases_fit_wifi_aware` (`core/src/msg.rs`).
- **Clippy rejects `to_…` names on methods that take `&mut self`** (`wrong_self_convention`):
  `to_clients` and `to_peer` became `pass_to_clients` and `send_to_peer`.
- **kaylee's `/etc/localtime` is a full TZif2 file** (Europe/London: 242 changes to 2037, then the
  rule `GMT0BST,M3.5.0/1,M10.5.0`). The core reads it itself (`core/src/tzif.rs`): the table
  first, then the rule past its last change. Its tests check London's 2027 changes from the rule
  alone, Sydney, Tokyo and `<-03>3`.

## After installing steps 3 to 5 (2026-12-28, 00:10–00:45)

- **Clock keeps a deleted alarm's card in its view tree for as long as its process lives,
  unshown** (Pixel, Clock 9.3, seen 2026-12-28). The probe deleted `probe-d1` (every day, 23:21,
  paused for Dec 27–28) through its editor at 21:48:50, and Clock said "Alarm deleted". At
  00:01:54 the same Clock process (pid 24729, running since at least 08:35 on Dec 27) was
  brought back, and the app read a card "Alarm probe-d1. every day 23:21 Alarm is currently
  enabled.", made it an item, and the Tab made a copy. The owner saw no such alarm; they swiped
  Clock away at 00:02:16, and the new Clock process showed none. Why the old process kept the
  card is unknown: its log had rolled by the time this was looked into. The new process later
  logged RecyclerView errors ("isRecyclable decremented below 0: unmatched pair of
  setIsRecyable() calls", one per card), so Clock's list does lose track of its cards, but those
  errors say nothing about the old process. The app now walks only nodes
  visible to the user (`isVisibleToUser`, which is false for alpha 0 or no visible area), and
  logs how many cards it left out. Not yet seen: whether the left-behind card is unshown in
  that sense; the next one will show in the log ("Clock's screen holds N alarm or timer cards
  that it doesn't show"). Evidence: `probe/data/clock-screens/stale-card-pixel.txt`.
- **A card the app reads is the only view of Clock's list.** Clock's alarms can't be read
  from outside it: `content query` finds no provider (`com.google.android.deskclock` or
  `com.android.deskclock`), and `dumpsys alarm` lists only the next alarm's changes (here,
  06:00 for "Upcoming alarm" and 08:00 for the 08:00 alarm), so it can't show that an alarm
  is absent.
- **Force-stopping the app doesn't keep it stopped, and it turns off its Clock access.**
  `am force-stop alarmsync.app` killed it, and Android at once rebound its notification
  listener, which started the process, and the node with it. It also took the accessibility
  service off `enabled_accessibility_services` (left `null`), so Clock access had to be
  turned on again. To change the app's saved state, write the file and kill the process in
  one step as the app (`run-as alarmsync.app sh -c 'mv …; kill -9 $(pidof alarmsync.app)'`):
  Android restarts it on the new state, and Clock access stays on.
- **A client never learned what devices had confirmed before it linked.** kaylee passed on
  each `applied` only as it arrived, so `alarm-sync status`, a new client each run, showed
  every copy as unconfirmed (`?`). kaylee now keeps each device's latest `applied` and passes
  it to a client as it links (`Node::replay_applied`). A device also tells kaylee what it
  holds whenever its link to kaylee opens (`Node::report_held`), since kaylee keeps these
  only in memory. Both have scenarios. (The first went with the client role on 2026-12-28:
  `status` now reads kaylee's own snapshot.)
- **A change that reaches kaylee only as pushed state goes no further:** pushed state is
  `local`. The Pixel's repaired state reached kaylee that way, and the Tab learned of it only
  when a PING made it say hello and kaylee sent it the state.

## 2026-12-28 morning: the first real ring of a synced alarm, and "Can't reach kaylee"

- **A synced alarm worked end to end without a test being set up.** The owner armed an
  unlabelled 08:00 alarm (`hu0`) on the Pixel at 00:02:33. The Tab's app set its copy ("Alarm
  ·hu0") 0.1 s later by the devices' own clocks, the Pixel's then about 1.5 s ahead (00:02:32 on
  the Tab's clock). At 08:00 both rang, each by its own clock, and the owner stopped the Pixel by
  hand (`stop sent to the group`, 08:00:11.39 by the Pixel's clock, about 08:00:09.9 by the
  Tab's). The Tab got the stop and pressed Stop on its copy (08:00:10.19 and .20 by its clock),
  and its ring ended at 08:00:10.25. The Tab's lag can't be told closer than the 1.5 s offset,
  which was measured 22 minutes later; it was well under a second. Neither app had logged a
  warning since it started. Evidence: `probe/data/app-logs/step2-first-morning-alarm.log`.
- **The Pixel's clock ran 1.65 s ahead of kaylee's, and the Tab's 0.18 s** (three reads over adb
  at 08:22, round trips 0.04–0.11 s), so the two were 1.5 s apart; the day before the Pixel was
  about 0.45 s ahead. The Pixel corrects its clock only past 2 s, so the stop rule's 2 s
  allowance (`SKEW_MS`) has less margin than it seemed, but only for a different ring that starts
  within a second or two of a stop. Copies of one alarm aren't touched by the offset: each
  device rings its copy by its own clock, and a stop always comes after that.
- **"Can't reach kaylee" works on both devices** (no ring, nothing armed). kaylee's peer was
  stopped for about 75 s, twice, with both devices at home. A minute in, each status notification
  read "Can't reach kaylee since 8:25 AM" (the Tab, set to a 12-hour clock) or "… since 08:25"
  (the Pixel), and neither blamed Tailscale: both share kaylee's LAN. The first build still
  listed kaylee in "In sync with …" above that line; the next leaves it out. After each restart
  the devices linked again within 33 s and 50 s, their retries backing off (1, 2, 4 … 60 s:
  `no link to 7kay9x … trying again in N s`), and the line went. Evidence:
  `probe/data/app-logs/unreached-kaylee.log`.

## Self-update from peers, Play Protect and a banking app (2026-12-28, 09:00–10:05)

Nothing rang. Evidence: `probe/data/app-logs/self-update-first-tests.log`.

- **Builds spread as designed.** kaylee fetched each build installed on the Pixel over adb about
  1.5 s after hearing of it, byte for byte the same (`cmp`). A build put on kaylee with
  `app/publish.sh` was announced within 4 s; the Pixel fetched its 33 MB in 1.3 s, the Tab in
  3.9 s.
- **One unattended self-update worked**: the Pixel, build 29974147, at 09:08. From commit to the
  new process took 17 s; the Clock-only accessibility service stayed on, and the installer's
  success report reached the new process.
- **A no-tap update needs "Install unknown apps"** (app op `REQUEST_INSTALL_PACKAGES` allowed)
  as well as `UPDATE_PACKAGES_WITHOUT_USER_ACTION`. Without it the Tab got
  `STATUS_PENDING_USER_ACTION`, and the app posted its "Update Alarm Sync" notification. Both
  devices were then allowed over adb.
- **Android allows one no-tap self-update per 30 s** for an installer and package
  (`SilentUpdatePolicy`, `SILENT_UPDATE_THROTTLE_TIME_MS`, counted in uptime): a second commit
  within 30 s asks for a tap. A core bug started a second install on the Tab (an older build's
  failure report cleared the newer install); fixed, and the app now waits a minute after it
  starts before it installs.
- **Play Protect warned about later builds on both devices.** 29974147 passed. 29974149,
  29974159 and 29974186 got an on-device APK analysis verdict of 13 and an overall verdict of 3,
  a warning the owner must answer. Why the verdict changed is not known: all are debug-signed and
  differ little.
  - The Pixel, with nobody answering, logged "User selected REJECT" after about 15 s (its timeout
    for the second result), and the install failed with `INSTALL_FAILED_VERIFICATION_FAILURE`
    "Install not allowed".
  - The Tab kept its prompt waiting. Samsung's own verifier
    (`com.samsung.android.sm.devicesecurity`) is asked too.
- **My mistake: re-asking lost the owner's answer.** The app started the install again 10
  minutes after committing it (`INSTALL_TIMEOUT_MS`), abandoning the session whose Play Protect
  prompt was on the Tab's screen. The owner's "Install anyway" at 09:33:27 ("User selected ALLOW")
  landed on that abandoned session, and nothing installed. From build 29974186 a committed session
  of the same build is left to finish. The tap didn't stop the warning on the next build
  (29974186, 09:46), but it never completed an install, so whether one that does earns trust is
  not known.
- **The owner's banking app refused to start on the Pixel**, saying it had detected Alarm Sync
  as a download from an unofficial app store (the owner's report, about 09:50). The owner
  uninstalled Alarm Sync from the Pixel; the probe app (sideloaded, holding no access) was still
  installed. The bank doesn't publish its rule for the owner's country. Its pages for other
  countries suspend access for apps from outside the official stores that hold accessibility or
  "full control of your device" permissions, or block such permissions whatever an app's
  source (the pages are linked in the owner's private notes, which name the bank).
- **Google Play's rules, for a way out** (read 2026-12-28):
  - An internal test reaches up to 100 testers within minutes, "might not be subject to standard
    Play policy or security reviews", and needs no closed test first, even from a new personal
    account: https://support.google.com/googleplay/android-developer/answer/9845334 and
    https://support.google.com/googleplay/android-developer/answer/14151465
  - An app from Google Play "may not modify, replace, or update itself using any method other
    than Google Play's update mechanism":
    https://support.google.com/googleplay/android-developer/answer/9888379
  - An app that isn't an accessibility tool may use the accessibility API with a Play Console
    declaration and an in-app disclosure the user accepts; rule-based automation is allowed:
    https://support.google.com/googleplay/android-developer/answer/10964491
  - A developer account costs US$25 once and needs identity verification:
    https://support.google.com/googleplay/android-developer/answer/6112435
- **My mistake: the app was in the Pixel's work profile.** `adb install -r` without `--user 0`
  installs into every profile, so the installs from 2026-12-27 14:42 on also put Alarm Sync into
  the work profile (user 10), where it was never launched and held nothing. Found and removed with
  `pm uninstall --user 10 alarmsync.app` at 10:00. The README now says `--user 0`.

## The banking app's trigger, Clock access on demand, and removals (2026-12-28, 10:16–11:45)

Evidence: `probe/data/banking-app-trigger-test.md` (steps 1–9) and
`probe/data/app-logs/group-key-install.log`.

- **The accessibility service alone makes the banking app refuse to start.** A sideloaded Alarm Sync
  with nothing granted, with "Install unknown apps", or with notification access leaves the banking
  app alone. The banking app ignored that the service watches Clock only (`packageNames`).
- **The banking app also checks while it is open.** A service coming on with the banking app in
  front switched it to its `RaspActivity` within 2 s, and it stayed there after the service went off
  again.
- **"Display over other apps" starts Clock's request activities from the background without the
  service, and the banking app doesn't mind it** (step 8). The app now sends its Clock requests that
  way and turns its service on (`WRITE_SECURE_SETTINGS`, granted over adb) only while Clock is in
  front, as usage events tell it: on 0.45 s before Clock's cards were read, off as the launcher came
  back. With the service off, the banking app opened (step 6).
- **DISMISS_ALARM brings Clock's main screen to the front, on both devices, even from the
  background.** SET_ALARM with `SKIP_UI` shows nothing. With Clock in front the service comes on,
  and the banking app, open behind Clock, showed its `RaspActivity` when the owner went back to it;
  started again, it opened (step 9). So a copy is now taken out of Clock:
  - by "Dismiss alarm" on its "Upcoming alarm" notification, which shows nothing and exists only
    from 2 h before the ring;
  - by DISMISS_ALARM, only while Clock is open anyway;
  - as a last resort, by DISMISS_ALARM 15 minutes before the copy would ring. The owner accepted
    this case's risk to the banking app (2026-12-28: "as long as I know the cause/effect").
  Until then an unwanted copy waits in Clock, armed, and the app takes it out in time.
- **A Play Protect check that times out installs anyway, even an older build.** On the Tab, an
  install that build 29974186 committed at 09:56 waited on Play Protect; when the check timed out
  at 10:56:49 ("Install-time verification timed out"), Android installed 29974186 over 29974251,
  which adb had installed since. Android doesn't check for a newer build at that point. From build
  29974259 the app drops, each time it starts, every install session that Android still holds
  ("dropping an install of build … that Android still holds", the Tab at 11:00:20). That also took
  away the Play Protect prompt that had come up at 10:57:53.
- **A reinstalled app is a new device to the group.** The Pixel's reinstall at 10:54 made a new
  node (`jd4udr`); the old one (`5pix9x`) stayed listed as "together" everywhere, as nothing
  parts a device that never says goodbye. The new node found the owner's 16:15 alarm in Clock
  and, holding no item for it, made a second group item. The extra item was removed by hand.
  What came of it, from build 29974297: a person can forget a device for the whole group (swipe
  left in the app, `alarm-sync forget` on kaylee). The device that holds one of the forgotten
  device's alarms as its own in Clock takes the alarm over, so the other devices' copies stay.
- **Changing how the group key is made needs every device changed at once, and even then a
  device can drop kaylee.** The key became case-blind (FNV of the lower-cased name). kaylee's new
  peer came up 70 s before the Tab's new build. Both phones' old builds read its hello on their
  links as "in another group now: it has left this one" and removed kaylee from their peers.
  A device links only to link hosts it has saved, so neither new build linked to kaylee when it
  started. One `alarm-sync ping` brought both links back within 2 s: a device links to a link
  host as soon as it hears that host's hello. The same gap exists when kaylee moves to another
  group and back while a device is linked: it drops kaylee then, and nothing links it again until
  it hears kaylee directly.
- **Notification channels keep the importance they were made with, and a foreground service's
  can't go below "low"** (both devices, build 29974332-4, `dumpsys notification`). Making the
  existing channel again with a lower importance changed its name only (`mUserLockedFields=0`,
  importance still 2). A new channel made at `IMPORTANCE_MIN` was posted at importance 2 as soon
  as the service's notification used it (the Pixel's `NotifAttentionHelper` line: `importance=2`,
  `FOREGROUND_SERVICE`). A deleted channel stays listed with `mDeleted=true`, and its settings
  come back if the app makes it again. So the app's quiet channel is silent, not hidden; only the
  owner can turn it off. Not yet seen: what Android 17 shows, if anything, when the owner turns
  off a running foreground service's channel.
- **Found by the simulator, before it bit: an install could land just before a ring.** With
  "Upcoming alarm" reported, the moment Clock takes that notification away as the alarm fires
  (under half a second before the ring's own notification) woke the node. The app saw no ring
  and no alarm due, and installed. The quiet check now looks 10 s back for an alarm due; the
  scenario `a_device_installs_only_once_nothing_rings_is_due_or_has_clock_open` failed until then.

## Updates through kaylee alone, and links kept across groups (2026-12-28, 12:45–13:05)

- **The first deploy without adb half worked.** Build 29974372 went to kaylee with `app/publish.sh`
  at 12:52:50; both phones fetched its 33 MB within 25 s. The Tab installed it by itself and was
  back on its link at about 12:57. The Pixel committed its install at 12:53:15 and got "waits for
  you to confirm it" (`STATUS_PENDING_USER_ACTION`): its app had "Install unknown apps"
  (`REQUEST_INSTALL_PACKAGES`) at `default`, since the owner's reinstall at 10:17 reset it, while
  the Tab's, never reinstalled, was `allow`. The app asked only by notification, which the owner had
  turned off, so nothing showed. Fix: the app's screen now shows a waiting update with INSTALL. The
  banking app test of 10:20 (step 2) had "Install unknown apps" allowed alone, and the banking app
  opened.
- **Found by the simulator: a sleeping Pixel never relinked to kaylee after kaylee left the group
  and came back**, nor after its app restarted meanwhile, as it had dropped kaylee from the
  devices it links to. The scenario
  `kaylee_moved_to_another_group_and_back_reaches_sleeping_phones_at_once` fails on that and
  passes with links kept open. It also checks that no message of kaylee's other group goes over
  either phone's link.
- **The next build went everywhere through kaylee alone.** With "Install unknown apps" allowed on
  the Pixel, build 29974398, published at 13:18:40, was installed with no tap by the Tab (back on
  its link about 13:20) and the Pixel (about 13:21, from 29974354). The Pixel's waiting 29974381
  was left behind, as designed.
- **My mistake: the docs and the simulator had the Pixel's unicasts to the Tab going through
  kaylee.** Corrected from the Pixel's routes and the probe's logs:
  - kaylee's Tailscale advertises only 192.168.0.10/32 (`tailscale debug prefs`, since
    2026-12-15), and on 2026-12-27 the Tailscale network on the Pixel carried only that and the
    tailnet (above, "Tailscale on the Pixel carries only kaylee's LAN address").
  - The probe's Tab accepted the Pixel's TCP connections from 192.168.0.160 (2026-12-27 09:43:46
    and 10:19:56, `asp-tab.log`), while the Pixel's link to kaylee came from 100.64.0.60
    (09:35:13 and 09:46:33, `hub.log`).
  - Today, with NordVPN in Tailscale's place, `ip route get` for the app's uid sends both the Tab
    (192.168.0.13) and kaylee (192.168.0.10) over `wlan0` from 192.168.0.160.
  The one scenario built on the old routing (a Tab deaf to broadcasts proved by nothing the Pixel
  sent) now shows the Pixel's stop over Wi-Fi silencing it at once. The claim that a PING from the
  Tab with kaylee down shows the Pixel as not heard was never tested; it is dropped.
- **NordVPN replaced Tailscale on the Pixel again, by itself**: connected at 11:51:09 on
  2026-12-28 (`dumpsys connectivity`), and Tailscale last saw the Pixel at 11:50. At home nothing
  changes; away, the Pixel can't reach kaylee.
- **Away without Tailscale, the Pixel kept trying home.** The simulator's count, before the fix:
  5 unicasts (its hello to the Tab's and kaylee's LAN addresses and kaylee's Tailscale address)
  and 2 link requests in its first 61 s on mobile data, with the runtime redialling up to once a
  minute after. Now it sends and dials only addresses reachable from its networks, and says
  "Can't reach kaylee" only at home (the owner: no reaching home from away unless they turn
  Tailscale on, but mobimux must still control the Pixel's alarms then).
- **A client stays in the group it linked in.** A command still linked while kaylee moves sees
  nothing of kaylee's new group, and kaylee forgets it as a client; a new command takes the group
  afresh. Each `alarm-sync` command links anew, so this doesn't show. (Gone with the client role
  on 2026-12-28.)

## Swipes, notifications off, and ids from ANDROID_ID (2026-12-28, 12:00–12:40)

Evidence: `probe/data/app-logs/swipe-stop-test.log`.

- **Swipe right to stop one device works.** probe-s1 (set on the Tab from kaylee) rang on both at
  12:22:00; the owner swiped right on the Tab's row in the Pixel's app. The Tab pressed Stop
  about 0.1 s after the Pixel sent the stop; the Pixel rang on until stopped by hand.
- **My mistake: the swipe acted three times** (three "stop sent to Galaxy Tab S9" in 0.45 s).
  Material 3 1.5.0's `SwipeToDismissBox` calls `onDismiss` from
  `LaunchedEffect(state.settledValue, onDismiss)` (read from its bytecode), so a new lambda on
  each redraw, while the row is still swiped, calls it again; the row redrew with each report as
  the Tab went quiet. Do instead: pass one remembered callback, reading the latest values through
  `rememberUpdatedState`.
- **Turning an app's notifications off ends the app** ("Killing … PermissionHelper", the Tab at
  12:19:56, the Pixel at 12:20:32, as the owner turned them off); Android started it again within
  a second. With notifications denied, the service stayed in the foreground
  (`isForeground=true`) and the stop above worked. So notifications are optional.
- **ANDROID_ID gave each device a new id once** (Pixel `rpix9x`, Tab `3tab9x`, 12:30). The old
  ids were forgotten from kaylee (`alarm-sync forget`): the Pixel took over the 16:15 alarm and
  the Tab kept its copy. But a device whose id changes under a saved group doesn't join, and the
  Tab, linked 3 s before the Pixel started, never heard of the new Pixel: not from kaylee's ping
  either, only from kaylee's list when its link opened again (its app restarted at 12:32). Only
  this one change of id could cause that; a reinstall joins as the group is typed.
- **Found by the simulator before the switch: a reinstalled app made a second item** for its own
  alarm. An alarm seen in Clock stood for another device's item set by hand (a twin), never for
  an item of the device's own that it had lost track of. The scenario
  `a_reinstalled_app_takes_up_its_alarms_again_and_makes_no_new_ones` failed until it did.
- **The command's reply could leave out the alarm's own device**: `alarm-sync alarm … --device
  "Galaxy Tab S9"` printed "set on Pixel 7 Pro". A device is listed for its own item only once it
  reports, and the command stopped waiting as soon as all those listed had answered. Now a device
  is listed, unconfirmed, while it has yet to apply a change made elsewhere.

## Step 2's reading of Clock (2026-12-27, 21:00–21:52)

Probe alarms made by `SET_ALARM` on both devices (en-US; the Pixel 24-hour, the Tab 12-hour), read
by the probe app's accessibility service; all deleted afterwards. Data: `probe/data/clock-screens/`.

- **Clock's list names a repeating alarm's days**, not its next ring, in the week's order from
  Sunday. Recorded:
  - every day: `every day` (lower case);
  - one day: `Saturday`;
  - two days: `Sunday, Saturday`, `Monday, Tuesday`, `Sunday, Monday`;
  - three or more days in a row: `Monday to Wednesday`, `Sunday to Thursday`, `Monday to Friday`,
    `Monday to Saturday`;
  - otherwise each day: `Monday, Wednesday, Friday`, `Sunday, Friday, Saturday` (Friday to Sunday
    isn't joined across the week's end), `Sunday, Monday, Tuesday, Thursday, Friday, Saturday`.

  A one-time alarm reads `Today` or `Tomorrow`, or `Scheduled for December 30` for one set to a
  date. A switched-off alarm reads `Not scheduled`, whatever its days, so they can't be read then.
  The full description: `Alarm probe-d3. Monday to Wednesday 23:23 Alarm is currently enabled. `;
  without a label: `Alarm Today 23:50 Alarm is currently enabled. `.
- **The Tab writes `10:50 PM` with a narrow no-break space (U+202F) before `PM`**, in the card,
  `#digital_clock`, `#onoff` (`10:50 PM alarm`) and the editor's `#clock`. Its day buttons read
  `Sun`…`Sat`, the Pixel's `S`, `M`, …; their descriptions are the full names on both, and button
  0 is Sunday on both.
- **The editor keeps a change only on Save.** Back closes it without asking and the change is lost
  (Saturday ticked, Back, reopened: Saturday off). Save changed the card at once (`Monday to
  Saturday`).
- **Save and Delete clicks made by the accessibility service were not reported** as click events,
  though clicks on day buttons and on Undo were: the editor closes as it is pressed. Finger taps
  weren't tried. The list's snackbar gives the outcome: `Alarm deleted` (with Undo, which brings
  the alarm back) or `Alarm set for 2 days, 1 hour, and 37 minutes from now.`
- **The editor shows `Alarm` as the name of an alarm without a label** (`#alarm_label "Alarm"`),
  which can't be told from a label "Alarm": take labels from the card.
- **The editor's `#schedule_alarm_detail_1` reads `Upcoming alarm`**, with the next ring's day
  under it (`#schedule_alarm_detail_2` `Today`, `Tomorrow` or `Tue, Dec 29`); for an alarm set to
  a date it reads `Scheduled for Wed, Dec 30`.
- **"Dismiss alarm" on the "Upcoming alarm" notification deleted the alarm**: `probe-up`
  (one-time, made by `SET_ALARM` with `SKIP_UI`, as the app's copies are) left the list. The
  notification went 0.17 s after the press, the next alarm moved 0.53 s after. Not tried on a
  one-time alarm made by hand in Clock.
- **Each alarm under 2 h away has its own "Upcoming alarm" notification**, with the alarm
  instance's number as its id, under a group summary (id 2147483646) without text. Its sort key
  is the ring's local time, `2026-12-27 22:50:00.000`, in 24-hour form on both devices; its text
  is `Sun 22:50 - probe-up` or `Sun 10:50 PM - probe-up`; `when` is when it was posted.
- **"Pause alarm" skips an alarm's rings between two dates, and its card looks the same.** It opens
  a date-range picker; the editor then shows `Pause alarm Dec 27 – 28`, kept on Save. The card
  still read `every day 23:21 Alarm is currently enabled.`, but the next alarm moved to Dec 29 and
  the alarm's "Upcoming alarm" notification (its ring was 1.6 h away) went. So the list can't show
  a pause: the editor, the next alarm and the notification can.
- **"Schedule alarm" sets an alarm for one date**: picking Dec 30 cleared every day button, and
  the card became `Scheduled for December 30 23:22`.
- **Reading the Pixel's whole list took 21 scrolls**: it holds about 100 cards, five or six to a
  screen.
- **The Tab took 10–60 s to pass the probe its commands** (`am broadcast`), and one `logcat -d`
  there took over a minute.

## Step 1 on the devices (2026-12-27)

The step 1 app on both devices and kaylee's peer, group "Home Alarms", all three together. Times
are kaylee's: the Pixel's clock was 0.72 s ahead and the Tab's 0.07 s ahead (best of 8 adb round
trips of 31–36 ms, measured at 15:10). Raw logs: `probe/data/app-logs/step1-test-*.log`.

- **Alarm, stopped by hand on the Pixel** (one-time alarm "step1-a" at 15:07 on both, both
  unlocked): the Pixel rang at 15:06:59.42 (its fast clock), the Tab at 15:07:00.17. The Pixel sent
  its stop at 15:07:07.34; the Tab pressed Clock's Stop at 15:07:07.35 and its sound ended at
  15:07:07.43, **0.09 s after the stop**. Clock then deleted both one-time alarms.
- **Timer, stopped by hand on the Tab** (2-minute "step1-t" on both, started together): rings at
  15:10:33.61 (Pixel) and 15:10:33.88 (Tab). The Tab sent its stop at 15:10:41.16; the Pixel
  pressed Stop at 15:10:41.20 and its sound ended at 15:10:41.30, **0.14 s after the stop**.
- **STOP ALL from the app's notification on a locked Pixel** (alarm "step1-b" at 15:14 on the Tab
  only, the Pixel locked with its screen off): the notification showed on the lock screen, and
  its button worked **without unlocking**. The tap woke the Pixel from the always-on display
  ("Waking up from Dozing … NOTIFICATION_CLICK", 15:14:05.80), the stop went 46 ms later while
  the keyguard moved from AOD to LOCKSCREEN (not GONE), the Tab pressed Stop 18 ms after that,
  and its sound ended at 15:14:05.98, **0.18 s after the tap**. The Pixel stayed locked
  (`step1-test-pixel-lockscreen.log`). A broadcast action needs no unlock unless the app asks for
  it (`setAuthenticationRequired`, [Notification.Action.Builder]).
- kaylee showed each ring and its end within a second (`alarm-sync watch`).
- The route each stop took isn't logged; the app logs only "stop sent to the group".

## Quiet when nothing happens (2026-12-27)

The devices stopped saying hello on a timer. This section records the first quiet design, with a
"check" (an ask, answers, then reports) on every start, network change and ring; the design that
replaced it the same day is in "The minimal-wake rebuild" below and DESIGN.md. Captured
on kaylee with `sudo tcpdump -i any 'udp port 47800 or udp port 47803 or tcp port 47801'`; raw
data, decoded without hardware addresses: `probe/data/app-logs/step1-quiet-ping*.log`.

- **`alarm-sync status` sends nothing to the phones**: none of their packets between 16:03:34.8
  (the command) and 16:03:40.6 (the next ping).
- **A check of the three devices** (`alarm-sync ping`, 16:06:25.80): every device answered with
  one hello, the Pixel in 31 ms and the Tab in 285 ms, and each sent one round of reports, the last
  at 16:06:27.70. 12 messages in 44 packets on kaylee, then nothing. Before reports were
  gathered: 15 messages, about 70 packets.
- **The Pixel answered from deep Doze**: `dumpsys deviceidle` showed `mState=IDLE`, the screen
  `DOZE`. The core's own sockets work in Doze, as the probe's Java sockets did.
- **kaylee hears a sleeping Pixel's broadcasts**: the Pixel's answer arrived by LAN broadcast
  (`255.255.255.255`) as well as by Tailscale and its link. A Linux machine needs no multicast
  lock.
- **An idle group sends nothing**: in 15 minutes (16:06:42–16:21:42) the only packets were four
  checks the Tab's app started between 16:15:29 and 16:15:53, one of them with syncing off
  (`step1-quiet-idle.log`). The Tab announced only its Wi-Fi address throughout.
- **The Pixel's sends to kaylee go through Tailscale**, even at home: its hello to kaylee's Wi-Fi
  address 192.168.0.10 arrived from its Tailscale address 100.64.0.60, as did its link. Only its
  broadcasts reached kaylee from its Wi-Fi address, 192.168.0.160. So a message the Pixel sends
  straight to kaylee doesn't show kaylee that the Pixel is home; a broadcast does. (Its sends to
  the Tab go over Wi-Fi: see "Updates through kaylee alone".)
- **A ringing Pixel hears broadcasts; a sleeping one doesn't** (2026-12-27, one-time alarm
  "bc-test" on the locked Pixel only, `step1-ring-broadcast.log`). Its packet filter (APF, read
  with `adb shell dumpsys network_stack`, section `IpClient.wlan0 APF dump`) follows the screen,
  not the ring as such:
  - dozing, before the ring: `ApfConfig: { mcast: DROP …}`, with `DROPPED_IPV4_BROADCAST_ADDR`
    (255.255.255.255) and `DROPPED_IPV4_BROADCAST_NET` (192.168.0.255) counting our hellos among
    the drops;
  - 8 s into the ring, the screen on (`mWakefulness=Awake`): `mcast: ALLOW`;
  - dozing again after the stop: `mcast: DROP`.

  The Pixel's own reports agree: during the ring it reported hearing kaylee directly "0 s ago",
  0.7 s after kaylee's broadcast (16:51:00.43) and again 0.9 s after the next (16:51:10.57). At
  16:03:40, dozing, it had reported "35 s ago" just after kaylee's broadcast ask. The dump also
  prints the Wi-Fi name and router address: keep only the `ApfConfig` and counter lines.
- **The Pixel's hand stop went out by broadcast from its Wi-Fi address** (16:51:18.59, from
  192.168.0.160), 7 ms after its "ringing: nothing" message. Clock deleted the one-time alarm
  after the stop, as before.
- **While a ring starts, the device list can flicker**: kaylee showed the Tab as "not heard"
  and then "apart" for 0.34 s (16:50:59.70–16:51:00.04), because while anything rings the list
  counts only contacts in the last 15 s, and the Tab hadn't answered yet.
- **Each message goes several ways**: kaylee sent its ask by broadcast, subnet broadcast and
  multicast, then unicast to every address it knows for each device, and on each link. The Pixel
  announces three addresses: Wi-Fi (`wlan0`), Tailscale (`tun2`), and the work profile's VPN
  (`tun1`, 100.96.0.115, owned by the work VPN's app in `dumpsys connectivity`), which kaylee
  can't reach. Mobile data (`rmnet16`) is already left out.

## The minimal-wake rebuild (2026-12-27)

The first quiet design still checked on every start, network change and ring. The rebuild sends
only for events (DESIGN.md, "Quiet when nothing happens"), and proves being together by how each
message arrives ("Being together"). What it taught:

- **The 255-byte budget is tight.** With a 32-character group name and three addresses, the first
  draft's messages came to 341 bytes for three rings, 288 for a block entry and 267 for kaylee's
  hello. What made them fit:
  - the group as an 8-digit hash (`g`), with the name itself only in kaylee's hello as a link
    opens (`gn`), for clients (gone on 2026-12-28: the name never travels now);
  - addresses only on first-hand copies; a copy passed on carries the passer's id (`rl`) instead;
  - no addresses on kaylee's list entries' envelopes, or on its link hello (its check of the link
    carries them);
  - labels cut, in steps of 4 characters, when three rings ring at once.

  Largest now: a block entry 252 bytes, two rings with full labels 250, an answer to a ping 226
  (`msg::tests::worst_cases_fit_wifi_aware`, which counts `local` and every flag as sent).
- **A source address proves nothing by itself.** A subnet router passes traffic on from its own
  LAN address (kaylee would, for any LAN address it routed; it routes only its own). So a message
  proves its maker is here only if it arrives from an address the message itself lists as its
  maker's, on a LAN the receiver is on. A copy passed on (`rl`) never does, even over Wi-Fi Aware.
- **Vouching for a third device was dropped.** It matched networks by their numbers, so a phone at
  a friend's house on 192.168.0.x could have been vouched together with home. The stopping
  device's follow-up covers the same case: it sends the stop to any device whose ring it first
  heard of directly, while that device still rings.
- **The work profile's VPN looks like Tailscale.** `tun1` (100.96.0.115) is inside 100.64.0.0/10,
  the range Tailscale uses, so it was taken for a Tailscale address. The node now announces a
  tunnel (an interface with no broadcast address) only if the app's own network callbacks name
  it. LAN interfaces are always announced, since a hotspot's isn't among the app's networks.

On the devices, 2026-12-27 (raw data: `probe/data/app-logs/minwake-*.log`):

- **Idle means silent**: no alarm-sync packet at all on kaylee for 5 min 39 s (17:59:21–18:05:00),
  `alarm-sync status` included.
- **A PING**: kaylee's ask went out at 18:05:00.739. The Pixel, in deep Doze (`mState=IDLE`),
  answered in 87 ms, and the Tab in 134 ms, each saying the ask reached it directly, and each only
  to kaylee. 6 messages in about 21 packets on kaylee, against 12 messages in 44 packets for the
  first quiet design's check. The Tab answered twice: the Pixel's passed-on copy of the ask reached
  it before kaylee's own, so its first answer said "not directly", and kaylee's copy brought a
  second.
- **The work profile's VPN is not among the personal app's networks**: the Pixel's app names
  `tun2, wlan0`, the Tab's `wlan0`. Until the app's list arrived (0.5 s after start), the first
  build read every interface and announced `tun1` (17:55:12); the runtime now waits for the list,
  up to 3 s, before reading its addresses or opening links.
- **The old app found the same Wi-Fi Aware peer every 20–60 s** (17:45–17:54, both devices on
  Wi-Fi), and each find told the node the network had changed, which started a check. A failed
  send drops the handle, and the next discovery finds it again. Now Wi-Fi Aware runs only without
  Wi-Fi, each device announces its id in it, and the node hears only of a device that wasn't in
  range before.
- **A ring on both, stopped on the Tab** (19:35, both locked, `step1-minwake-ring.log`): the
  Pixel rang at 19:34:59.46 and the Tab at 19:35:00.42. Both notifications counted 2 while both
  rang, and the Tab's icon badge showed 2. The Tab's stop reached kaylee at 19:35:23.127; the
  Pixel, untouched, passed it on by 23.230, pressed Stop at about 23.24, and its ring ended at
  about 23.33: **0.20 s after the stop**. 5 messages in 114 packets, nothing before the ring or
  after it, and Clock deleted both one-time alarms.
- **Tailscale on a just-woken Pixel passes nothing for about 5 s**: kaylee's copies over the link
  went unanswered and were sent again 5 times (19:34:59.67–19:35:02.85), then everything the
  Pixel had queued arrived at once at 19:35:04.66. Over Wi-Fi it answered within 4 ms. So the
  first seconds of a ring depend on the LAN, never on the link.
- **A passed-on copy goes back to its maker**: kaylee passed the Pixel's ring back to the Pixel over
  its link, and the Tab's stop back to the Tab. The maker drops it as a repeat. It arrives while
  the maker is awake anyway, so it costs no wake, only traffic. Now a copy goes by unicast or
  link neither to its maker nor to the device it came from (a scenario test counts them).
- **Android 14 and later let the user clear a foreground service's notification**: the Tab's
  Clear removed the app's status (reason 3, cancel all, 19:35:38.99) while the service ran on.
  The app posts it again when the status changes or something rings.
- **Arrival order isn't sending order** (18:29:02, after kaylee restarted): kaylee's check reached
  the Pixel directly at .980, and kaylee's link hello and list, sent before it, at 03.014: the link
  runs through Tailscale, the check over Wi-Fi. Ranked by arrival, the link messages, which prove
  nothing, made kaylee "apart", and the Pixel's notification read "Away: only this phone's
  alarms". The Tab, whose link runs over Wi-Fi, saw kaylee together. Do instead: rank by the
  sender's own message numbers (DESIGN.md, "Being together"). Making links count neither way was
  tried first and was wrong: away on Tailscale alone, nothing then marked the other apart.
- **When last heard wasn't saved**: a restart brought back the times of the last name or address
  change (16:51 for both phones), so after each install the phones showed each other apart until a
  PING. The simulation missed it, because it restarted nodes from their live state, not from what
  they last saved. Now a device saves whenever it hears another, and the simulation restarts from
  the last save.
- **The simulation gave every route the same time and opened both ends of a link at once**, so it
  could not show one message overtaking another. On a real link the dialer opens first, and the
  far end one trip later, as the dialer's hello arrives; through Tailscale a trip took about 34 ms
  more than over Wi-Fi. Now it models both, and three tests failed on the old ranking.

## The Pixel's work profile (2026-12-27, read-only checks over adb)

- The work profile is user 10, and Google Clock isn't installed in it (`pm list packages --user
  10`).
- From the work profile, `SET_ALARM`, `SET_TIMER` and `SHOW_ALARMS` resolve to
  `com.android.internal.app.ForwardIntentToParent`: Android passes them to the personal profile,
  where Google Clock takes them (`cmd package query-activities --user 10 -a …`). `SHOW_TIMERS`,
  `DISMISS_ALARM`, `DISMISS_TIMER` and `SNOOZE_ALARM` find nothing there. These are Android's
  default cross-profile intent filters ([work profiles]).
- So an app in the work profile can add alarms and timers to the phone's Clock, but can't open its
  timers, dismiss, snooze or turn anything off. Not tested, since it needs an install in the
  managed profile: whether a notification listener there sees the personal profile's notifications
  (expected not: listeners see their own profile's), and whether an accessibility service there
  can run at all.
- The work profile's apps use its own VPN (`tun1`); the personal profile's
  Tailscale (`tun2`) isn't theirs.

## Battery and network use, measured (2026-12-28, 13:53)

From Android's battery stats (since the last full charge) and network history, read over adb.
Data: `probe/data/battery/2026-12-28-app-use.txt`.

- **On battery, the app costs next to nothing.** Pixel, 11 h 21 min on battery: about 1.4 mAh,
  0.07 mAh of it in 6 h 43 min with the screen off (CPU 0.066, Wi-Fi 0.001). Its wake locks: 1 ms.
  Its messages and link, on Wi-Fi and Tailscale together: tens of KB per 2 hours.
- **The headline figures are the screen.** Android blames the screen on the app in front: the
  Pixel's 51 mAh was 41 mAh of screen, nearly all while charging with the app open in testing; the
  Tab's 188 mAh in 1 h 45 min was 184 mAh of screen in the 17 min the app was in front.
- **Builds are the only big traffic: 33–35 MB each, as debug builds.** The Tab's app moved about
  330 MB each way in 6 hours. All of it was builds: 9 fetched from kaylee and 9 that kaylee
  fetched from the Tab, the ones installed there with adb, which were newer than kaylee's store
  (kaylee's journal, 10:39–12:35). Nothing flowed in a minute's check after. Of a build's 35 MB,
  33 MB is unshrunk code (classes.dex 20 MB, classes6.dex 12 MB); the Rust core is 1.1 MB.
- **The Pixel never deep-slept: the work VPN in the work profile held a wake lock** for 6 h 31
  min straight, still held when read, and used 313 mAh, 14% of the Pixel's drain. So the app's
  screen-off figure is for an awake CPU, and says nothing of waking a sleeping one.

## Release builds, the first device, and no Wi-Fi Aware (2026-12-28, 14:16–14:28)

Data: `probe/data/app-logs/release-rollout.log` (kaylee's journal and both devices' app logs).

- **Wi-Fi Aware is gone** (the owner's decision): the app's route, its permissions
  (`NEARBY_WIFI_DEVICES`, `CHANGE_WIFI_STATE`) and the core's. Its results above stay. A message
  may now be 1200 bytes, one datagram through Tailscale's 1280-byte tunnel; the cuts of names and
  labels, made for Aware's 255 bytes, stay as they were.
- **Builds come from kaylee alone, and a new one goes to the Tab first.** kaylee's service runs
  `serve --first "Galaxy Tab S9"`. Build 29974459 went to the Tab at 14:21:45 (fetched in
  0.15 s), ran there from 14:22:35, and at 14:27:35, after 5 minutes on one link, kaylee gave it
  to the Pixel, which ran it 9 s later. Before that, build 29974456 went to both at once
  (installed within 10 s), with no `--first`: on older builds every device gave the build it ran,
  so the Pixel would have fetched a trial build straight from the Tab.
- **A release build is 4.0 MB, against 35 MB.** R8 cuts the code from 33 MB to 2.4 MB. The keep
  rules for JNA and the UniFFI bindings (`app/proguard-rules.pro`) hold: `dexdump` lists every
  binding and JNA class of the debug build in the release build, but 25 synthetic lambdas folded
  away. It is signed with the debug key of every build before (`apksigner verify --print-certs`
  gives the same certificate), so it installed over the debug build, keeping the app's settings
  and permissions.
- **A release build can't be read with run-as** ("run-as: package not debuggable:
  alarmsync.app"). Build 29974459 kept its log in its folder on shared storage,
  `/sdcard/Android/data/alarmsync.app/files/log.txt`, which `adb shell cat` read; from 29974490
  the app keeps no log file at all (the owner: nobody reads the devices' logs now), only logcat.
  The files earlier builds wrote stay where they are: no code removes them.
- **Gradle has no `testReleaseUnitTest` here** (AGP 9): the unit tests run as `testDebugUnitTest`,
  on the same code unshrunk. A fault that only shrinking makes, such as a class R8 strips, shows
  only on a device, and so on the first device.
- **Play Protect asked on the Tab about the first release build.** Its on-device scan passed
  (verdict 0), but the overall verdict, 9, brought up Play Protect's dialog at 14:21:46. At
  14:22:33 someone at the Tab chose to install without a scan
  (`USER_RESUMED_INSTALLATION_WITHOUT_SCANNING`), and the app restarted on the new build a second
  later. The Pixel installed the same build 9 s after kaylee gave it, so it either asked nothing or
  was answered at once; its logcat no longer held which. With the Tab first, a build Play Protect
  asks about waits on the Tab's screen until answered, and the Pixel waits with it.
- **Play Protect asks about the builds the app installs itself, not those adb installs**
  (`probe/data/app-logs/play-protect-installs.log`). On the Tab, five adb installs (12:12–12:35)
  were checked in under a second with no dialog. Of seven the app made itself (12:53–14:52),
  debug and release alike, six brought up a dialog; the three whose verdicts the log still held
  were Play Protect's prompt to scan an app it hasn't seen (on-device verdict 0, overall 9), each
  answered with an install without a scan. The Pixel asked the same about 29974490 (14:57:59,
  answered at 14:58:08). Google's help says it "may get a recommendation to scan an app from
  outside of Google Play that has never been scanned"; each build is a new app to it. Source:
  https://support.google.com/googleplay/answer/2812853 and
  https://developers.google.com/android/play-protect/client-protections (neither mentions adb).

## Long labels in Clock, and old log files (2026-12-28, 14:40–15:08)

Data: `probe/data/app-logs/long-label-test.log`.

- **Google Clock 9.3 keeps a 105-character label whole**, on both devices: a 100-character label
  of accents, ⏰ and 😀, with a copy's tag after it (138 bytes), set by SET_ALARM from the
  background. A house alarm armed from kaylee became a copy on each device; with Clock open,
  deleting it from kaylee had each app remove its copy by DISMISS_ALARM, searching for that exact
  label, and both devices were left with no next alarm. Clock's card shows such a label on three
  lines and ends it with "…"; that is only its display. Clock's own layouts limit nothing but
  its timer presets (`maxLength` 20, `preset_time_period` and `preset_time_unit`); its label
  editor sets no limit there. Source: the installed APK, read with `aapt2 dump`.
- **Leftover log files:** adb removed the shared-storage `log.txt` that build 29974459 wrote
  (`adb shell rm /sdcard/Android/data/alarmsync.app/files/log.txt`). The `log.txt` and
  `log.1.txt` that debug builds wrote in the app's private files (256 KB each at most) are out
  of adb's reach on a release build: `run-as` refuses it, and nothing else reads an app's private
  files without root.
- **Turning Alarm Sync's notifications off in Settings restarts the app**: Android kills it
  ("Killing … PermissionHelper", the Tab at 14:46:46), and its listener brings it back within a
  second. Nothing is lost: it saves its state as it goes.
- **"Dismiss alarm" on a copy's "Upcoming alarm" notification disarms the alarm everywhere**, as
  designed: a tap in the Tab's notification shade at 14:47:04 sent Clock its dismiss, and the app
  disarmed the 16:15 alarm (5sp) on every device. When Clock was next opened on the Tab, the app
  removed that copy.

## No clients, and a link that hears nothing (2026-12-28, 16:10–16:45)

- **Anything that opened a TCP link to kaylee heard the whole group**, saying nothing: kaylee's
  first hello on every link named the group (`gn`, for clients to take it), its list followed,
  and the runtime's "every link" meant every open link, whoever was at the other end. So any
  program on the home Wi-Fi or the tailnet could follow and drive the group. Do instead: the
  node, not the runtime, picks the links a message goes on (`Link::carries`): only links where
  this end has said hello in its group and the other end hasn't since said hello in another.
  The end that dials speaks first; kaylee answers only a hello in its group, and a hello in
  another group gets one hello in no group. Checked on kaylee at 16:40: a silent link to 47801
  heard 0 bytes in 6 s.
- **A repeat of a hello must still join its link.** A device's join after a move reaches kaylee
  by UDP and by link; whichever comes second is a repeat, which the node otherwise drops before
  looking at it. If the link copy is second, kaylee would never greet that link. Do instead: a
  link joins on a hello in the group before repeats are dropped (`Node::receive`), and a link
  forgets what it joined as when its other end's group changes.
- **The command's output stayed the same** although it now reads kaylee's own snapshot, which
  lists kaylee first as "this device": it shows kaylee's row as before, together and on "this
  machine", among the others (`verbs::seen`).

## MCP in the peer (2026-12-28, 16:45–17:05)

- **rmcp 3.17 answers a 2025-06-18 client in 2025-06-18:** it takes the client's version when
  that is one of its `KNOWN_VERSIONS` with an `initialize`, and falls back to its newest such
  otherwise (`negotiate_protocol_version` in `src/service/server.rs`). Checked on kaylee with
  curl, and tested.
- **axum's `serve` can't close an idle connection,** so the peer serves hyper itself. hyper's
  HTTP/1 `header_read_timeout` covers the wait between requests on a kept-alive connection too
  (its timer starts whenever it waits for a request's head), and needs `.timer(TokioTimer)`, or
  it panics.
- **tokio's `TcpSocket` can't turn `IPV6_V6ONLY` off;** socket2 can, and makes one socket
  serve IPv4 and IPv6. kaylee's `net.ipv6.bindv6only` is 0, but the peer doesn't rely on it.
- **rmcp's `StreamableHttpService::handle` is public,** so a service made for each request can
  hold what its path names (the group), with no lookup in the request's extensions. In
  stateless mode rmcp makes a handler for each request anyway.
- **rmcp asks a handler's `get_tool`** to check SEP-2243 `Mcp-Param-*` headers against the tool's
  inputs; the default, None, skips the check.
- **rmcp's `allowed_hosts`:** an entry with no port matches any port; IPv6 goes in brackets. A
  refused `Host` or `Origin` gets 403, an oversized body 413.
- **Clock times in these notes come from kaylee's journal or `date`,** never from memory: two
  written from memory were 35 and 48 minutes out, and were corrected.

## mobimux over MCP (2026-12-28, deployed 18:07)

- **mobimux keeps a remote server's tools** in its `gateway.json` and asks for them again only
  when the server is added, signed in to, or reloaded on its card. Turning kaylee's native
  connection into the remote one in the file meant writing the tools from the peer's live
  `tools/list` too, with mobimux stopped (it rewrites the file as it runs).
- **A mobimux without the native kind can't read a file that still holds one:** it starts with
  no connections and writes over the file. The swap came first, the new mobimux after.
- **kaylee's static mobimux finds no other machine's `.local` name:** musl skips nsswitch's mDNS,
  and kaylee's systemd-resolved has mDNS off, though it answers `kaylee.local` itself. kaylee's
  mobimux uses 127.0.0.1; the Mac's mobimux, built for macOS, uses the system's resolver.

## A delete that waits for the devices (2026-12-28, 18:22–18:45)

- **"deleted" didn't mean out of Clock:** a device said nothing of a deleted copy until it had
  taken it out, up to 2 hours before the ring while Clock is closed. After a probe alarm for
  17:45 the next day was deleted through MCP at 18:22, `adb shell dumpsys alarm` (read-only) on
  both devices still showed 17:45 as Clock's next alarm clock, with Clock's
  `UPDATE_ALARM_INSTANCES` at 15:45 (its "Upcoming alarm") and at 17:45, each followed by
  more 15 s apart. Now each device says when it lets go, and the command waits for it.
- **A device can't tell whether Clock's "Upcoming alarm" notifications are off,** so it can't
  say whether a copy goes 2 hours or 15 minutes before the ring. It names the ring
  (`Goes::Before`), and kaylee's command gives both times.
- **A copy set while the screen is in use flashes it:** SET_ALARM starts Clock's
  `HandleSetApiCalls` in a new task in front. On the Pixel (19:06:04, `logcat -b events`,
  read-only) the app in front, a Chrome web app, was paused for 245 ms, with Clock's handler on
  top for 110 ms of them before it finished itself. On the Tab, asleep then, the handler was
  paused at once with `sleep`, and nothing showed. Android's documented way for an app to add an
  alarm is this activity ([AlarmClock]); none was found that adds one without an activity.
- **A verb that reads the last snapshot can lag a change just made:** `group After` then `group
  after` both "moved" once in 4 runs of the whole workspace's tests, since the second read the
  group from a snapshot published before the first move. The group is now read and moved in one
  call on the node.

## Names, not ids (2026-12-31)

- **A small model can't use ids it must look up.** mobimux's Jarvis (Qwen3-4B, 2,048 tokens of
  context, the 11 tools taking about 1,340 of them) passed 0 of 10 requests that changed an
  existing alarm or timer: it made ids up (`timer_123`, `7`, `t123`), put the time in the label
  ("half seven tomorrow"), gave "tomorrow" as days, asked about devices, and read "rings
  15:06:12" as 15 minutes and 6 seconds. Qwen3.5-4B cancelled the wrong timer by id. Now nothing
  has an id anyone sees: an alarm is its name, or its time; a timer its name, or its length
  (DESIGN.md, "Names, not ids"), and `status` says time left in words.
- **The protocol's version stays 1 for such a change.** A device refuses any other version, and
  learns of new builds only from kaylee's hellos, so a bump would leave the devices unable to
  update. Items and timers under keys that don't fit them are refused instead, as heard and as
  loaded: a device that updates drops its old ones, removes their copies, and takes its own
  alarms in Clock in again when it next sees them. None was shared when the change went out.
- **A key made from a name must be a hash:** the name as the key would double an item's size,
  and the longest label already fills most of a message (MAX_BYTES).

## A set that waited for nothing (2027-01-01)

- **A device answered only after asking Clock for something.** The owner set an alarm through
  MCP from the Mac, deleted it, and set it again 2 s later: the agent reported a timeout. The Tab
  still held its copy, waiting for Clock's "Upcoming alarm" to let go of it, so setting it again
  needed nothing of Clock, and the Tab never said so: kaylee showed "on Tab?" minutes later, and
  the set waited its full 10 s. The Pixel had made a new copy, and answered. Now a device that
  holds what a change wants already answers at once.
- **Copies more than a day ahead have no one to wait for.** An alarm set for a ring days away
  left every device "?" until a day before, and a set waited 10 s to say "no answer yet". Now
  every device works out from the alarm that its copies are due later, and says when.

## Timers ended by their own copies (2027-01-01)

- **What the owner saw:** two timers started through Jarvis on kaylee (55 and 3 minutes, 19:33
  and 19:40) kept being reset on the Tab, then ended everywhere at 19:43. Timers the owner then
  started on the Tab ended within seconds too. They stayed only once syncing was off on the Tab.
  Both devices' logs (read over adb, nothing installed) and kaylee's state gave the timeline.
- **Clock's timer cards show an old time as Clock comes back on screen.** Reopened 8 s after it
  left, the Tab's Clock showed each running card's time as it had been when it left, until the
  card next ticked (19:43:14). Read then, both timers seemed 8 s later than they were: the app
  shared that as a person's change, and changed them back at the next read, a second later. Seen
  again at 19:46:16 (away 56 s) and 19:48:18 (6 s). A lag under 3 s, not a person's change, still
  moved the Tab's own figure far enough that it deleted its good copy and started another
  (19:42:30). Do instead: read a running or ringing card's time once it has changed since Clock
  came on screen (`ClockTimers.Ticks`).
- **Clock's notification can change before it shows a request.** With two copies, the Pixel can
  only "Reset all" and start again those still wanted. It took the first change of its timers
  notification as the new copy started, and the next reading, which didn't show the copy yet, as
  that copy reset by a person. It ended the 55-minute timer at 19:43:17 and the 3-minute one a
  second later, then the owner's timers from the Tab, again and again from 19:44:26. A reading
  kept from while a request was under way, taken in once it was done, could do the same. Do
  instead: a timer request is done once Clock's timers show what it did (`ClockTimers.took`); the
  node passes over what Clock shows while a request is under way, and the app reads the timers
  again once it is done.
- **A start Clock didn't take was tried again at once.** A failed request was counted under a key
  holding the start's seconds, which shrink as the timer runs, so each try was a new request: the
  Tab, with Clock open but the new copies not yet on screen, started three in 6 s and deleted two
  later. Now a start goes by its label, and waits 30 s as any request does.
- The devices' clocks, measured over adb afterwards: the Tab 0.08 s ahead of kaylee, the Pixel
  1.5 s ahead. To line events up, move each device's log to kaylee's clock.

## Reset copies left in Clock (2027-01-01)

- **A reset copy stays in Clock's Timers tab until Clock is opened**, as no request deletes a
  reset timer. The owner chose to have the app bring Clock's Timers forward to delete them on an
  unlocked device, "even if it means popping it to the front on an unlocked screen", and to let
  them be on a locked one.
- **SHOW_TIMERS is answered by Clock's `HandleApiCalls` on both devices**, with no permission
  (`adb shell cmd package query-activities -a android.intent.action.SHOW_TIMERS`, read-only; the
  Tab's Samsung Clock answers it too). In AOSP it opens DeskClock on its Timers tab, at the newest
  timer ([HandleApiCalls.kt], `handleShowTimers`).
- **A given-up delete of a reset copy was never let go.** The Tab pressed Delete on "Timer ·tiz"
  three times, 30 s apart, with Clock open (19:41–19:42), and again after the update restarted the
  app (20:17–20:18), each time "not done", while it deleted two other reset copies in the same
  second. An alarm removal given up already counted as done; a timer's now does too.
- **Starting a copy again forgot its reset copy whatever its length.** Clock starts a reset timer
  again only for a SET_TIMER of its label and length, so a copy restarted after "Reset all", for
  its time left, is a new timer beside the reset one, which the ledger no longer knew of and so
  never deleted. The ledger now keeps the length each copy was started with.
- **The app pressed timer cards whenever Clock was open, on any tab**, the likely cause of the
  "Timer ·tiz" failures above: Clock's alarm list holds no timer cards to find. It now presses
  them only while Clock's screen shows them, and its alarm cards only while the list shows.

## A timer deleted by hand on Clock's screen (2027-01-01)

- **The app never saw a person delete a timer card.** On the Tab, the owner's copy of the Pixel's
  5-minute timer got two screen touches, at 23:51:38.2 and 23:51:40.5, each followed within 10 ms
  by Clock cancelling its timer notifications, as it does on any change to its timers. The first
  read as the end moved a minute later, which the Tab shared and the Pixel matched with +1 min:
  most likely Add 1 min. After the second, the Tab shared nothing, and its copy never rang (no
  `TIMER_EXPIRED`): most likely Delete. The Pixel's
  timer rang at 23:57. A screen read tells the node only of the cards it shows, as a list that
  scrolls holds only some, and none at all once the last card goes. The app now knows a Delete by
  the person's tap on a card's `#delete_button`, matched to the cards it read last.
- **Matched by the tapped button alone, the Delete was missed** (build 29980831, 2027-01-02
  00:50:56: the owner's Delete on the Tab's copy changed Clock's timers 10 ms after the touch, and
  the app logged nothing). Likely the button was gone from Clock's tree by the time its click was
  reported, up to 100 ms later (`notificationTimeout`), so the event's source didn't resolve. The
  app now also matches the click's own description, `Delete 10 minutes timer` as recorded for a
  card's `#delete_button`, tells the node only once a read shows one card fewer with that label,
  within 2 s, and logs each tap a person makes on Clock's timers.
- **Reset copies deleted by hand stayed in the ledger.** The Tab's "Timer ·tiz" and "Timer ·2:00"
  and the Pixel's three leftovers failed to delete within 6 ms of each other, before any press:
  their cards weren't on screen. Each was pressed for three times, then let go.
- **Matched by its description, the Delete was seen** (build 29980854, 2027-01-02 01:09:36: "a
  person tapped "Delete Timer ·5:00" on Clock's timers, its button gone"), confirming the button
  was gone by the time its click was reported. The Pixel, with Clock open, then pressed Reset on
  the owner's own timer, as the app did for any own timer ended elsewhere, and the owner deleted
  it by hand: "the pixel timer stopped, but didn't delete". A Delete now travels as such.
- **A person's Reset on Clock's screen was never matched**: a reset card was paired only with a
  reset timer of the ledger, so one a person had just reset, still running or paused in the
  ledger, matched nothing. It was shared only once Clock left the screen, when its notification
  no longer showed the timer. A scenario with Clock left open found it (2027-01-02).
- **How to tell a person's doing from the app's, read-only**: a person's touch shows in `adb
  logcat` as InputReader's `Touch event's action is 0x0` then `0x1`, delivered to Clock's pid; the
  app's presses are accessibility actions and show none. A timer ring shows as Clock's
  `deskclock.action.TIMER_EXPIRED` broadcast in ActivityManager's lines; a change to Clock's
  timers while it is in front, as `notification_cancel` of its timer notifications in the events
  buffer (`logcat -b events`).

## Alarms put right on Clock's screen (2027-01-01)

- **The owner chose to have alarms deleted, disarmed or edited elsewhere put right at once on an
  unlocked device**, as reset timer copies are ("can we do this for dismissed alarms that I
  create?"): their own alarms and copies ("Mine and copies"), an own alarm deleted rather than
  switched off ("always delete"), and "just make sure it doesn't get into an infinite loop like
  before".
- **SHOW_ALARMS is answered by Clock's `HandleApiCalls` on both devices**, as SHOW_TIMERS is
  (`adb shell cmd package query-activities -a android.intent.action.SHOW_ALARMS`, read-only).
- **Clock's tabs and its Timers keypad have ids**, recorded by the probe on 2026-12-27:
  `#tab_menu_alarm`, `#tab_menu_timer`, `#tab_menu_stopwatch`, and the keypad's
  `#timer_setup_digit_0`… and `#timer_setup_delete`. An empty Timers tab shows only the keypad,
  so the app knows the tab by its cards or its keypad. Known by cards alone, the first build of
  this (29980786) held back a timer copy on the Tab while the owner watched its empty Timers tab
  for it (23:51:01–23:51:27), and started it only once Clock closed.
- **A timer copy started while Clock shows another tab can't be seen to start**: Clock hides its
  timers notification while open, and that tab shows no timer cards. The request would read as not
  taken, and its second try would start a second copy. Starts now wait for Clock to show its
  timers or to close.
- **The scenarios found two ways Clock could have been left to a person, or brought forward for
  nothing.** A request to bring Clock forward, refused on a locked device, followed by the person
  opening Clock before the refusal arrived, would have had the app press Back on the person's
  Clock: a refusal now means any Clock on screen is the person's. And while a forgotten install's
  alarms moved to the new one, their items were missing for a moment, which read as copies to
  delete: a copy whose item is unknown now goes only from the background.

## Not yet known

- What Back does on Clock brought forward by SHOW_ALARMS or SHOW_TIMERS: whether it goes back to
  the app that was in front, or first to another of Clock's tabs. The app presses Back at most
  three times, each only while Clock is still in front 0.7 s after the last.

- Whether SET_TIMER made while Clock shows its Timers keypad shows the new timer's card, as the
  app needs to see the start: on an empty tab, and while a person makes a timer with "+".

- Whether Clock reports a person's tap on a timer card's Delete at all, with its description,
  and whether it offers Undo for it, which would bring the timer back as one started by a person.
  The app's log now says, for each tap on Clock's timers: "a person tapped …".

- Whether the app's Delete in an alarm's editor works on the devices as the probe's did
  (2026-12-27): the app confirms it only once the list no longer shows the alarm's card.

- How to tell Clock's alarm list when it holds no alarms: the app knows the list by its cards, so
  an empty list reads as another tab, and nothing is done on it.

- How Clock labels a timer with no name of an hour or more. The app takes `1h 30m Timer`, as
  `10m Timer` is seen; another form gives the timer the length it has left when first seen.

- Whether Samsung puts Alarm Sync to sleep on the Tab. On 2026-12-29 the owner found its "Never
  auto sleeping apps" list held the probe app ("Alarm Sync probe"), not Alarm Sync, and the list's
  add screen doesn't offer Alarm Sync; it isn't on "Sleeping apps" or "Deep sleeping apps"
  either. Owners report that an app set to Unrestricted battery use, as Setup asks, is left out
  of that add screen (not Samsung's word:
  https://forum.developer.samsung.com/t/unable-to-add-app-to-never-sleeping-apps-list/11663).
  Alarm Sync kept working all the same: the Tab relinked to kaylee within a second of the peer's
  restart at 19:55:42. The owner chose to leave it until syncing on the Tab is seen to fail
  ([Samsung background limits]).
- The battery cost, over a day, of a foreground service with an idle TCP link, and messages only
  on events, on a phone that deep-sleeps. Measured only on an awake one (2026-12-28, below): how
  often the app wakes a sleeping phone is still unknown.
- Whether choosing "Scan app" (sending a build to Google) stops Play Protect asking about the
  next build. Every answer so far was to install without a scan.
- How slow the routes get in real sleep, with no wireless adb keeping Wi-Fi busy (the no-router
  Aware run had no adb either, but the screens may have been on).
- Whether the app can act on Clock's screen while the device is locked: it can't see Clock under
  the lock screen, and bringing Clock up over it is untested.
- Why kaylee's timestamps in the scripts' output went backwards: by about 0.07 s near 08:35:23 and
  about 0.6 s near 09:00:00 on 2026-12-27, within a single script. systemd-timesyncd is active, a
  20-second check found no jump, and the system journal can't be read without more permission. Until
  this is understood, go by the devices' logs.
- Whether Bedtime's notifications carry `FOREGROUND_SERVICE` (the stopwatch's don't). If they do,
  the ringing rule needs to exclude them.
- Whether an alarm can be deleted another way than its editor's Delete (a swipe or a long press
  on its card weren't tried).
- Whether a finger tap on the editor's Save or Delete is reported as a click (the accessibility
  service's own clicks weren't).
- Whether "Dismiss alarm" ahead of time deletes a one-time alarm made by hand in Clock, or only
  switches it off, as it deleted one made by `SET_ALARM`.
- How a date in another year reads in `Scheduled for …`, and whether Clock's "Start week on"
  setting changes the order of a card's days.
- How the editor's "Pause alarm" line reads for a pause across months, across years, or of one
  day, and on the Tab (only the Pixel's `Pause alarm Dec 27 to Dec 28` was recorded), and
  whether Clock clears the line once the pause is over.
- Whether the app's own run of an alarm's editor (tap its card, tick days, Save) works whole on
  the devices: each step was tested with the probe, not together.
- Whether the Clock-only accessibility service gets any event as Clock leaves the screen. The app
  doesn't rely on one: while Clock is open it checks every 2 s that it still is.
- Whether Clock requests work from the background with the screen off and the device in Doze.
  The probe sent them from the background with the screen on.
- From steps 3 and 5: how a snoozed alarm's card reads in Clock's list; whether the Tab's
  "Snoozed alarm" names the minute with AM or PM, as a 12-hour device; whether an unnamed
  timer's label ("10m Timer") changes after Add 1 min; the Tab's Timers tab, its layout and ids;
  and SET_TIMER started from the background.

## Probe kit (`probe/`)

Tools used above. They talk to the devices over wireless adb.

- **The probe app** (`probe/app/`, package `alarmsync.probe`): a foreground service that tests the
  routes and relays stops, driven from adb and logging to logcat tag `ASP`. Build with
  `probe/app/build.sh` (Docker image from `probe/app/Dockerfile`; Gradle and the debug key are
  cached in `~/.cache/alarm-sync`). Set up a device:
  - `adb install -r --user 0 probe/app/build/outputs/apk/debug/alarm-sync-probe-debug.apk`
  - `adb shell pm grant alarmsync.probe android.permission.<P>` for `ACCESS_LOCAL_NETWORK`,
    `NEARBY_WIFI_DEVICES`, `BLUETOOTH_SCAN`, `BLUETOOTH_ADVERTISE`, `BLUETOOTH_CONNECT`,
    `POST_NOTIFICATIONS`
  - `adb shell cmd notification allow_listener alarmsync.probe/alarmsync.probe.Listener` (adb
    skips the "Allow restricted settings" step)
  - for the Clock-only accessibility service (only if no other service is on; check first with
    `settings get secure enabled_accessibility_services`): `adb shell settings put secure
    enabled_accessibility_services alarmsync.probe/alarmsync.probe.Access` and `settings put secure
    accessibility_enabled 1`; turn off with `null` and `0`
  - `adb shell am start -n alarmsync.probe/.Main` starts it.

  Commands: `adb shell am broadcast -n alarmsync.probe/.Cmd --es c "'<command>'"` (only the adb
  shell may send them). Among them: `perm`, `time`, `udp|tcp <host> [n] [gap ms]`, `bcast`,
  `mcast`, `mlock on|off`, `nsd [off]`, `hub <host>|off`, `ble-info`, `ble-scan [low|bal|fast]`,
  `ble-ping`, `l2-listen` / `l2-connect`, `aware-info`, `aware`, `aware-ping`, `clock` (Clock's
  notifications), `stop-all`, `press <button title>`, `next`, `clock-alarm <h> <m> <label> [days]`,
  `clock-timer <secs> <label>`, `clock-dismiss next|all|label <l>|time <h> <m>`,
  `clock-dismiss-timer`, `clock-show alarms|timers`, `a11y-dump`, `a11y-click <text> [#child id]`
  and `a11y-long` (click or long-click on Clock's screen, by text or description), `a11y-scroll
  fwd|back`, `a11y-home`, `a11y-lock`, `fsi [delay]` (a full-screen page test), `tcp-wifi <host>`
  (TCP bound to Wi-Fi, past a VPN), `ble-pi on|off` (a scan that wakes the app), `aware-auto
  <secs>` (Wi-Fi Aware with no adb, logging to `files/auto.log`), `wakelock on|off`,
  `cal-list`, `cal-use <id>`, `cal-watch [off]`, `cal-send`, `cal-clean` (needs `READ_CALENDAR`
  and `WRITE_CALENDAR`), `relay on routes=udp,bcast,hub,ble,aware peers=<ip>,…` / `relay off`,
  `quit`. See `Probe.run`. `am start -n alarmsync.probe/.Main --ez ask true` asks for all the
  runtime permissions at once.
- `data/`: the raw test data and device snapshots ([data/README.md](probe/data/README.md)).
- `session_record.py <transcript.jsonl> <out.md> --keep <old record> --hide
  <text>=<placeholder>…`: rebuilds the session record from a Claude Code transcript, with emails
  and the given names and addresses replaced. The record holds private data, so write it outside
  the repository.
- `permloop.sh <device> <out file> <seconds>`: records the text of each permission prompt shown.
  It uses `uiautomator`, so never run it during other tests.
- `hub.py`: the test hub on kaylee (UDP 47800, TCP 47801). It answers pings and forwards each new
  stop to every other device. `hub.py ctl ping|list|sil` drives it.

- Find the devices: `avahi-browse -t -r -p _adb-tls-connect._tcp`, then
  `adb connect <ip>:<port>`. The port changes whenever wireless debugging restarts.
- `watch.sh <device> <seconds> <name>`: every second, appends a snapshot to `log-<name>.txt`
  whenever something changed. A snapshot holds Google Clock's notifications, the next alarm,
  alarm-usage audio players, and the top activity.
- `summary.py log-<name>.txt [from] [to]`: one readable block per change (channel, flags, title,
  text, buttons, audio, top activity). `changes.py` gives the raw diffs instead.
- `relay.sh <deviceA> <deviceB> <seconds> DISMISS_TIMER|DISMISS_ALARM [am extras…]`: the
  stop-everywhere test by hand. When one device stops ringing while the other still rings, it sends
  the other the dismiss request. For alarms, add
  `--es android.intent.extra.alarm.SEARCH_MODE android.next`.
- `silence.sh <seconds> <device>...`: the "Stop silences everything" test by hand. When anything
  stops ringing on any device, it silences everything still ringing everywhere: one dismiss request
  per device per round, rounds a second apart.
- `ringcheck.py log-*.txt`: checks the ringing rule (the `FOREGROUND_SERVICE` flag) against every
  recorded snapshot, using alarm-usage audio as the truth. It prints any disagreements.
- Creating test items needs the user's go-ahead, because they ring. For example:
  `adb shell am start -n com.google.android.deskclock/com.android.deskclock.HandleSetApiCalls -a
  android.intent.action.SET_TIMER --ei android.intent.extra.alarm.LENGTH 180 --es
  android.intent.extra.alarm.MESSAGE probe --ez android.intent.extra.alarm.SKIP_UI true`
  (alarms: SET_ALARM with `HOUR` and `MINUTES` instead of `LENGTH`).

[AlarmManager.getNextAlarmClock]: https://developer.android.com/reference/android/app/AlarmManager#getNextAlarmClock()
[NotificationListenerService]: https://developer.android.com/reference/android/service/notification/NotificationListenerService
[AlarmClock]: https://developer.android.com/reference/android/provider/AlarmClock
[AlarmClock]: https://developer.android.com/reference/android/provider/AlarmClock#ACTION_SET_ALARM
[HandleApiCalls.kt]: https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/HandleApiCalls.kt
[FetchMatchingAlarmsAction.kt]: https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/FetchMatchingAlarmsAction.kt
[AlarmStateManager.kt]: https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/alarms/AlarmStateManager.kt
[background starts]: https://developer.android.com/guide/components/activities/background-starts
[restricted settings]: https://support.google.com/android/answer/12623953
[AudioService.java]: https://android.googlesource.com/platform/frameworks/base/+/refs/heads/main/services/core/java/com/android/server/audio/AudioService.java
[local network permission]: https://developer.android.com/privacy-and-security/local-network-permission
[MulticastLock]: https://developer.android.com/reference/android/net/wifi/WifiManager.MulticastLock
[package visibility]: https://developer.android.com/training/package-visibility
[TimerModel.kt]: https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/data/TimerModel.kt
[Notification.Action.Builder]: https://developer.android.com/reference/android/app/Notification.Action.Builder#setAuthenticationRequired(boolean)
[Doze]: https://developer.android.com/training/monitoring-device-state/doze-standby
[SystemClock]: https://developer.android.com/reference/android/os/SystemClock
[work profiles]: https://developer.android.com/work/managed-profiles
[AlarmManagerService]: https://cs.android.com/android/platform/superproject/+/main:frameworks/base/apex/jobscheduler/service/java/com/android/server/alarm/AlarmManagerService.java
[AccessibilityNodeInfo]: https://developer.android.com/reference/android/view/accessibility/AccessibilityNodeInfo#getChecked()

[Samsung background limits]: https://dontkillmyapp.com/samsung
