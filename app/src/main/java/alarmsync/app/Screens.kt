package alarmsync.app

import alarmsync.core.DeviceView
import alarmsync.core.HolderView
import alarmsync.core.Holding
import alarmsync.core.ItemView
import alarmsync.core.Presence
import alarmsync.core.Snapshot
import alarmsync.core.TimerView
import alarmsync.core.UpdateTap
import alarmsync.core.groupMax
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private enum class Page { MAIN, BLOCKED, SETUP }

/** The app: the main page and the pages its menu opens, with their dialogs. */
@Composable
fun App(checks: Checks, fix: (Fix) -> Unit, about: Boolean, showAbout: (Boolean) -> Unit) {
    val snap by Core.snapshot.collectAsState()
    val clockTrouble by ClockTrouble.lines.collectAsState()
    val s = snap ?: return
    var page by rememberSaveable { mutableStateOf(Page.MAIN) }
    var details by rememberSaveable { mutableStateOf<String?>(null) }
    var editGroup by rememberSaveable { mutableStateOf(false) }
    // The clock ticks only while the screen shows.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val now by produceState(System.currentTimeMillis(), lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                value = System.currentTimeMillis()
                delay(1000)
            }
        }
    }
    BackHandler(page != Page.MAIN) { page = Page.MAIN }
    when (page) {
        Page.MAIN -> MainPage(s, checks, clockTrouble, now, fix, { editGroup = true }, { showAbout(true) }, { details = it }, { page = it })
        Page.BLOCKED -> BlockedPage(s, now) { page = Page.MAIN }
        Page.SETUP -> SetupPage(checks, fix) { page = Page.MAIN }
    }
    if (about) AboutDialog(s) { showAbout(false) }
    if (s.group.isEmpty() || editGroup) {
        GroupDialog(s.group, { Core.node?.setGroup(it); editGroup = false }, { editGroup = false })
    }
    details?.let { id ->
        val d = s.devices.find { it.id == id }
        if (d == null) details = null else DeviceDialog(d, s, now) { details = null }
    }
}

@Composable
private fun MainPage(
    s: Snapshot,
    checks: Checks,
    clockTrouble: List<String>,
    now: Long,
    fix: (Fix) -> Unit,
    editGroup: () -> Unit,
    showAbout: () -> Unit,
    open: (String) -> Unit,
    go: (Page) -> Unit,
) {
    val c = LocalContext.current
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Row(Modifier.clickable(onClick = editGroup), verticalAlignment = Alignment.CenterVertically) {
                        Text(s.group.ifEmpty { "Alarm Sync" }, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Spacer(Modifier.width(8.dp))
                        Icon(painterResource(R.drawable.ic_edit), "Change the group", Modifier.size(18.dp))
                    }
                },
                actions = {
                    if (s.syncOn) {
                        FilledIconButton(onClick = {
                            Core.node?.setSync(false)
                            scope.launch {
                                val r = snackbar.showSnackbar("Syncing off", "UNDO", duration = SnackbarDuration.Short)
                                if (r == SnackbarResult.ActionPerformed) Core.node?.setSync(true)
                            }
                        }) { Icon(painterResource(R.drawable.ic_sync), "Syncing: tap to turn off") }
                    } else {
                        IconButton(onClick = { Core.node?.setSync(true) }) {
                            Icon(
                                painterResource(R.drawable.ic_sync_disabled),
                                "Syncing off: tap to turn on",
                                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                            )
                        }
                    }
                    // While kaylee gives a newer build, the update button takes the menu's place (the
                    // owner, 2026-12-29), turning while the update it started is under way.
                    if (s.update != 0u) {
                        val built = Text.built(c, s.update)
                        IconButton(enabled = !s.updating, onClick = {
                            scope.launch {
                                // It asks the node, which answers at once: off the main thread all the same.
                                val tap = withContext(Dispatchers.Default) { Core.node?.installUpdate() }
                                val said = when (tap) {
                                    UpdateTap.NOW -> "Getting the build of $built from ${s.updateFrom}"
                                    UpdateTap.AFTER_RINGS -> "Updates once nothing rings or is about to"
                                    UpdateTap.UNREACHABLE -> "Can't reach ${s.updateFrom} for the new build"
                                    UpdateTap.NOTHING, null -> null
                                }
                                if (said != null) snackbar.showSnackbar(said, duration = SnackbarDuration.Short)
                            }
                        }) {
                            if (s.updating) {
                                CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                            } else {
                                Icon(painterResource(R.drawable.ic_system_update), "Update to the build of $built")
                            }
                        }
                    } else {
                        Box {
                            IconButton(onClick = { menu = true }) { Icon(painterResource(R.drawable.ic_more_vert), "More") }
                            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                                DropdownMenuItem(text = { Text("Blocked devices") }, onClick = { menu = false; go(Page.BLOCKED) })
                                DropdownMenuItem(text = { Text("Setup") }, onClick = { menu = false; go(Page.SETUP) })
                                DropdownMenuItem(text = { Text("About") }, onClick = { menu = false; showAbout() })
                            }
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { pad ->
        LazyColumn(contentPadding = PaddingValues(top = pad.calculateTopPadding(), bottom = pad.calculateBottomPadding() + 16.dp)) {
            val banners = buildList {
                if (!checks.clock) add("Google Clock isn't installed" to null)
                if (!checks.listener) add("Notification access is off" to Fix.LISTENER)
                if (!checks.switching) add("Clock access isn't granted: alarms you change in Clock aren't shared (see Setup)" to null)
                if (!checks.usage) add("Usage access is off: alarms you change in Clock aren't shared" to Fix.USAGE)
                if (!checks.overlay) add("Display over other apps is off: alarms from your other devices aren't set here" to Fix.OVERLAY)
                clockTrouble.forEach { add(it to null) }
                if (!checks.nearby) add("Nearby devices permission is off" to Fix.NEARBY)
            }
            items(banners) { (text, f) -> Banner(text, if (f == null) null else ({ fix(f) })) }
            s.blockedNotice?.let { item { Banner(it, null) } }
            if (!s.syncOn) {
                item {
                    Banner("SYNCING IS OFF ON THIS ${Text.deviceNoun(c).uppercase()}\nIt acts on its own. Tap the sync button to sync.", null)
                }
            }
            items(s.banners) { Banner(it, null) }
            items(s.unreached) { Banner(Text.unreached(c, it, now), null) }
            val ringing = s.devices.filter { it.rings.isNotEmpty() && (it.isMe || it.presence == Presence.TOGETHER) }
            if (s.ringing && ringing.isNotEmpty()) {
                item {
                    val labels = ringing.flatMap { d -> d.rings.map { Text.ringLabel(it) } }.distinct()
                    Header("RINGING: ${labels.joinToString(", ")}")
                    Button(
                        onClick = { Core.node?.stopAll() },
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).height(96.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = MaterialTheme.colorScheme.error,
                            contentColor = MaterialTheme.colorScheme.onError,
                        ),
                    ) { Text("STOP ALL", style = MaterialTheme.typography.headlineMedium) }
                    Spacer(Modifier.height(8.dp))
                }
            }
            item { DevicesHeader(s, now) }
            items(s.devices, key = { it.id }) { d ->
                SwipeDeviceRow(d, s, now, { open(d.id) }) { said -> scope.launch { snackbar.showSnackbar(said) } }
            }
            if (s.group.isNotEmpty() && s.devices.none { !it.isMe }) {
                item {
                    Text(
                        "No other device in \"${s.group}\" yet: check the name on your other devices.",
                        Modifier.padding(16.dp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            item { Header("ALARMS AND TIMERS") }
            if (s.items.isEmpty() && s.timers.isEmpty()) {
                item {
                    Text(
                        "None armed. Alarms you arm and timers you start in Google Clock show here.",
                        Modifier.padding(horizontal = 16.dp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            items(s.items, key = { it.id }) { ItemRow(it, now) }
            items(s.timers, key = { "t" + it.id }) { TimerRow(it, now) }
        }
    }
}

/** The DEVICES heading, with when this device last pinged, and PING to ask every device to answer now. */
@Composable
private fun DevicesHeader(s: Snapshot, now: Long) {
    val c = LocalContext.current
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("DEVICES", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.weight(1f))
        if (s.pinged > 0) {
            Text(
                "pinged ${Text.ago(c, s.pinged, now)}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        TextButton(onClick = { Core.node?.ping() }, enabled = s.group.isNotEmpty()) { Text("PING") }
    }
}

@Composable
private fun Header(text: String) {
    Text(
        text,
        Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 8.dp),
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
    )
}

@Composable
private fun Banner(text: String, fix: (() -> Unit)?) {
    Card(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.errorContainer,
            contentColor = MaterialTheme.colorScheme.onErrorContainer,
        ),
    ) {
        Row(Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(text, Modifier.weight(1f).padding(vertical = 4.dp))
            if (fix != null) TextButton(onClick = fix) { Text("FIX") }
        }
    }
}

/** Draws ● for together, ◐ for apart, ○ for not heard. */
@Composable
private fun PresenceDot(p: Presence) {
    val color = if (p == Presence.NOT_HEARD) MaterialTheme.colorScheme.outline else MaterialTheme.colorScheme.primary
    Canvas(Modifier.size(12.dp)) {
        val r = size.minDimension / 2
        when (p) {
            Presence.TOGETHER -> drawCircle(color, r)
            Presence.APART -> {
                drawArc(color, 90f, 180f, true, Offset.Zero, Size(size.width, size.height))
                drawCircle(color, r - 1.dp.toPx(), style = Stroke(1.5.dp.toPx()))
            }
            Presence.NOT_HEARD -> drawCircle(color, r - 1.dp.toPx(), style = Stroke(1.5.dp.toPx()))
        }
    }
}

/**
 * A device's row, with a swipe each way: right stops everything ringing on that device, and on
 * no other; left forgets it on every device in the group, for one gone for good. This device's
 * own row swipes right only.
 *
 * @param say Shows a line saying what the swipe did.
 */
@Composable
private fun SwipeDeviceRow(d: DeviceView, s: Snapshot, now: Long, onClick: () -> Unit, say: (String) -> Unit) {
    val c = LocalContext.current
    val state = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    val act by rememberUpdatedState { way: SwipeToDismissBoxValue ->
        when (way) {
            SwipeToDismissBoxValue.StartToEnd -> {
                Core.node?.stopDevice(d.id)
                say(if (d.isMe) "Stop sent to this ${Text.deviceNoun(c)}" else "Stop sent to ${d.name}")
            }
            SwipeToDismissBoxValue.EndToStart -> {
                Core.node?.forget(d.id)
                say("Forgot ${d.name} in ${s.group}")
            }
            SwipeToDismissBoxValue.Settled -> {}
        }
    }
    // One callback for the row's life: the box calls it again each time it changes while the
    // row is still swiped, and the row redraws with every report from the group.
    val onDismiss = remember(state) {
        { way: SwipeToDismissBoxValue ->
            act(way)
            scope.launch { state.reset() }
            Unit
        }
    }
    SwipeToDismissBox(
        state = state,
        backgroundContent = { SwipeHint(state.dismissDirection) },
        enableDismissFromEndToStart = !d.isMe,
        onDismiss = onDismiss,
    ) { DeviceRow(d, s, now, onClick) }
}

/** Shows what a device row's swipe does, under the row as it moves. */
@Composable
private fun SwipeHint(way: SwipeToDismissBoxValue) {
    val (text, color, at) = when (way) {
        SwipeToDismissBoxValue.StartToEnd -> Triple("STOP", MaterialTheme.colorScheme.error, Alignment.CenterStart)
        SwipeToDismissBoxValue.EndToStart -> Triple("FORGET", MaterialTheme.colorScheme.secondary, Alignment.CenterEnd)
        SwipeToDismissBoxValue.Settled -> return
    }
    Box(Modifier.fillMaxSize().background(color).padding(horizontal = 24.dp), contentAlignment = at) {
        Text(text, color = MaterialTheme.colorScheme.surface, fontWeight = FontWeight.Bold)
    }
}

@Composable
private fun DeviceRow(d: DeviceView, s: Snapshot, now: Long, onClick: () -> Unit) {
    val c = LocalContext.current
    val right = when {
        d.isMe -> "this ${Text.deviceNoun(c)}" + if (!s.syncOn) " · off" else ""
        d.syncOff -> "syncing off"
        d.presence == Presence.NOT_HEARD -> if (d.lastHeard > 0) "last heard ${Text.clock(c, d.lastHeard, now)}" else "not heard"
        else -> listOf(d.route, Text.ago(c, d.lastHeard, now)).filter { it.isNotEmpty() }.joinToString(" · ")
    }
    Column(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.background).clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            PresenceDot(d.presence)
            Spacer(Modifier.width(12.dp))
            Text(
                d.name + if (d.sameName) " (${d.id})" else "",
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.width(8.dp))
            Text(right, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        val indent = Modifier.padding(start = 24.dp, top = 2.dp)
        if (!d.isMe && d.presence == Presence.APART && !d.syncOff) {
            Text("apart: not sharing alarms", indent, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        for (r in d.rings) {
            Row(indent, verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "▶ RINGING  ${Text.ringLabel(r)}",
                    Modifier.weight(1f),
                    color = MaterialTheme.colorScheme.error,
                    fontWeight = FontWeight.Bold,
                )
                // A device together with this one stops with STOP ALL; one apart gets its own STOP.
                if (!d.isMe && d.presence != Presence.TOGETHER) {
                    TextButton(onClick = { Core.node?.stopDevice(d.id) }) { Text("STOP") }
                }
            }
        }
    }
}

/** One shared alarm: its label, time and days, then whose it is and which devices hold it. */
@Composable
private fun ItemRow(it: ItemView, now: Long) {
    val c = LocalContext.current
    SharedRow(it.label.ifBlank { "Alarm" }, Text.alarm(c, it, now), it.mine, it.origin, it.holders, now)
}

/** One shared timer: its label and when it rings, then whose it is and which devices hold it. */
@Composable
private fun TimerRow(t: TimerView, now: Long) {
    val c = LocalContext.current
    SharedRow(t.label.ifBlank { "Timer" }, Text.timer(c, t, now), t.mine, t.origin, t.holders, now)
}

/**
 * One shared alarm or timer.
 *
 * @param label Its label.
 * @param time When it rings, as the row says it.
 * @param mine True if it is this device's own; false otherwise.
 * @param origin The name of the device it is from.
 * @param holders The devices that hold a copy of it, or should.
 * @param now The time now, in milliseconds since 1970.
 */
@Composable
private fun SharedRow(label: String, time: String, mine: Boolean, origin: String, holders: List<HolderView>, now: Long) {
    val c = LocalContext.current
    val from = if (mine) "from this ${Text.deviceNoun(c)}" else "from $origin"
    val held = holders.map { h ->
        when (val x = h.holding) {
            Holding.Holds -> "on ${h.name} ✓"
            Holding.Unconfirmed -> "on ${h.name}?"
            Holding.NotShared -> "not shared with ${h.name}"
            is Holding.Not -> "not on ${h.name}" + Text.why(x.why)
            // Copies are made a day before each ring.
            is Holding.Later -> "on ${h.name} from ${Text.day(x.from, now)}"
        }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                label,
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.width(8.dp))
            Text(time, style = MaterialTheme.typography.bodyMedium)
        }
        Text(
            (listOf(from) + held).joinToString(" · "),
            Modifier.padding(start = 12.dp, top = 2.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun DeviceDialog(d: DeviceView, s: Snapshot, now: Long, close: () -> Unit) {
    val c = LocalContext.current
    var confirmBlock by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(d.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    "id ${d.id} · syncing ${if (if (d.isMe) s.syncOn else !d.syncOff) "on" else "off"}",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                HorizontalDivider()
                if (!d.isMe) {
                    when (d.presence) {
                        Presence.TOGETHER -> Fact("Together", "sharing alarms")
                        Presence.APART -> Fact("Apart", "not sharing alarms")
                        Presence.NOT_HEARD -> Fact("Not heard", if (s.pinged > 0 && d.lastHeard > 0) "no answer to PING" else "")
                    }
                    Fact("Last heard", if (d.lastHeard > 0) Text.ago(c, d.lastHeard, now) else "never")
                    Fact("Heard directly", if (d.heardDirectly > 0) Text.ago(c, d.heardDirectly, now) else "never")
                    if (d.routes.isEmpty()) {
                        Fact("Reached by", "nothing now")
                    } else {
                        d.routes.forEachIndexed { i, r -> Fact(if (i == 0) "Reached by" else "", "${r.route} · ${Text.ago(c, r.last, now)}") }
                    }
                }
                Fact("Ringing", if (d.rings.isEmpty()) "nothing" else d.rings.joinToString(", ") { Text.ringLabel(it) })
                if (d.build > 0u) Fact("App", "built ${Text.built(c, d.build)}")
            }
        },
        confirmButton = {
            if (d.isMe) TextButton(onClick = close) { Text("CLOSE") } else TextButton(onClick = { confirmBlock = true }) { Text("BLOCK") }
        },
        dismissButton = {
            if (!d.isMe) {
                TextButton(onClick = {
                    Core.node?.forget(d.id)
                    close()
                }) { Text("FORGET") }
            }
        },
    )
    if (confirmBlock) {
        AlertDialog(
            onDismissRequest = { confirmBlock = false },
            title = { Text("Block ${d.name}?") },
            text = {
                Text(
                    "It is kept out of ${s.group} on every device until someone unblocks it. Blocking keeps out a " +
                        "visitor's phone or an old tablet, not someone determined: a reinstalled app can join again.",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    Core.node?.block(d.id)
                    confirmBlock = false
                    close()
                }) { Text("BLOCK") }
            },
            dismissButton = { TextButton(onClick = { confirmBlock = false }) { Text("CANCEL") } },
        )
    }
}

@Composable
private fun Fact(name: String, value: String) {
    Row(Modifier.fillMaxWidth()) {
        Text(name, Modifier.weight(1f))
        Text(value, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun GroupDialog(current: String, change: (String) -> Unit, cancel: () -> Unit) {
    val c = LocalContext.current
    val first = current.isEmpty()
    var name by rememberSaveable { mutableStateOf(current) }
    AlertDialog(
        onDismissRequest = { if (!first) cancel() },
        title = { Text(if (first) "Choose a group name" else "Group name") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(name, { name = Text.upTo(it, groupMax().toInt()) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                Text(
                    if (first) {
                        "Use the same name on every device that should stop together, for example \"Home Alarms\"."
                    } else {
                        "Changing it takes this ${Text.deviceNoun(c)} out of $current. It then stops together with the " +
                            "devices in the new group."
                    },
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { change(name.trim()) }, enabled = name.isNotBlank() && name.trim() != current) {
                Text(if (first) "OK" else "CHANGE")
            }
        },
        dismissButton = { if (!first) TextButton(onClick = cancel) { Text("CANCEL") } },
    )
}

@Composable
private fun SubPage(title: String, back: () -> Unit, content: @Composable (PaddingValues) -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = { IconButton(onClick = back) { Icon(painterResource(R.drawable.ic_arrow_back), "Back") } },
            )
        },
        content = content,
    )
}

@Composable
private fun BlockedPage(s: Snapshot, now: Long, back: () -> Unit) {
    val c = LocalContext.current
    SubPage("Blocked devices", back) { pad ->
        LazyColumn(contentPadding = pad) {
            if (s.blocked.isEmpty()) {
                item { Text("No device is blocked.", Modifier.padding(16.dp), color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            items(s.blocked, key = { it.id }) { b ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                    Row {
                        Text(b.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                        Text("id ${b.id}", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    Text(
                        "blocked ${Text.clock(c, b.at, now)} from ${b.by}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        TextButton(onClick = { Core.node?.unblock(b.id) }) { Text("UNBLOCK") }
                    }
                }
            }
        }
    }
}

@Composable
private fun SetupPage(checks: Checks, fix: (Fix) -> Unit, back: () -> Unit) {
    SubPage("Setup", back) { pad ->
        LazyColumn(contentPadding = pad) {
            item { Check("Notification access", "Lets the app see Clock ring and press Stop.", checks.listener) { fix(Fix.LISTENER) } }
            item {
                Check(
                    "Clock access",
                    "Lets the app turn on its accessibility service, which sees only Google Clock, just while Clock is open: " +
                        "apps that refuse accessibility services, such as some banks', still run. " +
                        "Granted once from a computer: adb shell pm grant alarmsync.app android.permission.WRITE_SECURE_SETTINGS",
                    checks.switching,
                    null,
                )
            }
            item { Check("Usage access", "Lets the app see when Google Clock is open.", checks.usage) { fix(Fix.USAGE) } }
            item {
                Check("Display over other apps", "Lets the app set alarms and timers in Clock from the background. It draws nothing.", checks.overlay) {
                    fix(Fix.OVERLAY)
                }
            }
            item {
                Check("Nearby devices", "Lets the app reach your other devices on the local network.", checks.nearby) {
                    fix(Fix.NEARBY)
                }
            }
            item {
                Check(
                    "Notifications (optional)",
                    "Android shows \"Running in the background\" while the app runs: the app's only notification.",
                    checks.notifications,
                ) { fix(Fix.NOTIFICATIONS) }
            }
            item { Check("Unrestricted battery use", "Keeps the app running in the background.", checks.battery) { fix(Fix.BATTERY) } }
            item {
                Check("Install updates", "Lets the update button install a new build without Android asking you.", checks.updates) {
                    fix(Fix.UPDATES)
                }
            }
            item { Check("Google Clock", "The app works through Google Clock's alarms and timers.", checks.clock, null) }
        }
    }
}

@Composable
private fun Check(name: String, what: String, ok: Boolean, fix: (() -> Unit)?) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(name, style = MaterialTheme.typography.bodyLarge)
            Text(what, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Spacer(Modifier.width(8.dp))
        when {
            ok -> Text("✓", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.titleLarge)
            fix != null -> TextButton(onClick = fix) { Text("FIX") }
            else -> Text("no", color = MaterialTheme.colorScheme.error)
        }
    }
}

/** Says in plain words why the app exists, and which build this is. */
@Composable
private fun AboutDialog(s: Snapshot, close: () -> Unit) {
    val c = LocalContext.current
    val build = remember { Updater.build(c) }
    val me = s.devices.find { it.isMe }?.name
    AlertDialog(
        onDismissRequest = close,
        title = { Text("Alarm Sync") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Alarm Sync keeps the alarms and timers in Google Clock the same on all your devices.")
                Text(
                    "Turn an alarm on or start a timer on one device, and your other devices get it too. When it rings, " +
                        "stopping it on one device stops it on all of them, so you don't have to silence each one.",
                )
                Text(
                    "Google Clock still does the ringing: Alarm Sync only keeps your devices in step while they are " +
                        "together on the same Wi-Fi. Alarms you turn off aren't shared.",
                )
                HorizontalDivider()
                Text(
                    "Build $build, made ${Text.built(c, build)}\nThis ${Text.deviceNoun(c)}: ${me ?: "?"} (id ${s.me})",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("CLOSE") } },
    )
}
