package alarmsync.probe;

import static java.nio.charset.StandardCharsets.UTF_8;

import android.app.PendingIntent;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothServerSocket;
import android.bluetooth.BluetoothSocket;
import android.bluetooth.le.AdvertiseCallback;
import android.bluetooth.le.AdvertiseData;
import android.bluetooth.le.AdvertiseSettings;
import android.bluetooth.le.BluetoothLeAdvertiser;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanFilter;
import android.bluetooth.le.ScanRecord;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.Intent;
import android.os.SystemClock;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.nio.ByteBuffer;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Bluetooth LE routes: short advertisements (no pairing, no connection) and an unpaired L2CAP
 * channel. An advertisement carries manufacturer data under the test company id 0xFFFF:
 * "AS", type, sender id, seq (2 bytes), sender's wall time (6 bytes), extra (2 bytes).
 */
final class Ble {
    static final int MFR = 0xFFFF;
    static final int PING = 1, PONG = 2, SIL = 3, L2 = 5;

    private final Probe p;
    private final BluetoothAdapter ad;
    private final Map<Integer, AdvertiseCallback> advs = new HashMap<>();
    private final Set<String> seen = ConcurrentHashMap.newKeySet();
    private final Map<Integer, Long> pingSent = new ConcurrentHashMap<>();
    private ScanCallback cb;
    private BluetoothServerSocket l2ss;
    private volatile int l2pings;

    Ble(Probe p) {
        this.p = p;
        ad = p.getSystemService(BluetoothManager.class).getAdapter();
    }

    static String name(int id) {
        return id == 1 ? "pixel" : id == 2 ? "tab" : "dev" + id;
    }

    void info() {
        L.i("ble state=" + ad.getState() + " multiAdv=" + ad.isMultipleAdvertisementSupported()
                + " extAdv=" + ad.isLeExtendedAdvertisingSupported()
                + " periodicAdv=" + ad.isLePeriodicAdvertisingSupported()
                + " 2M=" + ad.isLe2MPhySupported() + " codedPhy=" + ad.isLeCodedPhySupported()
                + " maxAdvData=" + ad.getLeMaximumAdvertisingDataLength()
                + " offloadFilter=" + ad.isOffloadedFilteringSupported()
                + " offloadBatch=" + ad.isOffloadedScanBatchingSupported());
    }

    private byte[] payload(int type, int seq, long t, int extra) {
        ByteBuffer b = ByteBuffer.allocate(14);
        b.put((byte) 'A').put((byte) 'S').put((byte) type).put((byte) p.myId).putShort((short) seq);
        for (int i = 5; i >= 0; i--) b.put((byte) (t >>> (8 * i)));
        b.putShort((short) extra);
        return b.array();
    }

    synchronized void advertise(int type, int seq, long t, int extra, int secs, boolean connectable) {
        BluetoothLeAdvertiser adv = ad.getBluetoothLeAdvertiser();
        if (adv == null) {
            L.i("ble advertiser unavailable");
            return;
        }
        AdvertiseCallback old = advs.remove(type);
        if (old != null) adv.stopAdvertising(old);
        AdvertiseSettings s = new AdvertiseSettings.Builder()
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
                .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_HIGH)
                .setConnectable(connectable)
                .setTimeout(Math.min(secs, 180) * 1000)
                .build();
        AdvertiseData d = new AdvertiseData.Builder()
                .addManufacturerData(MFR, payload(type, seq, t, extra))
                .build();
        long t0 = Probe.el();
        AdvertiseCallback c = new AdvertiseCallback() {
            @Override
            public void onStartSuccess(AdvertiseSettings e) {
                L.i("ble advertising type " + type + " #" + seq + " (started in " + (Probe.el() - t0) + "ms)");
            }

            @Override
            public void onStartFailure(int code) {
                L.i("ble advertising type " + type + " failed: " + code);
            }
        };
        advs.put(type, c);
        adv.startAdvertising(s, d, c);
    }

    synchronized void stopAdv(int type) {
        AdvertiseCallback c = advs.remove(type);
        BluetoothLeAdvertiser adv = ad.getBluetoothLeAdvertiser();
        if (c != null && adv != null) adv.stopAdvertising(c);
    }

    private static List<ScanFilter> filters() {
        return List.of(new ScanFilter.Builder()
                .setManufacturerData(MFR, new byte[] {'A', 'S'}, new byte[] {(byte) 0xFF, (byte) 0xFF})
                .build());
    }

    private static int mode(String m) {
        return switch (m) {
            case "low" -> ScanSettings.SCAN_MODE_LOW_POWER;
            case "fast" -> ScanSettings.SCAN_MODE_LOW_LATENCY;
            default -> ScanSettings.SCAN_MODE_BALANCED;
        };
    }

    synchronized void scan(String m, int secs) {
        stopScan();
        BluetoothLeScanner sc = ad.getBluetoothLeScanner();
        cb = new ScanCallback() {
            @Override
            public void onScanResult(int type, ScanResult r) {
                handle(r, "ble");
            }

            @Override
            public void onBatchScanResults(List<ScanResult> rs) {
                for (ScanResult r : rs) handle(r, "ble-batch");
            }

            @Override
            public void onScanFailed(int code) {
                L.i("ble scan failed: " + code);
            }
        };
        sc.startScan(filters(), new ScanSettings.Builder().setScanMode(mode(m)).build(), cb);
        L.i("ble scan started, mode " + m);
        if (secs > 0) p.h.postDelayed(this::stopScan, secs * 1000L);
    }

    synchronized void stopScan() {
        if (cb == null) return;
        ad.getBluetoothLeScanner().stopScan(cb);
        cb = null;
        L.i("ble scan stopped");
    }

    /** A scan the system runs for us, delivering results to {@link BleRx} even if we are not running. */
    void piScan(boolean on) {
        PendingIntent pi = PendingIntent.getBroadcast(p, 7, new Intent(p, BleRx.class),
                PendingIntent.FLAG_MUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        BluetoothLeScanner sc = ad.getBluetoothLeScanner();
        if (on) {
            int rc = sc.startScan(filters(),
                    new ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_POWER).build(), pi);
            L.i("ble-pi scan started, rc=" + rc);
        } else {
            sc.stopScan(pi);
            L.i("ble-pi scan stopped");
        }
    }

    void ping(int n, int gapSecs) {
        for (int i = 0; i < n; i++) {
            p.h.postDelayed(() -> {
                int seq = p.nextSeq();
                pingSent.put(seq, Probe.el());
                advertise(PING, seq, Probe.now(), 0, 10, false);
            }, i * gapSecs * 1000L);
        }
    }

    void handle(ScanResult r, String route) {
        ScanRecord rec = r.getScanRecord();
        byte[] d = rec == null ? null : rec.getManufacturerSpecificData(MFR);
        if (d == null || d.length < 14 || d[0] != 'A' || d[1] != 'S') return;
        ByteBuffer b = ByteBuffer.wrap(d);
        b.position(2);
        int type = b.get(), dev = b.get(), seq = b.getShort() & 0xFFFF;
        long t = 0;
        for (int i = 0; i < 6; i++) t = (t << 8) | (b.get() & 0xFF);
        int extra = b.getShort() & 0xFFFF;
        if (dev == p.myId || !seen.add(type + ":" + dev + ":" + seq + ":" + t)) return;
        String who = name(dev);
        long now = Probe.now();
        switch (type) {
            case PING -> {
                L.i("BLE PING from " + who + " #" + seq + " via " + route + " rssi=" + r.getRssi()
                        + ", heard " + (now - t) + "ms after it was sent (" + who + "'s clock)");
                advertise(PONG, seq, now, dev, 8, false);
            }
            case PONG -> {
                if (extra != p.myId) return;
                Long t1 = pingSent.remove(seq);
                L.i("BLE PONG from " + who + " #" + seq + " via " + route + " rssi=" + r.getRssi()
                        + (t1 == null ? "" : " rtt=" + (Probe.el() - t1) + "ms"));
                stopAdv(PING);
            }
            case SIL -> p.relay.onSil(who, seq, t, route);
            case L2 -> {
                L.i("BLE L2CAP offer from " + who + " psm=" + extra + " addr=" + r.getDevice().getAddress());
                int n = l2pings;
                if (n > 0) {
                    l2pings = 0;
                    l2connect(r.getDevice(), extra, n);
                }
            }
            default -> L.i("BLE unknown type " + type + " from " + who);
        }
    }

    /** Opens an unpaired L2CAP channel and advertises its PSM, connectable, for 3 minutes. */
    synchronized void l2listen() throws IOException {
        if (l2ss == null) {
            l2ss = ad.listenUsingInsecureL2capChannel();
            BluetoothServerSocket ss = l2ss;
            p.net.ex.execute(() -> {
                while (true) {
                    try {
                        BluetoothSocket s = ss.accept();
                        L.i("l2cap accepted from " + s.getRemoteDevice().getAddress());
                        p.net.ex.execute(() -> serve(s, "l2cap-in"));
                    } catch (IOException e) {
                        L.i("l2cap accept ended: " + e);
                        return;
                    }
                }
            });
        }
        L.i("l2cap listening on psm " + l2ss.getPsm());
        advertise(L2, 0, Probe.now(), l2ss.getPsm(), 180, true);
    }

    void l2want(int n) {
        l2pings = n;
        L.i("l2cap: will connect to the next offer seen (the scan must be on)");
    }

    private void l2connect(BluetoothDevice dev, int psm, int n) {
        p.net.ex.execute(() -> {
            try {
                BluetoothSocket s = dev.createInsecureL2capChannel(psm);
                long t0 = Probe.el();
                s.connect();
                L.i("l2cap connected in " + (Probe.el() - t0) + "ms");
                PrintWriter out = new PrintWriter(new OutputStreamWriter(s.getOutputStream(), UTF_8), true);
                p.net.ex.execute(() -> serve(s, "l2cap-out"));
                for (int i = 0; i < n; i++) {
                    synchronized (out) {
                        out.println(p.ping());
                    }
                    SystemClock.sleep(500);
                }
                SystemClock.sleep(2000);
                s.close();
            } catch (IOException e) {
                L.i("l2cap connect failed: " + e);
            }
        });
    }

    private void serve(BluetoothSocket s, String route) {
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
        } catch (IOException e) {
            L.i(route + " ended: " + e);
        }
    }
}
