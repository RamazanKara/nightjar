package com.limelight.binding.video;

import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.locks.ReentrantLock;

/**
 * Serializes calls into a native renderer against its teardown, without letting a caller wait on
 * the GPU. Stopping and freeing the renderer may wait for the GPU, for seconds when it is wedged
 * (#73: the UI waited on it and Android reported the app not responding). Once teardown has begun,
 * other calls give up instead of waiting for it, and stop() waits for the native stop only so long.
 */
final class RendererGate {
    /**
     * How long stop() waits for the native stop before leaving it to finish on its own: well over
     * a normal stop, and under the 5 s after which Android reports an app whose UI waits.
     */
    static final long STOP_WAIT_MS = 2500;
    private static final long POLL_MS = 5;

    private final ReentrantLock lock = new ReentrantLock();
    private final AtomicBoolean stopping = new AtomicBoolean();

    /**
     * Takes the lock for a call, waiting for other calls (which are quick) but not for teardown:
     * false, without the lock, once stop() or free() has begun. Release it with {@link #exit()}.
     */
    boolean enter() {
        return enter(Long.MAX_VALUE);
    }

    /**
     * As {@link #enter()}, but gives up after {@code waitMs}: a call that hangs in the graphics driver keeps the lock, and the
     * UI must not wait for it. Calls made between this and {@link #exit()} on the same thread don't wait either.
     */
    boolean enter(long waitMs) {
        long startNs = System.nanoTime();
        // An interrupted caller still gets its call, as with synchronized; its flag is kept for it.
        boolean interrupted = false;
        boolean locked = lock.tryLock();
        while (!locked && !stopping.get() && TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs) < waitMs) {
            try {
                locked = lock.tryLock(POLL_MS, TimeUnit.MILLISECONDS);
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
        if (!locked) return false;
        if (stopping.get()) {
            lock.unlock();
            return false;
        }
        return true;
    }

    void exit() {
        lock.unlock();
    }

    /** Whether teardown has begun: from then on no call gets in, and none waits. */
    boolean closed() {
        return stopping.get();
    }

    /**
     * Runs nativeStop once, on its own thread under the lock, and waits up to STOP_WAIT_MS for it.
     * Later calls return at once: the first one is stopping the renderer. False only when this call
     * started the stop and stopped waiting for it.
     */
    boolean stop(Runnable nativeStop) {
        if (!stopping.compareAndSet(false, true)) return true;
        Thread worker = new Thread(() -> {
            lock.lock();
            try {
                nativeStop.run();
            } finally {
                lock.unlock();
            }
        }, "Vulkan stop");
        worker.start();
        long deadlineNs = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(STOP_WAIT_MS);
        boolean interrupted = false;
        for (long leftMs = STOP_WAIT_MS; leftMs > 0 && worker.isAlive();
             leftMs = TimeUnit.NANOSECONDS.toMillis(deadlineNs - System.nanoTime())) {
            try {
                worker.join(leftMs);
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
        return !worker.isAlive();
    }

    /** Runs nativeFree under the lock, after any stop, however long it takes; for the shutdown worker. */
    void free(Runnable nativeFree) {
        stopping.set(true);
        lock.lock();
        try {
            nativeFree.run();
        } finally {
            lock.unlock();
        }
    }
}
