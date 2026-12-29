package alarmsync.probe;

import static java.nio.charset.StandardCharsets.UTF_8;

import android.net.wifi.aware.AttachCallback;
import android.net.wifi.aware.AwareResources;
import android.net.wifi.aware.Characteristics;
import android.net.wifi.aware.DiscoverySession;
import android.net.wifi.aware.DiscoverySessionCallback;
import android.net.wifi.aware.PeerHandle;
import android.net.wifi.aware.PublishConfig;
import android.net.wifi.aware.PublishDiscoverySession;
import android.net.wifi.aware.ServiceDiscoveryInfo;
import android.net.wifi.aware.SubscribeConfig;
import android.net.wifi.aware.SubscribeDiscoverySession;
import android.net.wifi.aware.WifiAwareManager;
import android.net.wifi.aware.WifiAwareSession;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import java.io.File;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Wi-Fi Aware route: devices find each other and exchange short messages with no access point. */
final class Aware {
    private final Probe p;
    private final WifiAwareManager wam;
    private WifiAwareSession session;
    private SubscribeDiscoverySession sub;
    private final Map<Integer, PeerHandle> peers = new LinkedHashMap<>();
    private long t0;
    private int msgId;

    Aware(Probe p) {
        this.p = p;
        wam = p.getSystemService(WifiAwareManager.class);
    }

    void info() {
        if (wam == null) {
            L.i("aware: not supported");
            return;
        }
        Characteristics c = wam.getCharacteristics();
        AwareResources r = wam.getAvailableAwareResources();
        L.i("aware available=" + wam.isAvailable()
                + (c == null ? "" : " maxServiceInfo=" + c.getMaxServiceSpecificInfoLength()
                        + " instantMode=" + c.isInstantCommunicationModeSupported())
                + (r == null ? "" : " freePublish=" + r.getAvailablePublishSessionsCount()
                        + " freeSubscribe=" + r.getAvailableSubscribeSessionsCount()
                        + " freeDataPaths=" + r.getAvailableDataPathsCount()));
    }

    void start() {
        t0 = Probe.el();
        wam.attach(new AttachCallback() {
            @Override
            public void onAttached(WifiAwareSession s) {
                session = s;
                L.i("aware attached in " + (Probe.el() - t0) + "ms");
                s.publish(new PublishConfig.Builder()
                        .setServiceName("alarmsync")
                        .setServiceSpecificInfo(p.relay.group.getBytes(UTF_8))
                        .build(), new Cb("publish"), p.h);
                s.subscribe(new SubscribeConfig.Builder().setServiceName("alarmsync").build(),
                        new Cb("subscribe"), p.h);
            }

            @Override
            public void onAttachFailed() {
                L.i("aware attach failed");
            }

            @Override
            public void onAwareSessionTerminated() {
                L.i("aware session terminated");
                session = null;
                sub = null;
                synchronized (peers) {
                    peers.clear();
                }
            }
        }, p.h);
    }

    private class Cb extends DiscoverySessionCallback {
        private final String role;
        private DiscoverySession ds;

        Cb(String role) {
            this.role = role;
        }

        @Override
        public void onPublishStarted(PublishDiscoverySession s) {
            ds = s;
            L.i("aware publishing (" + (Probe.el() - t0) + "ms)");
        }

        @Override
        public void onSubscribeStarted(SubscribeDiscoverySession s) {
            ds = sub = s;
            L.i("aware subscribed (" + (Probe.el() - t0) + "ms)");
        }

        @Override
        public void onServiceDiscovered(ServiceDiscoveryInfo i) {
            found(i.getPeerHandle(), i.getServiceSpecificInfo());
        }

        @Override
        public void onServiceDiscovered(PeerHandle ph, byte[] info, List<byte[]> filter) {
            found(ph, info);
        }

        private void found(PeerHandle ph, byte[] info) {
            boolean fresh;
            synchronized (peers) {
                fresh = peers.put(ph.hashCode(), ph) == null;
            }
            if (!fresh) return;
            L.i("aware found peer " + ph.hashCode() + " group=" + (info == null ? null : new String(info, UTF_8))
                    + " after " + (Probe.el() - t0) + "ms");
            send(sub, ph, p.ping());
        }

        @Override
        public void onMessageReceived(PeerHandle ph, byte[] m) {
            DiscoverySession s = ds;
            p.onMsg(new String(m, UTF_8), "aware-" + role, r -> send(s, ph, r));
        }

        @Override
        public void onMessageSendFailed(int id) {
            L.i("aware message #" + id + " failed");
        }

        @Override
        public void onSessionTerminated() {
            L.i("aware " + role + " ended");
        }
    }

    private void send(DiscoverySession s, PeerHandle ph, String m) {
        if (s == null) return;
        s.sendMessage(ph, ++msgId, m.getBytes(UTF_8));
    }

    private List<PeerHandle> peerList() {
        synchronized (peers) {
            return new ArrayList<>(peers.values());
        }
    }

    void ping(int n) {
        for (int i = 0; i < n; i++) {
            p.h.postDelayed(() -> {
                for (PeerHandle ph : peerList()) send(sub, ph, p.ping());
            }, i * 500L);
        }
    }

    void broadcast(String m) {
        List<PeerHandle> l = peerList();
        if (l.isEmpty()) L.i("aware: no peers; not sent");
        for (PeerHandle ph : l) send(sub, ph, m);
    }

    /**
     * Runs on its own for the given time, with or without a router, logging to files/auto.log:
     * pings every peer every 2 s, logs Wi-Fi and Wi-Fi Aware changes, and re-attaches whenever
     * Wi-Fi Aware comes back.
     */
    void auto(int secs) {
        L.toFile(new File(p.getFilesDir(), "auto.log"));
        L.i("aware-auto for " + secs + " s as " + p.me);
        info();
        BroadcastReceiver rx = new BroadcastReceiver() {
            @Override
            public void onReceive(Context c, Intent i) {
                L.i("aware availability changed: available=" + wam.isAvailable());
                if (wam.isAvailable() && session == null) start();
            }
        };
        p.registerReceiver(rx, new IntentFilter(WifiAwareManager.ACTION_WIFI_AWARE_STATE_CHANGED),
                Context.RECEIVER_EXPORTED);
        ConnectivityManager cm = p.getSystemService(ConnectivityManager.class);
        ConnectivityManager.NetworkCallback nc = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network n) {
                L.i("default network up: " + n);
            }

            @Override
            public void onLost(Network n) {
                L.i("default network lost: " + n);
            }

            @Override
            public void onCapabilitiesChanged(Network n, NetworkCapabilities c) {
                L.i("default network " + n + " wifi=" + c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                        + " internet=" + c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED));
            }
        };
        cm.registerDefaultNetworkCallback(nc, p.h);
        if (session == null) start();
        long end = Probe.el() + secs * 1000L;
        Runnable tick = new Runnable() {
            @Override
            public void run() {
                if (Probe.el() > end) {
                    p.unregisterReceiver(rx);
                    cm.unregisterNetworkCallback(nc);
                    L.i("aware-auto done");
                    L.toFile(null);
                    return;
                }
                List<PeerHandle> l = peerList();
                if (session == null || l.isEmpty()) {
                    L.i("aware: available=" + wam.isAvailable() + " attached=" + (session != null) + " peers=" + l.size());
                }
                for (PeerHandle ph : l) send(sub, ph, p.ping());
                p.h.postDelayed(this, 2000);
            }
        };
        p.h.postDelayed(tick, 2000);
    }

    void stop() {
        if (session != null) session.close();
        session = null;
        sub = null;
        synchronized (peers) {
            peers.clear();
        }
        L.i("aware closed");
    }
}
