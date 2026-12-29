package alarmsync.probe;

import static java.nio.charset.StandardCharsets.UTF_8;

import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.net.wifi.WifiManager;
import android.os.SystemClock;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.InterfaceAddress;
import java.net.MulticastSocket;
import java.net.NetworkInterface;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Wi-Fi routes: UDP (unicast, broadcast, multicast), TCP, mDNS discovery, and a link to kaylee. */
final class Net {
    static final int UDP = 47800, TCP = 47801, MC = 47803;
    static final String MC_GROUP = "239.255.47.80";

    final ExecutorService ex = Executors.newCachedThreadPool();
    private final Probe p;
    private DatagramSocket udp;
    private MulticastSocket mc;
    private WifiManager.MulticastLock ml;
    private volatile String hubHost;
    private volatile PrintWriter hubOut;
    private volatile Socket hubSock;
    private boolean hubRunning;
    private NsdManager nsd;
    private NsdManager.RegistrationListener reg;
    private NsdManager.DiscoveryListener disc;
    private long nsdStart;

    Net(Probe p) {
        this.p = p;
    }

    void start() {
        ex.execute(this::udpLoop);
        ex.execute(this::tcpLoop);
        ex.execute(this::mcLoop);
    }

    private void udpLoop() {
        try {
            udp = new DatagramSocket(null);
            udp.setReuseAddress(true);
            udp.setBroadcast(true);
            udp.bind(new InetSocketAddress(UDP));
            L.i("udp listening on " + UDP);
            byte[] b = new byte[1500];
            while (true) {
                DatagramPacket d = new DatagramPacket(b, b.length);
                udp.receive(d);
                String m = new String(d.getData(), 0, d.getLength(), UTF_8);
                InetAddress from = d.getAddress();
                int port = d.getPort();
                p.onMsg(m, "udp:" + from.getHostAddress(), r -> udpSend(from, port, r));
            }
        } catch (Exception e) {
            L.e("udp loop", e);
        }
    }

    private void mcLoop() {
        try {
            mc = new MulticastSocket(MC);
            NetworkInterface wlan = NetworkInterface.getByName("wlan0");
            mc.setNetworkInterface(wlan);
            mc.joinGroup(new InetSocketAddress(MC_GROUP, MC), wlan);
            L.i("multicast listening on " + MC_GROUP + ":" + MC);
            byte[] b = new byte[1500];
            while (true) {
                DatagramPacket d = new DatagramPacket(b, b.length);
                mc.receive(d);
                String m = new String(d.getData(), 0, d.getLength(), UTF_8);
                InetAddress from = d.getAddress();
                p.onMsg(m, "mcast:" + from.getHostAddress(), r -> udpSend(from, UDP, r));
            }
        } catch (Exception e) {
            L.e("multicast loop", e);
        }
    }

    private void tcpLoop() {
        try (ServerSocket ss = new ServerSocket()) {
            ss.setReuseAddress(true);
            ss.bind(new InetSocketAddress(TCP));
            L.i("tcp listening on " + TCP);
            while (true) {
                Socket s = ss.accept();
                String route = "tcp-in:" + s.getInetAddress().getHostAddress();
                L.i("tcp accepted from " + s.getInetAddress().getHostAddress());
                ex.execute(() -> serve(s, route));
            }
        } catch (Exception e) {
            L.e("tcp loop", e);
        }
    }

    private void serve(Socket s, String route) {
        try {
            BufferedReader in = new BufferedReader(new InputStreamReader(s.getInputStream(), UTF_8));
            PrintWriter out = new PrintWriter(new OutputStreamWriter(s.getOutputStream(), UTF_8), true);
            String line;
            while ((line = in.readLine()) != null) {
                p.onMsg(line, route, r -> {
                    synchronized (out) {
                        out.println(r);
                    }
                });
            }
        } catch (Exception e) {
            L.i(route + " ended: " + e);
        }
    }

    void udpSend(InetAddress to, int port, String m) {
        ex.execute(() -> {
            try {
                byte[] b = m.getBytes(UTF_8);
                udp.send(new DatagramPacket(b, b.length, to, port));
            } catch (Exception e) {
                L.i("udp send to " + to.getHostAddress() + " failed: " + e);
            }
        });
    }

    void udpPings(String host, int n, int gap) {
        ex.execute(() -> {
            try {
                InetAddress a = InetAddress.getByName(host);
                for (int i = 0; i < n; i++) {
                    udpSend(a, UDP, p.ping());
                    SystemClock.sleep(gap);
                }
            } catch (Exception e) {
                L.i("udp pings to " + host + " failed: " + e);
            }
        });
    }

    /** Sends one message three times (0, 0.2 and 0.6 s), since UDP may drop it. */
    void udpRepeat(String host, String m) {
        ex.execute(() -> {
            try {
                InetAddress a = InetAddress.getByName(host);
                for (int d : new int[] {0, 200, 400}) {
                    SystemClock.sleep(d);
                    udpSend(a, UDP, m);
                }
            } catch (Exception e) {
                L.i("udp to " + host + " failed: " + e);
            }
        });
    }

    private List<InetAddress> broadcasts() throws Exception {
        List<InetAddress> l = new ArrayList<>();
        l.add(InetAddress.getByName("255.255.255.255"));
        NetworkInterface wlan = NetworkInterface.getByName("wlan0");
        if (wlan != null) {
            for (InterfaceAddress ia : wlan.getInterfaceAddresses()) {
                if (ia.getBroadcast() != null) l.add(ia.getBroadcast());
            }
        }
        return l;
    }

    void bcastPings(int n) {
        ex.execute(() -> {
            try {
                List<InetAddress> bs = broadcasts();
                L.i("broadcasting to " + bs);
                for (int i = 0; i < n; i++) {
                    for (InetAddress b : bs) udpSend(b, UDP, p.ping());
                    SystemClock.sleep(500);
                }
            } catch (Exception e) {
                L.i("broadcast failed: " + e);
            }
        });
    }

    void bcastRepeat(String m) {
        ex.execute(() -> {
            try {
                List<InetAddress> bs = broadcasts();
                for (int d : new int[] {0, 200, 400}) {
                    SystemClock.sleep(d);
                    for (InetAddress b : bs) udpSend(b, UDP, m);
                }
            } catch (Exception e) {
                L.i("broadcast failed: " + e);
            }
        });
    }

    void mcastPings(int n) {
        ex.execute(() -> {
            try {
                InetAddress g = InetAddress.getByName(MC_GROUP);
                for (int i = 0; i < n; i++) {
                    byte[] b = p.ping().getBytes(UTF_8);
                    mc.send(new DatagramPacket(b, b.length, g, MC));
                    SystemClock.sleep(500);
                }
            } catch (Exception e) {
                L.i("multicast send failed: " + e);
            }
        });
    }

    void mlock(boolean on) {
        if (ml == null) {
            ml = p.getSystemService(WifiManager.class).createMulticastLock("alarmsync-probe");
        }
        if (on && !ml.isHeld()) ml.acquire();
        if (!on && ml.isHeld()) ml.release();
        L.i("multicast lock " + (ml.isHeld() ? "held" : "released"));
    }

    /**
     * Opens a TCP connection to {@code host} and pings over it. With {@code wifiOnly}, the socket is
     * bound to the Wi-Fi network itself, which bypasses a VPN (Tailscale) if the VPN allows it.
     */
    void tcpPings(String host, int n, int gap, boolean wifiOnly) {
        android.net.Network wifi = null;
        if (wifiOnly) {
            android.net.ConnectivityManager cm = p.getSystemService(android.net.ConnectivityManager.class);
            for (android.net.Network nw : cm.getAllNetworks()) {
                android.net.NetworkCapabilities c = cm.getNetworkCapabilities(nw);
                if (c != null && c.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI)
                        && !c.hasTransport(android.net.NetworkCapabilities.TRANSPORT_VPN)) wifi = nw;
            }
            if (wifi == null) {
                L.i("tcp to " + host + ": no Wi-Fi network");
                return;
            }
        }
        android.net.Network via = wifi;
        ex.execute(() -> {
            try (Socket s = new Socket()) {
                if (via != null) {
                    via.bindSocket(s);
                    L.i("tcp to " + host + ": socket bound to Wi-Fi network " + via);
                }
                long t0 = Probe.el();
                s.connect(new InetSocketAddress(host, TCP), 5000);
                s.setTcpNoDelay(true);
                L.i("tcp connected to " + host + " in " + (Probe.el() - t0) + "ms from "
                        + s.getLocalAddress().getHostAddress());
                ex.execute(() -> serve(s, "tcp-out:" + host));
                PrintWriter out = new PrintWriter(new OutputStreamWriter(s.getOutputStream(), UTF_8), true);
                for (int i = 0; i < n; i++) {
                    synchronized (out) {
                        out.println(p.ping());
                    }
                    SystemClock.sleep(gap);
                }
                SystemClock.sleep(2000);
            } catch (Exception e) {
                L.i("tcp to " + host + " failed: " + e);
            }
        });
    }

    /** Keeps a TCP connection open to kaylee's test hub, reconnecting every 3 s while it is down. */
    synchronized void hub(String host) {
        hubHost = host;
        if (host == null) {
            Socket s = hubSock;
            try {
                if (s != null) s.close();
            } catch (Exception ignored) {
            }
            L.i("hub off");
            return;
        }
        if (!hubRunning) {
            hubRunning = true;
            ex.execute(this::hubLoop);
        }
    }

    private void hubLoop() {
        while (hubHost != null) {
            String host = hubHost;
            try (Socket s = new Socket()) {
                long t0 = Probe.el();
                s.connect(new InetSocketAddress(host, TCP), 5000);
                s.setKeepAlive(true);
                s.setTcpNoDelay(true);
                hubSock = s;
                PrintWriter out = new PrintWriter(new OutputStreamWriter(s.getOutputStream(), UTF_8), true);
                hubOut = out;
                L.i("hub connected to " + host + " in " + (Probe.el() - t0) + "ms from "
                        + s.getLocalAddress().getHostAddress());
                out.println("HELLO " + p.me + " " + p.relay.group.replace(' ', '_'));
                BufferedReader in = new BufferedReader(new InputStreamReader(s.getInputStream(), UTF_8));
                String line;
                while ((line = in.readLine()) != null) {
                    p.onMsg(line, "hub", r -> {
                        synchronized (out) {
                            out.println(r);
                        }
                    });
                }
                L.i("hub closed the connection");
            } catch (Exception e) {
                L.i("hub link down: " + e);
            }
            hubOut = null;
            hubSock = null;
            if (hubHost != null) SystemClock.sleep(3000);
        }
        synchronized (this) {
            hubRunning = false;
        }
    }

    void hubSend(String m) {
        PrintWriter o = hubOut;
        if (o == null) {
            L.i("hub not connected; not sent: " + m);
            return;
        }
        ex.execute(() -> {
            synchronized (o) {
                o.println(m);
            }
        });
    }

    void nsd(String mode) {
        if (nsd == null) nsd = p.getSystemService(NsdManager.class);
        if (mode.equals("off")) {
            try {
                nsd.unregisterService(reg);
            } catch (Exception ignored) {
            }
            try {
                nsd.stopServiceDiscovery(disc);
            } catch (Exception ignored) {
            }
            L.i("nsd off");
            return;
        }
        nsdStart = Probe.el();
        String mine = "alarmsync-" + p.me;
        NsdServiceInfo si = new NsdServiceInfo();
        si.setServiceName(mine);
        si.setServiceType("_alarmsync._tcp");
        si.setPort(TCP);
        si.setAttribute("g", p.relay.group);
        reg = new NsdManager.RegistrationListener() {
            @Override
            public void onServiceRegistered(NsdServiceInfo i) {
                L.i("nsd registered " + i.getServiceName() + " in " + (Probe.el() - nsdStart) + "ms");
            }

            @Override
            public void onRegistrationFailed(NsdServiceInfo i, int code) {
                L.i("nsd registration failed " + code);
            }

            @Override
            public void onServiceUnregistered(NsdServiceInfo i) {}

            @Override
            public void onUnregistrationFailed(NsdServiceInfo i, int code) {}
        };
        nsd.registerService(si, NsdManager.PROTOCOL_DNS_SD, reg);
        disc = new NsdManager.DiscoveryListener() {
            @Override
            public void onDiscoveryStarted(String t) {
                L.i("nsd discovery started");
            }

            @Override
            public void onServiceFound(NsdServiceInfo i) {
                if (i.getServiceName().equals(mine)) return;
                L.i("nsd found " + i.getServiceName() + " after " + (Probe.el() - nsdStart) + "ms");
                nsd.registerServiceInfoCallback(i, ex, new NsdManager.ServiceInfoCallback() {
                    @Override
                    public void onServiceInfoCallbackRegistrationFailed(int code) {
                        L.i("nsd resolve failed " + code);
                    }

                    @Override
                    public void onServiceUpdated(NsdServiceInfo r) {
                        byte[] g = r.getAttributes().get("g");
                        L.i("nsd resolved " + r.getServiceName() + " " + r.getHostAddresses() + ":"
                                + r.getPort() + " group=" + (g == null ? null : new String(g, UTF_8))
                                + " after " + (Probe.el() - nsdStart) + "ms");
                    }

                    @Override
                    public void onServiceLost() {
                        L.i("nsd lost (resolve)");
                    }

                    @Override
                    public void onServiceInfoCallbackUnregistered() {}
                });
            }

            @Override
            public void onServiceLost(NsdServiceInfo i) {
                L.i("nsd lost " + i.getServiceName());
            }

            @Override
            public void onDiscoveryStopped(String t) {}

            @Override
            public void onStartDiscoveryFailed(String t, int code) {
                L.i("nsd discovery failed " + code);
            }

            @Override
            public void onStopDiscoveryFailed(String t, int code) {}
        };
        nsd.discoverServices("_alarmsync._tcp", NsdManager.PROTOCOL_DNS_SD, disc);
    }
}
