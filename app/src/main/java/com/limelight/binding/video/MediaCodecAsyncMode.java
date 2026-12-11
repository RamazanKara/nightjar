package com.limelight.binding.video;

import java.util.ArrayDeque;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaCodec.CodecException;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Debug;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * Event-driven asynchronous {@link MediaCodec.Callback} pipeline for API 30+,
 * inspired by Moonlight V+ and Punktfunk: eliminates synchronous
 * {@code dequeueInputBuffer}/{@code dequeueOutputBuffer} polling, removes
 * receive-thread input-wait stalls, avoids 50 ms shutdown/recovery waits, and
 * decouples {@link MediaCodec.Callback} dispatch ({@code Video - CodecAsync})
 * from output release, pacing, phase-lock JNI, and ADPF work
 * ({@code Video - CodecAsyncDrain}) while preserving every Nightjar pacing,
 * upscaling, HDR, and recovery invariant.
 */
final class MediaCodecAsyncMode {
    static final String ASYNC_SWITCH = "async_codec";
    static final int INPUT_QUEUE_CAPACITY = 32;
    private static final int WAKE_SENTINEL = -1;
    private static final long STOP_JOIN_TIMEOUT_MS = 3_000L;

    private static final class PendingOutput {
        int index;
        long ptsUs;
        long outputNs;
        MediaFormat format;
    }

    private final MediaCodecDecoderRenderer r;
    private final Object lifecycleLock = new Object();
    // Serializes callback active/flush/generation checks + queue insertion with flushAndStart(),
    // registerCallback(), clearBuffersForRecovery(), and stopAndJoin() so a pre-flush callback
    // already inside onInputBufferAvailable/onOutputBufferAvailable cannot enqueue a stale buffer
    // index after clear() + MediaCodec.flush(). Lock order: lifecycleLock -> callbackFenceLock -> pendingOutputs.
    private final Object callbackFenceLock = new Object();

    private volatile boolean active;
    private volatile boolean modeCommitted;
    private volatile HandlerThread callbackThread;
    private volatile Handler callbackHandler;
    private volatile Thread drainThread;
    // Ended-ness of the last stopAndJoin() that had threads to join. stopAndJoin() nulls the
    // thread fields, so a second call (cleanup after stop) must report this, not a fresh true.
    private volatile boolean lastStopEnded = true;
    private volatile ArrayBlockingQueue<Integer> availableInputBuffers;
    private final AtomicInteger codecGeneration = new AtomicInteger();
    // Counts in-flight flush barriers posted to callbackHandler: any callback executing while > 0
    // was enqueued before MediaCodec.flush() and carries invalidated buffer indices.
    private final AtomicInteger pendingFlushCount = new AtomicInteger();

    // Pending outputs shared between callbackThread (enqueue) and drainThread (drain/poll).
    // Guarded by synchronized (pendingOutputs).
    private final ArrayDeque<PendingOutput> pendingOutputs = new ArrayDeque<>(16);
    private final ArrayDeque<PendingOutput> outputPool = new ArrayDeque<>(16);
    private boolean drainWaiting;
    private boolean quiesceRequested;
    private boolean startHintsRequested;

    // Accessed only on drainThread.
    private final BufferInfo drainInfo = new BufferInfo();

    MediaCodecAsyncMode(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    static boolean shouldUseAsync(int videoFormat) {
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return false;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return false;
        }
        // Real Android API 30+ defaults to async mode (override via debug.nightjar.async_codec).
        // Robolectric defaults to sync so existing sync-shadow tests continue exercising sync paths
        // unless they explicitly enable debug.nightjar.async_codec=1.
        boolean defaultOn = !"robolectric".equals(Build.FINGERPRINT);
        return MediaCodecHelper.debugSwitch(ASYNC_SWITCH, defaultOn);
    }

    boolean isActive() {
        return active;
    }

    void commitMode() {
        synchronized (lifecycleLock) {
            if (active) {
                modeCommitted = true;
            }
        }
    }

    void prepareForSetup(int videoFormat) {
        if (r.stopping || !shouldUseAsync(videoFormat)) {
            disableAndReset();
            return;
        }
        synchronized (lifecycleLock) {
            if (r.stopping) {
                return;
            }
            modeCommitted = false;
            lastStopEnded = true;
            synchronized (pendingOutputs) {
                quiesceRequested = false;
                startHintsRequested = false;
                while (!pendingOutputs.isEmpty()) {
                    recycleOutputLocked(pendingOutputs.pollFirst());
                }
            }
            if (callbackThread == null || !callbackThread.isAlive()) {
                HandlerThread thread = new HandlerThread("Video - CodecAsync", Process.THREAD_PRIORITY_URGENT_DISPLAY);
                thread.start();
                callbackThread = thread;
                callbackHandler = new Handler(thread.getLooper());
            }
            if (availableInputBuffers == null) {
                availableInputBuffers = new ArrayBlockingQueue<>(INPUT_QUEUE_CAPACITY);
            } else {
                availableInputBuffers.clear();
            }
            active = true;
            if (drainThread == null || !drainThread.isAlive()) {
                Thread thread = new Thread(this::drainLoop, "Video - CodecAsyncDrain");
                drainThread = thread;
                thread.start();
            }
            LimeLog.info("MediaCodec async callback mode enabled");
        }
    }

    /**
     * Registers {@link MediaCodec.Callback} on {@code codec} before {@code configure()} and {@code start()}.
     * Falls back cleanly to synchronous mode during initial setup if the platform refuses async
     * registration; once {@link #commitMode()} has committed to async mode, rethrows so recovery
     * escalates cleanly to reset/rebuild instead of killing the async thread mid-stream.
     */
    void registerCallback(MediaCodec codec) {
        if (codec == null) {
            return;
        }
        final Handler handler;
        final int generation;
        final boolean committed;
        synchronized (lifecycleLock) {
            if (!active || r.stopping) {
                return;
            }
            committed = modeCommitted;
            handler = callbackHandler;
            if (handler == null) {
                if (committed) {
                    throw new IllegalStateException("MediaCodec async callback handler unavailable during recovery");
                }
                active = false;
                return;
            }
            synchronized (callbackFenceLock) {
                generation = codecGeneration.incrementAndGet();
                pendingFlushCount.set(0);
                ArrayBlockingQueue<Integer> inputQueue = availableInputBuffers;
                if (inputQueue != null) {
                    inputQueue.clear();
                }
                clearPendingOutputsLocked();
            }
        }
        try {
            codec.setCallback(new MediaCodec.Callback() {
                @Override
                public void onInputBufferAvailable(MediaCodec mc, int index) {
                    boolean overflow = false;
                    synchronized (callbackFenceLock) {
                        if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                                generation != codecGeneration.get() || mc != r.videoDecoder) {
                            return;
                        }
                        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
                        if (queue != null && !queue.offer(index)) {
                            overflow = true;
                        }
                    }
                    if (overflow) {
                        LimeLog.warning("Async input buffer queue overflow; flushing decoder");
                        if (r.codecRecoveryType.compareAndSet(
                                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH)) {
                            requestQuiesce();
                            wakeInputWaiters();
                        }
                    }
                }

                @Override
                public void onOutputBufferAvailable(MediaCodec mc, int index, BufferInfo info) {
                    // Stamp availability at callback entry (like Punktfunk) before handing to drainThread.
                    long outputNs = r.nowNs();
                    synchronized (callbackFenceLock) {
                        if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                                generation != codecGeneration.get() || mc != r.videoDecoder) {
                            return;
                        }
                        enqueuePendingOutput(index, info.presentationTimeUs, outputNs, null);
                    }
                }

                @Override
                public void onError(MediaCodec mc, CodecException e) {
                    synchronized (callbackFenceLock) {
                        if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                                generation != codecGeneration.get() || mc != r.videoDecoder) {
                            return;
                        }
                    }
                    r.recovery.handleDecoderException(e);
                }

                @Override
                public void onOutputFormatChanged(MediaCodec mc, MediaFormat format) {
                    synchronized (callbackFenceLock) {
                        if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                                generation != codecGeneration.get() || mc != r.videoDecoder) {
                            return;
                        }
                        enqueuePendingOutput(-1, 0L, 0L, format);
                    }
                }
            }, handler);
        } catch (RuntimeException e) {
            if (committed) {
                LimeLog.warning("MediaCodec.setCallback failed during recovery (" + e + "); escalating");
                if (e instanceof IllegalStateException) {
                    throw e;
                }
                throw new IllegalStateException("MediaCodec.setCallback failed during recovery", e);
            }
            LimeLog.warning("MediaCodec.setCallback failed (" + e + "); falling back to sync mode");
            disableAndReset();
        }
    }

    private void enqueuePendingOutput(int index, long ptsUs, long outputNs, MediaFormat format) {
        synchronized (pendingOutputs) {
            if (!active) {
                return;
            }
            PendingOutput item = outputPool.pollFirst();
            if (item == null) {
                item = new PendingOutput();
            }
            item.index = index;
            item.ptsUs = ptsUs;
            item.outputNs = outputNs;
            item.format = format;
            pendingOutputs.addLast(item);
            if (drainWaiting) {
                pendingOutputs.notifyAll();
            }
        }
    }

    /** Starts ADPF performance hints on the dedicated output drain thread when the stream begins. */
    void startPerformanceHints() {
        if (!active) {
            return;
        }
        synchronized (pendingOutputs) {
            startHintsRequested = true;
            if (drainWaiting) {
                pendingOutputs.notifyAll();
            }
        }
    }

    /** Non-blocking poll for an already-available input buffer index; -1 if none ready. */
    int pollInputIndexImmediate() {
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (!active || queue == null) return -1;
        while (active && !r.stopping &&
                r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            Integer idx = queue.poll();
            if (idx == null) {
                return -1;
            }
            if (idx >= 0) {
                return idx;
            }
            // Skip stale WAKE_SENTINEL (-1) and keep draining any valid indices behind it.
        }
        return -1;
    }

    /** Waits up to {@code timeoutUs} for an available input buffer index; -1 if timed out or woken for stop. */
    int pollInputIndex(long timeoutUs) {
        if (timeoutUs <= 0) {
            return pollInputIndexImmediate();
        }
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (!active || queue == null) return -1;
        long deadlineNs = System.nanoTime() + TimeUnit.MICROSECONDS.toNanos(timeoutUs);
        try {
            while (active && !r.stopping &&
                    r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
                long remainingNs = deadlineNs - System.nanoTime();
                Integer idx = remainingNs > 0
                        ? queue.poll(remainingNs, TimeUnit.NANOSECONDS)
                        : queue.poll();
                if (idx == null) {
                    return -1;
                }
                if (idx >= 0) {
                    return idx;
                }
                // WAKE_SENTINEL (-1): exits immediately if stopping/recovering, else skips stale sentinel.
            }
            return -1;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return -1;
        }
    }

    private int lastPolledOutputIndex = -1;
    private long lastPolledOutputNs;

    /**
     * Polls the next already-decoded output coalesced on {@code drainThread} without invoking
     * synchronous {@code dequeueOutputBuffer}. Called only on {@code drainThread}.
     */
    int pollPendingOutput(BufferInfo outInfo) {
        synchronized (pendingOutputs) {
            PendingOutput next = pendingOutputs.peekFirst();
            if (next == null) {
                return MediaCodec.INFO_TRY_AGAIN_LATER;
            }
            if (next.format != null) {
                return MediaCodec.INFO_OUTPUT_FORMAT_CHANGED;
            }
            pendingOutputs.pollFirst();
            int index = next.index;
            lastPolledOutputIndex = index;
            lastPolledOutputNs = next.outputNs;
            outInfo.set(0, 0, next.ptsUs, 0);
            recycleOutputLocked(next);
            return index;
        }
    }

    /** Returns the callback-arrival timestamp for {@code index} if it was just popped by {@link #pollPendingOutput}. */
    long outputNsForPolled(int index, long fallbackNs) {
        return index >= 0 && index == lastPolledOutputIndex && lastPolledOutputNs != 0
                ? lastPolledOutputNs : fallbackNs;
    }

    /** Clears invalidated async buffers during codec recovery (called with threads quiesced). */
    void clearBuffersForRecovery() {
        if (!active) return;
        synchronized (callbackFenceLock) {
            ArrayBlockingQueue<Integer> queue = availableInputBuffers;
            if (queue != null) {
                queue.clear();
            }
            clearPendingOutputsLocked();
        }
    }

    /**
     * Flushes {@code codec} and resumes async callbacks with a Looper barrier so stale callbacks
     * queued on {@code callbackHandler} prior to {@link MediaCodec#flush()} are discarded before
     * post-start callbacks are delivered.
     */
    void flushAndStart(MediaCodec codec) {
        if (codec == null) return;
        if (!active) {
            codec.flush();
            return;
        }
        Handler handler = callbackHandler;
        boolean fenced = false;
        synchronized (callbackFenceLock) {
            if (handler != null) {
                pendingFlushCount.incrementAndGet();
                fenced = true;
            }
            ArrayBlockingQueue<Integer> queue = availableInputBuffers;
            if (queue != null) {
                queue.clear();
            }
            clearPendingOutputsLocked();
        }
        try {
            codec.flush();
            if (fenced) {
                // Posted after synchronous flush() and before start(): executes after all pre-flush
                // messages already in callbackHandler's queue and before any post-start callbacks.
                if (!handler.post(() -> {
                    synchronized (callbackFenceLock) {
                        pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1));
                    }
                })) {
                    synchronized (callbackFenceLock) {
                        pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1));
                    }
                }
                fenced = false;
            }
            codec.start();
        } finally {
            if (fenced) {
                synchronized (callbackFenceLock) {
                    pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1));
                }
            }
        }
    }

    /**
     * Prompts the output drain thread to enter {@link MediaCodecRecovery#doCodecRecoveryIfRequired}
     * promptly even when no new output frames are arriving from the codec.
     */
    void requestQuiesce() {
        if (!active) return;
        Thread thread = drainThread;
        if (thread == null || Thread.currentThread() == thread) {
            return;
        }
        synchronized (pendingOutputs) {
            quiesceRequested = true;
            if (drainWaiting) {
                pendingOutputs.notifyAll();
            }
        }
    }

    /**
     * Wakes any thread blocked in {@link #pollInputIndex} during shutdown or recovery.
     * Never clears the queue here: callers invoke this outside {@code codecRecoveryMonitor}, so
     * clearing could race with a freshly restarted codec and permanently discard live input buffer
     * indices. {@link #clearBuffersForRecovery()} clears under the recovery monitor once quiesced.
     */
    void wakeInputWaiters() {
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (queue != null) {
            queue.offer(WAKE_SENTINEL);
        }
    }

    void prepareForStop() {
        if (!active) return;
        wakeInputWaiters();
        requestQuiesce();
    }

    /** @return whether the drain and callback threads have ended (recorded when a re-join has none left). */
    boolean stopAndJoin() {
        HandlerThread cbThread;
        Handler cbHandler;
        Thread dThread;
        synchronized (lifecycleLock) {
            cbThread = callbackThread;
            cbHandler = callbackHandler;
            dThread = drainThread;
            synchronized (callbackFenceLock) {
                active = false;
                modeCommitted = false;
                codecGeneration.incrementAndGet();
                pendingFlushCount.set(0);
                wakeInputWaiters();
                availableInputBuffers = null;
            }
            callbackHandler = null;
            callbackThread = null;
            drainThread = null;
        }
        synchronized (pendingOutputs) {
            quiesceRequested = false;
            startHintsRequested = false;
            while (!pendingOutputs.isEmpty()) {
                recycleOutputLocked(pendingOutputs.pollFirst());
            }
            pendingOutputs.notifyAll();
        }
        if (cbHandler != null && cbThread != null) {
            if (!cbHandler.post(cbThread::quit)) {
                cbThread.quit();
            }
        } else if (cbThread != null) {
            cbThread.quit();
        }
        long deadlineMs = android.os.SystemClock.uptimeMillis() + STOP_JOIN_TIMEOUT_MS;
        boolean interrupted = joinBounded(dThread, deadlineMs, "async MediaCodec drain thread");
        if (joinBounded(cbThread, deadlineMs, "async MediaCodec callback thread")) {
            interrupted = true;
        }
        if (interrupted) {
            Thread.currentThread().interrupt();
        }
        boolean ended = (dThread == null || !dThread.isAlive())
                && (cbThread == null || !cbThread.isAlive());
        if (dThread != null || cbThread != null) {
            lastStopEnded = ended;
        } else {
            ended = lastStopEnded;
        }
        return ended;
    }

    private static boolean joinBounded(Thread thread, long deadlineMs, String label) {
        if (thread == null || Thread.currentThread() == thread) {
            return false;
        }
        boolean interrupted = false;
        while (thread.isAlive()) {
            long remainingMs = deadlineMs - android.os.SystemClock.uptimeMillis();
            if (remainingMs <= 0L) {
                LimeLog.warning("Timed out waiting for " + label + " to stop");
                if (thread instanceof HandlerThread) {
                    ((HandlerThread) thread).quit();
                } else {
                    thread.interrupt();
                }
                break;
            }
            try {
                thread.join(remainingMs);
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        return interrupted;
    }

    private void disableAndReset() {
        stopAndJoin();
    }

    private void clearPendingOutputsLocked() {
        synchronized (pendingOutputs) {
            while (!pendingOutputs.isEmpty()) {
                recycleOutputLocked(pendingOutputs.pollFirst());
            }
        }
    }

    private void recycleOutputLocked(PendingOutput item) {
        item.format = null;
        if (outputPool.size() < 32) {
            outputPool.addLast(item);
        }
    }

    private void drainLoop() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
        DecoderPerformanceHints performanceHints = null;
        boolean hintsActive = false;
        boolean cpuTime = false;
        try {
            while (active && !r.stopping) {
                boolean initHints = false;
                boolean doRecovery = false;
                int outIndex = -1;
                long workStartNs = 0;
                long ptsUs = 0;
                MediaFormat formatChange = null;
                boolean haveItem = false;
                synchronized (pendingOutputs) {
                    while (active && !r.stopping &&
                            r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE &&
                            !quiesceRequested &&
                            !startHintsRequested &&
                            pendingOutputs.isEmpty()) {
                        drainWaiting = true;
                        try {
                            pendingOutputs.wait();
                        } catch (InterruptedException e) {
                            if (!active || r.stopping) {
                                Thread.currentThread().interrupt();
                                break;
                            }
                        } finally {
                            drainWaiting = false;
                        }
                    }
                    if (!active || r.stopping) {
                        break;
                    }
                    if (startHintsRequested) {
                        startHintsRequested = false;
                        initHints = true;
                    }
                    if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE || quiesceRequested) {
                        quiesceRequested = false;
                        if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
                            doRecovery = true;
                        }
                    } else if (!initHints) {
                        PendingOutput item = pendingOutputs.pollFirst();
                        if (item != null) {
                            outIndex = item.index;
                            workStartNs = item.outputNs;
                            ptsUs = item.ptsUs;
                            formatChange = item.format;
                            recycleOutputLocked(item);
                            haveItem = true;
                        }
                    }
                }

                if (initHints) {
                    if (performanceHints != null) {
                        performanceHints.close();
                    }
                    performanceHints = new DecoderPerformanceHints(r.context, r.prefs.phonePerformanceHints, r.refreshRate);
                    hintsActive = performanceHints.isActive();
                    cpuTime = hintsActive && r.prefs.phonePerformanceHints &&
                            MediaCodecHelper.debugSwitch(DecoderPerformanceHints.CPU_TIME_SWITCH, true);
                }

                if (doRecovery) {
                    r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                    continue;
                }

                if (!haveItem) {
                    continue;
                }

                long workCpuStartNs = 0;
                try {
                    if (formatChange != null) {
                        r.framePresenter.onOutputFormatChanged(formatChange);
                    } else {
                        drainInfo.set(0, 0, ptsUs, 0);
                        if (cpuTime) workCpuStartNs = Debug.threadCpuTimeNanos();
                        long outputDrainStartNs = r.elapsedNs();
                        r.framePresenter.handleDecodedOutput(outIndex, workStartNs, drainInfo, outputDrainStartNs);
                    }
                } catch (IllegalStateException e) {
                    r.recovery.handleDecoderException(e);
                } finally {
                    if (formatChange == null && workStartNs != 0 && hintsActive && performanceHints != null) {
                        long workNs = cpuTime ? Debug.threadCpuTimeNanos() - workCpuStartNs :
                                System.nanoTime() - workStartNs;
                        if (r.submitHints) {
                            HandlerThread cbThread = callbackThread;
                            int cbTid = cbThread != null ? cbThread.getThreadId() : 0;
                            performanceHints.setSubmitThreads(r.submitWork.threadId(), r.submitWork.secondThreadId(), cbTid);
                            workNs += r.submitWork.take();
                        }
                        performanceHints.reportWorkDuration(workNs, r.refreshRate);
                    }
                    r.vulkanHelper.checkUpscaling();
                    r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                }
            }
        } finally {
            if (performanceHints != null) {
                performanceHints.close();
            }
        }
    }
}
