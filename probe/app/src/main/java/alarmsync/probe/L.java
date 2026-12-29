package alarmsync.probe;

import java.io.File;
import java.io.FileWriter;
import java.io.IOException;
import java.io.PrintWriter;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

/** Logs to logcat under the tag ASP and, while a file is set, to that file too. */
final class L {
    private static PrintWriter file;

    static synchronized void toFile(File f) {
        if (file != null) file.close();
        file = null;
        if (f == null) return;
        try {
            file = new PrintWriter(new FileWriter(f, true), true);
        } catch (IOException e) {
            android.util.Log.e("ASP", "log file " + f + ": " + e);
        }
    }

    private static synchronized void write(String s) {
        if (file != null) {
            file.println(new SimpleDateFormat("HH:mm:ss.SSS", Locale.UK).format(new Date()) + " " + s);
        }
    }

    static void i(String s) {
        android.util.Log.i("ASP", s);
        write(s);
    }

    static void e(String s, Throwable t) {
        android.util.Log.e("ASP", s + ": " + t, t);
        write("ERROR " + s + ": " + t);
    }
}
