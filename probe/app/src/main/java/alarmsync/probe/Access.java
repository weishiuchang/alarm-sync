package alarmsync.probe;

import android.accessibilityservice.AccessibilityService;
import android.os.Handler;
import android.os.Looper;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import java.util.ArrayDeque;
import java.util.Locale;

/**
 * Accessibility service limited to Google Clock (res/xml/accessibility.xml). Logs taps, and dumps
 * what Clock shows (texts, descriptions, switch states) whenever it settles after a change.
 */
public class Access extends AccessibilityService {
    static volatile Access I;
    private static final String ID_PREFIX = Listener.CLOCK + ":id/";
    private final Handler h = new Handler(Looper.getMainLooper());
    private final Runnable dump = () -> dump(false);
    private String last = "";

    @Override
    protected void onServiceConnected() {
        I = this;
        L.i("accessibility connected");
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent e) {
        CharSequence pkg = e.getPackageName();
        if (pkg == null || !Listener.CLOCK.contentEquals(pkg)) return;
        if (e.getEventType() == AccessibilityEvent.TYPE_VIEW_CLICKED) {
            AccessibilityNodeInfo n = e.getSource();
            L.i("a11y tap " + e.getText() + (e.getContentDescription() == null ? "" : " cd=" + e.getContentDescription())
                    + (n == null ? "" : " id=" + id(n) + (n.isCheckable() ? (n.isChecked() ? " [on]" : " [off]") : "")));
        }
        h.removeCallbacks(dump);
        h.postDelayed(dump, 700);
    }

    @Override
    public void onInterrupt() {}

    @Override
    public void onDestroy() {
        I = null;
        super.onDestroy();
    }

    private static String id(AccessibilityNodeInfo n) {
        String id = n.getViewIdResourceName();
        return id == null ? "" : id.startsWith(ID_PREFIX) ? "#" + id.substring(ID_PREFIX.length()) : id;
    }

    /** Logs Clock's visible screen, unless it is unchanged since the last dump (or force). */
    void dump(boolean force) {
        AccessibilityNodeInfo root = getRootInActiveWindow();
        if (root == null || root.getPackageName() == null || !Listener.CLOCK.contentEquals(root.getPackageName())) {
            if (force) L.i("a11y: Google Clock is not on screen");
            return;
        }
        StringBuilder b = new StringBuilder();
        walk(root, b, 0);
        String s = b.toString();
        if (!force && s.equals(last)) return;
        last = s;
        L.i("a11y screen:");
        for (String line : s.split("\n")) L.i("a11y| " + line);
    }

    /**
     * Clicks (or long-clicks) the first node on Clock's screen whose text or description contains
     * {@code what}, ignoring case; with {@code childId}, the node with that view id inside it. The
     * click goes to the nearest node that accepts it.
     */
    void click(String what, String childId, boolean longClick) {
        AccessibilityNodeInfo root = clockRoot("click");
        if (root == null) return;
        AccessibilityNodeInfo n = find(root, what.toLowerCase(Locale.ROOT));
        if (n == null) {
            L.i("a11y click: nothing matches \"" + what + "\"");
            return;
        }
        if (childId != null) {
            AccessibilityNodeInfo c = findId(n, childId);
            if (c == null) {
                L.i("a11y click: no #" + childId + " inside \"" + what + "\"");
                return;
            }
            n = c;
        }
        AccessibilityNodeInfo t = n;
        while (t != null && !(longClick ? t.isLongClickable() : t.isClickable())) t = t.getParent();
        if (t == null) {
            L.i("a11y click: \"" + what + "\" and its parents don't accept a " + (longClick ? "long " : "") + "click");
            return;
        }
        boolean ok = t.performAction(longClick ? AccessibilityNodeInfo.ACTION_LONG_CLICK : AccessibilityNodeInfo.ACTION_CLICK);
        L.i("a11y click" + (longClick ? " long" : "") + " \"" + what + "\"" + (childId == null ? "" : " #" + childId)
                + " on " + id(t) + " text=" + t.getText() + " cd=" + t.getContentDescription() + ": " + (ok ? "done" : "REFUSED"));
    }

    /** Scrolls the first scrollable view on Clock's screen. */
    void scroll(boolean forward) {
        AccessibilityNodeInfo root = clockRoot("scroll");
        if (root == null) return;
        ArrayDeque<AccessibilityNodeInfo> q = new ArrayDeque<>();
        q.add(root);
        while (!q.isEmpty()) {
            AccessibilityNodeInfo n = q.poll();
            if (n.isScrollable()) {
                boolean ok = n.performAction(forward ? AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
                        : AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD);
                L.i("a11y scroll " + (forward ? "forward" : "back") + " " + id(n) + ": " + (ok ? "done" : "at the end"));
                return;
            }
            for (int i = 0; i < n.getChildCount(); i++) if (n.getChild(i) != null) q.add(n.getChild(i));
        }
        L.i("a11y scroll: nothing scrollable");
    }

    void global(String what) {
        int a = "lock".equals(what) ? GLOBAL_ACTION_LOCK_SCREEN : GLOBAL_ACTION_HOME;
        L.i("a11y " + what + ": " + (performGlobalAction(a) ? "done" : "REFUSED"));
    }

    private AccessibilityNodeInfo clockRoot(String why) {
        AccessibilityNodeInfo root = getRootInActiveWindow();
        if (root == null || root.getPackageName() == null || !Listener.CLOCK.contentEquals(root.getPackageName())) {
            L.i("a11y " + why + ": Google Clock is not on screen");
            return null;
        }
        return root;
    }

    private static AccessibilityNodeInfo find(AccessibilityNodeInfo n, String what) {
        if (n == null) return null;
        CharSequence t = n.getText(), d = n.getContentDescription();
        if ((t != null && t.toString().toLowerCase(Locale.ROOT).contains(what))
                || (d != null && d.toString().toLowerCase(Locale.ROOT).contains(what))) return n;
        for (int i = 0; i < n.getChildCount(); i++) {
            AccessibilityNodeInfo r = find(n.getChild(i), what);
            if (r != null) return r;
        }
        return null;
    }

    private static AccessibilityNodeInfo findId(AccessibilityNodeInfo n, String childId) {
        if (n == null) return null;
        if (("#" + childId).equals(id(n))) return n;
        for (int i = 0; i < n.getChildCount(); i++) {
            AccessibilityNodeInfo r = findId(n.getChild(i), childId);
            if (r != null) return r;
        }
        return null;
    }

    private static void walk(AccessibilityNodeInfo n, StringBuilder b, int depth) {
        if (n == null) return;
        CharSequence t = n.getText(), d = n.getContentDescription();
        if (t != null || d != null || n.isCheckable()) {
            b.append("  ".repeat(Math.min(depth, 12))).append(id(n));
            if (t != null) b.append(" \"").append(t).append('"');
            if (d != null) b.append(" cd=\"").append(d).append('"');
            if (n.isCheckable()) b.append(n.isChecked() ? " [on]" : " [off]");
            b.append('\n');
        }
        for (int i = 0; i < n.getChildCount(); i++) walk(n.getChild(i), b, depth + 1);
    }
}
