package com.limelight.utils;

import android.app.Application;
import android.content.Context;
import android.os.Build;

import androidx.annotation.VisibleForTesting;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;

/**
 * The app's last streams for the problem report, one line each: the bounded event log can lose a session's start, and a report
 * often comes several streams after the one that went wrong. Split screen's two sides and a second screen stream in processes
 * of their own, which end soon after them, so every row is a small file that any of the app's processes can add and read.
 * Rows hold counters and the device's own decoder names, never addresses or PC names.
 */
public final class RecentStreams {
    static final int MAX_ROWS = 8;
    static final String DIRECTORY = "recent-streams";
    /** Ends the name of a whole row of this version: one still being written, or from before an update, is left out. */
    private static final String WHOLE = "-" + BuildConfig.VERSION_NAME;

    /** This process's rows that could not be saved. */
    private static final ArrayDeque<String> UNSAVED = new ArrayDeque<>();
    private static String link = "link unknown";
    private static File directory;
    private static String process = "";
    /** The name in the files of a process that is no other: see {@link #keepIn(Context)}. */
    private static String main = "main";

    private RecentStreams() {}

    /** Every process of the app calls this as it starts: from here on its rows are where the others see them. */
    public static void keepIn(Context context) {
        String name = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P ? Application.getProcessName() : null;
        // Below Android 9 a process cannot tell its name, so the second screen's is "main" too: its number tells them apart.
        if (name == null) main = "main" + android.os.Process.myPid();
        int own = name == null ? -1 : name.indexOf(':');
        keepIn(new File(context.getNoBackupFilesDir(), DIRECTORY), own < 0 ? "" : name.substring(own + 1));
    }

    /** {@code process} names one beside the app's main process, as the manifest does, such as {@code split1}. */
    static synchronized void keepIn(File directory, String process) {
        RecentStreams.directory = directory;
        RecentStreams.process = process;
    }

    /** The route of the stream that is connecting, for its row. */
    public static synchronized void noteLink(WiredLink.Hints hints) {
        link = hints.wireless ? "link wireless" : hints.mbps > 0 ? "link wired " + hints.mbps + " Mbps" : "link unknown";
    }

    /** Adds a finished stream's row, with the link noted for it and the process it ran in when that is not the main one. */
    public static synchronized void add(String row) {
        String line = row + " | " + link + (process.isEmpty() ? "" : " | process " + process);
        link = "link unknown";
        if (directory != null) {
            try {
                save(line);
                return;
            } catch (IOException | RuntimeException e) {
                LimeLog.warning("A stream's row for the problem report was not saved: " + e.getClass().getSimpleName());
            }
        }
        if (UNSAVED.size() == MAX_ROWS) {
            UNSAVED.removeFirst();
        }
        UNSAVED.addLast(line);
    }

    /** Numbered after the newest row there is, whatever the clock says. Two processes that take the same number differ in their name. */
    private static void save(String line) throws IOException {
        String[] there = saved();
        int number = there.length == 0 ? 1 : Integer.parseInt(there[there.length - 1].split("-")[0]) + 1;
        String name = String.format(Locale.ROOT, "%08d-%s", number, process.isEmpty() ? main : process) + WHOLE;
        if (!directory.isDirectory() && !directory.mkdirs()) throw new IOException("No folder");
        File part = new File(directory, name + ".part");
        try (FileOutputStream out = new FileOutputStream(part)) {
            out.write(line.getBytes(StandardCharsets.UTF_8));
        }
        if (!part.renameTo(new File(directory, name))) throw new IOException("Not renamed");
        for (int i = 0; i <= there.length - MAX_ROWS; i++) {
            new File(directory, there[i]).delete();
        }
    }

    /** The files in the folder, oldest first. */
    private static String[] saved() {
        String[] names = directory == null ? null : directory.list();
        if (names == null) return new String[0];
        Arrays.sort(names);
        return names;
    }

    /** The report's section, ending with an empty line. */
    public static synchronized String section() {
        List<String> rows = new ArrayList<>();
        for (String name : saved()) {
            if (!name.endsWith(WHOLE)) continue;
            try {
                rows.add(CacheHelper.readInputStreamToString(new FileInputStream(new File(directory, name))));
            } catch (IOException gone) {
                // Another process has just dropped it for a newer one.
            }
        }
        rows.addAll(UNSAVED);
        rows = rows.subList(Math.max(0, rows.size() - MAX_ROWS), rows.size());
        return "Recent streams, oldest first (up to " + MAX_ROWS + ", times in UTC):\n" +
                (rows.isEmpty() ? "None finished with this version." : String.join("\n", rows)) + "\n\n";
    }

    /** This process as it was before it started: saved rows stay, but it does not know where. */
    @VisibleForTesting
    public static synchronized void clear() {
        UNSAVED.clear();
        link = "link unknown";
        main = "main";
        keepIn(null, "");
    }
}
