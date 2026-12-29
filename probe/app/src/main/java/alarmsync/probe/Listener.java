package alarmsync.probe;

import android.app.Notification;
import android.app.PendingIntent;
import android.os.SystemClock;
import android.service.notification.NotificationListenerService;
import android.service.notification.StatusBarNotification;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;

/**
 * Watches Google Clock's notifications. Ringing = a Clock notification flagged
 * FOREGROUND_SERVICE that is not a group summary (see LESSONS.md, rule 2). Can press Stop on every
 * ringing notification.
 */
public class Listener extends NotificationListenerService {
    static volatile Listener I;
    static final String CLOCK = "com.google.android.deskclock";

    volatile Map<String, String> ringing = new LinkedHashMap<>();
    private final Map<String, Long> pressed = new HashMap<>();

    @Override
    public void onListenerConnected() {
        I = this;
        L.i("listener connected");
        recompute("connected");
    }

    @Override
    public void onListenerDisconnected() {
        L.i("listener disconnected");
        I = null;
    }

    @Override
    public void onNotificationPosted(StatusBarNotification s) {
        if (!CLOCK.equals(s.getPackageName())) return;
        L.i("CLOCK POSTED " + full(s));
        recompute("posted id=" + s.getId());
    }

    @Override
    public void onNotificationRemoved(StatusBarNotification s, RankingMap rm, int reason) {
        if (!CLOCK.equals(s.getPackageName())) return;
        L.i("CLOCK REMOVED reason=" + reason + " " + describe(s));
        recompute("removed id=" + s.getId() + " reason=" + reason);
    }

    static boolean isRinging(StatusBarNotification s) {
        int f = s.getNotification().flags;
        return CLOCK.equals(s.getPackageName())
                && (f & Notification.FLAG_FOREGROUND_SERVICE) != 0
                && (f & Notification.FLAG_GROUP_SUMMARY) == 0;
    }

    static String kind(Notification n) {
        if (n.actions != null) {
            for (Notification.Action a : n.actions) {
                if (a.title != null && a.title.toString().equalsIgnoreCase("Snooze")) return "alarm";
            }
        }
        return "timer";
    }

    static String piKind(PendingIntent pi) {
        if (pi == null) return "none";
        if (pi.isBroadcast()) return "broadcast";
        if (pi.isForegroundService()) return "fgs";
        if (pi.isService()) return "service";
        if (pi.isActivity()) return "activity";
        return "?";
    }

    static String describe(StatusBarNotification s) {
        Notification n = s.getNotification();
        StringBuilder b = new StringBuilder(kind(n));
        b.append(" id=").append(s.getId()).append(" ch=").append(n.getChannelId());
        b.append(" flags=0x").append(Integer.toHexString(n.flags));
        CharSequence title = n.extras.getCharSequence(Notification.EXTRA_TITLE);
        if (title != null) b.append(" title=").append(title);
        if (n.actions != null) {
            for (Notification.Action a : n.actions) {
                b.append(" [").append(a.title).append(" sem=").append(a.getSemanticAction())
                        .append(' ').append(piKind(a.actionIntent)).append(']');
            }
        }
        return b.toString();
    }

    /** describe(), plus the text and any timer metrics (label, time left). */
    static String full(StatusBarNotification s) {
        Notification n = s.getNotification();
        StringBuilder b = new StringBuilder(describe(s));
        CharSequence text = n.extras.getCharSequence(Notification.EXTRA_TEXT);
        if (text != null) b.append(" text=").append(text);
        Object m = n.extras.get("android.metrics");
        java.util.List<Object> ms = m instanceof android.os.Parcelable[] arr ? java.util.Arrays.asList((Object[]) arr)
                : m instanceof java.util.List<?> list ? new java.util.ArrayList<>(list) : null;
        if (ms != null) {
            for (Object x : ms) {
                if (!(x instanceof android.os.Bundle mb)) continue;
                b.append(" {metric");
                for (String k : mb.keySet()) {
                    Object v = mb.get(k);
                    if (v instanceof android.os.Bundle vb) {
                        b.append(' ').append(k).append("={");
                        for (String k2 : vb.keySet()) {
                            Object v2 = vb.get(k2);
                            b.append(k2).append('=').append(v2);
                            if (k2.equals("zeroElapsedRealtime") && v2 instanceof Long z) {
                                b.append("(left ").append((z - SystemClock.elapsedRealtime()) / 1000).append("s)");
                            }
                            b.append(' ');
                        }
                        b.append('}');
                    } else {
                        b.append(' ').append(k).append('=').append(v);
                    }
                }
                b.append('}');
            }
        } else if (m != null) {
            b.append(" metrics=").append(m);
        }
        return b.toString();
    }

    /** Presses the first Clock notification button with this title (e.g. "Pause", "Dismiss alarm"). */
    static void pressTitle(String title) {
        Listener l = I;
        if (l == null) {
            L.i("listener not connected");
            return;
        }
        for (StatusBarNotification s : l.getActiveNotifications()) {
            if (!CLOCK.equals(s.getPackageName()) || s.getNotification().actions == null) continue;
            for (Notification.Action a : s.getNotification().actions) {
                if (a.title == null || !a.title.toString().equalsIgnoreCase(title)) continue;
                try {
                    a.actionIntent.send();
                    L.i("PRESSED '" + a.title + "' on " + describe(s));
                } catch (PendingIntent.CanceledException e) {
                    L.e("press", e);
                }
                return;
            }
        }
        L.i("no Clock button titled '" + title + "'");
    }

    synchronized void recompute(String why) {
        StatusBarNotification[] all;
        try {
            all = getActiveNotifications();
        } catch (RuntimeException e) {
            L.e("getActiveNotifications", e);
            return;
        }
        Map<String, String> now = new LinkedHashMap<>();
        if (all != null) for (StatusBarNotification s : all) if (isRinging(s)) now.put(s.getKey(), describe(s));
        Map<String, String> old = ringing;
        if (now.keySet().equals(old.keySet())) return;
        Set<String> gone = new HashSet<>(old.keySet());
        gone.removeAll(now.keySet());
        Set<String> added = new HashSet<>(now.keySet());
        added.removeAll(old.keySet());
        ringing = now;
        for (String k : added) L.i("RING START " + now.get(k) + " (" + why + ")");
        long e = SystemClock.elapsedRealtime();
        boolean ours = true;
        for (String k : gone) {
            Long t = pressed.get(k);
            boolean o = t != null && e - t < 5000;
            ours &= o;
            L.i("RING END " + old.get(k) + " (" + why + ")"
                    + (o ? ", " + (e - t) + "ms after our press" : ", not by us"));
        }
        Probe p = Probe.I;
        if (p == null) return;
        if (!gone.isEmpty() && !ours) p.relay.onUserStop();
        if (!added.isEmpty()) p.relay.onRingStart();
        if (now.isEmpty()) p.relay.onAllQuiet();
    }

    private static Notification.Action stopButton(Notification n) {
        if (n.actions == null) return null;
        for (Notification.Action a : n.actions) {
            if (a.title != null && a.title.toString().equalsIgnoreCase("Stop")) return a;
        }
        return null;
    }

    synchronized int pressAll(String why) {
        StatusBarNotification[] all = getActiveNotifications();
        if (all == null) return 0;
        int n = 0;
        for (StatusBarNotification s : all) {
            if (!isRinging(s)) continue;
            Notification.Action a = stopButton(s.getNotification());
            if (a == null) {
                L.i("no Stop button on " + describe(s));
                continue;
            }
            pressed.put(s.getKey(), SystemClock.elapsedRealtime());
            try {
                a.actionIntent.send();
                n++;
                L.i("PRESSED Stop on " + kind(s.getNotification()) + " id=" + s.getId() + " (" + why + ")");
            } catch (PendingIntent.CanceledException x) {
                L.e("press", x);
            }
        }
        return n;
    }

    static int pressAllStatic(String why) {
        Listener l = I;
        return l == null ? -1 : l.pressAll(why);
    }

    static void dump() {
        Listener l = I;
        if (l == null) {
            L.i("listener not connected");
            return;
        }
        L.i("ringing now: " + l.ringing.values());
        for (StatusBarNotification s : l.getActiveNotifications()) {
            if (CLOCK.equals(s.getPackageName())) L.i("clock notification " + full(s));
        }
    }
}
