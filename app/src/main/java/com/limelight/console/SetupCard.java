package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;

import androidx.annotation.VisibleForTesting;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.SimpleProfile;

import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;

/**
 * Home's set-up card: after the first pairing it says that everything is ready, so the player chooses a game instead
 * of looking through Settings. There is nothing to press but its close button, and once closed it never returns. The
 * first stream closes it too: by then they know how to start one. The shared app has the same card (home/actions.rs).
 *
 * <p>It speaks for Recommended's Auto only: while the stream's settings are the player's own (Custom) it does not show.
 */
public final class SetupCard {
    /** State, not settings: it is no part of a backup of preferences, a profile or a reset. */
    private static final String PREFS = "home_setup_card";
    /** The PC the card is for; absent when there is no card to show. */
    private static final String HOST = "host";
    /** A pairing was seen: the card was offered, or this was not the first PC, and no later pairing offers it. */
    private static final String SEEN = "seen";

    /** What the card says. */
    public static final class Text {
        public final String title;
        public final String line;

        Text(String title, String line) {
            this.title = title;
            this.line = line;
        }
    }

    private static final Object LOCK = new Object();
    private static final Object START_LOCK = new Object();
    private static final ExecutorService START_EXECUTOR = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "SetupCard-init");
        t.setDaemon(true);
        return t;
    });
    private static Future<?> pendingStart;

    private SetupCard() {
    }

    private static SharedPreferences state(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** A pairing succeeded. The first one this device ever makes offers the card; with another PC already paired it is not the first. */
    public static void offer(Context context, ComputerDetails computer) {
        if (computer == null || computer.uuid == null) return;
        awaitPendingStart();
        synchronized (LOCK) {
            if (state(context).getBoolean(SEEN, false)) return;
            int others = otherPairedPcs(context, computer.uuid);
            if (others != UNREAD) offerLocked(context, computer.uuid, others);
        }
    }

    @VisibleForTesting
    static void offer(Context context, String uuid, int otherPairedPcs) {
        awaitPendingStart();
        synchronized (LOCK) {
            offerLocked(context, uuid, otherPairedPcs);
        }
    }

    private static void offerLocked(Context context, String uuid, int otherPairedPcs) {
        SharedPreferences state = state(context);
        if (state.getBoolean(SEEN, false)) return;
        SharedPreferences.Editor edit = state.edit().putBoolean(SEEN, true);
        if (otherPairedPcs == 0) edit.putString(HOST, uuid);
        edit.apply();
    }

    /** Runs {@link #atStart(Context)} on a background executor so application startup does no SQLite or SharedPreferences I/O on the UI thread. */
    public static void atStartAsync(Context context) {
        if (context == null) return;
        Context app = context.getApplicationContext();
        Context target = app != null ? app : context;
        synchronized (START_LOCK) {
            pendingStart = START_EXECUTOR.submit(() -> atStart(target));
        }
    }

    @VisibleForTesting
    public static void awaitStartForTest() {
        awaitPendingStart();
    }

    private static void awaitPendingStart() {
        Future<?> pending;
        synchronized (START_LOCK) {
            pending = pendingStart;
        }
        if (pending == null) return;
        try {
            pending.get();
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (ExecutionException ignored) { }
    }

    /**
     * The app starts. A device with a PC paired and no pairing seen came from a version before the card: its first
     * pairing is long done, so no later one (the same PC paired again, say) offers it.
     */
    public static void atStart(Context context) {
        synchronized (LOCK) {
            if (state(context).getBoolean(SEEN, false)) return;
            if (otherPairedPcs(context, "") > 0) state(context).edit().putBoolean(SEEN, true).apply();
        }
    }

    /** For the debug build's demo and its captures: the card as the first pairing with this PC leaves it. */
    public static void show(Context context, String uuid) {
        state(context).edit().putString(HOST, uuid).putBoolean(SEEN, true).apply();
    }

    /** The saved list could not be read: nothing is known, so no card is offered and nothing is marked. */
    private static final int UNREAD = -1;

    /** The PCs paired besides this one, from the saved list, or {@link #UNREAD}. */
    private static int otherPairedPcs(Context context, String uuid) {
        ComputerDatabaseManager database = null;
        try {
            database = new ComputerDatabaseManager(context);
            int others = 0;
            for (ComputerDetails saved : database.getAllComputers()) {
                if (saved.serverCert != null && !uuid.equals(saved.uuid)) others++;
            }
            return others;
        } catch (RuntimeException e) {
            LimeLog.warning("Set-up card: the saved PCs could not be read: " + e);
            return UNREAD;
        } finally {
            if (database != null) database.close();
        }
    }

    /** The PC the card is for, or null when there is none to show. */
    static String host(Context context) {
        return state(context).getString(HOST, null);
    }

    /** The card was closed, or a stream runs: it does not come back. */
    public static void dismiss(Context context) {
        state(context).edit().remove(HOST).putBoolean(SEEN, true).apply();
    }

    /** What the card says for {@code host}, or null while the stream's settings are not Recommended's Auto. */
    static Text text(Context context, ComputerDetails host) {
        if (!SimpleProfile.allAuto(context)) return null;
        return new Text(context.getString(R.string.home_setup_title),
                context.getString(R.string.home_setup_line, host.displayName()));
    }
}
