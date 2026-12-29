package alarmsync.probe;

import android.accounts.Account;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.database.ContentObserver;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.CalendarContract;
import android.provider.CalendarContract.Calendars;
import android.provider.CalendarContract.Events;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/**
 * Google Calendar sync as a route: an event written here is synced by Google to the other devices
 * on the same account, where the probe watches for it. Test events are dated 1 January 2000, carry
 * no reminders, and start with {@link #PREFIX}.
 */
final class Cal {
    static final String PREFIX = "alarmsync-probe ";
    private static final long BASE = 946684800000L; // 2000-01-01T00:00Z

    private final Probe p;
    private final ContentResolver cr;
    private final Set<Long> seen = new HashSet<>();
    private final Map<Long, Long> sentAt = new HashMap<>();
    private ContentObserver obs;
    private long calId = -1;
    private Account account;

    Cal(Probe p) {
        this.p = p;
        cr = p.getContentResolver();
    }

    void list() {
        String[] cols = {Calendars._ID, Calendars.ACCOUNT_NAME, Calendars.ACCOUNT_TYPE,
            Calendars.CALENDAR_DISPLAY_NAME, Calendars.IS_PRIMARY, Calendars.SYNC_EVENTS,
            Calendars.CALENDAR_ACCESS_LEVEL};
        try (Cursor c = cr.query(Calendars.CONTENT_URI, cols, null, null, null)) {
            while (c != null && c.moveToNext()) {
                L.i("calendar id=" + c.getLong(0) + " account=" + c.getString(1) + " type=" + c.getString(2)
                        + " name=" + c.getString(3) + " primary=" + c.getInt(4) + " sync=" + c.getInt(5)
                        + " access=" + c.getInt(6));
            }
        }
    }

    void use(long id) {
        String[] cols = {Calendars.ACCOUNT_NAME, Calendars.ACCOUNT_TYPE, Calendars.CALENDAR_DISPLAY_NAME};
        try (Cursor c = cr.query(ContentUris.withAppendedId(Calendars.CONTENT_URI, id), cols, null, null, null)) {
            if (c == null || !c.moveToFirst()) {
                L.i("cal: no calendar " + id);
                return;
            }
            calId = id;
            account = new Account(c.getString(0), c.getString(1));
            L.i("cal: using calendar " + id + " (" + c.getString(2) + ")");
        }
    }

    void send() {
        if (calId < 0) {
            L.i("cal: choose a calendar first (cal-use <id>)");
            return;
        }
        int s = p.nextSeq();
        long t = Probe.now();
        ContentValues v = new ContentValues();
        v.put(Events.CALENDAR_ID, calId);
        v.put(Events.TITLE, PREFIX + "SIL " + p.me + " " + s + " " + t);
        v.put(Events.DTSTART, BASE + s * 60000L);
        v.put(Events.DTEND, BASE + s * 60000L + 60000L);
        v.put(Events.EVENT_TIMEZONE, "UTC");
        v.put(Events.HAS_ALARM, 0);
        v.put(Events.AVAILABILITY, Events.AVAILABILITY_FREE);
        Uri u = cr.insert(Events.CONTENT_URI, v);
        if (u == null) {
            L.i("cal: insert failed");
            return;
        }
        long id = ContentUris.parseId(u);
        seen.add(id);
        sentAt.put(id, Probe.el());
        L.i("cal sent " + v.getAsString(Events.TITLE) + " as event " + id);
        sync();
    }

    void sync() {
        if (account == null) return;
        Bundle b = new Bundle();
        b.putBoolean(ContentResolver.SYNC_EXTRAS_MANUAL, true);
        b.putBoolean(ContentResolver.SYNC_EXTRAS_EXPEDITED, true);
        try {
            ContentResolver.requestSync(account, CalendarContract.AUTHORITY, b);
            L.i("cal: sync requested");
        } catch (RuntimeException e) {
            L.i("cal: requestSync failed: " + e);
        }
    }

    void watch(boolean on) {
        if (on && obs == null) {
            obs = new ContentObserver(p.h) {
                @Override
                public void onChange(boolean self, Uri uri) {
                    scan("change");
                }
            };
            cr.registerContentObserver(Events.CONTENT_URI, true, obs);
            scan("start");
            L.i("cal: watching");
        } else if (!on && obs != null) {
            cr.unregisterContentObserver(obs);
            obs = null;
            L.i("cal: not watching");
        }
    }

    private void scan(String why) {
        String[] cols = {Events._ID, Events.TITLE, Events._SYNC_ID};
        try (Cursor c = cr.query(Events.CONTENT_URI, cols, Events.TITLE + " LIKE ? AND " + Events.DELETED + "=0",
                new String[] {PREFIX + "%"}, null)) {
            while (c != null && c.moveToNext()) {
                long id = c.getLong(0);
                Long sent = sentAt.get(id);
                if (sent != null && c.getString(2) != null) {
                    sentAt.remove(id);
                    L.i("cal: event " + id + " uploaded to Google " + (Probe.el() - sent) + "ms after it was written");
                }
                if (!seen.add(id)) continue;
                String[] a = c.getString(1).substring(PREFIX.length()).split(" ");
                long t = Long.parseLong(a[3]);
                L.i("cal got " + c.getString(1) + ", " + (Probe.now() - t) + "ms after it was written ("
                        + a[1] + "'s clock; " + why + ")");
                p.relay.onSil(a[1], Integer.parseInt(a[2]), t, "calendar");
            }
        } catch (RuntimeException e) {
            L.e("cal scan", e);
        }
    }

    void clean() {
        int n = cr.delete(Events.CONTENT_URI, Events.TITLE + " LIKE ?", new String[] {PREFIX + "%"});
        L.i("cal: deleted " + n + " test events");
        sync();
    }
}
