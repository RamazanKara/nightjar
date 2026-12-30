/** Work transport cadence. Input cancels an idle wait without waiting for the transport worker. */
package com.limelight.workstation;

import java.util.concurrent.Future;
import java.util.concurrent.RejectedExecutionException;
import java.util.function.BooleanSupplier;

final class WorkPollLoop {
    interface Timer {
        Future<?> schedule(Runnable action, long delayMs);
    }

    private static final int ACTIVE_MS = 4;
    private static final int IDLE_MS = 20;
    // Keep draining codec output, short gaps between packets and replies to local input.
    private static final int ACTIVE_POLLS = 250 / ACTIVE_MS;
    private static final int INPUT_POLLS = 2000 / ACTIVE_MS;
    private final Timer timer;
    private final BooleanSupplier poll;
    private Future<?> next;
    private long generation;
    private int remaining;
    private boolean running;
    private boolean sleeping;

    WorkPollLoop(Timer timer, BooleanSupplier poll) {
        this.timer = timer;
        this.poll = poll;
    }

    synchronized void start() {
        if (running) return;
        running = true;
        remaining = ACTIVE_POLLS;
        schedule(0);
    }

    synchronized void stop() {
        running = false;
        generation++;
        if (next != null) next.cancel(false);
        next = null;
    }

    synchronized void input() {
        if (!running) return;
        remaining = INPUT_POLLS;
        if (sleeping && next != null) {
            next.cancel(false);
            schedule(0);
        }
    }

    private void schedule(long delayMs) {
        long ticket = ++generation;
        sleeping = delayMs == IDLE_MS;
        try {
            next = timer.schedule(() -> tick(ticket), delayMs);
        } catch (RejectedExecutionException stopped) {
            running = false;
            next = null;
        }
    }

    private void tick(long ticket) {
        synchronized (this) {
            if (ticket != generation) return;
            next = null;
        }
        boolean active = poll.getAsBoolean();
        synchronized (this) {
            if (ticket != generation) return;
            if (active) remaining = Math.max(remaining, ACTIVE_POLLS);
            schedule(remaining > 0 ? ACTIVE_MS : IDLE_MS);
            if (remaining > 0) remaining--;
        }
    }
}
