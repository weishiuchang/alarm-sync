# Alarm Sync

Arm an alarm on one device and the devices with you ring for it too; stop it on one, and they all
stop. It works through Google Clock: you keep setting alarms and timers in Clock as usual.

All five steps are built (see DESIGN.md, "Building it"): stopping everywhere, alarms in sync,
timers in sync, the `alarm-sync` command, and snoozing everywhere. Stopping everywhere, alarms
in sync and the command have worked on the devices; timers and snoozing haven't been tried there
yet. Your agents can use it too, from kaylee or another computer at home (see "From your agents"
below).

## Setting it up

1. Build and install the app on each phone or tablet:
   ```bash
   app/build.sh
   adb install -r --user 0 app/build/outputs/apk/release/alarm-sync-release.apk
   ```
   `--user 0` keeps it out of a work profile: without it, adb installs into every profile on
   the phone.
2. Open **Alarm Sync** and allow the two prompts: nearby devices (which lets it use your Wi-Fi),
   then notifications. Notifications are optional: the app's only one says "Running in the
   background", as Android requires.
3. Turn on its notification access: tap **FIX** on "Notification access is off", and Settings
   opens at the right page. An app installed from a downloaded APK first needs **Allow
   restricted settings** on its App info page.
4. Grant its **Clock access** once, from the computer:
   ```bash
   adb shell pm grant alarmsync.app android.permission.WRITE_SECURE_SETTINGS
   ```
   The app then turns on its accessibility service, which sees only Google Clock, just while
   Clock is open, and off again when you leave Clock. Apps that refuse to run beside an
   accessibility service, as some banking apps do, keep running.
5. Tap **FIX** on each of "Usage access is off" (so the app knows when Clock is open) and
   "Display over other apps is off" (so it can set alarms in Clock from the background; it draws
   nothing).
6. Type the group name, for example "Home Alarms". Use the same name on every device; capitals
   don't matter.
7. Open Google Clock's alarm list once, so the app sees the alarms you already have armed.
8. On kaylee, run the always-on helper, which links the devices whether they are home or away:
   ```bash
   peer/install.sh "Home Alarms"
   ```
   Running it again later updates the helper and keeps its group: to move kaylee, see **Moving
   kaylee** under [Using it](#using-it).

**Setup** in the app's ⋮ menu shows anything still missing, with a FIX button. **Unrestricted
battery use** there keeps the app from being held back in the background, and **Install
updates** lets the update button install a new build without Android asking you (see
**Updating** below).

## Using it

- **Arm, disarm, change or delete alarms in Clock as usual.** Each device with you gets a copy of
  your armed alarms, made a day before each ring and labelled with its label and a dot, for
  example "Wake up ·", or "Alarm ·07:00" for an alarm without a label. A copy is a one-time alarm,
  so a repeating alarm shows on the other devices as its next ring only. Switching a copy off disarms the alarm everywhere; changing its time, label
  or days changes the alarm everywhere. A copy whose days you tick turns back into a one-time
  copy within a second, while the alarm repeats on those days.
- **"Pause alarm" in an alarm's editor** pauses it on every device. Open the editor of an alarm
  you paused before installing the app, so that the others learn of it.
- **"Dismiss alarm" on Clock's "Upcoming alarm" notification** skips that ring on every device. A
  one-time alarm is disarmed everywhere.
- **An alarm's label is its name, and only one alarm has each name.** A second alarm you make
  with a label already in use, on any device, replaces the first: the alarm moves to the new one's
  time and days, and the old one is switched off while Clock is open.
  Alarms without a label work the same way by their time: there is one for each time.
- **Start, pause, resume, add a minute to, reset or delete timers in Clock as usual.** Each
  device with you runs a copy, labelled the same way, for example "Pasta ·", or "Timer ·10:00" for
  a 10-minute timer without a label, and it does the same. Delete a copy and your timer is deleted
  too; reset it and your timer stays reset in Clock's list. A second timer with a label in use, or without a
  label and of a length in use, replaces the first.
- **The app's screen lists the shared alarms and timers**, with the device each belongs to and
  whether each other device holds its copy: "on Tab S9 ✓", "on Tab S9?" (not confirmed yet),
  "on Tab S9 from Thu" (copies come a day before each ring), or "not shared with Tab S9" (apart,
  or syncing off). An alarm changed somewhere other than its own
  device (by the command, say) also shows its own device with "?" until that device's Clock has
  it.
- **Stop a ring in Clock as usual.** Every device together with this one goes quiet within about
  a second.
- **Snooze a ring in Clock as usual.** Every device together with this one goes quiet, and they
  all ring again at the snooze's minute. Ending the snooze early ("Dismiss alarm" on Clock's
  "Snoozed alarm" notification), switching off its copy on another device, or switching off the
  alarm, ends it everywhere.
- **STOP ALL** appears on the app's screen while anything rings.
- **Together** (●) means the devices hear each other directly, on the same Wi-Fi. ◐ is reachable
  but apart (for example over Tailscale from elsewhere); ○ is not heard. Devices apart never
  silence each other.
- **The device list shows each device as it was when last heard**, and when that was. To save
  battery, the devices say nothing to each other until something happens: a ring, a stop, a
  device joining. **PING** asks every device to answer now; one that doesn't shows as not heard.
- **Swipe a device right to stop whatever rings on it**, and on no other device: together or
  apart, whether the app noticed the ring or not. If nothing rings there, nothing happens. Your
  own device's row stops only this device.
- **A ringing device that is apart** also shows its own STOP: the kitchen timer when nobody is
  home.
- **The sync button** (top right) turns syncing off on this device only. It then neither stops
  others nor is stopped by them, and the copies leave both ways. Tap it again to turn syncing back
  on.
- **Away from home**, a phone keeps only its own alarms: the house's copies leave it 5 minutes
  after you go, and come back when you return. The phone's copies leave the house's devices the
  same way, and nothing rings or stops across. With Tailscale off, the phone sends nothing home
  and says nothing about it. With Tailscale on, kaylee still reaches it, so your agents and
  `alarm-sync` can see and set its alarms.
- **Swipe a device left to forget it** on every device in the group, for one that is gone for
  good, such as a phone that was reset. A reinstalled app comes back as the same device, once
  you type the group name again. Alarms it made that another device has as its own in Clock carry on
  as that device's, so their copies stay; its other alarms and timers go. A device forgotten while
  still about comes back as soon as it is heard. **FORGET** in its details does the same.
- **Tap a device** for its details, or to **Block** it (it stays out, on every device, until
  unblocked under ⋮ › Blocked devices).
- **Tap Alarm Sync** in the title bar (or ⋮ › About) for what the app is for, its build, and
  this device's id.
- **The update button** (a phone with an arrow) takes ⋮'s place while kaylee has a newer build:
  see **Updating** below.
- **Tap the group name** to move this device to another group. Typing the same name in other
  capitals only changes how it is shown.
- **The app's screen says when something is wrong**: "Can't reach kaylee since 08:25" once kaylee
  has been out of reach for a minute while you are at home, or "Can't read Google Clock's
  notifications: has Clock changed?" after a Clock update.
- **The app's notification** only ever says "Running in the background", silently at the bottom
  of the shade, as Android requires of an app that works in the background. To hide it, touch and
  hold it and turn off **Running in the background**.

On kaylee:

```bash
alarm-sync group                  # the group kaylee is in
alarm-sync group "Upstairs"       # move kaylee to another group
alarm-sync status                 # the group as last heard: devices, rings, alarms and timers
alarm-sync ping                   # ask every device to answer, then show the group
alarm-sync watch                  # one JSON line per change, until Ctrl-C
alarm-sync stop                   # stop every ring on the devices together
alarm-sync stop --device "Tab S9" # stop whatever rings on one device, together or not
alarm-sync forget 5pix9x          # forget a device for good, on every device; name or id

alarm-sync alarm 06:45 --days mon-fri --name "Wake up"   # every device at home holds it
alarm-sync alarm 7:15am --name "Wake up"  # the same alarm, moved; its days stay
alarm-sync alarm 07:30 --days tomorrow    # no name: it is known by its time
alarm-sync off "Wake up"          # disarm; `on` arms it again, `delete` removes it
alarm-sync delete 07:30           # one without a name, by its time
alarm-sync timer 10m --name Pasta # also 90s, 1h30m, 10 min, 25:00; again restarts it
alarm-sync pause                  # the only timer; or `pause Pasta`, `resume`, `cancel 10m`
```

Where two devices share a name, give the id: `alarm-sync status` doesn't show device ids, but
the error from `stop --device` or `forget` lists them.

Each change says what the alarm or timer is now, which devices hold it and when it rings, for
example `alarm "Wake up" 06:45 mon,tue,wed,thu,fri: set on Pixel 7 Pro, Tab S9; rings 06:45
tomorrow`, after up to 10 seconds; a change also says what it was. Disarming or deleting says
what each device's Clock did, for example `alarm "Wake up" 06:45 mon,tue,wed,thu,fri: deleted;
still armed in Clock on Pixel 7 Pro, Tab S9 until 04:45 tomorrow (06:30 at the latest), or until
Clock is opened there`: a device with Clock closed takes the alarm out before it would ring (see
"A copy that should go" under Limits). Times are in kaylee's time zone, as `06:45`, `6:45 am` or
`7pm`. `--days` takes `once`, `today`, `tomorrow`, `daily`, `weekdays`, `weekends`, or days such
as `mon-fri` or `mon,wed,fri`; without it, a new alarm rings once, and an alarm changed keeps its
days. A name can't read as a time, a length, `today`, `tomorrow` or `once`, or have `·` in it.
The command works only on kaylee, as the user that runs Alarm Sync's service there.

**Moving kaylee to another group** takes its own alarms and timers (the ones set for the whole
group) with it, and the devices still in the old group take their copies out of Clock. At home
the devices go on syncing with each other; one away from home hears nothing new until it is back
home. Move each device by tapping its group name.

**From your agents:** kaylee serves them Alarm Sync's tools, over MCP, at
`http://kaylee.local:47804/mcp/<group>`, with your group's name in place of `<group>` (a space
as `%20`; capitals don't matter), for example `http://kaylee.local:47804/mcp/Home%20Alarms`. On
kaylee itself, use `127.0.0.1` in place of `kaylee.local`. Your agents can then see the devices,
set, arm, disarm and delete alarms, run timers and stop rings, the way the command does: by
name, or by time (an alarm) or length (a timer) for one without a name. Setting a name in use
changes that alarm rather than adding another, so a repeated request does no harm. They can't
move kaylee to another group, and can set at most 20 alarms and timers a minute.
- **In mobimux:** Settings › Connections › **Another MCP server**, named `alarms`, with that
  address. It asks for no sign-in or passkey. Your agents reach it through mobimux, under the
  grants you choose there.
- **An agent by itself,** for example Claude Code:
  `claude mcp add --transport http alarms "http://kaylee.local:47804/mcp/<group>"`.
- **Another computer** reaches it only on your home Wi-Fi (or Tailscale). On a Mac, an agent
  started from Terminal may connect as it is, but mobimux started by launchd must be allowed
  local network access: allow it when macOS asks, or in System Settings › Privacy & Security ›
  Local Network.

**Updating.** Publish a new build to kaylee with `app/build.sh && app/publish.sh`. kaylee doesn't
announce it, so no phone wakes just for a build: each device hears of it the next time it hears
from kaylee anyway, when you ping from it, when its link to kaylee opens again (as it leaves or
comes home, or restarts), or when kaylee restarts. The update button (a phone with an arrow) then
takes the place of ⋮ in the app's title bar. Nothing is downloaded until you tap it: the tap
fetches the build from kaylee (about 4 MB, on whatever network the device is on, mobile data
included), installs it and restarts the app, with the button turning meanwhile. If something
rings or is due within 2 minutes, or Clock is busy, it says "Updates once nothing rings or is
about to" and installs after. If kaylee is out of reach it says "Can't reach kaylee for the new
build", and a download that fails shows "Couldn't get the new build from kaylee": tap again
later. Until you update, ⋮'s Blocked
devices and Setup are out of reach (About is still a tap on Alarm Sync in the title bar). Each
device updates only at its own tap, so you choose the order: the Tab first, say, so that a build
that breaks the app breaks only the Tab.

With **Install updates** (Android's "Install unknown apps" for Alarm Sync) allowed in Setup,
nothing else asks; without it, Android asks you to confirm. A reinstalled app has it off again.
Play Protect may warn about a build: tap **Install anyway**. On the Pixel it turns the build down
by itself if nobody answers within about 15 seconds. A build turned down stays on the button, and
the next tap installs it without downloading it again.
A build taken out of kaylee's folder is offered no more on a device that hasn't installed it, once
that device next hears from kaylee: ping from it before you update.
kaylee keeps the two newest builds.

To remove kaylee's helper: `systemctl --user disable --now alarm-sync`, then delete
`~/.config/systemd/user/alarm-sync.service` and `~/.local/bin/alarm-sync`.

## Limits

- **Only Google Clock** rings are seen and stopped, and only Google Clock's alarms are shared.
- **Changes made in Clock are seen while Clock is open and the device unlocked.** An alarm armed
  before the app started is shared once you open Clock's alarm list.
- **A change in an alarm's editor counts when you press Save**, and Delete there deletes it
  everywhere.
- **Some changes made on another device can only be made on Clock's screen**: deleting an
  alarm, switching off a repeating one, giving one other days, and deleting a copy ahead of
  time. If the device is unlocked, the app opens Clock's alarm list for a second or two to make
  them, then goes back to what you had open; if you tap Clock meanwhile, it stays. It does this
  at most 10 times an hour, and no more than once for the same change. On a locked device they
  wait until you next open Clock there, and meanwhile the alarm's rings are kept right.
- **Changing an alarm's time or label on another device** replaces it on its own device: the new
  one is set, and the old one deleted as above.
- **A copy that should go, on a locked device, stays in Clock's list for a while**, still armed:
  the app takes it out silently up to 2 hours before it would ring (with "Dismiss alarm" on
  Clock's "Upcoming alarm" notification), or as soon as you open Clock. The same goes for skipping
  a ring of your own alarm, and for the copies of a device that leaves home.
- **If "Upcoming alarm" notifications are off in Clock**, the app instead takes such a copy out 15
  minutes before it would ring, and Clock's alarm list comes up on screen for a moment. If a banking
  app that refuses accessibility services is open behind it, it then shows its warning when you go
  back to it; start it again and it works.
- **Deleting a copy** deletes the alarm on every device, its own included, as above.
- **Only English** is read: on a device set to another language, the app can't read Clock's
  screen, and says so.
- **Long names and labels are shortened** as the other devices show them: a device's name to 64
  characters, and an alarm's or timer's label to 100. A group's name can be up to 32 characters.
  With many timers ringing at once, the ringing list may shorten their labels further.
- **A snoozed alarm isn't changed until its snooze rings or ends.** A change made elsewhere
  meanwhile reaches it after.
- **Changing one timer of several from another device, with Clock closed:** if all of them are
  copies, the app resets them all and starts them again, which you may see. If one is your own,
  it is left alone: a right copy starts beside the wrong one, and the wrong one is stopped the
  moment it rings.
- **A timer copy reset for you, or your timer deleted elsewhere, stays in Clock's Timers list
  reset while Clock is closed**, as Clock keeps reset timers. If the device is unlocked, the app
  opens Clock's Timers for a second or two to delete it, then goes back to what you had open; if
  you tap Clock meanwhile, it stays. On a locked device, and for a
  copy you reset yourself, it stays until you next open Clock's Timers, when the app deletes it.
- **While Clock shows its alarms or another tab, timer changes from other devices wait** until
  it shows its Timers tab or you leave it.
- **An alarm or timer set from kaylee (the command, or an agent) belongs to kaylee**: every device
  at home holds a copy, and a phone that leaves drops it until it is back. There is no setting one
  for a single device: set it on that device, in Clock.
- **Renaming an alarm, or moving one without a label to another time,** makes it a new alarm on
  every device: the old one goes as a deleted one does.
- **An alarm Clock silences by itself** ("Silence after") quiets only that device.
- **A stop made just after a whole minute reaches the others up to 1 s later**, while the app
  checks it wasn't Clock silencing an alarm by itself.
- **If a device can't be reached when you stop**, the stopping device says so ("Can't reach Tab
  S9: it may still be ringing"). The stop reaches it if it is back within 5 minutes.
- **A device switched off or out of range shows as it was** until you press PING.
- **While kaylee is off**, the devices at home still stop each other and keep in step, but a
  phone away from home reaches nobody until kaylee is back.
- **Anyone who uses the same group name joins.** Blocking keeps out a visitor's phone or an old
  tablet, not someone determined: a program on your home Wi-Fi that hears the devices can join
  without knowing the name.
- **Anything on your home Wi-Fi or Tailscale can use kaylee's agent tools** if it knows the
  group's name: they have no password, and what they send isn't encrypted. Nothing beyond your
  home network and tailnet can reach kaylee's helper, even if your router lets it through.
- **The app's settings aren't backed up** to your Google account or moved to a new phone: set up
  a new phone afresh.

## License

MIT: see [LICENSE](LICENSE).
