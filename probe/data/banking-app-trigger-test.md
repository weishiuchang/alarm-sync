# Which Alarm Sync permission makes the banking app refuse to start (2026-12-28)

The banking app refused to start on the Pixel about 09:50, naming Alarm Sync as "a download from
an unofficial app store". At that time Alarm Sync (installed over adb, debug-signed) held its
runtime permissions, notification access (since 2026-12-27 ~14:58), its Clock-only
accessibility service (since 2026-12-27 22:47) and "Install unknown apps" (since 2026-12-28
09:08). The owner had not opened the banking app since before Alarm Sync was installed.

Method: one change at a time over adb on the Pixel's personal profile (user 0); before each check
the owner swipes the banking app away from Recents, opens it, and reports what it shows. The banking
app is never touched over adb.

| Time | State on the Pixel | The banking app |
|---|---|---|
| ~09:55 | Alarm Sync uninstalled from user 0 by the owner. Still installed: the probe app (adb, holding nearby devices, notifications, Bluetooth, calendar, exact alarms; no notification access, no accessibility, no "Install unknown apps", no overlay) and, unknown to anyone, an Alarm Sync copy in the work profile (user 10, never launched). Wireless debugging on | opens |
| ~10:10 | Work-profile copy removed (`pm uninstall --user 10`) | opens |
| 10:16 | Step 1: Alarm Sync 29974186 installed (`adb install --user 0`), nothing granted, never opened | opens |
| 10:20 | Step 2: "Install unknown apps" allowed (`appops set alarmsync.app REQUEST_INSTALL_PACKAGES allow`); app not running | opens |
| 10:23 | Step 3: "Install unknown apps" back to default; notification access only (`cmd notification allow_listener alarmsync.app/alarmsync.app.ClockWatcher`), which starts the app (checked in `enabled_notification_listeners`) | opens |
| 10:26 | Step 4: notification access off (`cmd notification disallow_listener …`); the Clock-only accessibility service only (`settings put secure enabled_accessibility_services alarmsync.app/alarmsync.app.ClockScreen`, `accessibility_enabled 1`); Android bound it | **refuses** |
| 10:24 | Step 4b: accessibility off again (`settings delete secure enabled_accessibility_services`, `accessibility_enabled 0`); nothing granted | opens (checked within step 5) |
| 10:35 | Step 5: build 29974234, whose `ClockAccess` turns the service on only while Clock is in front or a request is sent. Granted: `WRITE_SECURE_SETTINGS` (`pm grant`), usage access (`appops set … GET_USAGE_STATS allow`), notifications, notification access; no group. Service off | opens |
| 10:37–10:38 | Step 6: the owner opened Clock, went home, opened the banking app (twice). App log: `clock access on` 10:37:13.80 (Clock's alarm cards read 0.45 s later), `off` 10:37:29.58; `on` 10:38:04.86, `off` 10:38:31.12, the launcher's `ACTIVITY_RESUMED` logged in the same second. The banking app started 10:37:53 and after 10:38:34, both times with the service off. Android showed no notice about the accessibility service | opens |

**Accessibility is the trigger.** A sideloaded Alarm Sync with "Install unknown apps" allowed, or
with notification access, or with neither, leaves the banking app alone; its Clock-only
accessibility service on its own makes the banking app refuse. The banking app took no account of
the service watching Clock only (`packageNames`).

Accessibility services on the Pixel (user 0) at the time, all off: Google's (Accessibility Menu,
Switch Access, Voice Access, TalkBack, Select to Speak), Alarm Sync's, the probe's, a dictionary app's
`ScreenContentCaptureService` (installed by Google Play; every event type, every app,
`canRetrieveWindowContent`, `canTakeScreenshot`, `flagRetrieveInteractiveWindows`, no
`isAccessibilityTool`), and a bank's co-browsing service (installed by Google Play).
| 10:44 | Step 7: the banking app open on its logon screen (`LogonActivity`, resumed 10:44:34); the probe's Clock-only accessibility service turned on over adb at 10:44:36.5 (bound within 2 s), off at 10:44:51.9, standing in for Alarm Sync's service coming on for a request from the background. Watched by script (`dumpsys activity activities`, `dumpsys usagestats`) | **The banking app switched to its `RaspActivity` at 10:44:38**, 1.5 s after the service came on, and was still on it after the service went off |

**The banking app checks while it is open, not only as it starts**: an accessibility service coming
on while the banking app is in front makes it show its protection screen within 2 s, and it doesn't
leave that screen when the service goes off again.

The owner confirmed: the banking app started fine, then showed its warning page and refused to go
on.

| Time | State on the Pixel | The banking app |
|---|---|---|
| 10:47 | Step 8: the probe given "Display over other apps" (`appops set alarmsync.probe SYSTEM_ALERT_WINDOW allow`), the other way Android lets an app start Clock from the background (LESSONS.md); no accessibility service on; the probe's process idle since step 7 | opens |

The probe's "Display over other apps" went back to default afterwards (10:50).

## Step 9: requests from the background while the banking app is open (build 29974251)

Build 29974251 sends background requests under "Display over other apps" and turns the service on
only while Clock is in front. The owner rejoined the Pixel to the group at 10:54 and had the banking
app open (logged in, on its dashboard). On kaylee: `alarm-sync alarm 15:55 --label
probe-h1` at 10:55:32 (item `lpb`), `alarm-sync delete lpb` at 10:56:07; the banking app's screen
recorded every 0.5 s (`dumpsys activity activities`). Times by each device's own clock (the Pixel's
about 1.5 s ahead).

| Time | What happened | The banking app |
|---|---|---|
| 10:55:34 | The Pixel set its copy ("clock: set 15:55 \"probe-h1 ·lpb\""): Clock's `HandleSetApiCalls` came and went, nothing shown | stayed on its dashboard |
| 10:56:09 | The Pixel removed its copy (DISMISS_ALARM, label search): Clock's `HandleApiCalls`, then **Clock's main screen (`DeskClock`) came to the front over the banking app**, and stayed. The service came on (`clock access on` 10:56:09.99), as Clock was in front | in the background |
| 10:57:44 | The owner left Clock; `clock access off` 10:57:44.97 | |
| 10:57:45 | The banking app came back to the front | **`RaspActivity`: refused** |
| 10:57:54 | The owner started the banking app again | opens (logon, then dashboard 10:58:02) |

The Tab did the same: each DISMISS_ALARM (10:56:08, 11:00:29) was followed by `DeskClock` coming
to the front. SET_ALARM shows nothing.

**A removal sent with DISMISS_ALARM opens Clock's screen, and the banking app, even in the
background, takes note of the accessibility service that comes on with it.**

