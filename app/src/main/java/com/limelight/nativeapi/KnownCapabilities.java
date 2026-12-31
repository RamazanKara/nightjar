package com.limelight.nativeapi;

import androidx.annotation.VisibleForTesting;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.concurrent.atomic.AtomicLong;

/**
 * The last GET /capabilities each host answered in this process, as the {@code capabilities} op returned it, for
 * menus that decide without asking the host (see
 * {@link com.limelight.nvstream.http.HostCapabilities#withNativeCapabilities}). The computer manager reads every
 * native host's capabilities when a poll first finds it online and again while it polls, so a menu opened after that
 * knows them and a permission changed in the console arrives within half a minute. It lacks the file permissions the {@code files.capabilities} op adds: gate files on that op, not on this.
 */
public final class KnownCapabilities {
    /** Observer invoked after native capabilities JSON is cached for a host. */
    public interface Listener {
        void onCapabilitiesRecorded(String hostUuid);
    }

    // A read is also its own identity token. A late response cannot restore a revoked grant.
    static final class Read {
        final String last;
        final boolean current;
        final boolean agentControlAllowed;
        final long agentAuthEpoch;
        final boolean present;

        Read(String last, boolean current, boolean agentControlAllowed,
             long agentAuthEpoch, boolean present) {
            this.last = last;
            this.current = current;
            this.agentControlAllowed = agentControlAllowed;
            this.agentAuthEpoch = agentAuthEpoch;
            this.present = present;
        }
    }

    private static final Map<String, Read> byHost = new ConcurrentHashMap<>();
    private static final AtomicLong agentAuthEpochSeq = new AtomicLong(0L);
    private static final AtomicLong globalAgentAuthEpoch = new AtomicLong(0L);
    private static volatile Listener listener;
    private static final CopyOnWriteArraySet<Listener> observers = new CopyOnWriteArraySet<>();

    /** Foreground pages also need withdrawals, without replacing the Hub sync callback. */
    public static void observe(Listener observer) {
        observers.add(observer);
    }

    public static void removeObserver(Listener observer) {
        observers.remove(observer);
    }

    private KnownCapabilities() {
    }

    public static void setListener(Listener newListener) {
        listener = newListener;
    }

    private static boolean grantsAgentControl(String json) {
        if (json == null) return false;
        NativeCapabilities caps = NativeCapabilities.parseOptional(json);
        return caps != null && caps.offersWorkstationAgent() && caps.hostControl && caps.launch;
    }

    static Read begin(String hostUuid) {
        if (hostUuid == null) return null;
        return byHost.compute(hostUuid, (id, prior) -> {
            long base = globalAgentAuthEpoch.get();
            long epoch = prior == null ? base : Math.max(base, prior.agentAuthEpoch);
            if (prior == null || !prior.present) {
                return new Read(null, false, false, epoch, true);
            }
            return new Read(prior.last, prior.current, prior.agentControlAllowed, epoch, true);
        });
    }

    @VisibleForTesting
    static void record(String hostUuid, String json) {
        finish(hostUuid, begin(hostUuid), json);
    }

    static void finish(String hostUuid, Read request, String json) {
        if (hostUuid == null || request == null) return;
        boolean allowsAgentControl = json != null && grantsAgentControl(json);
        boolean[] updated = new boolean[1];
        byHost.compute(hostUuid, (id, current) -> {
            if (current != request) return current;
            updated[0] = true;
            long epoch = allowsAgentControl
                    ? Math.max(globalAgentAuthEpoch.get(), current.agentAuthEpoch)
                    : agentAuthEpochSeq.incrementAndGet();
            return json == null
                    ? new Read(request.last, false, false, epoch, true)
                    : new Read(json, true, allowsAgentControl, epoch, true);
        });
        if (!updated[0]) return;
        for (Listener observer : observers) observer.onCapabilitiesRecorded(hostUuid);
        Listener active = listener;
        if (json != null && active != null) active.onCapabilitiesRecorded(hostUuid);
    }

    /** Existing menus can use the last known listing while offline. */
    public static String of(String hostUuid) {
        Read entry = hostUuid == null ? null : byHost.get(hostUuid);
        return entry == null || !entry.present ? null : entry.last;
    }

    /** Every PC that was asked in this process, always in the same order. */
    public static java.util.List<String> hosts() {
        java.util.List<String> hosts = new java.util.ArrayList<>(byHost.keySet());
        java.util.Collections.sort(hosts);
        return hosts;
    }

    /** Work requires a successful listing since the last disconnect or failed read. */
    public static String current(String hostUuid) {
        Read entry = hostUuid == null ? null : byHost.get(hostUuid);
        return entry != null && entry.present && entry.current ? entry.last : null;
    }

    /**
     * Monotonic revocation epoch for {@code hostUuid}'s workstation agent-control authorization
     * ({@code workstation_agent}, {@code host_control} and {@code launch}). Increments
     * synchronously at cache-mutation time whenever a capability update, failed read, disconnect,
     * forget or clear leaves agent control revoked or absent, before asynchronous UI observers run.
     */
    public static long agentAuthEpoch(String hostUuid) {
        Read entry = hostUuid == null ? null : byHost.get(hostUuid);
        long base = globalAgentAuthEpoch.get();
        return entry == null ? base : Math.max(base, entry.agentAuthEpoch);
    }

    /**
     * True when {@code hostUuid} currently holds a live capabilities listing granting workstation
     * agent control ({@code workstation_agent}, {@code host_control} and {@code launch}).
     */
    public static boolean agentControlAllowed(String hostUuid) {
        Read entry = hostUuid == null ? null : byHost.get(hostUuid);
        return entry != null && entry.present && entry.current && entry.agentControlAllowed;
    }

    public static void disconnected(String hostUuid) {
        if (hostUuid == null) return;
        boolean[] hadEntry = new boolean[1];
        byHost.compute(hostUuid, (id, entry) -> {
            long epoch = agentAuthEpochSeq.incrementAndGet();
            if (entry == null || !entry.present) {
                return new Read(null, false, false, epoch, false);
            }
            hadEntry[0] = true;
            return new Read(entry.last, false, false, epoch, true);
        });
        if (hadEntry[0]) {
            for (Listener observer : observers) observer.onCapabilitiesRecorded(hostUuid);
        }
    }

    /** Clears cached native capabilities when a host is forgotten or unpaired. */
    public static void forget(String hostUuid) {
        if (hostUuid == null) return;
        boolean[] hadEntry = new boolean[1];
        byHost.compute(hostUuid, (id, entry) -> {
            long epoch = agentAuthEpochSeq.incrementAndGet();
            if (entry != null && entry.present) {
                hadEntry[0] = true;
            }
            return new Read(null, false, false, epoch, false);
        });
        if (hadEntry[0]) {
            for (Listener observer : observers) observer.onCapabilitiesRecorded(hostUuid);
        }
    }

    @VisibleForTesting
    public static void clear() {
        long next = agentAuthEpochSeq.incrementAndGet();
        globalAgentAuthEpoch.accumulateAndGet(next, Math::max);
        byHost.clear();
    }
}
