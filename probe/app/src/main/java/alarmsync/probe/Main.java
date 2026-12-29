package alarmsync.probe;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/**
 * Starts the probe service from the foreground, then closes. Started with {@code --ez ask true}, it
 * first asks for the runtime permissions together, to see how Android groups the prompts.
 */
public class Main extends Activity {
    private static final String[] ASK = {
        "android.permission.POST_NOTIFICATIONS", "android.permission.NEARBY_WIFI_DEVICES",
        "android.permission.ACCESS_LOCAL_NETWORK", "android.permission.BLUETOOTH_SCAN",
        "android.permission.BLUETOOTH_ADVERTISE", "android.permission.BLUETOOTH_CONNECT",
    };

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        if (getIntent().getBooleanExtra("ask", false)) {
            L.i("ask: requesting " + String.join(", ", ASK));
            requestPermissions(ASK, 1);
            return;
        }
        startForegroundService(new Intent(this, Probe.class));
        finish();
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] ps, int[] rs) {
        StringBuilder s = new StringBuilder("ask: results");
        for (int i = 0; i < ps.length; i++) {
            s.append(' ').append(ps[i].substring(ps[i].lastIndexOf('.') + 1)).append('=').append(rs[i] == 0 ? "granted" : "denied");
        }
        L.i(s.toString());
        startForegroundService(new Intent(this, Probe.class));
        finish();
    }
}
