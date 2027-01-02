package com.limelight.binding.audio;

import android.content.Context;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import androidx.annotation.VisibleForTesting;

import com.limelight.LimeLog;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.MoonBridge;

import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.Predicate;

/**
 * Whether this device plays 7.1.4 (12 channels), so the audio setting offers it: Android 12L or
 * later takes the 7.1.4 channel mask, and an output reports 12 or more channels. The stream asks
 * for 7.1 otherwise. The request on the wire is Moonlight V+'s
 * (MoonBridge.AUDIO_CONFIGURATION_714_SURROUND), and only a host that reports 7.1.4 gets it
 * ({@link #forHost}).
 *
 * <p>The sound service answers in a few milliseconds, or hangs for seconds: Google Play reported the app not responding in
 * here. So it is asked on a thread of its own, once and again when the outputs change, and a caller waits only
 * {@link #WAIT_MS} for the first answer.
 */
public final class Surround714 {
    public static final int CHANNELS = 12;

    /** How long a caller waits for the first answer, well under the 5 s after which Android reports an app whose UI waits. */
    @VisibleForTesting
    static final long WAIT_MS = 500;
    private static final ExecutorService PROBES = Executors.newSingleThreadExecutor(work -> {
        Thread thread = new Thread(work, "7.1.4 probe");
        thread.setDaemon(true);
        return thread;
    });
    @VisibleForTesting
    static volatile Predicate<Context> probe = Surround714::probe;
    private static volatile Boolean known;
    private static Future<Boolean> asked;
    private static boolean listening;

    private Surround714() {
    }

    /** Android's 7.1.4 mask (FL FR FC LFE BL BR SL SR TFL TFR TBL TBR), 0 before Android 12L. */
    static int channelMask() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S_V2 ? AudioFormat.CHANNEL_OUT_7POINT1POINT4 : 0;
    }

    /** The last answer; the first one is waited for, at most {@link #WAIT_MS}, and a sound service that hangs counts as no. */
    public static boolean playable(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S_V2) {
            return false;
        }
        Boolean last = known;
        if (last != null) return last;
        try {
            return ask(context).get(WAIT_MS, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (ExecutionException | TimeoutException e) {
            LimeLog.warning("The sound service hasn't said whether 7.1.4 plays: " + e);
        }
        return false;
    }

    private static synchronized Future<Boolean> ask(Context context) {
        if (asked == null || (asked.isDone() && known == null)) askAgain(context);
        return asked;
    }

    private static synchronized void askAgain(Context context) {
        Context app = context.getApplicationContext() == null ? context : context.getApplicationContext();
        asked = PROBES.submit(() -> {
            listen(app);
            boolean plays = probe.test(app);
            known = plays;
            return plays;
        });
    }

    /** An output that comes or goes may change the answer. Android also calls this right away, with the outputs there are. */
    private static synchronized void listen(Context app) {
        AudioManager manager = app.getSystemService(AudioManager.class);
        if (listening || manager == null) return;
        listening = true;
        manager.registerAudioDeviceCallback(new AudioDeviceCallback() {
            @Override
            public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
                askAgain(app);
            }

            @Override
            public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
                askAgain(app);
            }
        }, new Handler(Looper.getMainLooper()));
    }

    @VisibleForTesting
    static synchronized void forgetForTest(Predicate<Context> answers) {
        probe = answers == null ? Surround714::probe : answers;
        known = null;
        asked = null;
    }

    private static boolean probe(Context context) {
        AudioManager manager = context.getSystemService(AudioManager.class);
        if (manager == null) {
            return false;
        }
        boolean trackAccepts;
        try {
            trackAccepts = AudioTrack.getMinBufferSize(48000, channelMask(), AudioFormat.ENCODING_PCM_16BIT) > 0;
        } catch (RuntimeException e) {
            trackAccepts = false;
        }
        AudioDeviceInfo[] outputs = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS);
        int[][] channelCounts = new int[outputs.length][];
        for (int i = 0; i < outputs.length; i++) {
            channelCounts[i] = outputs[i].getChannelCounts();
        }
        return offered(Build.VERSION.SDK_INT, trackAccepts, channelCounts);
    }

    /** The decision {@link #playable} makes from what it read, kept apart so it is testable. */
    static boolean offered(int sdk, boolean trackAccepts, int[][] outputChannelCounts) {
        if (sdk < Build.VERSION_CODES.S_V2 || !trackAccepts) {
            return false;
        }
        for (int[] counts : outputChannelCounts) {
            for (int count : counts) {
                if (count >= CHANNELS) {
                    return true;
                }
            }
        }
        return false;
    }

    /**
     * What the stream asks {@code caps}'s host for: 7.1.4 only from a host that reports it in
     * serverinfo (AudioLayouts, which Rubylight sends while it streams 7.1.4), 7.1 from every
     * other. A host without 7.1.4 may answer a 12-channel request with no sound at all. Foundation
     * Sunshine isn't told apart from stock Sunshine here (Moonlight V+ asks every host), so it gets
     * 7.1 too.
     */
    public static MoonBridge.AudioConfiguration forHost(MoonBridge.AudioConfiguration requested, HostCapabilities caps) {
        if (requested.channelCount < CHANNELS || caps.has(HostCapabilities.Feature.SURROUND_714)) {
            return requested;
        }
        LimeLog.info("The host doesn't report 7.1.4 audio; asking for 7.1");
        return new MoonBridge.AudioConfiguration(8, 0x63F);
    }
}
