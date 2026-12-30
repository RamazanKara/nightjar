package com.limelight.computers;

import android.content.Context;

import androidx.annotation.VisibleForTesting;

import com.limelight.nvstream.jni.NightjarHostsJni;
import com.limelight.preferences.StreamNetwork;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * What "Sound buffer: Automatic" settled on in one PC's earlier streams, per output and network, for
 * one stream. The rules are Rust's ({@code nightjar_policy::audio_memory}, shared with the desktop
 * and Apple apps); the levels stay in {@code host_meta.json}. The audio thread asks and tells, and
 * never waits for a file once its output is open.
 */
public final class HostSoundMemory {
    // sound_memory.rs, soundMemoryOpen.
    static final int NETWORK_CABLE = 0, NETWORK_WIFI = 1, NETWORK_MOBILE = 2;

    /** Writes and closes in order, on a thread that goes when there is nothing to do. */
    private static final ExecutorService FILES = new ThreadPoolExecutor(0, 1, 5, TimeUnit.SECONDS,
            new LinkedBlockingQueue<>(), task -> new Thread(task, "Sound memory"));

    private final Context context;
    private final String hostUuid;
    private final int usualMs;
    // Opened with the first output, which is not on the main thread; -1 before.
    private long handle = -1;

    /** @param usualMs the most the reserve holds without repeated long pauses */
    public HostSoundMemory(Context context, String hostUuid, int usualMs) {
        this.context = context.getApplicationContext();
        this.hostUuid = hostUuid;
        this.usualMs = usualMs;
    }

    /** The sound comes out of {@code output} now: the level to start at there in ms, 0 for none. */
    public synchronized int levelMs(String output) {
        if (handle < 0) {
            handle = hostUuid == null ? 0 : NightjarHostsJni.soundMemoryOpen(
                    HostMetaStores.open(context), hostUuid, network(), usualMs);
        }
        return NightjarHostsJni.soundMemoryLevelMs(handle, output, nowSeconds());
    }

    /**
     * A second of the stream ended.
     *
     * @param levelMs what the network needed lately, whatever the stream started with
     * @param longPause a pause above the usual limit came in it
     */
    public synchronized void second(int levelMs, boolean longPause) {
        if (handle <= 0 || !NightjarHostsJni.soundMemorySecond(handle, levelMs, longPause, nowSeconds())) return;
        long stream = handle;
        FILES.execute(() -> NightjarHostsJni.soundMemorySave(stream));
    }

    /** The stream ended. What it settled on is written first. */
    public synchronized void close() {
        long stream = handle;
        handle = 0;
        if (stream > 0) FILES.execute(() -> NightjarHostsJni.soundMemoryClose(stream));
    }

    private int network() {
        StreamNetwork network = StreamNetwork.read(context, false);
        return network.cellular ? NETWORK_MOBILE : network.wifi ? NETWORK_WIFI : NETWORK_CABLE;
    }

    private static long nowSeconds() {
        return System.currentTimeMillis() / 1000;
    }

    /** Waits until everything asked for so far is written. */
    @VisibleForTesting
    public static void awaitWritten() throws Exception {
        FILES.submit(() -> { }).get(10, TimeUnit.SECONDS);
    }
}
