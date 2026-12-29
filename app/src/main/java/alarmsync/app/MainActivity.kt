package alarmsync.app

import android.Manifest
import android.app.ActionBar
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.Gravity
import android.view.ViewGroup
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext

/** The one screen: the group, its devices, their rings, STOP ALL, blocking, and the shared alarms. */
class MainActivity : ComponentActivity() {
    private var checks by mutableStateOf(Checks())
    private var about by mutableStateOf(false)
    private var then: (() -> Unit)? = null

    private val ask = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        SyncService.permissionsChanged()
        checks = Checks.read(this)
        then?.invoke()
        then = null
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        Core.start(this)
        SyncService.start(this)
        checks = Checks.read(this)
        val prefs = getSharedPreferences("alarm-sync", MODE_PRIVATE)
        if (!prefs.getBoolean("asked", false)) {
            prefs.edit().putBoolean("asked", true).apply()
            // Two prompts, as the probe found: nearby devices (the local network), then
            // notifications.
            then = { ask.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS)) }
            ask.launch(Checks.NEARBY)
        }
        setContent { AppTheme { App(checks, ::fix, about) { about = it } } }
        titleOpensAbout()
    }

    /** Makes the "Alarm Sync" in Android's title bar open the About box when tapped. */
    private fun titleOpensAbout() {
        val bar = actionBar ?: return
        val ctx = bar.themedContext
        val a = ctx.obtainStyledAttributes(null, intArrayOf(android.R.attr.titleTextStyle), android.R.attr.actionBarStyle, 0)
        val style = a.getResourceId(0, 0)
        a.recycle()
        val title = TextView(ctx).apply {
            text = getString(R.string.app_name)
            if (style != 0) setTextAppearance(style)
            gravity = Gravity.CENTER_VERTICAL
            setOnClickListener { about = true }
        }
        bar.setDisplayShowTitleEnabled(false)
        bar.setDisplayShowCustomEnabled(true)
        bar.setCustomView(
            title,
            ActionBar.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.MATCH_PARENT, Gravity.START or Gravity.CENTER_VERTICAL),
        )
    }

    override fun onStart() {
        super.onStart()
        Core.node?.watching(true)
    }

    override fun onStop() {
        Core.node?.watching(false)
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        checks = Checks.read(this)
        SyncService.permissionsChanged()
    }

    /** Opens what fixes one of the setup checks. */
    private fun fix(f: Fix) {
        when (f) {
            Fix.LISTENER -> startActivity(
                Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS).putExtra(
                    Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME,
                    ComponentName(this, ClockWatcher::class.java).flattenToString(),
                ),
            )
            Fix.USAGE -> startActivity(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS, Uri.parse("package:$packageName")))
            Fix.OVERLAY -> startActivity(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:$packageName")))
            Fix.NEARBY -> askOrSettings(Checks.NEARBY)
            Fix.NOTIFICATIONS -> askOrSettings(arrayOf(Manifest.permission.POST_NOTIFICATIONS))
            Fix.BATTERY -> startActivity(
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")),
            )
            Fix.UPDATES -> startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
        }
    }

    /** Asks for permissions, then opens the app's settings if they are still refused: Android stops asking after two refusals. */
    private fun askOrSettings(perms: Array<String>) {
        then = {
            if (!perms.all { checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }) {
                startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
            }
        }
        ask.launch(perms)
    }
}

/** What a setup check's fix opens. */
enum class Fix { LISTENER, USAGE, OVERLAY, NEARBY, NOTIFICATIONS, BATTERY, UPDATES }

/** The state of everything the app needs from Android. */
data class Checks(
    /** True if the app may read and act on notifications; false otherwise. */
    val listener: Boolean = true,
    /** True if the app may switch its Clock-only accessibility service ([ClockAccess]); false otherwise. */
    val switching: Boolean = true,
    /** True if the app may see which app is in front ("Usage access"); false otherwise. */
    val usage: Boolean = true,
    /** True if the app may start Clock from the background ("Display over other apps"); false otherwise. */
    val overlay: Boolean = true,
    /** True if the app may reach devices on the local network ("Nearby devices"); false otherwise. */
    val nearby: Boolean = true,
    /** True if the app may post notifications; false otherwise. */
    val notifications: Boolean = true,
    /** True if Android lets the app run unrestricted in the background; false otherwise. */
    val battery: Boolean = true,
    /** True if Google Clock is installed; false otherwise. */
    val clock: Boolean = true,
    /** True if the app may install its own updates ("Install unknown apps"); false otherwise. */
    val updates: Boolean = true,
) {
    companion object {
        /** The permissions of the "nearby devices" prompt: the local network's, new in Android 17. */
        val NEARBY = arrayOf(Manifest.permission.ACCESS_LOCAL_NETWORK)

        /** Gets every check, read now. */
        fun read(c: Context): Checks {
            val granted = { p: String -> c.checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED }
            return Checks(
                listener = c.getSystemService(NotificationManager::class.java)
                    .isNotificationListenerAccessGranted(ComponentName(c, ClockWatcher::class.java)),
                switching = ClockAccess.canSwitch(c),
                usage = ClockAccess.seesUsage(c),
                overlay = Settings.canDrawOverlays(c),
                nearby = NEARBY.all(granted),
                notifications = granted(Manifest.permission.POST_NOTIFICATIONS),
                battery = c.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(c.packageName),
                clock = runCatching { c.packageManager.getPackageInfo(ClockWatcher.CLOCK, 0) }.isSuccess,
                updates = c.packageManager.canRequestPackageInstalls(),
            )
        }
    }
}

/** Material 3 in the device's own colours, light or dark as the system is. */
@Composable
fun AppTheme(content: @Composable () -> Unit) {
    val c = LocalContext.current
    val scheme = if (isSystemInDarkTheme()) dynamicDarkColorScheme(c) else dynamicLightColorScheme(c)
    MaterialTheme(colorScheme = scheme, content = content)
}
