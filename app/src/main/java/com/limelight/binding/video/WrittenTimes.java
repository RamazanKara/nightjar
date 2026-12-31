package com.limelight.binding.video;

import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.Surface;
import android.view.SurfaceControl;
import android.view.SurfaceView;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;

import java.util.Arrays;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * When the pictures a decoder gives out are really written. A Snapdragon decoder asked for its output fence
 * ({@link VendorLowLatencyKeys}) gives a picture out while the hardware still writes it, and the picture carries a
 * fence that opens when it is done. Whoever takes the time it came out for the time it is ready is early, by 0.8 ms
 * at 1080p on a Snapdragon 8 Gen 2.
 *
 * <p>From Android 14 on this asks the system about a few pictures of the running stream: an empty transaction goes
 * along with the next one ({@link SurfaceView#applyTransactionToFrame}) and is told when that picture's fence opened
 * and when the system took it (jni/window-dataspace/written_time.h). Elsewhere {@link DecoderBenchmark}'s figure for
 * this decoder stands. Only pictures that go straight from the decoder to a SurfaceView count: the renderers of our own
 * wait for the fence themselves.
 *
 * <p>The overlay's and the CSV's own times stay the decoder's; this one has a line of its own in Debug and in the log.
 * Only a decode time that says nothing without it takes it in ({@link MediaCodecTelemetry#realDecodeMs}).
 */
class WrittenTimes {
    /** {@code setprop debug.nightjar.written_times 0} leaves all of it out for a comparison. */
    static final String SWITCH = "written_times";
    /** Below this it is only the way of the measuring itself, and every hand-over margin covers it. */
    static final long LEAST_LAG_NS = 700_000;
    /**
     * How long before its refresh an open picture has to be written where the system takes those: the screen's own
     * commit, and the GPU's work when something is drawn over the picture.
     */
    static final long COMMIT_NS = 3_000_000;
    /** Answers before the stream's own figure replaces the benchmark's. */
    static final int ENOUGH = 5;
    static final int KEPT = 15;
    private static final int QUICK_ANSWERS = 30;
    static final long QUICK_NS = 100_000_000, SLOW_NS = 1_000_000_000, FORGET_NS = 2_000_000_000;
    /** A picture handed over this shortly before the question may still take it along. */
    private static final long UNSURE_NS = 1_000_000;
    private static final long IMPOSSIBLE_NS = 100_000_000;
    private static final int INDEXES = 64;

    /** Asks the system about one picture. */
    interface Probe {
        /** Null for probes that can be asked directly on the latency thread. */
        default Handler askHandler() { return null; }
        /** Sends the question along with the next picture; false when this screen can't be asked now. */
        boolean ask(int id);
        /** One answer into out: the id, when the picture was written (0 unknown, -1 before it came out), when it was taken. */
        boolean poll(long[] out);
    }

    /** The screen's refresh and how long before one the system takes its picture. */
    interface Screen {
        long intervalNs();
        long deadlineNs();
        default boolean usesWriteLead() { return true; }
    }

    // Counted over all streams: an answer that comes after its stream's end belongs to nobody.
    private static final AtomicInteger ids = new AtomicInteger();

    /** Where a question is: on its way, waiting for the next picture, with one, or with one of two. */
    private enum Asked { NOTHING, ASKING, WAITS, WITH_PICTURE, UNSURE }

    private final Object lock = new Object();
    // Under the lock.
    private final long[] outputByIndex = new long[INDEXES];
    private Asked asked = Asked.NOTHING;
    private volatile int generation;
    private long nextAskNs, lastReleaseNs, outputNs, releaseNs, displayNs;
    // Written by start and stop, read by the threads that release pictures.
    private volatile Probe probe;
    private volatile SurfaceView view;
    private volatile long lagNs;
    // Unique across streams. Stop and restart invalidate both halves of a queued registration.
    private volatile int registeringId;
    // Latency thread.
    private final long[] lags = new long[KEPT];
    private final long[] answer = new long[3];
    private int askedId, answers;
    private long askedNs;
    private Screen screen;
    private volatile int takenOpen, cameLater, answered;
    private boolean logged;
    private boolean forceProbe;

    /** The view the pictures go to; null when there is none to ask (TextureView). */
    void setView(SurfaceView view) {
        this.view = view;
    }

    /** A stream starts. {@code benchmarkLagNs}: what the decoder test found for this decoder, 0 for nothing. */
    void start(long benchmarkLagNs, Screen screen, boolean eligible) {
        SurfaceView target = view;
        String setting = MediaCodecHelper.debugProperty(SWITCH);
        forceProbe = "1".equals(setting);
        boolean on = target != null && (forceProbe || (eligible && !"0".equals(setting)));
        start(on ? benchmarkLagNs : 0, on && Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE &&
                WindowDataspace.load() ? new SurfaceProbe(target) : null, screen);
    }

    void start(long benchmarkLagNs, Probe probe, Screen screen) {
        synchronized (lock) {
            generation++;
            registeringId = 0;
            this.screen = screen;
            asked = Asked.NOTHING;
            nextAskNs = lastReleaseNs = 0;
            Arrays.fill(outputByIndex, 0);
            answers = answered = takenOpen = cameLater = askedId = 0;
            logged = false;
            lagNs = benchmarkLagNs;
            this.probe = probe;
        }
        if (benchmarkLagNs >= LEAST_LAG_NS) LimeLog.info(describe());
    }

    /** The stream ended. Latency thread. */
    void stop() {
        synchronized (lock) {
            generation++;
            registeringId = 0;
            probe = null;
            view = null;
        }
        if (answered >= ENOUGH) LimeLog.info(describe());
    }

    /** The decoder gave out a picture. */
    void gaveOut(int index, long nowNs) {
        if (probe == null || index < 0 || index >= INDEXES) return;
        synchronized (lock) {
            outputByIndex[index] = nowNs;
        }
    }

    /**
     * That picture goes to the screen now, due at displayAtNs (0: at once). Every now and then a question about the one
     * after it follows, off this thread and a little later, so that it can't go along with this one.
     */
    void handedOver(int index, long nowNs, long displayAtNs, Handler handler) {
        if (probe == null || index < 0 || index >= INDEXES) return;
        int stream;
        synchronized (lock) {
            stream = generation;
            lastReleaseNs = nowNs;
            if (asked == Asked.ASKING) {
                asked = Asked.UNSURE;
            } else if (asked == Asked.WAITS) {
                asked = Asked.WITH_PICTURE;
                outputNs = outputByIndex[index] != 0 ? outputByIndex[index] : nowNs;
                releaseNs = nowNs;
                displayNs = displayAtNs;
            }
            if (nowNs < nextAskNs || handler == null) return;
            nextAskNs = nowNs + (answered < QUICK_ANSWERS ? QUICK_NS : SLOW_NS);
        }
        handler.postDelayed(() -> tick(nowNs(), handler, stream), 2);
    }

    /** The clock of the times this class is given; a test has its own. */
    long nowNs() {
        return System.nanoTime();
    }

    /** Takes the last question's answer and asks the next one. Latency thread. */
    void tick(long nowNs) {
        tick(nowNs, new Handler(Looper.myLooper()), generation);
    }

    private void tick(long nowNs, Handler latency, int stream) {
        Probe current = probe;
        if (current == null || registeringId != 0 || stream != generation) return;
        while (current.poll(answer)) {
            if (askedId != 0 && answer[0] == askedId) {
                askedId = 0;
                take(answer[1], answer[2]);
            }
        }
        // Display timing arrives after start and can change during playback.
        if (!forceProbe && !screen.usesWriteLead()) return;
        if (askedId != 0 && nowNs - askedNs < FORGET_NS) return;
        askedId = 0;
        int id;
        synchronized (lock) {
            if (stream != generation || nowNs - lastReleaseNs < UNSURE_NS) return;
            asked = Asked.ASKING;
            registeringId = id = ids.incrementAndGet() & Integer.MAX_VALUE;
        }
        Handler ui = current.askHandler();
        if (ui == null) {
            registered(id, nowNs, current.ask(id));
        } else if (!ui.post(() -> {
            // SurfaceView replaces its BLAST queue on the UI thread. Never hold the handoff lock here.
            if (registeringId != id) return;
            boolean sent = current.ask(id);
            latency.post(() -> registered(id, nowNs, sent));
        })) {
            registered(id, nowNs, false);
        }
    }

    private void registered(int id, long nowNs, boolean sent) {
        synchronized (lock) {
            if (registeringId != id) return;
            registeringId = 0;
            if (!sent) {
                asked = Asked.NOTHING;
                return;
            }
            if (asked == Asked.ASKING) asked = Asked.WAITS;
            askedId = id;
            askedNs = nowNs;
        }
    }

    private void take(long writtenNs, long takenNs) {
        long out, released, due;
        synchronized (lock) {
            if (writtenNs == 0 || asked != Asked.WITH_PICTURE) return;
            out = outputNs;
            released = releaseNs;
            due = displayNs;
        }
        long lag = writtenNs < 0 ? 0 : Math.max(0, writtenNs - out);
        // Taken before it was handed over: that was the picture before this one.
        if (lag > IMPOSSIBLE_NS || takenNs > 0 && takenNs < released) return;
        lags[answers++ % KEPT] = lag;
        if (answers >= ENOUGH) {
            long[] sorted = Arrays.copyOf(lags, Math.min(answers, KEPT));
            Arrays.sort(sorted);
            lagNs = sorted[sorted.length / 2];
        }
        if (takenNs > 0 && writtenNs > takenNs) takenOpen++;
        // There and due for the refresh before the one that showed it, but not written by then.
        long intervalNs = screen.intervalNs(), earlierNs = takenNs - intervalNs;
        if (takenNs > 0 && intervalNs > 0 && released + LEAST_LAG_NS < earlierNs && due < earlierNs + screen.deadlineNs() &&
                writtenNs > earlierNs && writtenNs <= takenNs) {
            cameLater++;
        }
        answered = answers;
        if (!logged && answers >= KEPT) {
            logged = true;
            LimeLog.info(describe());
        }
    }

    /** As {@link #lagNs}, from this stream's own pictures only; -1 while too few were asked about. */
    long measuredLagNs() {
        return answered >= ENOUGH ? lagNs() : -1;
    }

    /** How long after the decoder gave a picture out it is written; 0 for at once or not known. */
    long lagNs() {
        return lagNs >= LEAST_LAG_NS ? lagNs : 0;
    }

    /**
     * How much earlier than a written picture one has to be handed over that the decoder gave out heldNs ago, to be
     * taken for the same refresh. Up to Android 12 the system leaves an open picture for the next refresh. From Android
     * 13 on it takes one if nothing else changes with it (SurfaceFlinger's auto-single-layer rule), so the picture only
     * has to be written by the refresh itself, and there is the whole of deadlineNs until then.
     */
    long leadNs(long heldNs, long deadlineNs) {
        long lead = lagNs() - Math.max(0, heldNs);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (deadlineNs <= 0) return 0;
            lead -= Math.max(0, deadlineNs - COMMIT_NS);
        }
        return Math.max(0, lead);
    }

    /** Debug's and the log's line; null while nothing is known. */
    String describe() {
        long lag = lagNs;
        int count = answered;
        if (lag <= 0 && count < ENOUGH) return null;
        String text = String.format(Locale.US, "Picture written: %.1f ms after the decoder gave it out", lag / 1e6);
        long lead = leadNs(0, screen.deadlineNs());
        if (lead > 0) text += String.format(Locale.US, ", asked for %.1f ms earlier", lead / 1e6);
        if (count < ENOUGH) return text + " (decoder test)";
        return text + " (this stream, " + count + " pictures; " + takenOpen + " taken by the system before that, " +
                cameLater + " a refresh later for it)";
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    static class SurfaceProbe implements Probe {
        private final Handler ui = new Handler(Looper.getMainLooper());
        private final SurfaceView view;

        SurfaceProbe(SurfaceView view) {
            this.view = view;
        }

        @Override public Handler askHandler() { return ui; }

        boolean register(SurfaceControl.Transaction transaction, int id) {
            return nativeAsk(transaction, id);
        }

        @Override public boolean ask(int id) {
            if (!view.isAttachedToWindow() || !view.isShown()) return false;
            Surface surface = view.getHolder().getSurface();
            if (surface == null || !surface.isValid()) return false;
            return submit(new SurfaceControl.Transaction(), id);
        }

        boolean submit(SurfaceControl.Transaction transaction, int id) {
            boolean transferred = false;
            try {
                if (!register(transaction, id)) return false;
                view.applyTransactionToFrame(transaction);
                transferred = true;
                return true;
            } catch (RuntimeException e) {
                // The surface may have gone away before submission.
                return false;
            } finally {
                if (!transferred) transaction.close();
            }
        }

        @Override public boolean poll(long[] out) {
            return nativePoll(out);
        }
    }

    private static native boolean nativeAsk(SurfaceControl.Transaction transaction, int id);

    private static native boolean nativePoll(long[] out);
}
