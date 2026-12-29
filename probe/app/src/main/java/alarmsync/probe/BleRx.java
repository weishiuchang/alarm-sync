package alarmsync.probe;

import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanResult;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import java.util.ArrayList;

/** Receives scan results from a scan the system runs for us (startScan with a PendingIntent). */
public class BleRx extends BroadcastReceiver {
    @Override
    public void onReceive(Context c, Intent i) {
        ArrayList<ScanResult> rs =
                i.getParcelableArrayListExtra(BluetoothLeScanner.EXTRA_LIST_SCAN_RESULT, ScanResult.class);
        int err = i.getIntExtra(BluetoothLeScanner.EXTRA_ERROR_CODE, 0);
        Probe p = Probe.I;
        L.i("ble-pi delivery n=" + (rs == null ? 0 : rs.size()) + " err=" + err + " probeRunning=" + (p != null));
        if (rs != null && p != null) for (ScanResult r : rs) p.ble.handle(r, "ble-pi");
    }
}
