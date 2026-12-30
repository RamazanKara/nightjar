/**
 * Thin JNI delegate for {@code nightjar_policy::client_hint::Bitrate}.
 */
package com.limelight.nvstream;

import com.limelight.nvstream.jni.HandleReaper;
import com.limelight.nvstream.jni.NightjarPolicyJni;

public final class ClientHintBitrateController implements AutoCloseable {
    public static final long START_DELAY_MS = 3000;
    /** {@link #sample}: ask the PC what the stream runs at; its answer goes to {@link #hostRunsAt}. */
    public static final int ASK = -1;

    private final long handle;
    private final HandleReaper.Token reaper;

    public ClientHintBitrateController(int initialKbps, int limitKbps, long nowMs) {
        this.handle = NightjarPolicyJni.clientHintCreate(initialKbps, limitKbps, nowMs);
        this.reaper = HandleReaper.register(this, handle, NightjarPolicyJni::clientHintDestroy);
    }

    public static int[] range(int initialKbps) {
        return NightjarPolicyJni.clientHintRange(initialKbps);
    }

    public void resumeFrom(int kbps) { NightjarPolicyJni.clientHintResumeFrom(handle, kbps); }
    public void setThermalLevel(int level) { NightjarPolicyJni.clientHintSetThermalLevel(handle, level); }
    public void syncHostLink(int hostCurrentKbps, int hostCeilingKbps) {
        NightjarPolicyJni.clientHintSyncHostLink(handle, hostCurrentKbps, hostCeilingKbps);
    }

    /** The PC may run the stream below its own bitrate without saying so: ask before the first change. */
    public void askFirst() { NightjarPolicyJni.clientHintAskFirst(handle); }
    /** The change to request from what the PC runs at, or 0 for none; {@code kbps} 0 when it did not say. */
    public int hostRunsAt(int kbps) { return NightjarPolicyJni.clientHintHostRunsAt(handle, kbps); }

    /** The bitrate to request, 0 for none, {@link #ASK} only after {@link #askFirst}. */
    public int sample(long nowMs, boolean recentVideo, float lossPercent, float queueMs) {
        return NightjarPolicyJni.clientHintSample(handle, nowMs, recentVideo, lossPercent, queueMs);
    }

    public void applied(int kbps, long nowMs) { NightjarPolicyJni.clientHintApplied(handle, kbps, nowMs); }
    public void refused() { NightjarPolicyJni.clientHintRefused(handle); }
    public void overridden(int kbps, long nowMs) { NightjarPolicyJni.clientHintOverridden(handle, kbps, nowMs); }

    public int currentKbps() { return NightjarPolicyJni.clientHintState(handle)[0]; }
    /** Called by name from the shared policy traces (PolicyTraceTest). */
    public int minKbps() { return NightjarPolicyJni.clientHintState(handle)[1]; }
    public int maxKbps() { return NightjarPolicyJni.clientHintState(handle)[2]; }
    public boolean pending() { return NightjarPolicyJni.clientHintState(handle)[3] != 0; }
    public boolean stopped() { return NightjarPolicyJni.clientHintState(handle)[4] != 0; }
    public boolean hasRoomBeforeQualityReduction() { return NightjarPolicyJni.clientHintState(handle)[5] != 0; }

    @Override public void close() { reaper.close(); }
    public void destroy() { close(); }
}
