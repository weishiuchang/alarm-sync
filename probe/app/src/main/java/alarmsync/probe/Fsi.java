package alarmsync.probe;

import android.app.Activity;
import android.app.KeyguardManager;
import android.app.NotificationManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.widget.TextView;

/** The full-screen test page: logs that it was shown, then closes after 5 s. */
public class Fsi extends Activity {
    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        setShowWhenLocked(true);
        setTurnScreenOn(true);
        TextView t = new TextView(this);
        t.setText("alarm-sync probe: full-screen test. Closes in 5 s.");
        t.setTextSize(28);
        setContentView(t);
        L.i("fsi: page shown; locked=" + getSystemService(KeyguardManager.class).isKeyguardLocked()
                + " screenOn=" + getSystemService(PowerManager.class).isInteractive());
        new Handler(Looper.getMainLooper()).postDelayed(() -> {
            getSystemService(NotificationManager.class).cancel(9);
            L.i("fsi: page closed");
            finish();
        }, 5000);
    }
}
