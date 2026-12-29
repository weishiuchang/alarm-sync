package alarmsync.probe;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * The stop relay. When the user stops a ring here, it silences the rest of this device and sends
 * SIL (origin, seq, time) on every enabled route; when a SIL arrives by any route, it presses Stop
 * on everything ringing here, and keeps pressing anything that rings in the next 15 s.
 */
final class Relay {
    String group = "Home Alarms";
    private final Probe p;
    private volatile boolean on;
    private final List<String> peers = new ArrayList<>();
    private final Set<String> routes = new LinkedHashSet<>(List.of("udp", "bcast", "hub", "ble", "aware"));
    private final Set<String> seen = Collections.synchronizedSet(new HashSet<>());
    private volatile long windowUntil;
    private int rechecks;

    Relay(Probe p) {
        this.p = p;
    }

    /** relay on [routes=udp,bcast,hub,ble,aware] [peers=host,host] | relay off */
    void config(String[] a) {
        if (a.length > 1 && a[1].equals("off")) {
            on = false;
            L.i("relay off");
            return;
        }
        for (int i = 2; i < a.length; i++) {
            if (a[i].startsWith("routes=")) {
                routes.clear();
                routes.addAll(Arrays.asList(a[i].substring(7).split(",")));
            } else if (a[i].startsWith("peers=")) {
                peers.clear();
                peers.addAll(Arrays.asList(a[i].substring(6).split(",")));
            }
        }
        on = true;
        L.i("relay on, routes=" + routes + " peers=" + peers);
    }

    void onUserStop() {
        L.i("USER STOP detected" + (on ? "" : " (relay off)"));
        if (!on) return;
        int s = p.nextSeq();
        long t = Probe.now();
        seen.add(p.me + ":" + s);
        windowUntil = Probe.el() + 15000;
        String m = "SIL " + p.me + " " + s + " " + t;
        if (routes.contains("udp")) for (String h : peers) p.net.udpRepeat(h, m);
        if (routes.contains("bcast")) p.net.bcastRepeat(m);
        if (routes.contains("hub")) p.net.hubSend(m);
        if (routes.contains("aware")) p.aware.broadcast(m);
        if (routes.contains("ble")) p.ble.advertise(Ble.SIL, s, t, 0, 30, false);
        L.i("SIL sent: " + m);
        p.h.post(() -> L.i("pressed " + Listener.pressAllStatic("the rest of this device")));
        scheduleRecheck();
    }

    void onSil(String origin, int s, long t, String route) {
        if (origin.equals(p.me)) return;
        String k = origin + ":" + s;
        boolean first = seen.add(k);
        L.i("SIL " + k + " via " + route + ", " + (Probe.now() - t) + "ms after it was sent ("
                + origin + "'s clock)" + (first ? " FIRST" : ""));
        if (!first || !on) return;
        windowUntil = Probe.el() + 15000;
        p.h.post(() -> L.i("pressed " + Listener.pressAllStatic("SIL " + k + " via " + route)));
        scheduleRecheck();
    }

    /** Scans Bluetooth at full speed while anything rings here: the devices are awake anyway. */
    void onRingStart() {
        if (on && routes.contains("ble")) p.ble.scan("fast", 0);
        if (on && Probe.el() < windowUntil) {
            L.i("a ring started inside a silence window: pressing");
            p.h.post(() -> Listener.pressAllStatic("silence window"));
        }
    }

    void onAllQuiet() {
        if (on && routes.contains("ble")) p.ble.scan("bal", 0);
    }

    private void scheduleRecheck() {
        p.h.post(() -> {
            rechecks = 0;
            p.h.postDelayed(this::recheck, 1500);
        });
    }

    private void recheck() {
        Listener l = Listener.I;
        if (l == null || l.ringing.isEmpty() || Probe.el() > windowUntil) return;
        if (++rechecks > 5) {
            L.i("still ringing after 5 rechecks");
            return;
        }
        L.i("still ringing (" + l.ringing.size() + "): pressing again");
        l.pressAll("recheck");
        p.h.postDelayed(this::recheck, 1500);
    }
}
