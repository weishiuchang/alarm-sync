package alarmsync.probe;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Takes a command from adb: am broadcast -n alarmsync.probe/.Cmd --es c "<command>". */
public class Cmd extends BroadcastReceiver {
    @Override
    public void onReceive(Context c, Intent i) {
        String s = i.getStringExtra("c");
        Probe p = Probe.I;
        if (s == null) return;
        if (p == null) {
            L.i("probe not running; launch it first (am start -n alarmsync.probe/.Main)");
            return;
        }
        p.cmd(s);
    }
}
