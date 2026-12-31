package com.limelight.console;

import android.app.Activity;
import android.app.Service;
import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

/**
 * The paired hosts the app knows, for Home and the game detail. It binds the computer manager service as
 * the list of PCs does, polls while the screen is in front and calls the listener on the UI thread with
 * every change. Use it from the UI thread.
 */
public final class HostFeed {
    static final long WAIT_LIMIT_MS = 10_000;

    interface Listener {
        /** A host was added or its state changed. */
        void onHostsChanged();

        /** A manual reachability check began or ended, possibly with no change to the PC. */
        default void onCheckChanged() { }
    }

    private final Activity activity;
    private final Listener listener;
    private final Map<String, ComputerDetails> hosts = new LinkedHashMap<>();
    /** Saved PCs paired before that have not answered yet; on a start each one is like that until its first poll. */
    private final Map<String, ComputerDetails> unanswered = new LinkedHashMap<>();
    private final Set<String> checks = new HashSet<>();
    private volatile ComputerManagerService.ComputerManagerBinder binder;
    private boolean bound;
    private boolean polling;
    /** The manager has reported the PCs it saved. */
    private boolean reported;
    /** The wait is over: a saved PC that has not answered yet shows as offline from now on. */
    private boolean doneWaiting;
    private boolean foreground;
    private Thread waiter;
    private int connectionGeneration;
    private int pollGeneration;

    private final ServiceConnection connection = new ServiceConnection() {
        @Override
        public void onServiceConnected(ComponentName name, IBinder service) {
            // No binder (as under Robolectric) leaves nothing to wait for.
            if (!(service instanceof ComputerManagerService.ComputerManagerBinder)) return;
            ComputerManagerService.ComputerManagerBinder candidate = (ComputerManagerService.ComputerManagerBinder) service;
            int generation = ++connectionGeneration;
            // Waiting for the service to be ready can take a while; keep it off the UI thread.
            waiter = new Thread(() -> {
                if (!candidate.waitForReady() || activity.isFinishing() || activity.isDestroyed()) {
                    return;
                }
                List<ComputerDetails> saved = candidate.getSavedComputers();
                activity.runOnUiThread(() -> {
                    if (generation != connectionGeneration || !bound || activity.isFinishing() || activity.isDestroyed()) {
                        return;
                    }
                    binder = candidate;
                    invalidateRecentStreams(candidate);
                    for (ComputerDetails details : saved) {
                        if (details != null && details.uuid != null) {
                            update(new ComputerDetails(details));
                        }
                    }
                    startPolling();
                });
            }, "console-host-feed");
            waiter.start();
        }

        @Override
        public void onServiceDisconnected(ComponentName name) {
            connectionGeneration++;
            pollGeneration++;
            checks.clear();
            if (waiter != null) waiter.interrupt();
            binder = null;
            polling = false;
            listener.onHostsChanged();
        }
    };

    HostFeed(Activity activity, Listener listener) {
        this.activity = activity;
        this.listener = listener;
    }

    /** The PCs as the page before this one had them, until the manager reports. */
    void start(java.util.List<ComputerDetails> known) {
        for (ComputerDetails pc : known) hosts.put(pc.uuid, pc);
    }

    void bind() {
        bound = activity.bindService(new Intent(activity, ComputerManagerService.class), connection,
                Service.BIND_AUTO_CREATE);
        if (!bound) {
            // Nothing will report the saved PCs, so there is nothing to wait for.
            com.limelight.LimeLog.warning("Home could not bind the computer manager");
            reported = true;
        }
    }

    void unbind() {
        connectionGeneration++;
        pollGeneration++;
        if (waiter != null) {
            waiter.interrupt();
        }
        if (bound) {
            activity.unbindService(connection);
            bound = false;
        }
        binder = null;
        polling = false;
    }

    /** A manual retry after the computer manager never reported its saved PCs. */
    void retryBinding() {
        if (binder != null || !foreground) return;
        unbind();
        reported = false;
        doneWaiting = false;
        bind();
        listener.onHostsChanged();
    }

    private static final long STREAM_RETURN_WINDOW_MS = 10_000L;
    private static final java.util.concurrent.ConcurrentHashMap<String, Long> RECENT_STREAM_HOSTS =
            new java.util.concurrent.ConcurrentHashMap<>();

    /** Notes that a stream for {@code hostUuid} just ended so resuming library screens poll the host at once. */
    public static void noteStreamEnded(String hostUuid) {
        if (hostUuid != null && !hostUuid.isEmpty()) {
            RECENT_STREAM_HOSTS.put(hostUuid, android.os.SystemClock.uptimeMillis());
        }
    }

    /** Invalidates hosts whose stream recently ended, bypassing the poll cooldown; returns true if any ran. */
    public static boolean invalidateRecentStreams(ComputerManagerService.ComputerManagerBinder binder) {
        if (binder == null || RECENT_STREAM_HOSTS.isEmpty()) return false;
        long now = android.os.SystemClock.uptimeMillis();
        boolean invalidated = false;
        java.util.Iterator<java.util.Map.Entry<String, Long>> it = RECENT_STREAM_HOSTS.entrySet().iterator();
        while (it.hasNext()) {
            java.util.Map.Entry<String, Long> entry = it.next();
            if (now - entry.getValue() <= STREAM_RETURN_WINDOW_MS) {
                binder.invalidateStateForComputer(entry.getKey());
                invalidated = true;
            }
            it.remove();
        }
        return invalidated;
    }

    void resume() {
        foreground = true;
        invalidateRecentStreams(binder);
        startPolling();
    }

    void pause() {
        pollGeneration++;
        checks.clear();
        foreground = false;
        ComputerManagerService.ComputerManagerBinder current = binder;
        if (current != null && polling) {
            current.stopPolling();
            polling = false;
        }
    }

    private void startPolling() {
        ComputerManagerService.ComputerManagerBinder current = binder;
        if (current == null || polling || !foreground) {
            return;
        }
        polling = true;
        final int generation = ++pollGeneration;
        current.startPolling(new ComputerManagerListener() {
            @Override
            public void notifyComputerUpdated(ComputerDetails details) {
                ComputerDetails copy = new ComputerDetails(details);
                activity.runOnUiThread(() -> {
                    if (generation != pollGeneration || !foreground || activity.isFinishing() || activity.isDestroyed()) {
                        return;
                    }
                    update(copy);
                });
            }
        });
        // The manager reports its saved PCs from startPolling itself, so they are all in by now.
        if (!reported) {
            reported = true;
            listener.onHostsChanged();
        }
    }

    /** What the manager knows of this PC now, ahead of its next report. */
    void takeCurrent(String uuid) {
        ComputerDetails now = binder == null ? null : binder.getComputer(uuid);
        if (now != null) update(new ComputerDetails(now));
    }

    void update(ComputerDetails details) {
        if (waitsForFirstAnswer(details) && !doneWaiting) {
            unanswered.put(details.uuid, details);
            ComputerDetails shown = asPaired(details);
            if (shown != null) {
                hosts.put(details.uuid, shown);
                listener.onHostsChanged();
            }
            return;
        }
        boolean answered = unanswered.remove(details.uuid) != null;
        ComputerDetails shown = asPaired(details);
        if (shown == null) {
            if (hosts.remove(details.uuid) != null || answered) {
                listener.onHostsChanged();
            }
            return;
        }
        hosts.put(details.uuid, shown);
        listener.onHostsChanged();
    }

    /**
     * The PC as Home shows it, or null when it is not paired. A poll that reached the PC says; one that did not
     * leaves no pair state, and a PC paired before (its certificate is saved) is then an offline paired PC,
     * with its card and Wake, not gone.
     */
    static ComputerDetails asPaired(ComputerDetails details) {
        if (details.pairState == PairingManager.PairState.PAIRED) {
            return details;
        }
        if (details.pairState != null || details.serverCert == null) {
            return null;
        }
        ComputerDetails offline = new ComputerDetails(details);
        offline.pairState = PairingManager.PairState.PAIRED;
        if (offline.state != ComputerDetails.State.ONLINE) {
            offline.state = ComputerDetails.State.OFFLINE;
        }
        return offline;
    }

    /**
     * A PC read back from the saved list before its first poll: no state and no pair state yet, but the
     * certificate of an earlier pairing. It is paired as far as anyone knows until the poll says otherwise.
     */
    static boolean waitsForFirstAnswer(ComputerDetails details) {
        return details.pairState == null && details.serverCert != null
                && (details.state == null || details.state == ComputerDetails.State.UNKNOWN);
    }

    /**
     * Whether a paired PC may still turn up: the manager has not reported its saved PCs yet, or one of them,
     * paired before, has not answered its first poll. "No PCs yet" waits for this, so it shows only when no
     * paired PC is left to hear from.
     */
    boolean waiting() {
        return !doneWaiting && (!reported || !unanswered.isEmpty());
    }

    boolean checking(String uuid) {
        return !doneWaiting && unanswered.containsKey(uuid);
    }

    boolean rechecking() {
        return !checks.isEmpty();
    }

    boolean rechecking(String uuid) {
        return checks.contains(uuid);
    }

    static boolean samePc(ComputerDetails shown, ComputerDetails current) {
        return shown != null && current != null && shown.uuid != null && shown.uuid.equals(current.uuid)
                && current.pairState == PairingManager.PairState.PAIRED
                && Objects.equals(shown.serverCert, current.serverCert);
    }

    /** A Check again press is only a poll of the selected PC, even if it came online since the button was drawn. */
    void checkAgain(ComputerDetails expected) {
        if (!foreground || expected == null || activity.isFinishing() || activity.isDestroyed()) return;
        ComputerManagerService.ComputerManagerBinder manager = binder;
        String uuid = expected.uuid;
        ComputerDetails pc = host(uuid);
        if (manager == null) {
            Toast.makeText(activity, R.string.error_manager_not_running, Toast.LENGTH_SHORT).show();
            return;
        }
        if (!OfflineLook.isAway(pc) || !samePc(expected, pc) || checking(uuid) || !checks.add(uuid)) return;
        final int generation = pollGeneration;
        listener.onCheckChanged();
        new Thread(() -> {
            ComputerDetails result = poll(manager, uuid);
            activity.runOnUiThread(() -> {
                if (generation != pollGeneration || manager != binder || !foreground
                        || activity.isFinishing() || activity.isDestroyed()) return;
                checks.remove(uuid);
                // The manager also delivers events through startPolling. Never overwrite a newer report.
                if (result != null && uuid.equals(result.uuid) && host(uuid) == pc) update(result);
                listener.onCheckChanged();
                ComputerDetails current = host(uuid);
                if (!samePc(pc, current)) return;
                int status = result == null ? R.string.error_manager_not_running
                        : current.state == ComputerDetails.State.ONLINE ? R.string.pc_status_online : R.string.pc_offline;
                Toast.makeText(activity, activity.getString(R.string.settings_joined,
                        current.displayName(), activity.getString(status)), Toast.LENGTH_SHORT).show();
            });
        }, "console-check-pc").start();
    }

    private static ComputerDetails poll(ComputerManagerService.ComputerManagerBinder manager, String uuid) {
        try {
            return manager.pollComputerNow(uuid);
        } catch (RuntimeException e) {
            com.limelight.LimeLog.warning("Could not check the saved PC: " + e);
            return null;
        }
    }

    /**
     * Saved PCs that never answer appear offline when this wait ends. A manager that never became
     * ready leaves Home to offer a retry without guessing how many PCs are saved.
     */
    void stopWaiting() {
        if (doneWaiting) {
            return;
        }
        doneWaiting = true;
        if (!reported) {
            com.limelight.LimeLog.warning("Home stopped waiting for the computer manager");
        }
        for (ComputerDetails details : unanswered.values()) {
            ComputerDetails shown = asPaired(details);
            if (shown != null) {
                hosts.put(details.uuid, shown);
            }
        }
        unanswered.clear();
        listener.onHostsChanged();
    }

    /** A host was removed from this device; it leaves the feed at once instead of at the next poll. */
    void forget(String uuid) {
        boolean waitedFor = unanswered.remove(uuid) != null;
        if (hosts.remove(uuid) != null || waitedFor) {
            listener.onHostsChanged();
        }
    }

    /** Drops the hosts the manager no longer knows, such as one removed from its own settings page. */
    void prune() {
        ComputerManagerService.ComputerManagerBinder current = binder;
        if (current == null) {
            return;
        }
        boolean changed = unanswered.keySet().removeIf(uuid -> current.getComputer(uuid) == null);
        for (Iterator<String> it = hosts.keySet().iterator(); it.hasNext(); ) {
            if (current.getComputer(it.next()) == null) {
                it.remove();
                changed = true;
            }
        }
        if (changed) {
            listener.onHostsChanged();
        }
    }

    /** The paired hosts, in the order they were first seen. */
    List<ComputerDetails> hosts() {
        List<ComputerDetails> visible = new ArrayList<>(hosts.values());
        java.util.Set<String> hidden = com.limelight.computers.HiddenDevices.keys(activity);
        if (!hidden.isEmpty()) {
            visible.removeIf(pc -> hidden.contains(pc.uuid)
                    && !(pc.state == ComputerDetails.State.ONLINE && pc.hasRunningGame()));
        }
        return visible;
    }

    ComputerDetails host(String uuid) {
        return hosts.get(uuid);
    }

    /** Null until the service is ready. */
    ComputerManagerService.ComputerManagerBinder binder() {
        return binder;
    }

    /** The app's client identity; null until the service is ready. */
    String uniqueId() {
        ComputerManagerService.ComputerManagerBinder current = binder;
        return current == null ? null : current.getUniqueId();
    }
}
