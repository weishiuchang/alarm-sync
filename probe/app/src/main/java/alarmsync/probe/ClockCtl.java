package alarmsync.probe;

import android.app.AlarmManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.provider.AlarmClock;
import android.provider.Settings;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.Locale;

/**
 * Asks Google Clock to act, from the background, with the standard AlarmClock requests, and
 * watches the system's next alarm.
 */
final class ClockCtl {
    private static final String SET = "com.android.deskclock.HandleSetApiCalls";
    private static final String API = "com.android.deskclock.HandleApiCalls";
    private final Probe p;

    ClockCtl(Probe p) {
        this.p = p;
        p.registerReceiver(new BroadcastReceiver() {
            @Override
            public void onReceive(Context c, Intent i) {
                next("changed");
            }
        }, new IntentFilter(AlarmManager.ACTION_NEXT_ALARM_CLOCK_CHANGED), Context.RECEIVER_EXPORTED);
    }

    void next(String why) {
        AlarmManager.AlarmClockInfo a = p.getSystemService(AlarmManager.class).getNextAlarmClock();
        if (a == null) {
            L.i("NEXT ALARM none (" + why + ")");
            return;
        }
        String when = new SimpleDateFormat("EEE yyyy-MM-dd HH:mm:ss", Locale.UK).format(new Date(a.getTriggerTime()));
        String owner = a.getShowIntent() == null ? "?" : a.getShowIntent().getCreatorPackage();
        L.i("NEXT ALARM " + when + " owner=" + owner + " (" + why + ")");
    }

    private void start(Intent i) {
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        boolean overlay = Settings.canDrawOverlays(p);
        try {
            p.startActivity(i);
            L.i("clock: sent " + i.getAction() + " (overlay permission " + (overlay ? "granted" : "NOT granted") + ")");
        } catch (RuntimeException e) {
            L.e("clock: " + i.getAction() + " failed", e);
        }
    }

    /** clock-alarm <h> <m> <label> [days, e.g. 2,3,4,5,6 = Mon-Fri; 1 = Sunday] */
    void setAlarm(int h, int m, String label, String days) {
        Intent i = new Intent(AlarmClock.ACTION_SET_ALARM).setClassName(Listener.CLOCK, SET)
                .putExtra(AlarmClock.EXTRA_HOUR, h)
                .putExtra(AlarmClock.EXTRA_MINUTES, m)
                .putExtra(AlarmClock.EXTRA_MESSAGE, label)
                .putExtra(AlarmClock.EXTRA_SKIP_UI, true);
        if (days != null) {
            ArrayList<Integer> d = new ArrayList<>();
            for (String s : days.split(",")) d.add(Integer.parseInt(s));
            i.putExtra(AlarmClock.EXTRA_DAYS, d);
        }
        start(i);
    }

    /** clock-timer <seconds> <label> */
    void setTimer(int secs, String label) {
        start(new Intent(AlarmClock.ACTION_SET_TIMER).setClassName(Listener.CLOCK, SET)
                .putExtra(AlarmClock.EXTRA_LENGTH, secs)
                .putExtra(AlarmClock.EXTRA_MESSAGE, label)
                .putExtra(AlarmClock.EXTRA_SKIP_UI, true));
    }

    /** clock-dismiss next | all | label <label> | time <h> <m> */
    void dismissAlarm(String[] a) {
        Intent i = new Intent(AlarmClock.ACTION_DISMISS_ALARM).setClassName(Listener.CLOCK, API);
        switch (a[1]) {
            case "next" -> i.putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_NEXT);
            case "all" -> i.putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_ALL);
            case "label" -> i.putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_LABEL)
                    .putExtra(AlarmClock.EXTRA_MESSAGE, a[2]);
            case "none" -> { }
            case "time" -> i.putExtra(AlarmClock.EXTRA_ALARM_SEARCH_MODE, AlarmClock.ALARM_SEARCH_MODE_TIME)
                    .putExtra(AlarmClock.EXTRA_HOUR, Integer.parseInt(a[2]))
                    .putExtra(AlarmClock.EXTRA_MINUTES, Integer.parseInt(a[3]));
            default -> {
                L.i("clock-dismiss next|all|none|label <l>|time <h> <m>");
                return;
            }
        }
        start(i);
    }

    /** clock-show alarms|timers: opens Clock's alarm or timer screen. */
    void show(String what) {
        start(new Intent("timers".equals(what) ? AlarmClock.ACTION_SHOW_TIMERS : AlarmClock.ACTION_SHOW_ALARMS)
                .setPackage(Listener.CLOCK));
    }

    void dismissTimer() {
        start(new Intent(AlarmClock.ACTION_DISMISS_TIMER).setClassName(Listener.CLOCK, API));
    }
}
