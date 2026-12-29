# Test data

The raw data behind [LESSONS.md](../../LESSONS.md), kept so that a different design can be checked
against what the devices actually did without testing again. LESSONS.md holds the conclusions;
this folder holds the evidence.

- **Devices:** Pixel 7 Pro and Galaxy Tab S9, both Android 17 (API 37) and Google Clock 9.3
  (1033234942). Builds are in `devices/<device>/build.txt`.
- **Hub:** kaylee.
- **Recorded:** 2026-12-25 to 2026-12-28.
- **Times:** UK time, which is UTC in December. Each device's log is stamped by that device's own
  clock: the Pixel ran about 0.45 s fast and the Tab 0.04–0.09 s fast on 2026-12-27, and 1.65 s
  and 0.18 s fast on the morning of 2026-12-28.
- **Privacy:** email addresses are replaced by `<account-N>`, the home Wi-Fi's name by
  `<wifi-name>` and its router's address by `<router-bssid>`. Bluetooth addresses are kept: they
  are random and change every few minutes. The logs contain only Google Clock's notifications and
  screens, plus the names of a few other apps that were in front. In `clock-screens/`, the
  labels of the owner's own alarms are replaced by `<label>`; their times are kept.

## What is here

| Path | What it holds | Covers |
|---|---|---|
| The session record (private, not in the repository) | Every shell command run in the investigation, with its full output, and the user's own messages reporting what they did on the devices (including those sent while a command ran), in order. It holds the owner's private data (other projects, installed apps, hardware serials), so it is kept outside the repository. Rebuild it with `../session_record.py` | 2026-12-25 15:48 to 2026-12-27 13:11 |
| `watch/` | `watch.sh` snapshots, one per change, roughly every second: Clock's notifications, the next alarm, alarm-usage audio players and the top activity | four stop-everywhere tests, 2026-12-27 08:13–09:00 |
| `app-logs/asp-*.log` | The probe app's log (logcat tag `ASP`) on each device | 2026-12-27 09:38–11:34 |
| `app-logs/asp-*-afternoon.log` | The same, for the afternoon's tests (the Tab's only up to 12:33) | 2026-12-27 12:32–13:09 |
| `app-logs/hub.log`, `hub-afternoon.log` | `hub.py` on kaylee | 2026-12-27 09:34–10:22, 12:33–12:37 |
| `app-logs/system-pixel-afternoon.log` | The Pixel's system log, filtered to Clock, audio focus, the probe and background-start blocks | 2026-12-27 12:38–13:09 |
| `app-logs/release-rollout.log` | kaylee's journal and both devices' app logs as build 29974456 went to every device at once, then the first release build, 29974459, went to the Tab first and to the Pixel 5 minutes later | 2026-12-28 14:18–14:28 |
| `app-logs/long-label-test.log` | A 100-character label (accents, ⏰, 😀) armed from kaylee as a house alarm: each device's Clock kept it whole with its copy's tag, and each copy was deleted by searching for that exact label | 2026-12-28 15:06–15:08 |
| `app-logs/play-protect-installs.log` | Every install of the app the Tab's log held, and the Pixel's of 29974490: five with adb, none asked about; seven the app made itself, six of which brought up a Play Protect dialog (the three whose verdicts the log still held, its prompt to scan the app) | 2026-12-28 12:12–14:53 |
| `app-logs/permission-prompts.txt` | The text of each permission prompt, read off the screen by `uiautomator` | 2026-12-27 12:45 |
| `app-logs/step1-pixel.log`, `step1-tab.log` | The step 1 app's log (tag `alarm-sync`) and its crashes: first starts in the background, the `CHANGE_WIFI_STATE` crash, then Wi-Fi Aware finding the other device | 2026-12-27 14:42–14:46 |
| `app-logs/step1-test-pixel.log`, `step1-test-tab.log` | The step 1 ringing tests: each device's log filtered to `alarm-sync`, Clock and audio focus (stop by hand on the Pixel at 15:07, on the Tab at 15:10, STOP ALL from the locked Pixel at 15:14) | 2026-12-27 15:04–15:16 |
| `clock-screens/step2-*.txt` | Clock's screens for step 2, read by the probe app's accessibility service and decoded: alarm cards for one-time and repeating alarms and ten day sets (`step2-cards`), the editor on each device (`step2-editor-*`), the Upcoming notification's fields (`step2-upcoming`), "Dismiss alarm" on it (`step2-dismiss-upcoming-pixel`), pausing and scheduling (`step2-pause-schedule-pixel`), and the cleanup | 2026-12-27 21:00–21:52 |
| `app-logs/step1-test-pixel-lockscreen.log` | The Pixel's power and keyguard lines around the STOP ALL tap on its lock screen | 2026-12-27 15:13:55–15:14:12 |
| `app-logs/step1-test-kaylee-watch.log` | `alarm-sync watch` on kaylee during the same tests | 2026-12-27 15:04–15:16 |
| `app-logs/step1-ring-broadcast.log` | A one-time alarm rung on the locked Pixel: its packet filter's mode and counters before, during and after the ring (Wi-Fi name and router address left out), kaylee's and the Pixel's logs, and every packet on kaylee, decoded | 2026-12-27 16:48:44–16:52:12 |
| `app-logs/step1-quiet-idle.log` | Every alarm-sync packet on kaylee for 15 minutes with the group idle, decoded: none but four checks from the Tab's app at 16:15 | 2026-12-27 16:06:42–16:21:42 |
| `app-logs/step1-quiet-ping-before.log`, `step1-quiet-ping.log` | Every alarm-sync packet on kaylee during one `alarm-sync ping` each, decoded (no hardware addresses): before and after reports were gathered for 0.5 s; in the second the Pixel was in deep Doze | 2026-12-27 16:03:40, 16:06:25 |
| `app-logs/step1-minwake-ring.log` | A one-time alarm rung on both locked devices at once and stopped by hand on the Tab (`probe/ringtest.sh`): both devices' ringing state and the app's badge count each second, both apps' logs, the Tab's record of the notification being cleared, and every packet on kaylee, decoded | 2026-12-27 19:30:15–19:36:15 |
| `app-logs/minwake-deploy.log` | Every alarm-sync packet on kaylee, decoded, as the minimal-wake rebuild was deployed: kaylee's peer restarted, then two installs on each phone. Shows the start-up window in which the Pixel still announced the work profile's `tun1`, fixed by the second build | 2026-12-27 17:54:57–17:59:21 |
| `app-logs/minwake-idle-ping.log` | The same capture: `alarm-sync status`, 5 min 39 s with no packet at all, then one `alarm-sync ping` with the Pixel in deep Doze; ends with both commands' output | 2026-12-27 17:59:21–18:05:01 |
| `app-logs/minwake-apps.log` | Both apps' own logs over the same period: the old app's Wi-Fi Aware rediscoveries every 20–60 s, then the networks each new app names (`tun2, wlan0` on the Pixel, `wlan0` on the Tab) | 2026-12-27 17:44–18:07 |
| `app-logs/step1-kaylee-first-run.log`, `step1-kaylee-service.log` | kaylee's peer: a 25 s trial with `alarm-sync status`, `stop` and `watch` against it, then the installed service | 2026-12-27 14:21, 14:41– |
| `app-logs/step2-first-morning-alarm.log` | Both apps' own logs from 00:00: an 08:00 alarm armed by hand on the Pixel at 00:02, copied to the Tab, rung on both at 08:00 and stopped by hand on the Pixel; the Tab pressed Stop on its copy. With the clock offsets measured at 08:22 | 2026-12-28 00:00–08:22 |
| `app-logs/unreached-kaylee.log` | "Can't reach kaylee": kaylee's peer stopped twice for about 75 s, each device's status notification (this app's title and text only) during and after, both apps' logs and kaylee's journal | 2026-12-28 08:24–08:32 |
| `app-logs/self-update-first-tests.log` | Self-update from peers, first device tests: kaylee fetching a build from the Pixel, four published builds (29974147, 29974149, 29974159, 29974186) spreading to both devices, the Pixel's one unattended install (09:08), Android asking the Tab for a tap without "Install unknown apps", the double install a core bug caused (fixed), Play Protect's warning verdict on both devices (the Pixel rejecting it when nobody answered), and the owner's "Install anyway" on the Tab landing on a session the app had abandoned (fixed). Android's installer and verifier lines only, filtered from logcat; kaylee's journal and both apps' logs | 2026-12-28 09:07–10:04 |
| `banking-app-trigger-test.md` | Which part of Alarm Sync makes the banking app refuse to start: steps 1–9, the owner opening the banking app after each (nothing, "Install unknown apps", notification access, the accessibility service, the service on only while Clock is in front, Clock requests from the background), with the usage events and app logs that time each step | 2026-12-28 10:16–11:00 |
| `app-logs/group-key-install.log` | Installing the build with the case-insensitive group key on all three at once: kaylee's new peer up first, each device's old build reading its hello as "in another group" and dropping kaylee, the new builds not linking, then `alarm-sync ping` bringing both links back. kaylee's journal and both apps' logs | 2026-12-28 11:38–11:43 |
| `battery/2026-12-28-app-use.txt` | The app's own battery and network use on both devices from Android's battery stats and network history (only the app's lines, Wi-Fi names removed); the Tab's counters read twice a minute apart; the builds kaylee fetched from the Tab; and the work profile VPN's wake lock that kept the Pixel awake | 2026-12-28 13:53–13:58 |
| `app-logs/swipe-stop-test.log` | Swipe right to stop one device: probe-s1 rung on both, stopped on the Tab from the Pixel's app, the Pixel stopped by hand; the swipe acting three times; Android ending the app as its notifications were turned off. Both apps' logs and kaylee's journal, and the devices' kill lines from logcat | 2026-12-28 12:16–12:23 |
| `app-logs/aware-no-router-*.log` | The self-running Wi-Fi Aware test (`aware-auto 900`, the app's `files/auto.log`) | 2026-12-27 11:53:59–12:00:41 |
| `devices/<device>/` | Read-only snapshots, see below | 2026-12-27 12:12 |

The private session record is the only raw record of results from before 09:38 on 2026-12-27, when
streaming the app's log to files began. For example:
- the first LAN tests and the failures without `ACCESS_LOCAL_NETWORK` (09:35);
- broadcast, multicast and mDNS, with and without a multicast lock (09:36–09:38);
- the Bluetooth and Wi-Fi Aware capability readouts (09:17 and 09:36);
- the forced deep-sleep runs (09:43–09:45);
- every adb `dumpsys` readout of the earlier tests.

Search it by time or by keyword: each entry is headed `## <time> UTC: <what it did>`.

## The tests, and where each one's data is

| When (2026-12-27) | Test | Result in LESSONS.md | Data |
|---|---|---|---|
| 08:13–08:23 | First real rings: one alarm on each device (`probe-pixel`, `probe-tab`), stopped by hand | ringing notification, audio | `watch/…0813…`, record |
| 08:24–08:30 | Timers `probe-t1`, `probe-t2`; relay matching the label: **failed**, the Tab rang on | Mistakes: matching the label | `watch/…0813…`, record |
| 08:32–08:35 | Timer `probe-t3`, relay retest: passed | "Stop everywhere works" | `watch/…0813…`, record |
| 08:39–08:44 | Alarm `probe-a1`, the Tab locked with its screen off | "…locked tablet with its screen off" | `watch/…0839-a1…` |
| 08:48–08:53 | Alarm `probe-a2` and timer `probe-t4` at once: **failed** (ringing told by channel) | Mistakes: recognising ringing by channel | `watch/…0848-a2-t4…` |
| 08:56–09:00 | Alarm `probe-a3` and timer `probe-t5`, rerun with the flag rule: passed | "Stop silences everything: passed" | `watch/…0856-a3-t5…` |
| 09:35–09:46 | Routes: UDP/TCP with and without the local network permission, broadcast, multicast, mDNS, the kaylee link, Bluetooth advertising and L2CAP, Wi-Fi Aware; forced Doze on each device; clocks | the route table and the bullets after it | record; `asp-*.log` from 09:38; `hub.log` |
| 09:39–09:42 | Alarm `probe-a4`, relay on every route; the user stopped the Pixel | "End to end, every route at once" | `asp-*.log`, `hub.log` |
| 10:19–10:20 | Every route again, with a work VPN connected on the Tab | "A work VPN on the Tab doesn't affect the app" | record, `asp-*.log`, `hub.log` |
| 10:20–10:22 | Timer `probe-t6`, Bluetooth-only relay; the user stopped the Tab | "End to end, Bluetooth only" | `asp-*.log` |
| 10:29–10:43 | Google Calendar as a route, both ways | "Google Calendar sync is far too slow…" | `asp-*.log`, record |
| 11:20–11:34 | Arming: Clock requests from the background, the user's changes by hand on the Pixel, accessibility readouts, timers controlled from notifications (`probe-arm1`–`3`, `probe-t7`–`t9`) | "Seeing and setting alarms and timers" | `asp-*.log`, record |
| 11:53–12:00 | Wi-Fi Aware with both devices off the router (11:55–12:00) | "Wi-Fi Aware with no router works steadily" | `aware-no-router-*.log` |
| 12:12–12:20 | Device snapshots; what a sideloaded alarm app would be granted | "What Android allows another app" | `devices/`, record |
| 12:32 | Bluetooth waking the probe after `quit`, with its process dead | "A Bluetooth scan … revives a dead app" | `asp-*-afternoon.log` |
| 12:32–12:33 | Full-screen page from a silent notification, both devices locked | "A sideloaded app is allowed full-screen alarm pages…" | `asp-*-afternoon.log` |
| 12:33–12:38 | Binding to Wi-Fi past a VPN: NordVPN, then Tailscale; Tailscale's routes | "Android runs one VPN…" | `asp-pixel-afternoon.log`, `hub-afternoon.log`, record |
| 12:38–12:40 | Repeating alarms `probe-rep1`, `probe-rep2`: reading, removing by request, switching off and deleting on Clock's screen | "Clock 9.3 sets an alarm's label…", "DISMISS_ALARM on a repeating alarm", "The app can do anything to an alarm on Clock's screen" | `asp-pixel-afternoon.log` |
| 12:40 | Label search (`probe-x`, `probe-xy`) and removal with no search mode (`probe-x2`, `probe-x3`) | "Label search matches exactly", "DISMISS_ALARM with no search mode" | `asp-pixel-afternoon.log` |
| 12:41–12:42 | A timer started on Clock's screen; three timers (`probe-m2`, `probe-m3`); pausing one; reset; deleting | "Timers handled entirely inside Clock…", "Several timers share one notification" | `asp-pixel-afternoon.log` |
| 12:42–12:43 | The stopwatch | "The stopwatch's notification never looks like a ring" | `asp-pixel-afternoon.log` |
| 12:44–12:45 | Permission prompts, all six permissions asked at once | "Six runtime permissions take two prompts" | `permission-prompts.txt`, `asp-pixel-afternoon.log` |
| 12:46–12:56 | Clock requests blocked as background starts, traced to `uiautomator`; the exemption after a kill (`probe-bal`) | Mistakes: running `uiautomator dump`; "The accessibility exemption survives the app being killed" | `system-pixel-afternoon.log`, `asp-pixel-afternoon.log` |
| 12:49 | Alarm `probe-s1`, Pixel unlocked, snoozed on the heads-up notification; snooze ended with "Dismiss alarm" | "Snooze" | both afternoon Pixel logs |
| 12:52 | Alarm `probe-s2`, Pixel locked, snoozed on the full-screen page | "Locked, Clock opens its full-screen alarm page" | both afternoon Pixel logs |
| 12:54 | Alarm `probe-s3`, Pixel locked, stopped on the full-screen page | the same | both afternoon Pixel logs |
| 13:02–13:03 | Alarm `probe-d1` left alone, Clock's "Silence after" at 1 minute | "Clock's 'Silence after' ends an alarm by itself" | both afternoon Pixel logs |
| 13:04–13:06 | Timer `probe-e1` left ringing for 2 minutes, then stopped by the probe | "Timers ignore 'Silence after'" | both afternoon Pixel logs |
| 13:07–13:09 | Checking for leftovers: the whole alarm list scrolled, and the timers tab | — | `asp-pixel-afternoon.log` |
| 21:00–21:12 | Probe alarms made by `SET_ALARM` on both devices (`probe-up`, `probe-today`, `probe-multi`, an unlabelled one, `probe-d1`…`probe-d10` on the Pixel), and their cards read | "Clock's list names a repeating alarm's days" | `clock-screens/step2-cards.txt`, `step2-upcoming.txt` |
| 21:13–21:18 | The Pixel's editor: a day ticked then Back, ticked then Save, an unlabelled alarm, Delete and Undo | "The editor keeps a change only on Save", "Save and Delete clicks are not reported" | `clock-screens/step2-editor-pixel.txt` |
| 21:23 | "Dismiss alarm" pressed on `probe-up`'s Upcoming notification on the Pixel | "Dismissing an API-made one-time alarm ahead deletes it" | `clock-screens/step2-dismiss-upcoming-pixel.txt` |
| 21:31–21:34 | The Tab's editor, in 12-hour form; "Pause alarm" opened and cancelled | the same as the Pixel's editor | `clock-screens/step2-editor-tab.txt` |
| 21:43–21:47 | `probe-d1` paused for two days; `probe-d2` scheduled for a date | "A paused alarm's card looks the same", "A scheduled alarm is a one-time alarm" | `clock-screens/step2-pause-schedule-pixel.txt` |
| 21:34–21:52 | Every probe alarm deleted through its editor; the probe's access withdrawn | — | `clock-screens/step2-cleanup.txt` |
| 12-28 00:01–00:28 | `probe-d1`, deleted at 21:48, read from the same Clock process's list at 00:01 and shared; gone once Clock was swiped away | "Clock keeps a deleted alarm's card in its view tree" (LESSONS.md, "After installing steps 3 to 5") | `clock-screens/stale-card-pixel.txt` |
| 12-28 00:02–08:00 | The owner's own 08:00 alarm, armed on the Pixel, copied to the Tab, rung on both and stopped by hand on the Pixel | "A synced alarm worked end to end" (LESSONS.md, "2026-12-28 morning") | `app-logs/step2-first-morning-alarm.log` |
| 12-28 08:25–08:32 | kaylee's peer stopped twice for about 75 s, with both devices at home | the "Can't reach kaylee" entry (same section) | `app-logs/unreached-kaylee.log` |
| 12-28 09:07–10:04 | Builds published on kaylee with `app/publish.sh`; the devices fetch and install them unattended. Rings nothing | "Self-update from peers, Play Protect and a banking app" | `app-logs/self-update-first-tests.log` |

## Reading it

- Snapshot logs: `../summary.py <file.txt.gz> [from] [to]` gives one readable block per change.
  `../changes.py` gives the raw differences. `../ringcheck.py <files>` checks a ringing rule against
  every snapshot, using alarm audio as the truth. All three read `.gz` files directly.
- App logs: one line per event, `MM-DD HH:MM:SS.mmm I/ASP (pid): <event>`. Useful patterns:
  - `RING START` / `RING END`, `PRESSED`, `CLOCK POSTED` / `CLOCK REMOVED reason=`: Clock's
    notifications and the app's presses;
  - `SIL <device>:<seq> via <route>`: a stop arriving, with its delay, marked `FIRST` on the
    route that won;
  - `PONG from <device> … rtt= offset=`: round trips and clock offsets;
  - `a11y tap`, `a11y|`: the accessibility readouts;
  - `NEXT ALARM`: changes to the next alarm.
- `devices/<device>/`:
  - `build.txt`: selected build properties;
  - `google-clock-package.txt`: Clock's components, intent filters and permissions
    (`dumpsys package`);
  - `google-clock-channels.txt`: Clock's notification channels, with their importance and sound;
  - `google-clock-appops.txt`: Clock's app ops;
  - `time_detector.txt`: time-sync settings, including the 2 s and 100 ms correction thresholds;
  - `deviceidle.txt`: Doze settings and the exemption list;
  - on the Tab, `samsung-clock-package.txt.gz`: Samsung Clock, in case it is ever supported.

## Not kept

- **Other projects' files**, which keep their own licenses. A copy of each, as fetched on
  2026-12-25 (`FetchMatchingAlarmsAction.kt` on 2026-12-27), is in `probe/data/sources/` on
  kaylee, outside git. From upstream:
  - AOSP DeskClock (Apache 2.0), the sources LESSONS.md cites: `HandleApiCalls.kt`,
    `FetchMatchingAlarmsAction.kt`, `alarms/AlarmStateManager.kt`,
    `alarms/AlarmNotifications.kt`, `provider/AlarmInstance.kt`, `data/TimerModel.kt` and
    `data/TimerNotificationBuilder.kt` under
    https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/src/com/android/deskclock/
    and its manifest, which is AOSP's, not Google Clock's (Google Clock's real components are in
    `devices/*/google-clock-package.txt`):
    https://android.googlesource.com/platform/packages/apps/DeskClock/+/refs/heads/main/AndroidManifest.xml
  - AOSP's `AudioService.java` (Apache 2.0):
    https://android.googlesource.com/platform/frameworks/base/+/refs/heads/main/services/core/java/com/android/server/audio/AudioService.java
  - The manifests of the apps examined for the first question (which installable app could let
    mobimux set alarms):
    - Fossify Clock (GPL-3.0): https://github.com/FossifyOrg/Clock/blob/main/app/src/main/AndroidManifest.xml
    - Home Assistant (Apache 2.0): https://github.com/home-assistant/android/blob/main/app/src/main/AndroidManifest.xml
      and https://github.com/home-assistant/android/blob/main/common/src/main/AndroidManifest.xml
    - HTTP Shortcuts (MIT): https://github.com/Waboodoo/HTTP-Shortcuts/blob/develop/HTTPShortcuts/app/src/main/AndroidManifest.xml
    - Termux (GPLv3): https://github.com/termux/termux-app/blob/master/app/src/main/AndroidManifest.xml
    - Termux:API (GPLv3): https://github.com/termux/termux-api/blob/master/app/src/main/AndroidManifest.xml
- **The cloned prior-art app** (a Clock You fork): clone it again from
  https://github.com/0xConnorRhodes/android-clock. The copy examined was commit `fc63fbc3`, dated
  2026-12-24.
- **The devices' full logcat around each test:** only the excerpts in the private session record
  survive.
  The Pixel keeps only about 40 s of log.
