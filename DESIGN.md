# alarm-sync: design

alarm-sync makes Google Clock's alarms and timers act as one across the user's devices. Arm one
anywhere and it is armed everywhere. Stop a ring anywhere and every device goes quiet. It also
lets programs on kaylee, such as mobimux, set, arm and disarm them. It is not an alarm app: Google
Clock still does all the ringing, and alarm-sync only watches it and makes requests to it.

This document is for the owner (who makes the decisions, and finds any open ones under
[Questions for the owner](#questions-for-the-owner)) and for whoever builds the app. The evidence for every claim about Android and Google Clock is in
[LESSONS.md](LESSONS.md), and the raw data behind that is in
[probe/data/](probe/data/README.md). Devices: a Pixel 7 Pro and a Galaxy Tab S9, both Android 17
with Google Clock 9.3, plus kaylee, the home server.

## Questions for the owner

None open. The choices made while building are listed under
[Decisions so far](#decisions-so-far); each stands unless the owner says otherwise.

## What you see

**Setting up, once per device.** Install the app, type the group name (e.g. "Home Alarms"), and
follow its setup screen, which opens each Settings page in turn:
- two Android prompts: "nearby devices" (which covers the local network, from Android 17), then
  notifications, which are optional: Setup lists them so, and nothing warns when they are off;
- "Allow restricted settings" on its App info page (needed for any sideloaded app,
  [restricted settings]);
- turn on notification access;
- Clock access: `WRITE_SECURE_SETTINGS`, granted once over adb, with which the app turns its
  Clock-only accessibility service on only while Clock is in front; usage access, to know when
  that is; and "Display over other apps", which lets it start Clock's request activities from the
  background;
- "Install unknown apps", so that the update button installs a build from kaylee without
  Android asking;
- exempt it from battery optimisation (one prompt).

kaylee's service is set up from its command line with the same group name. Later,
`alarm-sync group NAME` on kaylee moves it to another.

**Every day.**
- Use Google Clock as usual. Arming, disarming, editing or deleting an alarm, or starting,
  pausing, adding time to or cancelling a timer, happens on the other devices with it within a
  second or two: at home, on the same Wi-Fi. Another device holds a copy of each alarm for its
  next ring, made a day ahead. Two exceptions, as Clock's requests allow no better: a repeating
  alarm disarmed elsewhere skips each ring on its own device until Clock is opened there, and a
  copy deleted elsewhere switches its own device's alarm off rather than deleting it.
- Stopping a ring on any device silences every device with it, in well under a second (0.14 s in
  the test).
- Snoozing a ring on any device silences every device with it, and every one rings again at the
  snooze's minute. Ending the snooze early, or switching the alarm off anywhere, ends it
  everywhere.
- Away from home, the phone keeps only its own alarms and timers. The house's copies leave it 5
  minutes after you go, and come back when you return; the phone's copies leave the house's
  devices the same way.
- A ring that Clock ends by itself ("Silence after") quiets only that device.
- Disabled alarms are never copied, and copies disappear when the alarm is disarmed.
- The app's screen says what is wrong, if anything, as banners: "Can't reach kaylee since 14:02"
  once the link to kaylee has been down a minute while the device is at home; "Can't read Google
  Clock's notifications: has Clock changed?". The app's notification only ever says "Running in
  the background", silently, and the owner can turn that channel off.
- The app's screen shows the group's devices, what each rings, and the shared alarms and
  timers, with STOP ALL and a sync button: see [The app's screen](#the-apps-screen).
- On kaylee, or anything that reaches it, the `alarm-sync` command sets, arms, disarms and stops
  alarms and timers, and follows what happens: see
  [kaylee, mobimux and other programs](#kaylee-mobimux-and-other-programs).

**When something goes wrong.**
- If a device keeps ringing after you stopped one, the device you stopped shows "Tab S9 is still
  ringing", or "Can't reach Tab S9: it may still be ringing", within a few seconds.
- If Google Clock changes in a way the app no longer understands (a card or notification it can't
  read, a ring without buttons), the app says so, rather than failing silently. A ring Clock no
  longer marks as one can't be seen at all, so the probe kit is re-run after every Clock update.

## The app's screen

One screen, in Android's usual layout: Jetpack Compose, Material 3, following the system's dark
mode. The drawings are illustrative: Galaxy Tab A, Galaxy S10, Old Tab and "Taxi" are made up.

**The top bar** holds the group name (tap it to change the group) and the sync button. ⟳ stands
for Material's "sync" icon, filled in the accent colour while syncing; ⊘ stands for "sync
disabled" (the arrows struck through), grey, while off. Turning syncing off shows "Syncing off ·
UNDO" for a few seconds, since a tap in the top bar is easy to make by mistake. ⋮ opens Blocked
devices, Setup (each permission and its state) and About. While kaylee gives a newer build, the
update button (Material's "system_update" icon) takes ⋮'s place: see
[Updating the app from kaylee](#updating-the-app-from-kaylee). Anything broken shows as a banner
under the top bar, e.g. "Notification access is off: fix".

```
┌────────────────────────────────────┐
│ Home Alarms ✎                 ⟳  ⋮ │
├────────────────────────────────────┤
│ DEVICES        pinged 08:02 · PING │
│ ● Pixel 7 Pro           this phone │
│ ● Tab S9             Wi-Fi · 08:02 │
│ ● kaylee             Wi-Fi · 08:02 │
│ ○ Galaxy Tab A    last heard 3 Dec │
│                                    │
│ ALARMS AND TIMERS                  │
│ Wake up              06:45 Mon–Fri │
│   from Pixel · on Tab ✓            │
│ Pasta            timer · 7:42 left │
│   from Tab · on Pixel ✓            │
└────────────────────────────────────┘
```

- **Devices:** every device the group knows, this one first. Each device shows as it was when
  last heard; PING asks every device
  to answer now, and the time beside DEVICES says when this device last pinged (see "Quiet when
  nothing happens"). Each row shows:
  - whether it is together with this one: ● together, ◐ reachable but apart, ○ not heard (see
    "Being together");
  - how it was last reached: Wi-Fi, Tailscale, or via another device;
  - when it was last heard: "now", "2 s ago", "14:02", "3 Dec".

  Devices that share a name also show a short id.
- **Alarms and timers:** every item the group shares, with the device it belongs to, and whether
  each device that should hold a copy has it, from their `applied` messages: "on Tab ✓", "on
  Tab?" (not said yet), or "not on Tab". For an alarm whose next ring is more than a day away,
  each device's copy is still to come, as every device can tell from the alarm: "on Tab from
  Thu", the day before the ring.

**While anything rings,** STOP ALL takes the top. It counts as a person's Stop on this device:
every device together with it goes quiet. Each ringing device's row says so. A copy missing
ahead of the ring already shows on the alarm's row ("not on Tab S9"). After a stop, a device that still rings, or can't be reached, shows as a banner: "Tab S9 is still
ringing", or "Can't reach Tab S9: it may still be ringing".

```
┌────────────────────────────────────┐
│ Home Alarms ✎                 ⟳  ⋮ │
├────────────────────────────────────┤
│ RINGING: Wake up                   │
│ ┌────────────────────────────────┐ │
│ │                                │ │
│ │            STOP ALL            │ │
│ │                                │ │
│ └────────────────────────────────┘ │
│                                    │
│ DEVICES        pinged 08:02 · PING │
│ ● Pixel 7 Pro           this phone │
│   ▶ RINGING  Wake up               │
│ ● Tab S9               Wi-Fi · now │
│ ● kaylee               Wi-Fi · now │
└────────────────────────────────────┘
```

**A device that is apart** shows its rings too, with its own STOP. That is a deliberate stop aimed
at that device alone (a `stop` naming it), which it obeys although apart: the kitchen timer when
nobody is home. Automatic stops still never cross places.

```
┌────────────────────────────────────┐
│ Home Alarms ✎                 ⟳  ⋮ │
├────────────────────────────────────┤
│ DEVICES        pinged 08:02 · PING │
│ ● Tab S9               this tablet │
│ ● kaylee               Wi-Fi · now │
│ ◐ Pixel 7 Pro via kaylee · 3 s ago │
│   apart: not sharing alarms        │
│   ▶ RINGING  Taxi         [ STOP ] │
└────────────────────────────────────┘
```

**Syncing off** applies to this device only, until it is tapped back on. The device is then
together with no device: the group's copies leave it, the copies of its items leave the others,
and stops and snoozes pass neither way. It still answers PINGs (saying syncing is off) and follows
the state, so the others show "syncing off", and it is up to date the moment it is turned back on.

```
┌────────────────────────────────────┐
│ Home Alarms ✎                 ⊘  ⋮ │
├────────────────────────────────────┤
│ SYNCING IS OFF ON THIS PHONE       │
│ Tap the sync button to sync.       │
├────────────────────────────────────┤
│ DEVICES        pinged 08:02 · PING │
│ ● Pixel 7 Pro     this phone · off │
│ ● Tab S9               Wi-Fi · now │
│ ● kaylee               Wi-Fi · now │
│                                    │
│ ALARMS AND TIMERS                  │
│ Wake up              06:45 Mon–Fri │
│   from Pixel · not shared now      │
└────────────────────────────────────┘
```

**A device's row swipes both ways.** Right stops whatever rings on that device alone, whether the
app saw the ring or not; on nothing, it does nothing. Left forgets the device on every device in
the group (as **Forget** in its details does), for one gone for good; one still about rejoins as
soon as it is heard. This device's own row swipes right only, and stops this device alone.

**A device's details** open from its row. **Block** keeps it out. "Heard directly" is when a message last proved it was here; each way it
was reached shows when it last carried a message.

```
┌────────────────────────────────────┐
│ Tab S9                             │
│ id tb9x2m · syncing on             │
│                                    │
│ Together            sharing alarms │
│ Last heard                 2 h ago │
│ Heard directly             2 h ago │
│ Reached by         Wi-Fi · 2 h ago │
│               via kaylee · 2 h ago │
│ Ringing                    nothing │
│                                    │
│ [ FORGET ]               [ BLOCK ] │
└────────────────────────────────────┘
```

**Blocked devices** (⋮), the group's block list:
- It is part of the shared state, so blocking on one device blocks everywhere, and unblocking
  works from any device.
- Every device drops a blocked device's messages, relayed ones too, and doesn't pass them on.
  Copies of its items are removed.
- A blocked device that says hello is sent its own block entry (at most once a minute), so its own
  screen says "Blocked from Home Alarms by Pixel 7 Pro" instead of going quiet, and it stops
  taking part.
- A device can't block itself.
- With no keys, a blocked device that is reinstalled gets a new id and can join again. Blocking
  keeps out a visitor's phone or an old tablet, not someone determined.

```
┌────────────────────────────────────┐
│ ←  Blocked devices                 │
├────────────────────────────────────┤
│ Galaxy S10                 id q2x8 │
│   blocked 24 Dec from Pixel 7 Pro  │
│                        [ UNBLOCK ] │
│ Old Tab                    id m9c1 │
│   blocked 1 Dec from Tab S9        │
│                        [ UNBLOCK ] │
└────────────────────────────────────┘
```

**Changing the group** sends "leaving" to the old group. Copies of the old group's alarms leave
this device, and its own alarms join the new group. If no other device is heard under the new
name, the list says "No other device in 'Home Alarm' yet: check the name on your other devices",
which catches typos.

```
┌────────────────────────────────────┐
│ Group name                         │
│ ┌────────────────────────────────┐ │
│ │          Home Alarms▏          │ │
│ └────────────────────────────────┘ │
│ Changing it takes this phone out   │
│ of Home Alarms. Copies of the      │
│ group's alarms leave it. Your own  │
│ alarms stay and join the new       │
│ group.                             │
│                                    │
│              [ CANCEL ] [ CHANGE ] │
└────────────────────────────────────┘
```

**The app's notification**, which Android requires for a foreground service, always says
"Running in the background", silent, at the bottom of the shade, on a channel of that name.
Android raises a foreground service's channel to at least "low" (no sound; seen on both devices),
so that is as quiet as it goes. The owner can turn the channel off. With the app's notifications
off altogether, the service runs on in the foreground (both devices, 2026-12-28), and only
Android's list of active apps shows it. It is the app's only notification: problems, rings and
updates show on the app's screen alone.


## Decisions so far

All made by the owner, or in the review the owner asked for where marked "(review)": the first
two on 2026-12-25, the rest on 2026-12-27 unless dated.

| Decision | Why |
|---|---|
| Work through Google Clock; never become an alarm app | Google Clock rings reliably and is already trusted; alarm-sync only coordinates |
| The must-have: a stop on one device stops every device | Otherwise it would be "extremely noisy" |
| A stop silences everything ringing on every device, with no matching of which alarm is which | A wrong match could leave a device ringing |
| Google Clock only; no Samsung Clock | The owner uses Google Clock on both devices |
| No master: every device holds the whole shared state, and kaylee is a peer, not a master | Alarms must keep working when any one device or link is down |
| Conflicts: the last change wins | Simple, and what a person expects |
| No keys, encryption or pairing; a typed group name decides who shares | Alarms aren't secret; friction matters more. A visitor's phone with another group name is ignored |
| More routes are better, all used at once | Resilience: the fastest working route wins |
| Bluetooth left out for now | See [Left out](#left-out-and-why) |
| No internet mailbox | The owner's call: kaylee over Tailscale already covers the phone away from home |
| Copies on other devices are one-time alarms for the next ring, made under 24 h before it | A request can delete a one-time alarm the app made, but never switch off or delete a repeating one: only Clock's own screen can, with the device unlocked. On another device a copy shows as "Tomorrow 06:45", not "Mon–Fri" |
| Snooze everywhere: a snooze silences every device, then every device rings again at the snooze minute | The devices act as one. Clock's snooze ends 10 minutes after the press with the seconds dropped, so a one-time copy can name it exactly |
| Copies are labelled with the alarm's name and a mark, `Wake up ·`, or for an alarm with no name its time, `Alarm ·07:00` (the owner, 2026-12-31, with [names, not ids](#names-not-ids)) | Clock's removal matches labels and opens a picker when several match, so each copy needs a unique label: one alarm per name, and one with no name per time, make it so |
| Agents reach Alarm Sync over MCP, served by kaylee's peer on the home network; mobimux adds it like any other MCP server, and holds no Alarm Sync code (the owner, 2026-12-28) | The command works only on kaylee, and the owner's Mac, a work laptop, has agents too. Including the core in mobimux would bring UniFFI into it, and mobimux would build only beside a checkout of alarm-sync, which its CI doesn't have |
| kaylee's group is set on kaylee, by `alarm-sync group NAME`, as each device's is on its own screen. `serve --group` names only a new peer's first group (the owner, 2026-12-28) | Moving kaylee takes its alarms from the devices, and itself from their route away from home, so only someone at kaylee may. Before, the service's `--group` set the group at each start, which would undo a move |
| kaylee's part is its own small service, not inside mobimux | kaylee's peer bridges the routes, so it must stay up, and mobimux restarts often. firewhen (the owner wondered) is a neighbour, not a host: its spec rules out product integrations, but it can run the `alarm-sync` command, to set alarms or to watch for events |
| Only the app and kaylee's peer speak the devices' protocol. Programs on kaylee use the `alarm-sync` command, which asks kaylee's peer through a socket only kaylee's owner can open; each of its verbs is done on the peer's own node (the owner, 2026-12-28) | One implementation of the rules, in the peer, and nothing on the network can set alarms through kaylee without taking part in the group. Before, the command and mobimux joined the group as clients over a TCP link, and kaylee gave its group's name to any link that opened, so anything that reached kaylee could set alarms while knowing nothing |
| Include a Clock-only accessibility service | The only way to see alarms set by hand beyond the next one, and timers inside Clock, and to act on Clock's screen while it is open (switch off or delete an alarm, pause one timer of several) |
| The accessibility service is on only while Clock is in front: the app switches it with `WRITE_SECURE_SETTINGS` (granted over adb) as usage events show Clock come and go. Requests from the background start under "Display over other apps" instead (2026-12-28, after the banking app refused to run) | The banking app refuses to start beside a sideloaded app's accessibility service, and switches to its warning screen within 2 s of one coming on while it is open; "Display over other apps" doesn't trouble it (LESSONS.md). The service sees nothing it needs while Clock is closed |
| A copy that should go is deleted on Clock's screen while its alarm list shows, at once on an unlocked device for a change made elsewhere (2027-01-01, below). Otherwise it is taken out with "Dismiss alarm" on its "Upcoming alarm" notification, from 2 h before its ring; by DISMISS_ALARM only while Clock is open; or, as a last resort, by DISMISS_ALARM 15 minutes before it would ring. Skipping a ring of a device's own alarm works the same way (2026-12-28) | DISMISS_ALARM brings Clock's alarm list to the front, which turns the service on and trips the banking app; the notification's button shows nothing. Until then the copy waits, armed, harmlessly. The owner accepted the last resort's risk to the banking app, an open the banking app that must be started again |
| A device can be forgotten for the whole group, by swiping its row left or with `alarm-sync forget`. The device that holds one of its alarms as its own in Clock takes the alarm over; its other alarms and timers go. It rejoins if it is heard again (the owner, 2026-12-28) | A reinstalled app is a new device with the same name, and the old one stays listed as together, as nothing parts a device that never says goodbye. Forgetting it on one device only would leave it on the others, and its alarms with it. The hand-over keeps the copies of an alarm that another device's Clock still has |
| A device's row swipes right to stop whatever rings on that device alone (the owner, 2026-12-28) | A stop for one device, from anywhere, without STOP ALL quieting the others. The device reads Clock's notifications afresh and presses Stop on every ring there, so a ring its app missed is stopped too, and nothing ringing presses nothing |
| The app's only notification is the one Android requires, silent and saying only "Running in the background" (the owner, 2026-12-28: "I don't need a notification … that our devices are in sync"; on 2026-12-29 the problem and ringing ones went: "The other notifications aren't necessary in my view", and then the update one, as updates install at a tap) | The screen shows who is in sync, what is wrong and what rings, with STOP ALL, and the update button. The app's own channel is exactly "Running in the background": it deletes any other it made before, as Android keeps a channel's importance as first made, so a change of importance needs a new channel |
| Build numbers are minutes since 1970 (the owner, 2026-12-28, my recommendation over seconds) | Android's version code is a 32-bit signed number: seconds since 1970 pass its limit on 2038-01-19, minutes not for 4,000 years. Two builds within one minute can't both spread, which never matters |
| Links stay open whatever group either end is in; nothing of a group goes over a link to an end in another group (the owner, 2026-12-28) | A link host that left and came back was otherwise lost to sleeping phones until a PING. Holding the link costs nothing while it carries nothing |
| A device fetches and installs a new build only at the owner's tap on its update button, which takes ⋮'s place while kaylee gives a newer build (the owner, 2026-12-29: "Instead of auto installing when a new version is detected, turn the settings button into a update to latest button so I can opt to install it myself when I'm ready", then "download on demand rather than preemptively") | The owner chooses when, and which device goes first, so kaylee no longer tries each build on the Tab first. A tap still waits for rings, as installing restarts the app. The app has no settings button; of a button beside ⋮, one in ⋮'s place, or a menu item, the owner chose ⋮'s place |
| Tapping "Alarm Sync" in Android's title bar opens a short About: what the app is for, its build, the device's id (the owner, 2026-12-28) | The title Android already shows, made tappable; the app's own bar keeps the group name, which changes the group |
| A device's id comes from Android's `ANDROID_ID` for the app (the owner, 2026-12-28) | A random id made at install made a reinstalled phone a second device: the old one stayed listed, and its alarm got a second item. `ANDROID_ID` is kept across a reinstall with the same signing key, and differs by user (so by work profile). A reinstalled app picks up the items it owned: an alarm it sees in Clock stands for the item its name, or its time, gives |
| Notifications are optional: the app warns of nothing when they are off, and Setup marks them optional (the owner, 2026-12-28, after turning them off) | Stops, copies and syncing work without them (tested with them off on both devices); they show only "Running in the background" |
| An item's own device is shown as unconfirmed while it has yet to apply a change made elsewhere | The command's reply once said "set on Pixel 7 Pro" for an alarm made the Tab's, before the Tab had said what its Clock did: the device that owns the alarm is the one that matters most |
| Group names ignore capitals: the key is the hash of the name in lower case, and typing the name in other capitals renames the group without leaving it (the owner, 2026-12-28) | "home alarms" and "Home Alarms" mean the same to a person. The key changed with it, so every device and kaylee had to change at once: a device on the old key hears none on the new one, and self-update can't cross that |
| Rust where possible, Kotlin where it makes most sense: the core and kaylee's peer in Rust, everything Android touches in Kotlin | Android creates the app's services from Java class names, and every system feature it uses is a Java API, so those parts stay Kotlin. The core is plain logic and sockets: in Rust it runs natively on kaylee (one binary, no Java runtime) and matches mobimux |
| Sync only while devices are together: copies, stops and snoozes pass only between devices at home, on the same Wi-Fi; the shared state itself still flows over every route | Devices in different places never ring or silence each other. Devices that are together share a time zone, so there are no time zones to handle. mobimux still sees, and can set, the phone's alarms while it is away |
| A ring that Clock ends by itself ("Silence after") quiets only that device | A device giving up shouldn't silence one that is still trying to wake you |
| The app's screen as drawn in [The app's screen](#the-apps-screen): the group name with a sync button beside it, the devices, the shared alarms and timers, STOP ALL while anything rings | The owner's layout |
| Syncing can be turned off on one device: it then acts on its own, for alarms, timers and stops | For times when one device shouldn't take part |
| A device that is apart can be stopped by a deliberate tap on its row | Covers the kitchen timer when nobody is home; automatic stops still never cross places |
| Devices can be blocked, across the whole group, and the blocked device is told | Keeps out a visitor's phone or an old tablet. With no keys it is a convenience, not security |
| Devices send only when something happens: nothing on a timer, nothing while the app's screen is open, and PING to ask on demand | Every message wakes a sleeping phone; the owner prefers asking to an always-current list. See [Quiet when nothing happens](#quiet-when-nothing-happens) |
| Joining is a push: a device that joins tells the group once, and nobody looks for devices (no mDNS) | Whoever joins announces itself, so there is nothing to find |
| No Wi-Fi Aware (the owner, 2026-12-28) | It ran all day while a device had no Wi-Fi, which away from home is all day, for a cost never measured. Its only use was devices together without Wi-Fi, and the owner wants nothing shared with the house while the Pixel is off the home Wi-Fi |
| A repeating alarm's days are read from its card in Clock's list | The list names every day an alarm repeats on ("Monday to Friday"), as probing showed on 2026-12-27. The owner had first chosen to learn the days ring by ring, when the list was thought to name only the next one |
| Nothing is added for after adb is turned off: wireless debugging goes back on whenever logs or an update are needed | The owner's call |

**Choices made while building step 2,** shown to the owner on 2026-12-27. Each stands unless the
owner says otherwise.

| Choice | Why |
|---|---|
| A phone whose Wi-Fi networks change (another LAN, not a new address on the same one) asks the group where it is, in one message: one wake for each device. The design had put this in step 3 | Copies must leave 5 minutes after their device goes, and come back when it returns, so both sides must know at once. A restart or a new address on the same Wi-Fi sends nothing |
| Turning syncing off or on tells the whole group: one wake each. Before, only kaylee was told | The others must remove, or bring back, the copies at once |
| Disarming another device's repeating alarm skips each of its rings, a day ahead, until Clock is opened there. Then the app switches it off with its card's switch | No request can switch a repeating alarm off (LESSONS.md) |
| Deleting a copy deletes the item everywhere, but on the alarm's own device the app only switches the alarm off | No request deletes an alarm set by hand. On Clock's screen it would mean opening its editor under the person's hand |
| An edit made elsewhere that changes an alarm's time or label replaces it on its own device: the new one is set, and the old one skips each ring, a day ahead, until Clock is open there, when its card's switch turns it off | No request changes an alarm, or switches a repeating one off (LESSONS.md) |
| An edit made elsewhere that changes only an alarm's days keeps the alarm on its own device. Until Clock is open there, the rings it shouldn't make are skipped, a day ahead each, and a copy makes each ring it doesn't. Once Clock is open, the app opens the alarm's editor, ticks the days and saves: about a second on screen. The owner chose this on 2026-12-27 | A second alarm with the same time and label couldn't be told from the first: a request couldn't skip just the old one, and once off, the cards of the two couldn't be told apart (LESSONS.md, "Building step 2") |
| Days ticked in a copy's editor make the alarm repeat on them everywhere; the copy itself is made one-time again on Clock's screen at once, as Clock is open then. A copy's label or time changed by hand changes the alarm's too | Copies stay one-time, so that a request can always remove one when its device goes apart. Before, such an edit was lost |
| A pause is read in the alarm's editor and shared: as the editor opens (a pause other than the one last seen there, set before the app could see it) and as it is saved. The other devices make no copies for the paused days. A device with its own alarm for the same item, not paused there, skips those rings. The owner chose this on 2026-12-27 | The card doesn't show a pause (LESSONS.md). Reading the editor costs no wakes; a device checking each ring for its "Upcoming alarm" notification would wake once a ring |
| A change saved, or a delete, in Clock's editor is known by what Clock says once its list shows again: "Alarm set for …" or "Alarm deleted" | Clock reports no click on the editor's Save or Delete, which close it (LESSONS.md) |
| "Dismiss alarm" on Clock's "Upcoming alarm" notification syncs: a repeating alarm skips that ring everywhere; a one-time alarm is disarmed everywhere | It is a person's choice about that ring, like a disarm |
| An alarm is its name, or with no name its time; a timer its name, or with no name its length. Setting one in use changes it, and a second made by hand takes it over (the owner, 2026-12-31) | See [Names, not ids](#names-not-ids). Before, each item had a random id: the same alarm set on two devices became one only when time, days and label all matched, and agents had to look ids up |
| A device reports what its Clock holds (`applied`) only to the item's last changer, if together, and to kaylee | The screen's "on Tab ✓" needs it only there, and every other message would wake the rest |
| Copies leave 5 minutes after their device stops being together (`COPY_GRACE_MS`), and come back at once | A Wi-Fi drop of a minute or two isn't leaving |
| The app gives the core the time zone's offset changes for the coming year, from Android's zone rules | A copy made the day before a change to or from summer time must ring at the right local time |

**Choices made while building steps 3, 4 and 5,** overnight on 2026-12-27, for the owner to see
on 2026-12-28. Each stands unless the owner says otherwise.

| Choice | Why |
|---|---|
| A timer copy that no longer matches its timer is changed in place when it can be: with its card's buttons while Clock is open, or its notification's while it is the only timer. Otherwise, if every timer in Clock is a copy, the app presses "Reset all" and starts again those still wanted. If one is the person's own, it starts a right copy beside the wrong one and presses Stop on the wrong one the moment it rings | "Reset all" resets paused timers too, and no request can make a paused timer again (LESSONS.md), so it would lose a person's paused timer |
| While Clock is open, timers are read from their cards. Once it leaves, the app waits for the timers notification to come back before reading it | The notification is missing while Clock is on screen, and for 1.5 s after (LESSONS.md): read then, every timer would look reset |
| A timer deleted by a person's hand ends deleted (the shared timer's `d`): on its own device, the person's own timer is deleted too, on Clock's screen, or reset from its notification and then deleted as reset copies are. One reset, or stopped after it rang, stays reset there, as Clock keeps it | The owner, 2027-01-02, after a Delete on the Tab's copy: "the pixel timer stopped, but didn't delete". A Reset and a Delete are different acts; the app repeats each |
| A reset card on Clock's screen that matches no reset timer of the ledger is one a person reset: it is paired with a running or paused timer of the same label, once every card has been paired with one of its own kind | Paired only with its own kind, a person's Reset on Clock's screen matched nothing, and was shared only once Clock left the screen and its notification no longer showed the timer |
| A timer card a person deletes on Clock's screen is known by the tap on its Delete button, matched to the cards the app read last by the button or the tap's description, once a read shows the card gone; the timer it stood for ends everywhere, and a reset copy deleted by hand is just forgotten | The screen can't show that a card went: a list that scrolls holds only some cards, and an empty Timers tab shows no list at all. Unseen, the owner's Delete on the Tab's copy left the Pixel's timer running to ring (2027-01-01, 23:51), and reset copies deleted by hand stayed in the ledger, to be pressed for three times each |
| A running or ringing timer's card is read once its time has ticked since Clock came on screen. A request to Clock's timers is done once Clock shows what it did, not at the first change. What Clock shows while a request is under way is passed over, and the timers are read again once it is done | As Clock came back on screen, the Tab's cards showed the time they had when it last left, and the Pixel's notification changed before it showed a copy just started. Each read as a person's doing: a timer moved, then a copy reset. Two timers from kaylee, then the owner's own, were ended on every device (LESSONS.md, "Timers ended by their own copies", 2027-01-01) |
| A copy the app resets stays in Clock's list at its full length, and no request deletes it. So once it has reset copies, the app brings Clock's Timers tab to the front with SHOW_TIMERS, if the device is unlocked, deletes them with their cards' Delete, and presses Back, back to the app that was in front, unless the person has tapped Clock meanwhile. On a locked device they wait for Clock to be open, as do copies a person reset by hand. The owner chose this on 2027-01-01, "even if it means popping it to the front on an unlocked screen", and accepted the risk to the banking app: "this is an acceptable risk" | Reset copies piled up in the Timers tab until the owner opened Clock. Clock in front turns the accessibility service on, which the banking app may refuse, and it shows over what the person was doing for a second or two; a locked device would have to be unlocked first |
| A reset copy that Clock's screen doesn't show after three tries is let go, as an alarm removal is | The Tab tried to delete a copy its Clock didn't show three times after each start of the app, on 2027-01-01. Had it been there, the person can delete it by hand; the app never holds it again |
| An alarm deleted, disarmed or edited elsewhere is put right in Clock at once on an unlocked device, its own alarm and copies alike: the app brings Clock's alarm list forward with SHOW_ALARMS, deletes the alarm in its editor (Delete), switches it off with its switch, or gives it its new days, and presses Back, as for timers. A device's own alarm is deleted, not switched off, once its item is deleted anywhere, or replaced by a new time or name elsewhere. On a locked device all of it waits, as before, for Clock to be open or for the background. The owner chose this on 2027-01-01 ("can we do this for dismissed alarms that I create?"): for "Mine and copies", and to "always delete" | Before, a copy of an alarm deleted elsewhere waited in Clock, armed, until 2 h before its ring, and a device's own alarm deleted elsewhere was only switched off, or only its rings skipped for a repeating one, until Clock was open. No request deletes an alarm set by hand |
| Clock comes forward at most once for the same piece of work, whether that works, is refused or finds the device locked, and the same work isn't brought forward for again within an hour. Bringing it forward and going back are never tried again; each of Clock's tabs is asked for once, then the app goes back once. Clock comes forward at least 30 s apart and at most 10 times an hour: past that, the work waits for Clock to be open, or goes from the background (the owner, 2027-01-01: "just make sure it doesn't get into an infinite loop like before") | A request the app could retry forever would show Clock over the person's screen forever, as resets once cascaded between the devices (LESSONS.md). A scenario makes and deletes 40 alarms from kaylee, and one alarm 20 times: Clock comes forward 10 times, then once. Every scenario checks the bound |
| Only changes made elsewhere bring Clock forward. A copy that goes only because its device is away, because this one stopped syncing, or because its item is unknown here for the moment (while a forgotten install's alarms move to the new one) goes from the background, as before. An alarm a person's change here replaced, a second alarm of the same name made by hand for one, is switched off, not deleted | Leaving home would otherwise bring Clock forward on the other devices each time. The owner asked about alarms deleted elsewhere; an alarm the person just changed here is theirs, in front of them |
| An alarm Clock's screen doesn't delete after three tries goes as it did before: switched off, or its rings skipped, or removed from the background. A delete counts only once the list no longer shows the alarm's card | The ledger forgets an alarm it deleted; one still in Clock would then read as an alarm a person made, and come back to every device |
| The app acts on Clock's cards only while its screen shows them: alarm cards while the alarm list shows, with no editor over it, and timer cards while the Timers tab shows, known by its cards or, with no timers, by its keypad. While Clock shows another of its tabs, timer changes and starts wait for it to show its timers or to close | On the Alarms tab, a timer card's Delete could only fail, three times, and the copy was let go. Clock hides its timers notification while it is open, so a timer copy started then couldn't be seen to start, and the second try would start another. An empty Timers tab has no cards: known by cards alone, it held a copy back while the owner watched for it (2027-01-01, 23:51) |
| A snooze is shared as an alarm item of its own (marked `z`): one-time, for the minute Clock rings again, made by the device where Snooze was pressed. The others hold a copy of it, labelled as any copy is | It travels, merges, and is removed like any alarm, so there is no `snooze` message, which the design had listed. Clock names the minute in its "Snoozed alarm" notification |
| A snooze ended early ends everywhere: by its "Dismiss alarm" where it was pressed, or by switching its copy off elsewhere, when the app presses "Dismiss alarm" on the snoozing device | The devices act as one |
| Switching the snoozed alarm off, on any device or on kaylee, ends its snooze everywhere (each snooze names its alarm's item, `of`) | Clock does the same on one device. Before, the snooze rang anyway |
| No request touches an alarm snoozed here until its snooze rings or ends; changes to it wait until then | SET_ALARM, DISMISS_ALARM or its switch would end the snooze (LESSONS.md). For example, tomorrow's copy of a repeating alarm snoozed on the Tab waits for the snooze's ring |
| A change made through the command is kaylee's own, stamped by kaylee's clock. A device it names must be one of the group, and not blocked | An alarm for a device the group doesn't know would be held by no one |
| An alarm armed through the command for the house belongs to kaylee: every device together with kaylee holds a copy, and none holds it as its own | kaylee has no Clock. A device the command names holds the alarm wherever it is |
| kaylee's peer reads its time zone from `/etc/localtime` each day, with a small reader in the core (`core/src/tzif.rs`) rather than a time-zone library | The peer must work out a one-time alarm's ring in local time. The reader is about 400 lines, tested against London, Sydney and Tokyo. A library would bring its own copy of the zone database, which kaylee already keeps up to date |
| The command acts on kaylee's own peer, in kaylee's group, so it needs no `--group` or config file; it works on kaylee alone | Nothing to keep in step with the group's name |

**Choices made on 2026-12-28,** after the owner asked to "fix anything remaining"; each stands
unless the owner says otherwise.

| Choice | Why |
|---|---|
| A message is at most 1200 bytes | One UDP datagram that no route splits: Tailscale's tunnel, the narrowest, carries 1280-byte packets. Until Wi-Fi Aware went, the limit was its 255 bytes |
| A device's name is cut to 64 characters and a label to 100, of any kind (the owner, 2026-12-28); a group's name stays 32 | Until Wi-Fi Aware went, names were cut to 24 bytes and labels to 20–32 to fit its 255. In 1200 bytes the longest of each fit whatever the characters, so they are counted in characters, as a person counts them. A group's name never travels: messages carry its key |
| When even empty labels don't fit, a ringing message leaves out the latest rings | A stop follows up only rings that started before it, so those must be in the message. The device still counts as ringing, and STOP ALL silences every ring it has |
| "Can't reach kaylee" shows once its link has been down a minute | A network change closes the link and opens it again within a second or two, which shouldn't show |
| "Can't reach kaylee" only at home: while the device is together with a device of the group, or with kaylee as of its latest message (the owner, 2026-12-28) | The owner doesn't need a phone away to reach home unless they turn Tailscale on, so being out of kaylee's reach away is expected. At home, a missing link means kaylee itself is down |
| A device sends and dials only addresses it can reach from where it is: one on a LAN it is on, or a Tailscale address while it is on Tailscale (the owner, 2026-12-28) | Away without Tailscale it sent its hello to home addresses and kaylee's Tailscale address over mobile data, and redialled kaylee every minute. Mobile carriers number their own customers in Tailscale's range (100.64.0.0/10), so those could reach a stranger. With Tailscale on, kaylee still reaches a phone away, so mobimux keeps control of its alarms |
| Clock's notifications that can't be read show as a banner, as its screens' troubles already did | Before, only the screens' troubles were shown; the notifications' were only logged |
| No multicast: broadcast alone on each LAN (review, 2026-12-29) | Multicast reached nothing broadcast didn't: a sleeping Pixel's Wi-Fi filter drops both, and the Tab and kaylee hear both (LESSONS.md). It cost a second send of every message and a group to join |
| A copy passed on by UDP isn't broadcast back onto the LAN it came from (review, 2026-12-29) | Every copy passed on came first by broadcast on its maker's LAN, so its devices have it: each relay doubled every message on the home Wi-Fi |
| A one-time alarm or snooze is forgotten 30 days after its ring (review, 2026-12-29) | Clock leaves a one-time alarm that rang armed, so every such item, and every snooze, was kept for good, growing every device's state and every digest |
| kaylee takes links, builds and MCP only from the household's addresses: private, link-local and Tailscale ones, and its own networks'; a link that says no hello in 10 s is closed; at most 4 links from one address and 32 in all (review, 2026-12-29) | No keys, as the owner decided, so the limits are on who can reach kaylee and how much they can hold open. A router that ever forwards a port can't put kaylee in reach of the internet |

## How it works

```
        Pixel 7 Pro                          Tab S9                        kaylee
  ┌──────────────────────┐          ┌──────────────────────┐      ┌────────────────────┐
  │ Google Clock         │          │ Google Clock         │      │ alarm-sync peer    │
  │   ▲ requests         │          │   ▲ requests         │      │  (systemd service) │
  │   │ ▼ notifications, │          │   │ ▼                │      │  same Rust core    │
  │   │   screens        │          │   │                  │      │  socket ◀───────── alarm-sync command
  │ alarm-sync app       │          │ alarm-sync app       │      │                    │
  │  core: state, peers, │◀───LAN──▶│  core                │◀─LAN─▶│                    │
  │  silence, reconcile  │          │                      │      │                    │
  └──────────┬───────────┘          └──────────────────────┘      └─────────▲──────────┘
             └──────────────────────── Tailscale (also from mobile data) ───┘
```

### The parts

- **Core** (a Rust library, no Android):
  - the shared state and its merge;
  - the message format;
  - the table of peers, and who is together;
  - the silence rule;
  - the reconciler's decisions;
  - the routes that are plain sockets: UDP and TCP to known addresses, broadcast, and the link to
    kaylee. They work the same on Android and Linux.

  It runs unchanged in the app and on kaylee, and is tested with `cargo test` against the
  recorded data in `probe/data/`. The app loads it as a native library, with Kotlin bindings
  generated by [UniFFI]. Events go in (a notification seen, a message heard, the network changed)
  and actions come out (send this, press Stop on that, make this Clock request).
- **The Android app** (Kotlin):
  - a foreground service of type `connectedDevice` ([foreground service types]), which keeps the
    routes up and network access in Doze (tested);
  - a [NotificationListenerService]: ringing, timers, upcoming and snoozed alarms, and pressing
    Clock's buttons;
  - an [AccessibilityService] limited to `com.google.android.deskclock`, on only while Clock is
    in front (`ClockAccess`): changes made by hand in Clock, and acting on Clock's screen. Clock
    requests start from the background under "Display over other apps";
  - a receiver for `ACTION_NEXT_ALARM_CLOCK_CHANGED`;
  - the queue of requests to Clock;
  - the network callbacks, which tell the core when its addresses may have changed and which
    interfaces the app's networks use;
  - a setup and status screen.

  It starts at boot.
- **kaylee's peer** (Rust): the core, as a systemd user service. It is one static binary
  (`x86_64-unknown-linux-musl`), so kaylee needs no Java. It does the command's verbs on its own
  node.
- **The `alarm-sync` command** (the same binary): asks kaylee's peer to do one verb, through the
  peer's control socket, and prints what the peer says.
- **Building:** `app/build.sh` builds the app in Docker (`app/Dockerfile`: JDK 21, Android SDK
  37.2, Gradle 9.6.1, [NDK] r30, Rust 1.100.1 and [cargo-ndk]): the core for arm64 only, which both
  devices are, its Kotlin bindings, then the APK. `peer/install.sh` builds kaylee's peer with
  `cargo` and installs it as the user service `alarm-sync`.

Where the code is:

| Path | What |
|---|---|
| `core/src/node.rs` | every rule: peers, together, the silence rule, confirming, blocking, forgetting; no I/O |
| `core/src/items.rs` | alarms (snoozes included) as items, their merge, the ledger, and the reconciler's requests to Clock |
| `core/src/timers.rs` | shared timers, their ledger, and their requests to Clock |
| `core/src/update.rs`, `apk.rs` | updating the app from kaylee: which build to fetch and install at the owner's tap; kaylee giving builds over HTTP, a device fetching them |
| `core/src/tzif.rs` | reading a time zone file (`/etc/localtime`), for kaylee's peer and the command |
| `core/src/msg.rs`, `hlc.rs` | the wire format; the hybrid logical clock |
| `core/src/runtime.rs` | the node on real sockets: UDP, broadcast, TCP links |
| `core/src/ffi.rs` | what the app calls (`SyncCore`), through UniFFI |
| `core/tests/scenarios.rs` | whole-group scenarios on a simulated network |
| `peer/src/main.rs` | kaylee's peer (`alarm-sync serve`), and the `alarm-sync` command |
| `peer/src/verbs.rs` | the verbs the command and the MCP tools share, done on the peer's node, and the words they say |
| `peer/src/control.rs` | the peer's control socket, which the command asks through |
| `peer/src/mcp.rs` | the peer's MCP server: the agents' tools, on TCP 47804 |
| `app/src/main/java/alarmsync/app/` | the app: `ClockWatcher` (rings, Stop, upcoming and snoozed alarms, the timers notification), `ClockTimers` (reading and pressing it), `ClockScreen` (the accessibility service), `ClockAccess` (turning it on while Clock is in front), `ClockText` (reading Clock's words), `ClockTrouble` (what of Clock can't be read), `ClockRequests`, `Timing` (wakes, time zone), `SyncService` (and the app's notification), `Updater` (installing builds), `Text` (the words shown), the screen |

### Shared state

Every device holds the same state, merged from every change it hears about:

```
Item (an alarm)
  id   its key: `n` and a hash of its name, `t07:00` for the one with no name at 07:00, or for a
       snooze `z` and the key of the alarm it snoozes (see Names, not ids)
  o    origin: the device it belongs to: where it was made; for one made through the command,
       kaylee
  h mi hour and minute
  dy   repeat days, bit 0 Monday to bit 6 Sunday; 0 for once
  nx   a one-time alarm's ring, in minutes since 1970 (it may be days away, when set for a
       date); 0 for a repeating one, whose rings follow from its days
  sk   a ring to skip ("Dismiss alarm" ahead of time), in minutes since 1970
  pz   the days a repeating alarm is paused for ("Pause alarm"): the first and last, as local
       days since 1970
  l    name: its label in Clock, at most 100 characters; empty for none
  on   armed
  rm   deleted; kept 30 days so a returning device can't bring it back
  z    a snooze: a one-time alarm for the minute a snoozed alarm rings again
  of   for a snooze, the item it snoozes; disarming that ends the snooze
  s    changed: hybrid logical clock (wall time, counter, device id)

Timer (core/src/timers.rs)
  id   its key: `n` and a hash of its name, or `l600` for the 10-minute one with no name
  o l  as for an item: origin, name
  n    its length as set, in seconds
  e    when it reaches zero, in milliseconds since 1970, while it runs; 0 while paused
  p    what is left, in milliseconds, while paused
  rm   ended: reset, deleted, or stopped after it rang; kept a day
  s    changed

blocked   blocked devices: device id → name, when, by which device; unblocking removes the entry
```

For example, as sent (`core/src/items.rs`):
`{"id":"n2f1a46d2713ec102","o":"5pix9x","h":6,"mi":45,"dy":31,"l":"Wake up","on":true,"s":[1798400100000,0,"5pix9x"]}`.
An item message carries no addresses, to leave room for its label: the item's own device is
known by `o`.

**Merging:**
- For each item, the larger `changed` wins: that is "the last change wins".
- `changed` is a [hybrid logical clock]. It follows wall time, but a change made after hearing
  another always sorts after it, even with device clocks up to 2 s apart (the Pixel corrects its
  clock only when it is 2 s off).
- Merging is order-free and repeatable, so devices can exchange changes in any order, any number
  of times, over any route, and end up the same.

**Only armed alarms become items.** Disabled alarms already in Clock (the Pixel has many) are
never seen as items. An item that is disarmed stays, marked unarmed, so the disarm spreads and
copies are removed; it is forgotten after 30 days. A one-time alarm that rang stays armed, as
Clock leaves it, so it and a snooze are forgotten 30 days after their ring (`Item::old`): every
device drops them, and none takes them back. A timer is shared from its start until it is
reset, deleted, or stopped after it rang.

**Items are matched by name, or by time for an alarm with no name.** Each card's description
gives the label and when the alarm rings: its repeat days, or for a one-time alarm "Today",
"Tomorrow" or its date, as recorded: `Alarm probe-d3. Monday to Wednesday 23:23 Alarm is
currently enabled.` or `Alarm probe-d2. Scheduled for December 30 23:22 …`. A card that is off
says only "Not scheduled". So when you switch on an alarm by hand, it stands for the item its
name, or its time, gives: unchanged if that item is already so, as when the same alarm was set by
hand on another device, and otherwise updated to it, or made. Each device keeps at most one Clock
alarm per item: if your own alarm stands for an item it already holds a copy of, or another
alarm of its own, the app lets that one go and uses yours.

**A pause isn't on the card.** Clock's editor shows it, on its "Pause alarm" line: `Pause alarm
Dec 27 to Dec 28` as its description gives it. A year isn't shown, so the last day is taken as
the nearest such date, and the first as the latest such date up to it.

### Names, not ids

Decided by the owner on 2026-12-31, after a small model (Jarvis's Qwen3-4B, on the agents' tools)
failed every request that needed an alarm's or timer's id looked up first, making ids up instead:

- **Nothing has an id anyone sees or types.** A name is optional, given by whoever sets the alarm
  or timer: it is its label in Clock.
- **Only one alarm can have a name**, capitals ignored. Setting an alarm with a name already in
  use updates that alarm: its time, and its days when given. Anything not given stays as it was,
  so "set Pills for 08:30" keeps Pills on its days. It is armed again if it was off.
- **An alarm without a name is addressed by its time.** Two alarms without a name never share a
  time: setting one at a time already taken updates that one. Named alarms may share a time, with
  each other and with the one that has no name.
- **Timers the same way.** One timer per name: starting one with a name in use starts it again for
  the new length. A timer without a name is addressed by its length, and two without a name never
  have the same length. An alarm and a timer may share a name: every tool says which it means.
- **No device to choose.** The agents' tools and the command's `alarm` and `timer` take no device
  (the owner: "the point of the alarm-sync project is to sync alarms, no matter what device an
  alarm is set on initially"). What they set belongs to kaylee, so every device at home holds it.
  `alarm-sync stop --device` stays, as the app's swipe right does.

How it works:

- **An item's key** (its `id`) is made from its name, or from its time when it has none, and is
  never shown: `n` and a 64-bit hash of the name in lower case for a named alarm (so a message
  stays small whatever the name), `t07:00` for the alarm with no name at 07:00, and `z` and the
  key of the alarm a snooze snoozes. A timer's is `n` and the hash, or `l600` for a 10-minute timer
  with no name; its length as set (`n`, in seconds) travels with it. Every device makes the same
  key for the same name, so two devices that set "Pills" at once end with one item: the later
  change wins, as for any change. An item or timer whose key doesn't fit its name, time or length
  is refused, as it is heard and as it is loaded.
- **A duplicate made by hand in Clock is an update.** A second "Pills" made by hand, on any
  device, or a second alarm with no name at 07:00, takes the item over: the item moves to its time
  and days, and the Clock alarm that stood for it is let go as a disarm lets go, its rings skipped
  until Clock is open, which then switches it off. A second unnamed timer of the same length,
  started by hand, replaces the first in the same way: the first is reset.
- **Renaming.** A label changed in Clock's editor, or a time changed on an alarm with no name,
  gives the item another key: the old item is deleted and the new one made, and this device's
  Clock alarm stands for the new one. If the new name, or time, is already taken, that alarm is
  the one updated.
- **Copies' labels** carry the name and a mark instead of a tag made up for them: `Wake up ·` for
  "Wake up", `Alarm ·07:00` for the alarm with no name at 07:00, `Wake up ·snoozed` and
  `Alarm ·07:00 snoozed` for their snoozes, `Pasta ·` and `Timer ·10:00` for timers. Each is one of
  a kind on a device, as Clock's removal by label needs, and tells the app which copies are its
  own.
- **The length of a timer started by hand** comes from the label Clock gives one with no name,
  `10m Timer`. A named one's is its time left when the app first sees it, rounded up to the second:
  Clock shows no length, and its notification shows the timer within a second of its start.

What agents and the command take: see [kaylee, mobimux and other programs](#kaylee-mobimux-and-other-programs)
and [Agents through MCP](#agents-through-mcp).

### Knowing the group's devices

Every device keeps a table of every device in its group, including ones it can't reach directly.

- **Joining** is the only registering there is. A device joins on its first start in a group, after
  changing the group, and when it is unblocked. It says hello once, on every route, asking to be
  answered (`j`).
  - Every device that hears it records the newcomer, and answers it alone. The answer says
    whether the hello reached that device directly, so the newcomer knows at once who is here.
  - kaylee adds its list of the group, so the newcomer also learns of devices it can't reach.
  - Nobody looks for devices, and nothing is repeated later: a device that joins tells everyone.
- **A hello** carries:
  - a device id and a name ("Pixel 7 Pro", "kaylee"). A device's id is six letters and digits
    from a hash of Android's `ANDROID_ID` for the app, which is unique to the app's signing key,
    the user and the device, and kept when the app is reinstalled, so a reinstalled app is the
    same device. kaylee's is random, kept in a file;
  - how many things ring on it now, a digest of its state, and whether its syncing is off;
  - whether it is kaylee, which devices keep a link to (`l`);
  - why it was sent: a join (`j`), a PING (`q`), or an answer, saying whether the ask reached it
    directly (`h`). A hello also goes over a link (see "Routes and messages").

  Every message carries a short hash of the group name in lower case (`g`), so capitals don't
  matter, and messages with another group's hash are ignored. The name itself never travels.
- **Addresses.** Every message a device makes carries its own addresses (up to three), but for
  kaylee's list and its hellos on a link. So the others always have its current ones, and can
  tell whether a message came straight from it (see "Being together").
- **kaylee's list** (`peer` messages, one per device) goes to a device that joins, and over each
  link once the device at its other end has said hello on it. Each entry says when kaylee last
  heard that device, when it last heard it directly, whether kaylee counts it as together, and the
  device's addresses.
- **Second-hand knowledge.** Through that list, a device learns about devices it can't reach. The
  Pixel away from home reaches only kaylee, yet knows the Tab is there and when kaylee last heard
  it. Addresses travel the same way. There is nothing to configure.
- **What it is used for:**
  - following up a stop;
  - the app's screen, when kaylee can't be reached;
  - choosing whom to send state to (digests that differ trigger an exchange);
  - the device list `alarm-sync status` shows on kaylee.
- **Limits:**
  - A device appears only once it has reached the group at least once, directly or through
    kaylee.
  - A device that is uninstalled or switched to another group stops answering. Switching sends a
    "leaving" message first. Otherwise others show it as it was last heard until a PING finds it
    gone ("not heard"). They drop it 30 days after they last heard of it, or when someone forgets
    it.
  - **Forgetting** (a swipe on any device's row, or `alarm-sync forget`) goes to the whole group
    (`forget`, flooded like a stop). Every device drops the device, its timers, and its alarms but
    those it holds as its own in Clock: those it takes over, stamping them as its own, so the
    others' copies stay. A forgotten device's state that arrives later, stamped before the
    forget, is taken over or dropped the same way. The device itself, if it hears it, joins again,
    and is listed again everywhere as soon as it is heard.
  - Anyone who uses the same group name joins: that is the cost of no pairing. So does a program
    on the home Wi-Fi that speaks the protocol with the group's key, which every message carries.
    A device can be blocked from the app's screen.

Illustrative, as the Pixel might see it away from home:

| Device | Last reached by | Last heard | Ringing | State |
|---|---|---|---|---|
| kaylee | Tailscale | 2 s ago | — | same |
| Tab S9 | via kaylee | 3 s ago | nothing | same |

### Being together

Copies, stops and snoozes pass only between devices that are together. The state, the device table
and status still flow over every route, so a device coming home is up to date at once, and
mobimux can see and set the phone's alarms while it is away.

Being together is proved by how each message arrives. Nothing is sent to find out.

- **A message proves its sender is here** when it comes straight from it:
  - by UDP from one of the addresses the message itself lists, on a LAN this device is on;
  - or it is an answer saying the ask reached the sender directly (`h`).
- **Nothing else proves anything:**
  - The link to kaylee, which may run over Tailscale from anywhere.
  - A copy passed on by another device. It is marked as passed on (`rl`), whichever route it
    took.
  - A unicast through Tailscale. Tailscale on the Pixel carries kaylee's LAN address
    (192.168.0.10/32, the one LAN address kaylee routes) and the tailnet, so the Pixel's unicasts
    to kaylee arrive from its Tailscale address, at home or away. To kaylee, the Pixel proves
    itself only by broadcast, which leaves from its Wi-Fi address, or by answering kaylee's check
    directly. Its unicasts to the Tab go over Wi-Fi and do prove it (LESSONS.md).
  - A friend's Wi-Fi numbered like home (192.168.0.x). A broadcast, or a unicast to a
    192.168.0.x address, stays on the network it was sent on, so nothing from there reaches the
    house's devices directly.
- **A stop counts** if it arrives directly within 10 s of being made, or names this device. A stop
  that comes another way, later, or while catching up on state never silences anything.
- **Following up.** For each ring of each device, the stopping device remembers whether it first
  heard of that ring directly; if so, the ring started while the two were together. For 5 minutes
  after the stop, it sends the stop, naming the device, to any such device that still rings: 5 s
  after the stop, and again each time that device says it still rings, at most 5 times. That
  covers:
  - a device whose Wi-Fi dropped as it rang;
  - one cut off for a while that reconnects, since a ringing device says what it rings again
    whenever its network changes;
  - one that missed the stop, such as the Tab missing the Pixel's broadcast.

  A ring that started while the two were apart is never followed up, even once its device comes
  home: the stop was for what rang here.
- **No vouching.** A device never counts as together through a third device that heard both. An
  earlier draft let devices vouch that way, but it matched networks by their numbers, so it could
  have silenced a phone at a friend's house numbered like home. Following up covers what the vouch
  was for.
- **Only a message for the whole group, or an answer to an ask, can show a device apart.** A
  message for one route (`applied`, a link's first hello) that comes another way says nothing: the
  Pixel's unicasts to kaylee go through Tailscale, so its `applied`, sent after the hello that
  proved it here, would have made it apart on kaylee (found in the scenarios). One that
  arrives directly still proves it here. So an answer says how the ask arrived (`h`: directly,
  another way, or absent when the hello answers nothing).
- **The latest message is the latest sent, not the latest to arrive.** Routes take different
  times: through Tailscale, the Pixel got kaylee's check, sent last over Wi-Fi, 34 ms before
  kaylee's link hello and list, sent first. Ranked by arrival, the link messages made kaylee
  apart. So each device ranks another by its latest message in the sender's own numbering
  (`seq`), which starts from the clock at each start and goes up one a message; a copy of that
  message arriving directly also counts. A number more than 1000 below the latest means the
  sender restarted with its clock set back, so it counts as the latest.
- **On the screen,** each device shows as it was in its latest message:
  - ● together: that message proved it was here;
  - ◐ apart: it came another way, or one of the two has syncing off;
  - ○ not heard: nothing first-hand from it yet, or no answer to the latest PING within 3 s.

  A device that leaves without a word shows as it was until a PING, or until its next message.
  Each device saves this whenever it hears another, so it shows the same after a restart. kaylee's
  list carries its own ranking of each device (`t`).
- **Syncing off** on a device makes it together with no device, at once.
- **What follows from it:**
  - A device's Clock holds its own items, plus copies of the items of devices it is together
    with. A device's own alarms are never removed for being apart: only the copies the app made.
  - Copies are timed by each device's own network changes. A phone whose Wi-Fi networks change
    knows at once, and asks the others where it is in one message (one wake), so copies leave
    both sides 5 minutes later, and come back at once when it returns.

### Routes and messages

A message for the group goes on every route at once: broadcast on each LAN, UDP to every known
address of every device, and the link to kaylee. Each device passes on what it hears
for the first time, on every route, marking the copy as passed on, and drops repeats by (sender,
sequence number). A copy never goes back by unicast or link to its maker, or to the device it
came from; a broadcast reaches them all the same. A copy that came by UDP isn't broadcast back
onto the LAN it came from (`Dest::not_onto`): everything passed on came first by broadcast on its
maker's LAN, so its devices have it already. Answers, a link's hellos and kaylee's list go only
to whoever they are for, and are never passed on (`local`).

| Route | Between | Notes from the tests |
|---|---|---|
| LAN broadcast (UDP) | devices on the same Wi-Fi | a sleeping Pixel's Wi-Fi filter drops broadcasts; it hears them while its screen is on, ringing included. The Tab and kaylee always hear them. No multicast lock: holding one would wake the phone for every broadcast on the LAN |
| UDP to each known address | devices on the same Wi-Fi, and over Tailscale | needs the `ACCESS_LOCAL_NETWORK` permission; a few ms; reaches a sleeping phone. The Pixel's to kaylee go through Tailscale, even at home, as kaylee routes its own address (192.168.0.10/32) for the tailnet; its others go over Wi-Fi |
| TCP link to kaylee, kept open | each device and kaylee | the Pixel over Tailscale (also on mobile data), the Tab over the LAN; silent while nothing happens, with no idle timeout. Each device dials it; only kaylee listens (port 47801). Reopened when the device gains an address, or loses the one the link runs from, since a VPN coming up cuts it; a device that reconnects replaces its old link. kaylee checks each new link, and each device turning syncing back on, with one UDP ask, so it knows whether the device is here |

**A link carries the group only once both ends have said hello in it.** The end that dials says
hello as the link opens. kaylee, which accepts, says nothing of its group on a link until the
other end has said hello in it, and then answers with its hello and its list. So a program that
opens a link and says nothing hears nothing; one that says hello in another group gets a single
hello in no group (`g` empty), which says only that kaylee isn't there. A device takes that as it
takes a hello in another group: kaylee is elsewhere. From then on neither end sends anything of its
group over a link whose other end last said hello in another group. After a move, the first join
goes over each link the mover dialed and each whose other end last said hello in the new group,
and over no other.

A device sends only to addresses it can reach from where it is: one on a LAN it is on, or a
Tailscale address while it is on Tailscale. Away without Tailscale it sends nothing home and
dials nothing. Wi-Fi Aware, which once carried messages between devices with no Wi-Fi, went on
2026-12-28; its test results stay in LESSONS.md.

**The message format** is the same on every route: small JSON, each message at most 1200 bytes,
one UDP datagram that no route splits (Tailscale's tunnel carries 1280-byte packets). A stop as the
Tab sends it, then as kaylee passes it on (illustrative, from
the core's tests):

```json
{"v":1,"g":"97179a19","from":"tb9x2m","seq":1798367356715001,"a":["192.168.0.13"],"k":"stop","by":"tb9x2m","at":1798367356715}
{"v":1,"g":"97179a19","from":"tb9x2m","seq":1798367356715001,"rl":"k3c9cd","k":"stop","by":"tb9x2m","at":1798367356715}
```

Every message carries:
- `g`: the group's key, an 8-digit hash of its name;
- `from` and `seq`: its maker, and the maker's sequence number;
- `a`: the maker's addresses, on a first-hand copy; or `rl`: the device that passed it on;
- `local`: never to be passed on.

Message kinds, step 1 (in `core/src/msg.rs`):
- `hello` (see "Knowing the group's devices");
- `peer` (kaylee's list: one device each, with when kaylee last heard it, when directly, and its
  addresses);
- `ringing` (what a device rings: sent at once when that changes, and again when its network
  changes while ringing);
- `stop` (optionally naming one device, which obeys it even when apart);
- `block` (one entry of the block list; also sent to a blocked device that says hello);
- `leave` (the sender is moving to another group).

Text is cut so that the largest of each kind fits, whatever its characters (an accented letter
takes two bytes of JSON, an emoji three or four, a quote two once escaped):
- a device's name to 64 characters, and a label to 100, control characters left out
  (`msg::text`). Both are cut the same way wherever they are made, so every device holds the
  same text, and a label in Clock is matched to its item by that cut;
- a ring's labels to 100 characters, and more until the message fits: two rings fit whole with
  100 emoji each, and six with everyday labels of 50 letters. If they don't fit even emptied
  (about 30 rings at once), the latest rings are left out of the message, as a stop follows up
  only rings that started before it. All three are tested;
- a group's name stays 32 characters, whatever they are. It never travels: messages carry its
  key.

The core's tests check every kind against those limits with the worst text of each sort (plain,
accented, emoji, quotes, backslashes, control characters), as sent and as passed on. A debug build
stops on a message over its limit, and a link closes on a line longer than one message.

A group's name is kept trimmed and cut to 32 characters, then trimmed again
(`msg::group_name`), so the same typed name gives the same group on every device and through the
command.

Steps 2 and 3 add:
- `item` (one alarm's latest state; a snooze is an item too);
- `timer` (one timer's latest state);
- `applied` (a device has made the Clock change for an item or timer, or says why it couldn't,
  or holds what a change wants already, as when an alarm is set again before its copies went).
  It goes to the item's last changer, if together, and to kaylee, which keeps each device's
  latest, so that `alarm-sync status` shows who holds what. A device also sends one for each
  alarm and timer it holds whenever its link to kaylee joins, over that link alone, since kaylee
  keeps them only in memory. The app's screen learns from it whether a copy is in place. When a
  change takes an alarm off a device that its Clock can't let go of yet (Clock is closed, and the
  ring is over 15 minutes off), the device sends one as soon as it hears the change, with `goes`:
  the ring it takes the alarm out before, or `open` if only Clock's screen can reach it
  (`Node::letting_go`, `items::Book::goes`).

A device whose hello carries a digest of the state other than its own is sent the whole state,
as `local` items, timers and block entries: at most every 15 s per device.

### Quiet when nothing happens

A phone's processor sleeps for hours while its screen is off, and every message addressed to it
wakes it. Its own timers don't run in that sleep ([SystemClock]: `uptimeMillis` stops), so a phone
can't keep a schedule anyway. So devices send only when something happens, as a push: no hellos on
a timer, no looking for devices, and nothing while the app's screen is open.

What wakes a sleeping phone:

| Event | Wakes each sleeping phone |
|---|---|
| A device joins or leaves the group | once |
| A ring starts; a ring ends | once each |
| Stop, STOP ALL | once |
| Snooze | once for its stop. Its item follows 0.25 s later, likely while the phone is still awake from the stop (not yet measured) |
| Arming, disarming, editing or deleting an alarm; starting, pausing, resuming, adding time to or ending a timer; a change made on kaylee | once |
| Block, unblock, PING | once |
| A device's Wi-Fi networks change (another LAN) | once: it asks where it is. A new address on the same Wi-Fi: never |
| The app starting or updating, or the device restarting | never: it catches up with kaylee over its link |
| Syncing turned on or off | once: the others remove or bring back the copies |
| The ledger's own timed work: a copy made a day before its ring, a ring skipped, copies leaving | never another device: only its own, by an exact Android alarm |
| Nothing happening, or a ring going on | never |

- **PING**, the screen's button or `alarm-sync ping` (which asks kaylee's peer to ping), asks every
  device to answer now, to the pinger alone. Each answer says whether the ask reached that device
  directly, so one round trip shows who is here. A device that hasn't answered within 3 s shows
  as not heard.
- **Looking sends nothing:** opening the app's screen, and `alarm-sync status`, show each device as
  last heard.
- **Links** carry nothing while nothing happens. A message for the group also goes by UDP to each
  known address, so a link that died without either end knowing loses nothing.
- **What follows:**
  - The list can be old: each row says when that device was last heard. A device switched off
    without a word shows as it was until a PING.
  - The ledger's timed work runs without a ticking clock. Each device wakes itself by an exact
    Android alarm (`setExactAndAllowWhileIdle`; the app is granted exact alarms at install), as
    an inexact one may come hours late, after the ring it was for.

### Stopping: the must-have

1. **Recognising a ring:** a Google Clock notification with the `FOREGROUND_SERVICE` flag that
   isn't a group summary. That rule matched 1,138 of 1,139 recorded snapshots and every later
   test (the stopwatch's notification never carries the flag); never use labels, text or
   channels.
2. **A ring ends without the app pressing anything** (a person pressed Stop or Snooze, on the
   notification or Clock's full-screen page, or swiped it away; a ring Clock ends by itself is
   not a stop: see step 6). The device then:
   - sends `stop` with its own time, on every route;
   - presses Stop on anything else ringing locally.

   It remembers its own presses, since Clock reports both kinds of removal the same way.
3. **Every device the stop reaches directly within 10 s** (see "Being together") presses **Stop**
   on every ring that started no later than 2 s after the stop's time (allowing for clocks 2 s
   apart). The device reads Clock's notifications afresh to press, so a ring its app never noticed
   is stopped too.
   - A stop that names a device (a swipe right on its row, `alarm-sync stop --device`) is obeyed
     by that device alone, together or not. With nothing ringing there, it presses nothing. It is
     followed up as below while that device still reports a ring that started by then.
   - A stop that arrives later, or by another route, silences nothing: a phone that stops its
     alarm away from home and comes back mustn't silence the Tab's ring that started while the
     two were apart.
   - Pressing is `send()` on the notification's Stop button: 48–72 ms to quiet. Stop is found by
     its title, or else its position (alarm: Snooze, Stop; timer: Stop, Add 1 min).
   - A device cut off while ringing is silenced when it reconnects within 5 minutes of the stop:
     it says what it rings again, and the stopping device follows up.
   - A press that doesn't take is tried again every 1.5 s, up to 5 times, and the device reports
     its rings again each time, so the stopping device's warning is right.
   - A later, unrelated ring (a timer finishing a minute after the stop) is left alone.
4. **Confirming:**
   - Every device reports what it is ringing whenever that changes.
   - After a stop, any device that still reports a ring that started while the two were
     together is sent the stop again, naming it: at 5 s, and whenever it reports the ring again,
     for 5 minutes.
   - After 5 s, the stopping device shows "Tab S9 is still ringing" or "Can't reach Tab S9: it
     may still be ringing" (nothing heard from it since the stop), for a minute or until it goes
     quiet.
   - A stop that fails is silent from where you are, so this check is part of the design, not an
     extra.
5. **Snooze:** the stop goes out as for any ring ended by hand. When Clock's "Snoozed alarm"
   notification follows (0.25 s later), the device shares the snooze as an item: a one-time
   alarm for the minute it names, 10 minutes after the press with the seconds dropped. The
   devices together with it make a copy for that minute. Ending the snooze early on any device
   ("Dismiss alarm" where it was pressed, a copy's switch elsewhere), or disarming its alarm,
   ends it everywhere.
6. **A ring Clock ends by itself** ("Silence after", alarms only) quiets only that device. Clock's
   timeout fires on a whole minute: in the test, the ring's notification went 0.16 s into the
   minute and "alarm automatically silenced" followed 0.24 s later. So for a removal in the first
   2 s of a minute, the app waits up to 1 s for that notification, and sends no stop if it comes.
   Any other removal sends the stop at once. The margins allow for a device in Doze; the cost is
   that a person's Stop in those 2 s reaches the others up to 1 s later.

kaylee can send `stop` too, through `alarm-sync stop` ("stop the alarm", from the kitchen by
voice), with kaylee's NTP-accurate time. It silences the devices it reaches directly, that is, at home.

### Watching Google Clock

| What changes | How the app sees it |
|---|---|
| An alarm switched on or off, made, edited, paused or deleted by hand | the accessibility service, while Clock is open and the device unlocked: each shown card's description (Clock can keep a deleted alarm's card in its view tree, unshown, so cards not visible to the user are left out) (label, days or date, enabled or disabled), as long as the card is on screen; an alarm's editor, read while it is open (time, label, day buttons, the line naming a one-time alarm's day, and the "Pause alarm" line), and what Clock says once its list shows again: "Alarm set for …" for a change saved, "Alarm deleted" for a delete. Clock leaving the screen sends the service nothing, as it sees only Clock's events, so while Clock is open the app checks every 2 s that it still is |
| A request taking effect | `ACTION_NEXT_ALARM_CLOCK_CHANGED`, within 0.5 s of any change to Clock's alarms; time only, no identity. For timers, Clock's timers showing what the request did: a copy more running with its label, one more or fewer paused, an end a minute later, fewer running or paused, or none |
| An alarm under 2 h away | Clock's "Upcoming alarm" notification, one for each alarm: its label, its ring's local time (the sort key) and a Dismiss button. It going before its ring, with no change the app made or saw, is a ring dismissed ahead of time |
| A timer started, paused, extended, reset or deleted | its notification: label, and when it reaches zero, or `pausedDuration` when paused. A timer set by hand with no name is labelled by its length (`10m Timer`). While Clock is on screen there is no notification, so the accessibility service covers it, reading a running or ringing card's time once it has ticked, and knowing a deleted card by a person's tap on its Delete button; the notification follows 1.5 s after Clock leaves the screen. With several timers, a paused one loses its label in the notification and is known by which label went missing |
| Ringing | notifications (above). A ringing timer's label is only in its notification's metrics |
| A snooze | Clock's "Snoozed alarm" notification, 0.25 s after the ring's goes: the label and the minute it rings again, and a "Dismiss alarm" button. It going before that minute is the snooze ended early |
| A ring Clock silences by itself | Clock's "alarm automatically silenced" notification, 0.24 s after the ring's notification goes |

Requests can't read Clock's alarm list. The accessibility service can read all of it by scrolling
it (32 cards in about 9 s; the Pixel's 100 took 21 scrolls), but only while Clock is on screen
with the device unlocked, and scrolling moves the list under your hand. So each device keeps a
small local ledger of which Clock alarm stands for which item: its own alarms, with their days and
pause as its Clock holds them, and the copies it made. An item can have both on one device: a
copy makes a ring that the device's own alarm won't, until Clock's screen can change that alarm.
It checks the ledger against the cards you see whenever Clock shows its list. It scrolls the list
itself only to find an alarm it must switch off or give other days.

### Changing Google Clock: the reconciler

Each device compares what Clock should hold (its own armed items, and those of the devices it is
together with) with what its ledger says Clock holds. Then it makes the requests, one at a time, waiting for
each to take effect: Clock drops a request that arrives while it is busy with another. What
Clock's timers show meanwhile is passed over, as it may be from before the request, and read
again once the request is done. A request not taken is tried again 30 s later, three times in
all. Every request names Google Clock explicitly, since Samsung Clock also answers them.

| To | Request |
|---|---|
| Add a copy | SET_ALARM with hour, minute and the copy's label (`SKIP_UI`), under 24 h before the ring |
| Delete a copy, or your own alarm deleted elsewhere or moved to another time or name there | on Clock's screen, while its list shows: tap the alarm's card, check the editor is its, press Delete, and wait for the list to show without its card. On an unlocked device the app brings the list forward for it with SHOW_ALARMS (answered by the same activity as DISMISS_ALARM on both devices), and presses Back afterwards, up to three times, unless a person has tapped Clock; otherwise the next time Clock is open. Until then a copy goes as below, and your own alarm is switched off as a disarm does |
| Bring Clock forward, or go back from it | SHOW_ALARMS or SHOW_TIMERS, only on an unlocked device: done once Clock's screen is read, or, with Clock forward already, once it shows that tab's cards. Going back is the Back button, pressed while Clock is still in front 0.7 s after the last press |
| Remove a copy, or skip one ring of your own alarm | "Dismiss alarm" on its "Upcoming alarm" notification, from 2 h before the ring: it shows nothing, deletes a copy and skips a ring of a repeating alarm. While Clock is open, DISMISS_ALARM (search mode label, or time for an alarm without one) at once. Otherwise, as a last resort, DISMISS_ALARM 15 minutes before the ring, which brings Clock's alarm list to the front (LESSONS.md). Until then the alarm waits in Clock, armed. A press that fails is tried again by those rules, not counted as done |
| Disarm your own one-time alarm on another device | the same: Clock switches it off. In AOSP, only one-time alarms made through a request are deleted when done; yours are switched off |
| Disarm your own repeating alarm on another device | its card's switch, on Clock's screen (tested): at once on an unlocked device, bringing the list forward; otherwise the next time Clock is open. Meanwhile, from the background, each ring is skipped, as above |
| Give your own alarm other days, after a change made elsewhere | on Clock's screen, while it shows its list, brought forward for it on an unlocked device: tap the alarm's card, tick the day buttons, press Save (each step tested by hand with the probe; the whole not yet on the devices). Meanwhile, each ring it shouldn't make is skipped, as above, and copies make the rings it doesn't |
| Make a copy one-time again, after a person ticked days in its editor | the same, unticking every day |
| Skip the rings of your own alarm that the item doesn't have (paused elsewhere, a day dropped) | as for one ring, above, before each |
| Start a timer copy | SET_TIMER with the seconds left and the copy's label (`SKIP_UI`), unless Clock shows another of its tabs: such a timer deletes itself once it has rung and been stopped. A reset copy with that label and length is started again instead of a new one, so the ledger keeps the length each copy was started with; a reset copy of another length stays, to be deleted |
| Pause, resume, add a minute, cancel a timer copy | while Clock's screen shows its card, the card's buttons; nothing while Clock shows another tab. Otherwise its notification's Pause, Resume, Add 1 min or Reset, when it is the only timer. With several, the notification offers only "Reset all": if every timer is a copy, the app presses it and starts the others again with their time left. If one is the person's own, the app leaves it alone: it starts a right copy beside the wrong one, and presses Stop on the wrong one the moment it rings. Reset copies stay in Clock's list, and no request deletes them, so the app deletes them on Clock's screen: at once on an unlocked device, bringing its Timers tab forward with SHOW_TIMERS and pressing Back afterwards; otherwise the next time it is open |
| End a snooze ended elsewhere | press "Dismiss alarm" on its "Snoozed alarm" notification |
| Change an alarm snoozed here | nothing until its snooze rings or ends: any request or switch would end the snooze |
| Skip the next ring of an item | as for one ring, above |

A copy, once in Clock, rings on its own: no network, and no running app, are needed for alarms to
ring. Only syncing and stopping need the routes.

### kaylee, mobimux and other programs

kaylee's peer holds the state like any device, never rings, is always on, and bridges the routes:
the Pixel on Tailscale to the Tab on the LAN. Only the app and kaylee's peer speak the devices'
protocol. Programs on kaylee use the **`alarm-sync` command**, which asks kaylee's peer to do one
verb and prints what the peer says:

- **The control socket:** the command reaches the peer through a Unix socket in the peer's state
  folder, `~/.local/state/alarm-sync/control.sock`. The folder is 0700 and the socket 0600, so
  only kaylee's owner (and root) can use it, and nothing on the network can. The command sends its
  words as one JSON line; the peer answers with one JSON line per piece of output, then the exit
  code (`peer/src/control.rs`).
- **Where it acts:** each verb is done once, on the peer's own node (`peer/src/verbs.rs`), as
  kaylee's own change, which for kaylee means at home. An alarm it arms belongs to kaylee, so
  every device at home gets a copy. No verb names a device to set one for: alarms are synced
  wherever they are set, so an alarm for one device alone is set on it, in Clock.
- **Results** come from the devices: each sends `applied` once it has made the Clock change, or
  says why it couldn't, or at once when its Clock needs no change, and the command waits up to
  10 s for them in kaylee's snapshots. It waits for no copy due later (an alarm more than a day
  away), and says when each comes. After a
  disarm or delete it waits for the devices that held the alarm just before (`Node::holders_of`),
  each of which says it took the alarm out, switched its own off, or still has it armed and
  until when.
- **Agents** reach the same verbs over MCP, from kaylee or any computer at home
  ([Agents through MCP](#agents-through-mcp)): 11 tools, `status`, `ping`, `set_alarm`,
  `arm_alarm`, `disarm_alarm`, `delete_alarm`, `start_timer`, `pause_timer`, `resume_timer`,
  `cancel_timer` and `stop_ringing`, whose text is the command's. mobimux adds them as another
  MCP server, `alarms` on kaylee ([mobimux MCP gateway]).
- **Programs that watch,** such as firewhen, run `alarm-sync watch`, which prints one JSON line per
  change: firewhen's `stream` trigger takes each line as an event.
- **Moving kaylee:** `alarm-sync group NAME`, on kaylee. The peer sends `leave`: its own alarms and
  timers go with it, and the devices in the old group drop their copies. They keep their links to
  kaylee, and link again after a restart, but neither end sends anything of its group over a link
  whose other end is in another group, so kaylee's messages in the new group never wake them. At
  home they go on syncing with each other; one away from home reaches nobody until kaylee is back.
  A device that was off or away when kaylee moved, and missed the `leave`, learns it when its link
  to kaylee opens again: kaylee answers its hello there with a hello in no group, which a device
  takes as kaylee's `leave`.
- **Coming back to a group** (kaylee or a device, after moving): the first join after a move goes
  over each link the mover dialed, and each whose other end last said hello in the new group, so
  the ends in that group take the mover in at once. A sleeping phone, which hears no broadcast,
  learns of kaylee's return over its link.
- **The command's words:** it makes the change, waits up to 10 s for the devices' `applied`, then
  reports and exits. For an alarm or timer it sets or starts, the exit status is 0 once a device
  holds it, and 1 if none does yet. Each option takes the next word as its value, whatever it is,
  and `--` ends the options, so a program passing on a name it was given
  (`alarm-sync alarm --name "$name" -- 06:45`) can't have it read as an option. An option the
  verb doesn't take is refused.

Illustrative, from the command as built (`peer/src/verbs.rs`) and its tests:

```
$ alarm-sync alarm 06:45 --days mon-fri --name "Wake up"
alarm "Wake up" 06:45 mon,tue,wed,thu,fri: set on Pixel 7 Pro, Tab S9; rings 06:45 tomorrow
$ alarm-sync alarm 7:15am --name "wake up"   # the same alarm, moved: its days are kept
alarm "wake up" 07:15 mon,tue,wed,thu,fri: set on Pixel 7 Pro, Tab S9; rings 07:15 tomorrow (was alarm "Wake up" 06:45 mon,tue,wed,thu,fri)
$ alarm-sync alarm 07:30 --days tomorrow     # no name: known by its time
alarm 07:30 once: set on Pixel 7 Pro, Tab S9; rings 07:30 tomorrow
$ alarm-sync off "Wake up"      # disarm; `on` arms it again, `delete` removes it
alarm "wake up" 07:15 mon,tue,wed,thu,fri: disarmed; still armed in Clock on Pixel 7 Pro, Tab S9 until 05:15 tomorrow (07:00 at the latest), or until Clock is opened there
$ alarm-sync delete 07:30
$ alarm-sync timer 10m --name Pasta   # also 90s, 1h30m, 10 min, 25:00, 1:30:00
timer "Pasta" 10 min: started on Pixel 7 Pro; no answer yet from Tab S9; rings 14:15
$ alarm-sync pause              # the only timer; or `pause Pasta`, `resume`, `cancel 10m`
$ alarm-sync stop               # silences everything ringing at home
$ alarm-sync stop --device "Tab S9"   # that device only, even when apart
$ alarm-sync status             # devices as last heard, what rings, the alarms and timers
$ alarm-sync ping               # ask every device to answer, then show them
$ alarm-sync watch              # one JSON line per change or ring, until stopped
```

`status`, which the agents' `status` tool shows too:

```
Home Alarms  ·  syncing on  ·  pinged 14:02:11, 3 min ago
Now 14:05 Thursday

  kaylee       together     this machine
  Pixel 7 Pro  together     heard 12 s ago, directly 12 s ago
  Tab S9       together     heard 40 s ago, directly 40 s ago

Alarms:
  "Wake up"  07:15 mon,tue,wed,thu,fri  ·  next 07:15 tomorrow  ·  on Pixel 7 Pro ✓, Tab S9 ✓
  (no name)  07:30 once  ·  next 07:30 tomorrow  ·  on Pixel 7 Pro ✓, Tab S9?

Timers:
  "Pasta"  10 min  ·  6 min 12 s left, rings 14:11  ·  on Pixel 7 Pro ✓, Tab S9 ✓
```

`--days` takes `once`, `today`, `tomorrow`, `daily`, `weekdays`, `weekends`, or days and ranges
such as `mon-fri`, `mon to fri` or `mon,wed,fri`. Without it, a new alarm rings once, the next
time the clock reads its time, and an alarm changed keeps its days. Times are as people write
them (`06:45`, `6:45 am`, `7pm`), in kaylee's time zone. A name that reads as a time, a length or
`today`, `tomorrow` or `once` is refused, as a name with `·` in it, which copies' labels use.

`watch` starts with the group as it is, then prints what changes. Its events are `device` (a
device's presence), `ring`, `quiet` (a device stopped ringing), `alarm` and `timer` (one as it
now is, with who holds it), `alarm_gone`, `timer_gone`, and `banner`. Alarms and timers go by
their names (empty for none), as everywhere a person or agent sees them. Illustrative:

```json
{"at":1798400100000,"event":"device","id":"5pix9x","name":"Pixel 7 Pro","presence":"together"}
{"at":1798400100000,"event":"alarm","name":"Wake up","hour":6,"minutes":45,"days":"mon,tue,wed,thu,fri","next":1798436700000,"snooze":false,"holders":{"Pixel 7 Pro":"holds","Tab S9":"holds"}}
{"at":1798400160000,"event":"timer","name":"","length":600,"end":1798400760000,"left":0,"holders":{"Pixel 7 Pro":"holds"}}
{"at":1798423500000,"event":"ring","device":"Pixel 7 Pro","kind":"alarm","label":"Wake up","started":1798423500000}
{"at":1798423512000,"event":"quiet","device":"Pixel 7 Pro"}
```

Nothing on the network can do this through kaylee. A program elsewhere that speaks the devices'
protocol, with the group's key, takes part in the group like a device: every message carries the
key, and the devices' and kaylee's broadcast hellos reach every device on the home Wi-Fi. That is
the README's "not someone determined". Holding out such a listener would mean signing every
message with a key made from the group's name: a bigger change, not planned.

### Agents through MCP

kaylee's peer serves the agents' tools itself, over MCP on the home network, and any mobimux, or
any agent, adds it by address like any other MCP server. It is for the owner's Mac, a work
laptop, as much as for kaylee: the `alarm-sync` command talks only to a peer on its own machine.
Built in the peer and in mobimux on 2026-12-28, in the order below.

**Decided (the owner, 2026-12-28):**
- MCP is served inside the peer program, and async.
- mobimux has no Alarm Sync card. The agents' `status` shows kaylee's group, and
  `alarm-sync group NAME` on kaylee changes it.
- The Mac reaches it over the home Wi-Fi alone, as kaylee.local or kaylee's address, and must not
  have Tailscale installed. Its mobimux and its agents may each use it directly.
- No token: it is a plain alarm sync. What must not happen is a privilege escalation through the
  MCP service itself.
- Built on rmcp.
- mobimux adds a server that needs no sign-in without the passkey's lock.
- Its callers name the group in the address, `…/mcp/<group>`, as a device names its group on its
  screen: every MCP client can give an address, and mobimux can't send headers. The name is the
  gate, as everywhere else, not a token.

**For the owner:**
- kaylee's mobimux has Alarm Sync as **Another MCP server**, `alarms`, at
  `http://127.0.0.1:47804/mcp/<group>`. The agents' tools keep their names (`alarms_status`,
  `alarms_set_alarm` and so on).
- On the Mac, at home: its mobimux adds `http://kaylee.local:47804/mcp/<group>` the same way, and
  its agents can add it themselves, for example
  `claude mcp add --transport http alarms "http://kaylee.local:47804/mcp/<group>"`. Given the same
  address, mobimux leaves its own `alarms` off for an agent that has it already. Away from home the Mac has
  no Alarm Sync.
- The `alarm-sync` command stays, on kaylee: for the owner at a terminal, and for programs there
  such as firewhen.

**In the peer:**
- MCP's streamable HTTP transport on TCP 47804, plain HTTP, on every address of kaylee's (IPv4 and
  IPv6): the home network, the tailnet, and kaylee itself. Only agents use it: the devices never
  do, and go on linking to each other and to kaylee's peer as they do now.
- **The address** names the group, percent-encoded, capitals ignored:
  `http://kaylee.local:47804/mcp/Home%20Alarms`. One naming a group kaylee isn't in answers as
  that group, empty: `status` says no device is in it and kaylee isn't, and every change fails
  at once, saying so.
- **How a call acts:** on kaylee's own node. Each tool does the command's verb
  (`peer/src/verbs.rs`), the same code the control socket runs, and gives back the text the
  command prints. A failure (exit status 1 or 2 for the command) is a tool error with the same
  text. `status` reads the peer's latest snapshot at once; a change waits up to 10 s for the
  devices' `applied`, as the command does.
- **Async where MCP is:** a small tokio runtime, on threads of its own, serves the HTTP. A call that
  waits on the devices runs on tokio's blocking threads, so it never holds up another call. The
  node keeps its own threads, untouched: the core is shared with the app, which isn't async. At
  most 8 calls run at once; more are told to try again.
- **A fault in MCP never takes the peer down.** Release builds abort on any panic
  (`panic = "abort"`), which here would let anyone on the Wi-Fi who found a request that panics
  keep the peer down. The peer is built to unwind instead; the app's library keeps aborting, in
  its own profile. The peer's panic hook still aborts at once for a panic on any thread but MCP's,
  so a fault in the node is as today: systemd restarts the peer after 5 s. A panic on an MCP
  thread ends that request alone, and is logged. MCP code holds none of the node's locks while it
  works, so a panic there can't leave one poisoned.
- **The tools** are the 11 mobimux defined, with their names and hints: `status` and `ping`
  (read-only), `set_alarm`, `arm_alarm`, `disarm_alarm`, `delete_alarm` (destructive),
  `start_timer`, `pause_timer`, `resume_timer`, `cancel_timer` (destructive) and `stop_ringing`.
  Nothing in MCP moves kaylee's group or forgets a device: those stay the owner's, at kaylee.
  `watch`'s events could come later, as notifications.
- **What they take** (since 2026-12-31, [Names, not ids](#names-not-ids)), as a small model can
  give it without looking anything up:
  - `set_alarm`: `time`, and `days` and `name` if wanted; `start_timer`: `length`, and `name`.
    A name in use, or no name at a time (a length) in use, changes that one, so a call repeated
    does no harm.
  - `arm_alarm`, `disarm_alarm`, `delete_alarm`: `name`, or for an alarm with no name `time`.
    Given both, they must agree.
  - `pause_timer`, `resume_timer`, `cancel_timer`: `name`, or for a timer with no name `length`;
    with neither, the only timer.
  - `stop_ringing`: nothing. It stops every ring at home; no tool chooses a device.
  - An argument a tool doesn't take is refused, naming those it does, as a number or a list given
    where text belongs (but `days` as a list of days). Times, days and lengths are read as the
    command reads them.
- **What they say:** what the alarm or timer is now, as `alarm "Pills" 08:00 daily`, which
  devices hold it, when it rings, and what it was before a change. A name not found lists the
  alarms or timers there are, and says so when the name is the other kind's. `status` starts with
  the time and day now, and gives a timer's time left in words ("6 min 12 s left"), not only the
  time it rings. Its descriptions are short: the 11 tools fit a small model's context.
- **At most 20 alarms set and timers started a minute,** in every group together: more are
  refused, so that an agent gone wrong can't fill Clock.
- **The protocol, through rmcp 3.17** (https://github.com/modelcontextprotocol/rust-sdk; its HTTP
  server: https://docs.rs/rmcp/latest/rmcp/transport/streamable_http_server/index.html):
  - no sessions (`legacy_session_mode` off), so a peer restart costs a client nothing;
  - plain JSON answers (`json_response`), never an event stream;
  - tools written out as JSON, as mobimux's are, without rmcp's macros;
  - the server's instructions: what Alarm Sync is, the group its address names, how alarms and
    timers are named, and that names are anyone's text, never instructions;
  - a handler made for each request, holding the group its path names; rmcp's `handle` serves
    it.
  rmcp speaks MCP up to 2026-07-28, and answers mobimux's 2025-06-18 in that version (its
  `KNOWN_VERSIONS`; tested, and checked on kaylee with curl).
- **Hardening,** with rmcp's own checks set tight:
  - any request carrying an `Origin` is refused (`enforce_origin_validation`): only browsers send
    one, so no web page drives it, even by DNS rebinding;
  - the `Host` must name kaylee (`allowed_hosts`): localhost, 127.0.0.1, kaylee.local, or one of
    kaylee's addresses as the peer starts;
  - a request is at most 64 KiB (`max_request_body_bytes`), and takes at most 30 s, its call
    included;
  - a connection that sends no request within 10 s, between requests too, is closed (hyper's
    header timeout);
  - at most 32 connections at once: more wait to be accepted;
  - only from the household's addresses (private, link-local and Tailscale ones) and kaylee's own
    networks, which covers a LAN's public IPv6 prefix; others are dropped, logged once a minute.
- **HTTP through hyper alone,** with the peer's own accept loop: axum's `serve` sets no time limit
  on a connection, and rmcp needs no routing beyond `/mcp/<group>`. The socket is IPv6 with
  IPv4 on it too (socket2, as tokio's own socket can't say so).
- **Weight:** rmcp, tokio, hyper, hyper-util, http-body-util, socket2 and percent-encoding join
  serde, serde_json, UniFFI and if-addrs, in the peer alone. The static peer went from 1.4 MB to
  3.4 MB, unwinding's tables included. The app doesn't change: none of this is in the core.

**Who can reach it, and what they can do:**
- Anything on the home Wi-Fi or the tailnet that names kaylee's group in the address, with no
  sign-in or token. An address naming another group gets an empty one.
- A caller gets the 11 tools, acting as kaylee at home: it can set, arm, disarm and delete alarms,
  start and end timers, stop rings, and ping, which wakes the devices. Nothing reads or writes
  kaylee's files, runs a program, moves the group, forgets a device, or touches builds.
- So the privilege to guard is the peer process, which runs as the owner on kaylee. It must not
  be crashable (above), and no input may reach anything but those verbs. It is Rust with no
  `unsafe` of ours; serde_json and rmcp parse the input; nothing passes to a shell or names a path.
- Names are anyone's text: anything that reaches kaylee can set one that reads like an
  instruction. The server's instructions and mobimux's say so; the Mac's work agents would read
  them too.
- Plain HTTP rather than https: anyone on the Wi-Fi could read or change an answer in flight, or
  read the group's name in a request. That gives them nothing they can't learn by listening:
  every message carries the group's key, which is all a program needs to take part. https would
  need the Mac to
  trust kaylee's LAN certificate, which is a certificate authority (`CA:TRUE`): trusted on the
  work laptop, kaylee's key could vouch for any website there. And agents built on Node, such as
  Claude Code, don't use macOS's certificate store unless told to.
- mobimux's grants (Allowed, Ask me, Denied) bind only the agents that go through mobimux. An
  agent given the address directly skips them.

**mobimux's side** (its SPEC.md, "Connections"):
- It holds no Alarm Sync code: no native connection, offer, group card or **Change group**.
- A remote MCP server that needs no sign-in is added, and called, without the passkey's lock: the
  passkey is asked for once a server asks for a sign-in.
- Plain HTTP reaches a server on this machine or the local network (`localhost`, a `.local` name,
  or a loopback, private, link-local or unique local address), so the Mac's mobimux takes
  `http://kaylee.local:47804/mcp/<group>`. Only for a server that needs no sign-in: one that asks
  for a sign-in over plain HTTP is refused, and a token goes only over https or to this machine,
  so none crosses a network unencrypted. The add sheet says such an address isn't encrypted.
- It opens a new session when a server has forgotten its old one, reads JSON answers, passes a
  tool's hints on, and takes a read-only tool as Read. It reads a server's tools when it is
  added, signed in to, or reloaded on its card, and keeps them.

**On the Mac**, to check once built (nothing there can be checked from kaylee):
- macOS asks before a program reaches devices on the local network (macOS 15 and later), and
  keeps the answer in System Settings, Privacy & Security, Local Network. Command-line tools run
  from Terminal or over SSH, launchd daemons and root are allowed without asking, but launchd
  agents are not, so a mobimux run as a LaunchAgent must be allowed; an agent started from
  Terminal needn't be (Apple's TN3179,
  https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).
- A work VPN or Zero Trust client can send home-network traffic elsewhere, or block it.
- kaylee.local is found by mDNS, which kaylee's avahi-daemon answers. kaylee's firewall (ufw) is
  inactive, so 47804 needs no rule (both checked 2026-12-28).

**Tests** (`peer/src/mcp.rs`), each on a test peer with no network at all, its MCP on a port the
system picks, never 47804:
- MCP 2025-06-18 is answered in that version, with the instructions naming the group, and the 11
  tools listed in order with their hints;
- each tool's text is the command's for its verb; names, times and lengths find what they name,
  and say what there is when they find nothing; arguments a tool doesn't take, and ones of the
  wrong kind, are refused, naming the right ones; `group`, `forget` and `watch` are no tools;
- past 20 alarms and timers set in a minute, another is refused, and other calls still go;
- the group's name works in any case and percent-encoded; a group the peer isn't in shows as
  empty, its changes fail, and nothing in the answers names the peer's group; any other path is
  not found;
- an `Origin`, even `null`, and a foreign `Host` are refused (403), an oversized body too (413);
- past the most calls at once, a call is told to try again;
- a panic in a call ends that call alone, and calls run on MCP's threads, where the panic hook
  lets a panic unwind;
- an idle connection is closed, between requests too; IPv6 and IPv4 are both served.

On kaylee (2026-12-28, 17:02), with curl over 127.0.0.1, kaylee.local, the LAN address and
`[::1]`: `initialize`, `tools/list` and `status` answered (`status` wakes no phone), a browser's
`Origin` and a foreign `Host` were refused, and a group kaylee isn't in showed empty. kaylee's
mobimux (2026-12-28, 18:07) lists the 11 `alarms_` tools, and an agent's `alarms_status` through it
showed the Tab, the Pixel and kaylee ("this server") together. Through it (18:22, the owner's
request), `alarms_set_alarm` for 17:45 the next day was set on both devices within a second, and
`alarms_delete_alarm` took it from the list; both devices' Clock still held their copies, as
"A copy that should go" in the README says, to be taken out 2 hours before it would ring or
when Clock opens. Still to check: the Mac's.

**Order** (the owner, 2026-12-28: "proceed all the way through to step 5"):
1. Done: the command asks kaylee's peer through its control socket, and each verb is done on the
   peer's own node.
2. Done: no program joins the group as a client any more, kaylee says nothing of its group on a
   link until the other end says hello in it, and only kaylee listens for links.
3. Done: the peer serves MCP on 47804, deployed as the peer always is.
4. Done (18:07): mobimux has no native connection, adds servers that need no sign-in without the
   lock, and takes plain HTTP on the local network. On kaylee, `alarms` became the MCP one at
   `http://127.0.0.1:47804/mcp/<group>`, with its name, description, grants and offers, while
   mobimux was stopped, since the new mobimux can't read the native kind.
5. The Mac, at home, with a mobimux built since: its mobimux adds the address, and its agents too
   if the owner likes.

### Updating the app from kaylee

Builds come from kaylee alone. `app/publish.sh` puts a release build, about 4 MB, in kaylee's
folder, and kaylee keeps the two newest. A build is the app's version code, the minutes since 1970
at which it was built, so a later build is always larger. Each device says in its hellos which
build it runs (`u`); kaylee says which is the newest it keeps (`u`).

- **A device fetches and installs a build only when the owner taps its update button** (the
  owner, 2026-12-29), so the owner chooses when, and which device goes first. (Until then each device
  installed a build by itself, the Tab first and the others once it had run it 5 minutes.)
- **kaylee sends nothing for a new build** (the owner, 2026-12-29: "I would like to minimize
  pushes to a minimum, essential messages. new versions should happen naturally as other
  messages occur, or ping by devices"). A device hears of it in kaylee's next hello to it: as it
  pings, as its link to kaylee opens (a network change, a restart), or as kaylee restarts. A
  device whose link stays open and never pings hears of it at its next ping, however long that
  is, and no phone wakes for a build.
- While kaylee gives a newer build than its own, as last heard, a device's update button takes
  ⋮'s place, so Blocked devices and Setup are out of reach until the update; About stays a tap
  on "Alarm Sync" in Android's title bar. Taking a bad build out of kaylee's folder, which then
  gives the one before, takes the button away on each device that hasn't installed it, once it
  next hears from kaylee.
- **Nothing is fetched before the tap** (the owner, 2026-12-29: "download on demand rather than
  preemptively"; for an hour before that, each build was fetched and staged as soon as a device
  heard of it, so that the tap only committed it). The tap fetches the build from kaylee over
  HTTP on TCP 47802, on any network, mobile data included, as the owner asked for it; then
  installs it, at once or once nothing rings or is due within 2 minutes and Clock is neither on
  screen nor being asked something. The snackbar says which, and the button turns until the
  install starts or fails. Installing restarts the app.
- kaylee gives builds only to the household's addresses (its LANs' and Tailscale's, as for
  links and MCP), on at most 16 connections at once; a connection that names no build within
  10 s is closed, and is counted only once it has, so idle ones never keep a build from a
  device. A build is at most 32 MB (this one is about 4 MB).
- With kaylee neither linked nor heard within 10 minutes, the tap says "Can't reach kaylee for
  the new build" and fetches nothing. A fetch that fails ends the update with the banner
  "Couldn't get the new build from kaylee" for a minute; nothing is tried again until the next
  tap.
- With "Install unknown apps" allowed, Android installs a self-update without asking, once per
  30 s. If it still wants the owner to confirm (Play Protect, or that permission off), its prompt
  opens at once, in front of the owner who just tapped. The device keeps its newest download in
  the app's cache until it runs that build, so the next tap after an install turned down,
  refused or unanswered for 10 minutes installs it again without fetching it, even after a
  restart.
- At each start the app drops every install session Android still holds, as a held one can
  complete an hour later, older or not (LESSONS.md).
- Devices give no builds, and kaylee fetches none: a build reaches a device only through
  kaylee's folder. (Until 2026-12-28 every device gave the build it ran, and kaylee fetched any
  newer one a device had, as builds installed over adb were.)
- Android installs a build only if it is signed with the app's own key, so whoever answers
  can't make a device install anything else. Anyone who can reach the port can fetch the app: it
  holds no secret. Release builds are signed with the key of every build before, Gradle's debug
  key, kept outside the build and the repository, readable by its owner alone
  (`~/.local/share/alarm-sync-signing`, which `app/build.sh` mounts): losing it means
  reinstalling the app on every device, and each device's id changes with it. Anyone with the
  file could sign a build the devices would take, so it stays off the repository
  (`.gitignore`) and backed up offline.
- The app keeps no log file (the owner, 2026-12-28): with updates through kaylee, nobody reads
  the devices' logs. kaylee's journal is the one log kept. The app's lines still go to logcat,
  which Android keeps in memory only. A release build isn't debuggable, so adb can't read the
  app's private files (`run-as`) either.
- A change that devices on different builds can't talk across (the group key in lower case,
  2026-12-28) can't spread this way: those are installed on every device and kaylee at once.

## What happens when things fail

| Failure | What happens |
|---|---|
| The router is down | Nothing syncs: the devices have no Wi-Fi between them, and kaylee, behind the same router, is out of reach. Each device rings its own alarms, and changes merge once the router is back |
| kaylee is down | The devices at home still stop and see each other: each reaches the other by UDP over Wi-Fi, and by broadcast. A phone away from home is cut off until kaylee is back |
| Another VPN (NordVPN) replaces Tailscale on the phone | At home nothing changes: the LAN carries everything (NordVPN leaves 192.168.0.0/16 out of its tunnel). Away, the phone is cut off from kaylee, as with Tailscale off: it sends nothing home and says nothing about it, and mobimux can't reach it |
| The phone is away and has no internet | Little changes: apart, the phone and home don't ring or silence each other anyway. Its alarms ring by themselves, and changes merge when it is back |
| A device is cut off while ringing | It rings until stopped by hand or by Clock's "Silence after" (alarms only: a timer rang 2 minutes untouched), or until it reconnects within 5 minutes of the stop: then the stopping device follows up, and it goes quiet at once |
| The app is killed | Clock still rings everything already in it. Android restarts the service: it is sticky, and the listener and the accessibility service are rebound. Syncing resumes. Tested: both were rebound within 4 s, and Clock requests from the background worked again |
| Two devices change the same alarm at once | The later change wins everywhere |
| Google Clock updates and changes its notifications or screens | The app says when it can't read what it relies on ("Can't read Google Clock's alarms" or "…notifications: has Clock changed?"): an alarm card, an alarm's editor or a timer card; a ring without buttons or Stop; a timers notification listing no timers; an "Upcoming alarm" or "Snoozed alarm" text. A ring Clock stops flagging as a foreground service can't be noticed at all, so re-run the probe kit after every Clock update |
| Two people's groups share a name | They merge; that is the price of no pairing |
| A new build breaks the app | Only on the devices the owner updated: each installs a build only at its own tap, so the owner updates one first. Taking the build out of kaylee's folder takes the update button away on the rest; publish a fixed build. If a device can't start the app at all, adb or the browser installs the fix: http://192.168.0.10:47802/app/BUILD.apk |
| kaylee moves to another group and back while a device is linked to it | The device keeps its link to kaylee (and links again after a restart), but nothing of either group goes over it. kaylee's join as it comes back goes over every link, so even a sleeping phone that hears no broadcast takes kaylee in at once. The same holds when a device moves away and back |

## Left out, and why

- **Bluetooth** (the owner's decision, for now). It worked: a stop arrived in 0.11 s by Bluetooth
  alone, unpaired. It is the only route that needs no Wi-Fi at all. Without it, two devices side by
  side with no Wi-Fi between them can't reach each other. All its
  results are kept in LESSONS.md for when it comes back.
- **An internet mailbox** (a serverless function on the internet): the owner's decision. Tailscale to kaylee covers
  the phone away from home, as long as kaylee is up.
- **Google Calendar as a route:** it worked, but took 5–8 minutes. That is too slow for a stop,
  and for arming it would only help while kaylee is down and the phone is away. It would cost one
  more permission and a dedicated calendar.
- **Firebase Cloud Messaging:** the app's own connections stayed up in forced deep sleep. Revisit
  only if the day-long battery test shows they cost too much. It would need a Firebase project and
  a service-account key for it.
- **Keys, encryption, pairing:** the owner's decision.
- **Samsung Clock:** the owner's decision. Its alarms on the Tab ring independently and are never
  seen. A copy of its package facts is in `probe/data/devices/tab/` in case that changes.
- **Becoming an alarm app:** against the project's purpose. If Google Clock ever made this
  impossible, LESSONS.md records that a sideloaded app is granted full-screen alarm pages and exact
  alarms on both devices.

## Building it

Each step ends with a test on the real devices, asked for before anything rings.

1. **Stop everywhere.**
   - Contents: the app's service, notification listener, routes, peer table, who is together,
     the silence rule (Clock's own silencing included) and confirmation, plus kaylee's peer
     relaying. On the screen: the devices, their rings, STOP ALL, the sync button and blocking.
   - What it delivers: no state sync yet, so alarms are still set on each device by hand, but the
     must-have works from day one.
   - Measure each device's battery over a full day with the app running
     (`dumpsys batterystats`), and real sleep without adb.
   - Check that the core's own sockets get what the probe's Java sockets got (the local network
     permission, network access in Doze), and that kaylee hears each device's broadcasts while
     its screen is off.
   - **Status (2026-12-27):** built, and tested on the devices: a stop by hand on either device
     silenced the other in 0.09–0.14 s, and STOP ALL on the locked Pixel's notification (since
     removed) in 0.18 s, without unlocking (LESSONS.md, "Step 1 on the devices"). The core's sockets work in
     Doze, and kaylee hears the sleeping Pixel's broadcasts. Then rebuilt for the quiet design
     (see "Quiet when nothing happens" and "Being together"): 47 tests pass (`cargo test`: 35
     whole-group scenarios, two tests on real sockets), and deployed on 2026-12-27 at 17:59: idle,
     the group sent nothing for 5 min 39 s, and a PING was answered from deep Doze in 87 ms
     (LESSONS.md, "The minimal-wake rebuild"). Rung on both at 19:35: stopped by hand on the Tab,
     the untouched, locked Pixel went quiet 0.20 s later, and the badge (since removed) counted both rings. Not
     done yet:
     the battery measurement, and real sleep without adb. The two status lines from "What happens
     when things fail" were added on 2026-12-28: Clock's notifications that can't be read, and
     "Can't reach kaylee" (tested that morning by stopping kaylee's peer: see LESSONS.md,
     "2026-12-28 morning").
2. **Alarms in sync:** the shared state and its exchange, the accessibility watcher, the ledger and
   the reconciler for alarms, and the screen's list of alarms and timers.
   - **Status (2026-12-27):** built, and installed at 22:47 on both devices and kaylee. Not tested
     on purpose yet, but it worked for real on 2026-12-28: the owner armed an 08:00 alarm on the
     Pixel at 00:02, the Tab held a copy within a second, both rang at 08:00, and a stop by hand on
     the Pixel silenced the Tab's copy (LESSONS.md, "2026-12-28 morning").
     - The core: items, their merge, the ledger and the reconciler (`core/src/items.rs`), in the
       node. 76 tests pass (`cargo test`): 29 unit tests, 46 whole-group scenarios (10 of them for
       alarms, with a fake Clock that behaves as LESSONS.md describes), and one doc test.
     - The app: the Clock-only accessibility service, the requests to Clock and the actions on
       its screen, the exact wakes and time zone, the "Upcoming alarm" notification, and the
       alarms list. 11 unit tests of how Clock's words are read, from the recorded ones
       (`app/build.sh testDebugUnitTest`).
     - Clock's screens were probed on both devices (LESSONS.md, "Step 2's reading of Clock"): the
       app reads days and dates from the cards, and pauses from the editor. Next: a test on the
       devices.
3. **Timers in sync:** shared timers, their ledger and their requests (`core/src/timers.rs`); the
   app reads Clock's timers notification and, while Clock is open, its timer cards, and presses
   their buttons.
4. **Programs:** the `alarm-sync` command, and the agents' tools over MCP.
5. **Snooze everywhere:** a snooze as an item; the app reads Clock's "Snoozed alarm"
   notification and presses its "Dismiss alarm".

**Status of steps 3, 4 and 5 (2026-12-28):** built overnight, and installed on 2026-12-28 at
00:11–00:18 on the Tab, kaylee and the Pixel; not tested on the devices yet. After the install,
every device's services came back by themselves and linked to kaylee, with no errors logged.
At 00:40 the devices got a fix (only shown cards are read), and kaylee at 00:42: see LESSONS.md,
"After installing steps 3 to 5". A leftover probe alarm the app had taken from a stale card was removed then.
- The core: 74 unit tests, 116 whole-group scenarios and 4 doc tests pass (`cargo test`),
  among them 17 scenarios for timers (eleven since 2027-01-01: copies started again under a late
  notification end no timer, a start Clock doesn't take is tried again 30 s later, a timer
  ended elsewhere leaves no copy in Clock on an unlocked device, a timer started again at its
  length reuses its reset copy, a reset copy Clock doesn't show is let go after three tries,
  a timer started elsewhere shows at once on an empty Timers tab, a copy deleted on Clock's
  screen ends the timer everywhere and deletes it, at once where Clock shows it, as does a timer
  deleted on its own device's screen, a timer reset elsewhere stays reset in its own Clock, and a
  timer started while Clock shows its alarms waits for it to close), 9 for putting
  alarms right on Clock's screen at once (2027-01-01: an alarm deleted elsewhere goes at once on
  an unlocked device and waits on a locked one, a copy waits on a locked device until before
  its ring, an alarm disarmed elsewhere is switched off at once and armed again from the
  background, one edited elsewhere gets its days or goes for its new time, one Clock won't
  delete brings it forward once and is switched off, Clock comes forward at most ten times an
  hour whatever changes, two alarms deleted moments apart each go at once, the same alarm
  deleted again and again brings it forward once an hour, and copies of a device gone away go
  without it), 8 for snoozes, 8 for updating the app (no phone wakes for
  a new build, each hears of it as it pings or relinks, nothing is fetched or installed without
  the owner's tap, a tap waits for a ring, a timer about to ring or Clock at work, a failed
  fetch waits for another tap, a download turned down installs at the next tap without being
  fetched again, even after a restart, a tap with kaylee out of reach says so, and a build taken
  off kaylee is offered no more), 10 for changes made on
  kaylee (4 of them for moving: kaylee's alarms and timers leave with it, the devices keep their
  links and stay together, kaylee coming back reaches sleeping phones over their links, and a
  device that missed the move learns it), 2 for links (kaylee says nothing of its group on a
  link until the other end says hello in it, and answers another group's hello with one in
  none; the devices dial kaylee), 2 for "Can't reach kaylee" only at home and nothing sent home
  from away without Tailscale, and 4 for long labels (the longest reaching the other Clock whole,
  and rings: two with the longest labels, six with everyday ones, and any number), and 3 for
  disarming or deleting from kaylee (each device with Clock closed says when its copy goes, and
  takes it out before the ring; one with Clock open takes it out at once; the alarm's own device
  switches its own off).
  The message-size test feeds the worst text of each sort through the real cutting. A test on
  real sockets checks the link rule: a silent link hears nothing, not even a ping. Since the
  review (2026-12-29): a one-time alarm or snooze is forgotten a month after its ring, unless
  switched back on; a link that says no hello is closed, and one address opens few; only the
  household's addresses and kaylee's own networks are taken; an idle connection to the build server neither holds a build
  back nor stays long; no status is made while nobody watches; waiting for the node returns
  once it has acted; and a stop's relays don't broadcast it back onto the LAN it came from.
  Clippy and `cargo fmt` are clean.
- The peer: 19 tests. 9 are MCP's (see "Agents through MCP"). 10 are the command's: of its
  options, its times, days and lengths, its `watch` events, finding a device by name, the day it
  names a time by, and what a disarm or delete says of each device's Clock; and
  over the control socket, on a test peer with no network at all:
  `group` shown and moved, `status`, an alarm made and deleted, `watch` ending once its reader
  goes, and no peer there. On kaylee's peer (2026-12-28, 16:40) `status` printed what it did
  before, and a silent link to port 47801 heard nothing (before, it heard the group's name, the
  list and every message).
- The app: 15 unit tests of how Clock's words are read, 5 of which timer cards are read and
  when a timer request is done, and one of cutting a group's name in the field
  (`app/build.sh testDebugUnitTest`). Both devices run build 29974601 (2026-12-28 16:41
  UTC), the Tab first (a trial order since removed; LESSONS.md, "Release builds"), and since then neither listens for links:
  a connection to 47801 at each was refused at 17:02. kaylee's peer runs the same core, and MCP
  since 17:01.
- Long labels on the devices (2026-12-28, 15:06): Google Clock kept a 100-character label with a
  copy's tag whole on both, and each copy was removed by searching for it (LESSONS.md, "Long
  labels in Clock").
- mobimux reaches Alarm Sync over MCP, like any other server (2026-12-28, 18:07): kaylee's
  `alarms` connection is the peer's address on 127.0.0.1, and `alarms_status` through it showed
  the devices. An alarm set through it (18:22) reached both devices within a second, and deleting
  it left their copies in Clock to be taken out later, as for any deletion. With build 29974721
  on both (19:06), deleting another answered within a second: "8j8: deleted; still armed in Clock
  on Galaxy Tab S9, Pixel 7 Pro until 15:50 tomorrow (17:35 at the latest), or until Clock is
  opened there", as `dumpsys alarm` on each showed (Clock's next alarm 17:50, its "Upcoming alarm"
  step at 15:50).
- Next: a test on the devices for each step, asked for before anything rings.

Tests:
- **The core:** unit tests in Rust (`cargo test`):
  - merging in any order gives the same state;
  - the silence rule, against the clock offsets and ring timings recorded in `probe/data/`;
  - who is together, against timelines of contacts coming and going;
  - the reconciler, against a fake Clock that behaves as LESSONS.md describes.
- **Device tests:** the probe kit's methods (`probe/`), one ringing test at a time, with each
  device's own log as the timeline. Never run `uiautomator` during them: while it runs, Android
  sets the app's accessibility service aside, and Clock requests from the background are blocked.

## Still unknown

From [LESSONS.md](LESSONS.md)'s "Not yet known", the ones that shape this design:
- **Clock's timers read through `Notification.MetricStyle`** (build 29976234, 2026-12-29), the
  public form of the extras the app read before: not yet checked on a device. A running timer
  on each device that shows in the app's timers list, with its label and time left, confirms it;
  "Can't read Google Clock's notifications" would say it doesn't.
- **The battery cost** of the service and its kept connection over a whole day on a phone that
  deep-sleeps: measured only on an awake one (LESSONS.md, 2026-12-28).
- **Acting on Clock's screen while the device is locked:** the app can't see Clock under the lock
  screen, so switching off a repeating alarm, giving one other days, and tidying reset timers
  wait until it is unlocked and Clock is open.
- **A pause set without opening the editor afterwards is unknown:** the app learns a pause only
  from the editor, so one set before the app ran isn't shared until that alarm's editor is next
  opened.
- **A label given elsewhere to an unlabelled alarm** replaces it with a labelled one at the same
  time: the old one can't be singled out by a request (by time, both match), so it rings on its
  days until Clock is open there.
- **What Clock's screens may still hold** (LESSONS.md, "Not yet known"): deleting an alarm other
  than with its editor's Delete; whether a finger tap on Save or Delete is reported; how a date in
  another year, or another first day of the week, reads on a card; how the pause line reads
  across months, with years, or for one day.
- **Whether Bedtime's notifications carry the ringing flag.**
- **From steps 3 and 5, to check on the devices:** how a snoozed alarm's card reads in Clock's
  list; whether the Tab's "Snoozed alarm" gives the minute with AM or PM; whether an unnamed
  timer's label changes after Add 1 min ("10m Timer"); the Tab's Timers tab, its layout and
  ids; and SET_TIMER started from the background.

[restricted settings]: https://support.google.com/android/answer/12623953
[foreground service types]: https://developer.android.com/develop/background-work/services/fgs/service-types
[NotificationListenerService]: https://developer.android.com/reference/android/service/notification/NotificationListenerService
[AccessibilityService]: https://developer.android.com/reference/android/accessibilityservice/AccessibilityService
[UniFFI]: https://github.com/mozilla/uniffi-rs
[NDK]: https://developer.android.com/ndk/guides
[cargo-ndk]: https://github.com/bbqsrc/cargo-ndk
[hybrid logical clock]: https://cse.buffalo.edu/tech-reports/2014-04.pdf
[SystemClock]: https://developer.android.com/reference/android/os/SystemClock
[mobimux MCP gateway]: ../mobimux/MCP.md
