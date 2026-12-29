package alarmsync.probe;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.SystemClock;
import java.util.Arrays;
import java.util.TimeZone;

/**
 * The probe: a foreground service that runs the route tests and the stop relay, driven by
 * commands from adb (see {@link Cmd}). Everything it learns goes to logcat under the tag ASP.
 */
public class Probe extends Service {
    static volatile Probe I;

    /** Sends a reply back the way a message came. */
    interface Reply {
        void send(String s);
    }

    String me;
    int myId;
    Handler h;
    Net net;
    Ble ble;
    Aware aware;
    Cal cal;
    ClockCtl clock;
    Relay relay;
    private PowerManager.WakeLock wl;
    private int seq;

    static long now() {
        return System.currentTimeMillis();
    }

    static long el() {
        return SystemClock.elapsedRealtime();
    }

    @Override
    public void onCreate() {
        super.onCreate();
        String m = Build.MODEL;
        me = m.startsWith("Pixel") ? "pixel" : m.startsWith("SM-X") ? "tab" : m.replaceAll("\\W", "");
        myId = me.equals("pixel") ? 1 : me.equals("tab") ? 2 : 3;
        HandlerThread t = new HandlerThread("probe");
        t.start();
        h = new Handler(t.getLooper());
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(
                new NotificationChannel("probe", "Probe", NotificationManager.IMPORTANCE_LOW));
        Notification n = new Notification.Builder(this, "probe")
                .setSmallIcon(android.R.drawable.ic_lock_idle_alarm)
                .setContentTitle("Alarm Sync probe running")
                .setOngoing(true)
                .build();
        startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        relay = new Relay(this);
        net = new Net(this);
        ble = new Ble(this);
        aware = new Aware(this);
        cal = new Cal(this);
        clock = new ClockCtl(this);
        I = this;
        net.start();
        L.i("probe started as " + me + " sdk=" + Build.VERSION.SDK_INT);
    }

    @Override
    public int onStartCommand(Intent i, int flags, int id) {
        if (i != null && i.getStringExtra("c") != null) cmd(i.getStringExtra("c"));
        return START_STICKY;
    }

    @Override
    public IBinder onBind(Intent i) {
        return null;
    }

    @Override
    public void onDestroy() {
        L.i("probe destroyed");
        I = null;
        super.onDestroy();
    }

    void cmd(String line) {
        h.post(() -> {
            try {
                L.i("cmd: " + line);
                run(line.trim().split("\\s+"));
            } catch (Throwable t) {
                L.e("cmd failed: " + line, t);
            }
        });
    }

    private static int n(String[] a, int i, int d) {
        return a.length > i ? Integer.parseInt(a[i]) : d;
    }

    private static String s(String[] a, int i, String d) {
        return a.length > i ? a[i] : d;
    }

    private void run(String[] a) throws Exception {
        switch (a[0]) {
            case "time" -> time();
            case "perm" -> perms();
            case "udp" -> net.udpPings(a[1], n(a, 2, 5), n(a, 3, 500));
            case "bcast" -> net.bcastPings(n(a, 1, 3));
            case "mcast" -> net.mcastPings(n(a, 1, 3));
            case "mlock" -> net.mlock("on".equals(a[1]));
            case "tcp-wifi" -> net.tcpPings(a[1], n(a, 2, 5), n(a, 3, 500), true);
            case "tcp" -> net.tcpPings(a[1], n(a, 2, 5), n(a, 3, 500), false);
            case "hub" -> net.hub("off".equals(a[1]) ? null : a[1]);
            case "nsd" -> net.nsd(s(a, 1, "on"));
            case "ble-info" -> ble.info();
            case "ble-scan" -> ble.scan(s(a, 1, "bal"), n(a, 2, 0));
            case "ble-stop" -> ble.stopScan();
            case "ble-pi" -> ble.piScan("on".equals(s(a, 1, "on")));
            case "ble-ping" -> ble.ping(n(a, 1, 1), n(a, 2, 12));
            case "l2-listen" -> ble.l2listen();
            case "l2-connect" -> ble.l2want(n(a, 1, 5));
            case "aware-info" -> aware.info();
            case "aware" -> aware.start();
            case "aware-ping" -> aware.ping(n(a, 1, 3));
            case "aware-off" -> aware.stop();
            case "aware-auto" -> aware.auto(n(a, 1, 600));
            case "cal-list" -> cal.list();
            case "cal-use" -> cal.use(Long.parseLong(a[1]));
            case "cal-send" -> cal.send();
            case "cal-sync" -> cal.sync();
            case "cal-watch" -> cal.watch(!"off".equals(s(a, 1, "on")));
            case "cal-clean" -> cal.clean();
            case "relay" -> relay.config(a);
            case "ringing", "clock" -> Listener.dump();
            case "stop-all" -> L.i("pressed " + Listener.pressAllStatic("cmd"));
            case "press" -> Listener.pressTitle(String.join(" ", Arrays.copyOfRange(a, 1, a.length)));
            case "next" -> clock.next("asked");
            case "clock-alarm" -> clock.setAlarm(n(a, 1, 0), n(a, 2, 0), a[3], s(a, 4, null));
            case "clock-timer" -> clock.setTimer(n(a, 1, 60), a[2]);
            case "clock-dismiss" -> clock.dismissAlarm(a);
            case "clock-dismiss-timer" -> clock.dismissTimer();
            case "a11y-dump" -> {
                Access x = Access.I;
                if (x == null) L.i("accessibility not connected");
                else new android.os.Handler(android.os.Looper.getMainLooper()).post(() -> x.dump(true));
            }
            case "a11y-click", "a11y-long" -> {
                Access x = Access.I;
                int end = a.length;
                String child = null;
                if (end > 2 && a[end - 1].startsWith("#")) child = a[--end].substring(1);
                String what = String.join(" ", Arrays.copyOfRange(a, 1, end));
                String c = child;
                if (x == null) L.i("accessibility not connected");
                else new android.os.Handler(android.os.Looper.getMainLooper())
                        .post(() -> x.click(what, c, "a11y-long".equals(a[0])));
            }
            case "a11y-scroll" -> {
                Access x = Access.I;
                if (x == null) L.i("accessibility not connected");
                else new android.os.Handler(android.os.Looper.getMainLooper()).post(() -> x.scroll(!"back".equals(s(a, 1, "fwd"))));
            }
            case "a11y-home", "a11y-lock" -> {
                Access x = Access.I;
                if (x == null) L.i("accessibility not connected");
                else new android.os.Handler(android.os.Looper.getMainLooper()).post(() -> x.global(a[0].substring(5)));
            }
            case "clock-show" -> clock.show(s(a, 1, "alarms"));
            case "fsi" -> fsi(n(a, 1, 5));
            case "wakelock" -> wakelock("on".equals(a[1]));
            case "quit" -> {
                L.i("quitting");
                stopForeground(STOP_FOREGROUND_REMOVE);
                stopSelf();
                android.os.Process.killProcess(android.os.Process.myPid());
            }
            default -> L.i("unknown command " + a[0]);
        }
    }

    private void time() {
        long w = now();
        String nt;
        try {
            long net = SystemClock.currentNetworkTimeClock().millis();
            nt = "networkTime-minus-wall=" + (net - now()) + "ms";
        } catch (Exception x) {
            nt = "no network time: " + x.getMessage();
        }
        L.i("time wall=" + w + " elapsed=" + el() + " " + nt + " tz=" + TimeZone.getDefault().getID());
    }

    private void perms() {
        String[] ps = {
            "android.permission.ACCESS_LOCAL_NETWORK", "android.permission.NEARBY_WIFI_DEVICES",
            "android.permission.BLUETOOTH_SCAN", "android.permission.BLUETOOTH_ADVERTISE",
            "android.permission.BLUETOOTH_CONNECT", "android.permission.POST_NOTIFICATIONS",
        };
        StringBuilder b = new StringBuilder("perms:");
        for (String p : ps) {
            boolean g = checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED;
            b.append(' ').append(p.substring(p.lastIndexOf('.') + 1)).append('=').append(g ? "yes" : "NO");
        }
        PowerManager pm = getSystemService(PowerManager.class);
        NotificationManager nm = getSystemService(NotificationManager.class);
        b.append(" batteryUnrestricted=").append(pm.isIgnoringBatteryOptimizations(getPackageName()));
        b.append(" listener=").append(
                nm.isNotificationListenerAccessGranted(new ComponentName(this, Listener.class)));
        b.append(" listenerConnected=").append(Listener.I != null);
        b.append(" fullScreenIntent=").append(nm.canUseFullScreenIntent());
        b.append(" exactAlarms=").append(getSystemService(android.app.AlarmManager.class).canScheduleExactAlarms());
        L.i(b.toString());
    }

    /** Posts a silent notification with a full-screen intent after {@code delay} seconds. */
    private void fsi(int delay) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        android.app.NotificationChannel ch = new android.app.NotificationChannel(
                "fsi", "Full-screen test", NotificationManager.IMPORTANCE_HIGH);
        ch.setSound(null, null);
        ch.enableVibration(false);
        nm.createNotificationChannel(ch);
        L.i("fsi: posting in " + delay + " s");
        h.postDelayed(() -> {
            android.app.PendingIntent pi = android.app.PendingIntent.getActivity(this, 9,
                    new Intent(this, Fsi.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                    android.app.PendingIntent.FLAG_IMMUTABLE | android.app.PendingIntent.FLAG_UPDATE_CURRENT);
            android.app.Notification n = new android.app.Notification.Builder(this, "fsi")
                    .setSmallIcon(android.R.drawable.ic_lock_idle_alarm)
                    .setContentTitle("alarm-sync probe: full-screen test")
                    .setContentText("Silent; closes itself in 5 s")
                    .setCategory(android.app.Notification.CATEGORY_ALARM)
                    .setFullScreenIntent(pi, true)
                    .build();
            PowerManager pm = getSystemService(PowerManager.class);
            android.app.KeyguardManager km = getSystemService(android.app.KeyguardManager.class);
            L.i("fsi: posting now; canUseFullScreenIntent=" + nm.canUseFullScreenIntent() + " screenOn="
                    + pm.isInteractive() + " locked=" + km.isKeyguardLocked());
            nm.notify(9, n);
        }, delay * 1000L);
    }

    private void wakelock(boolean on) {
        if (wl == null) {
            wl = getSystemService(PowerManager.class)
                    .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "alarmsync:probe");
        }
        if (on && !wl.isHeld()) wl.acquire();
        if (!on && wl.isHeld()) wl.release();
        L.i("wakelock " + (wl.isHeld() ? "held" : "released"));
    }

    synchronized int nextSeq() {
        return seq = (seq + 1) & 0xFFFF;
    }

    String ping() {
        return "PING " + me + " " + nextSeq() + " " + now();
    }

    /**
     * Handles a message from any route. PING gets a PONG back the same way; a PONG for us logs the
     * round trip and the clock offset; SIL goes to the relay.
     */
    void onMsg(String m, String route, Reply r) {
        long t = now();
        String[] a = m.trim().split(" ");
        try {
            switch (a[0]) {
                case "PING" -> {
                    if (a[1].equals(me)) return;
                    r.send("PONG " + me + " " + a[2] + " " + a[3] + " " + t + " " + a[1]);
                    L.i("PING from " + a[1] + " #" + a[2] + " via " + route);
                }
                case "PONG" -> {
                    if (!a[5].equals(me)) return;
                    long t1 = Long.parseLong(a[3]), t2 = Long.parseLong(a[4]);
                    L.i("PONG from " + a[1] + " #" + a[2] + " via " + route + " rtt=" + (t - t1)
                            + "ms offset=" + (t2 - (t1 + t) / 2) + "ms (" + a[1] + " minus " + me + ")");
                }
                case "SIL" -> relay.onSil(a[1], Integer.parseInt(a[2]), Long.parseLong(a[3]), route);
                default -> L.i("msg via " + route + ": " + m);
            }
        } catch (RuntimeException e) {
            L.i("bad msg via " + route + ": " + m + " (" + e + ")");
        }
    }
}
