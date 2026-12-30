/** Bounded HDMI observations for one playing surround PCM track. */
package com.limelight.binding.audio;

import android.content.Context;
import android.media.AudioDeviceInfo;
import android.media.AudioRouting;
import android.media.AudioTrack;
import android.os.Handler;
import android.os.Looper;

import com.limelight.LimeLog;

import java.util.concurrent.atomic.AtomicBoolean;

final class SurroundRoute implements AudioRouting.OnRoutingChangedListener {
    // At play and after a display switch, allow six seconds for an AVR to wake.
    // Other route notifications arm just three samples, never a polling loop.
    private static final int STARTUP = 7, AFTER_CHANGE = 3;
    private final AndroidAudioRenderer renderer;
    private final Context context;
    private final AudioTrack track;
    private final long started;
    // Each track gets its own flag. Even a queued callback from a released track can only set its old flag.
    private final AtomicBoolean changed = new AtomicBoolean();
    private Runnable stopDevices;
    private int remaining = STARTUP, logsLeft = 12;
    private boolean firstSample = true;
    private AndroidAudioRenderer.VideoMode mode;
    private int lastDevice, lastHdmi, pinned, retried = -1;
    // The HDMI device this track was opened on, or last asked to move to. A display mode switch can
    // drop HDMI for a moment: Android then moves the track to its stereo mixer and, when HDMI is back
    // under a new ID, leaves it there. The route says hdmi again, the receiver gets stereo (#394).
    private int home;
    private int lastProbe = -1;
    // HDMI device with a negative answer in this mode, and the one being checked after a switch.
    private int ineligibleHdmi, checkingHdmi;
    private long directCheckUntil;
    private String request;
    private int candidate;
    private String reason;
    private String settled;
    int listedChannels;

    SurroundRoute(AndroidAudioRenderer renderer, Context context, AudioTrack track,
                  AudioDeviceInfo preferred, boolean accepted) {
        this.renderer = renderer;
        this.context = context;
        this.track = track;
        started = renderer.uptimeMillis();
        mode = renderer.videoMode;
        pinned = preferred != null && accepted ? preferred.getId() : 0;
        if (pinned != 0 && AudioOutputSupport.isHdmi(preferred.getType())) home = pinned;
        request = !accepted ? "refused" : preferred == null ? "default" : "accepted";
        Handler main = new Handler(Looper.getMainLooper());
        try {
            track.addOnRoutingChangedListener(this, main);
        } catch (RuntimeException unavailable) {
            // The startup samples and device notifications still work.
        }
        try {
            // Also covers a removed sink when the playing track keeps reporting its old route.
            stopDevices = SpatialSound.watch(context, main, () -> changed.set(true));
        } catch (RuntimeException unavailable) {
            // Optional on devices without the audio service.
        }
    }

    @Override public void onRoutingChanged(AudioRouting router) {
        if (router == track) changed.set(true);
    }

    void close() {
        try {
            track.removeOnRoutingChangedListener(this);
        } catch (RuntimeException ignored) {}
        try {
            if (stopDevices != null) stopDevices.run();
        } catch (RuntimeException ignored) {}
    }

    boolean starting() {
        return firstSample;
    }

    boolean due() {
        return remaining > 0 || changed.get() || mode != renderer.videoMode;
    }

    private static int listedMaximum(AudioDeviceInfo output) {
        int maximum = 0;
        try {
            // Counts can include Dolby. They do not measure PCM on the wire.
            if (output != null) {
                for (int count : output.getChannelCounts()) maximum = Math.max(maximum, count);
            }
        } catch (RuntimeException unavailable) {}
        return maximum;
    }

    // Resolve again for Automatic's controller exception and ARC priority. Only a different
    // preferred ID can move a track. A previously refused request may be tried once after play.
    // replaced: Android already plays on the new HDMI device, but only the request takes the track
    // off the stereo mixer.
    private boolean requestReplacementOrKeepAuto(String preference, boolean automatic, boolean replaced) {
        AudioDeviceInfo target = renderer.preferredOutputDevice();
        if (target == null && automatic && pinned == 0) return true;
        if (!automatic && (target == null || !AudioOutputSupport.isHdmi(target.getType()))) return false;
        int id = target == null ? 0 : target.getId();
        if ((replaced || id != lastHdmi) && id != pinned && id != retried && renderer.stillUsingOutput(preference)) {
            retried = id;
            boolean accepted = AudioOutputSupport.moveTrack(track, target);
            if (accepted) pinned = home = id;
            request = (replaced ? "follow-" : "retry-") + (accepted ? "accepted" : "refused");
        }
        return false;
    }

    void sample(String preference, AudioDeviceInfo routed, int[][] attached) {
        long now = renderer.uptimeMillis();
        int type = routed == null ? -1 : routed.getType();
        int id = routed == null ? 0 : routed.getId();
        boolean hdmi = AudioOutputSupport.isHdmi(type);
        boolean idChanged = id != 0 && lastDevice != 0 && lastDevice != id;
        // A completed handoff ends both the old device's history and any pending confirmation.
        if (idChanged || (routed != null && !hdmi)) {
            ineligibleHdmi = checkingHdmi = 0;
        }
        AndroidAudioRenderer.VideoMode currentMode = renderer.videoMode;
        boolean modeChanged = mode.id() != 0 && currentMode.id() != 0 && currentMode != mode;
        boolean event = changed.getAndSet(false) || currentMode != mode;
        if (event) {
            remaining = Math.max(remaining, modeChanged ? STARTUP : AFTER_CHANGE);
            candidate = 0;
        }
        if (mode != currentMode) {
            // Consume the old mode's answer before probing. An interrupted or unknown probe
            // in the new mode cannot lend its predecessor's answer to another switch.
            boolean singleSwitch = modeChanged && currentMode.generation() == mode.generation() + 1;
            checkingHdmi = singleSwitch ? ineligibleHdmi : 0;
            ineligibleHdmi = 0;
            directCheckUntil = now + STARTUP * 1000L;
            mode = currentMode;
        }
        boolean start = firstSample;
        firstSample = false;
        remaining--;
        boolean automatic = AudioOutputSupport.OUTPUT_AUTO.equals(preference);
        boolean newRoute = id != lastDevice;
        if (id != 0) lastDevice = id;
        if (hdmi) lastHdmi = id;
        else if (routed != null && lastHdmi != 0 &&
                !(automatic && AudioOutputSupport.routedToController(context, routed))) lastHdmi = 0;

        int replacement = 0, hdmiCount = 0;
        boolean present = false;
        for (int[] output : attached) {
            if (!AudioOutputSupport.isHdmi(output[1])) continue;
            hdmiCount++;
            if (output[0] == lastHdmi) present = true;
            else replacement = output[0];
        }
        // #394: the first route can still be unknown when playback starts. Remember
        // a single attached HDMI sink before the mode switch, without pinning Automatic
        // or guessing between several outputs. A speaker route alone proves nothing.
        if (start && automatic && routed == null && home == 0 && hdmiCount == 1) {
            home = replacement;
        }
        if (hdmi && home == 0) home = id;
        boolean replaced = hdmi && present && id != home;
        int maximum = listedMaximum(routed);
        int direct = hdmi || (routed == null && replacement != 0) ? renderer.directEligibility(track) : -1;
        if (!renderer.stillUsingOutput(preference) || mode != renderer.videoMode) return;
        boolean defaultHdmi = automatic && pinned == 0 && hdmi && present && id != 0;
        if (defaultHdmi && direct >= 0) ineligibleHdmi = direct == 0 ? id : 0;

        // An AVR can still be waking up. Delay the explicit request, but
        // never let a negative direct-PCM probe cancel the player's choice.
        boolean ask = direct != 0 || (remaining == 0 && AudioOutputSupport.OUTPUT_HDMI.equals(preference));
        int next = 0;
        String why = null;
        if (!start && now - started >= 1000 && !present && replacement != 0 && (automatic || ask) &&
                (automatic ? lastHdmi != 0 : AudioOutputSupport.OUTPUT_HDMI.equals(preference))) {
            if (requestReplacementOrKeepAuto(preference, automatic, false) && (hdmi || routed == null)) {
                // Asking again for Android's default cannot invalidate an already unpinned track.
                next = replacement;
                why = "stale-hdmi";
            }
        } else if (replaced && !defaultHdmi) {
            if (ask) requestReplacementOrKeepAuto(preference, automatic, true);
        } else if (replaced && direct == 1) {
            // Android's own choice has no request to renew, so the track opens again.
            next = id;
            why = "hdmi-replaced";
        } else if (defaultHdmi && id == checkingHdmi && direct == 1 && now <= directCheckUntil) {
            // The exact PCM format became eligible on Android's default route after a mode switch.
            // Neither a mode change nor an advertised channel count alone justifies interrupting audio.
            next = id;
            why = "direct-available";
        }
        settled = next != 0 && next == candidate && why.equals(reason) ? why : null;
        candidate = next;
        reason = why;
        if (logsLeft > 0 && (event || newRoute || maximum != listedChannels || direct != lastProbe ||
                request != null || remaining == 0 || remaining == STARTUP - 2 || settled != null)) {
            logsLeft--;
            logSample(now, preference, type, idChanged, replaced, maximum, direct, modeChanged);
        }
        request = null;
        listedChannels = maximum;
        lastProbe = direct;
    }

    private void logSample(long now, String preference, int type, boolean idChanged,
                           boolean replaced, int maximum, int direct, boolean modeChanged) {
        long head = -1;
        try {
            head = Integer.toUnsignedLong(track.getPlaybackHeadPosition());
        } catch (RuntimeException unavailable) {}
        String route = type < 0 ? "unknown" : AudioDiagnostics.typeName(type);
        LimeLog.info("Surround route: ms=" + (now - started) + " channels=" + renderer.channels
                + " preference=" + preference + " route=" + route + " idChanged=" + idChanged
                + " replaced=" + replaced
                + " listedMax=" + maximum + " directEligible=" + direct + " modeChanged=" + modeChanged
                + " head=" + head + " request=" + (request == null ? "none" : request));
    }

    String settledReason() {
        return !changed.get() && mode == renderer.videoMode && renderer.stillUsingOutput(AudioOutputSupport.OUTPUT_AUTO)
                ? settled : null;
    }
}
