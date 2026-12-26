package com.limelight.binding.input;

import java.util.ArrayList;
import java.util.List;

/**
 * Pure per-slot rumble arbitration ensuring authored host rumble, hardware waveform haptics,
 * and authored waveform-to-rumble fallback strictly take priority over client-side
 * audio-to-haptics synthesis, mirroring {@code nightjar_policy::audio_haptics::RumblePriorityMixer}.
 *
 * <p>Priority order per controller slot:
 * <ol>
 *   <li>Active host standard rumble ({@code handleRumble} non-zero)</li>
 *   <li>Active hardware USB waveform playback (DualSense / Razer Kishi Sensa HD)</li>
 *   <li>Active authored DualSense waveform-to-rumble fallback (expires after {@value #AUTHORED_FALLBACK_EXPIRY_MS} ms)</li>
 *   <li>Cooldown window ({@value #AUTHORED_COOLDOWN_MS} ms) after host rumble stops</li>
 *   <li>Client-side audio-to-haptics synthesis</li>
 * </ol>
 */
public final class RumblePriorityTracker {
    /** Cooldown after host rumble clears before audio-to-haptics may resume on that slot. */
    public static final long AUTHORED_COOLDOWN_MS = 150L;

    /** Maximum lifetime of a waveform-to-rumble fallback sample without a fresh packet. */
    public static final long AUTHORED_FALLBACK_EXPIRY_MS = 60L;

    public enum Source {
        NONE,
        HOST,
        STEAM_HAPTICS,
        HARDWARE_WAVEFORM,
        AUTHORED_FALLBACK,
        COOLDOWN,
        AUDIO_HAPTICS
    }

    public static final class ResolvedRumble {
        public short low;
        public short high;
        public Source source;

        public ResolvedRumble(short low, short high, Source source) {
            this.low = low;
            this.high = high;
            this.source = source;
        }
    }

    private static final int FAST_SLOTS = 16;

    private static final class SlotState {
        final short controllerNumber;
        short hostLow;
        short hostHigh;
        long lastHostActiveMs = Long.MIN_VALUE;

        short steamLow;
        short steamHigh;
        long lastSteamActiveMs = Long.MIN_VALUE;

        short authoredFallbackLow;
        short authoredFallbackHigh;
        long authoredFallbackExpiresMs = Long.MIN_VALUE;

        boolean hardwareWaveformActive;

        SlotState(short controllerNumber) {
            this.controllerNumber = controllerNumber;
        }
    }

    private final SlotState[] fastSlots = new SlotState[FAST_SLOTS];
    private List<SlotState> extraSlots;
    private short audioLow;
    private short audioHigh;
    private boolean deviceHostActive;
    private long lastDeviceHostActiveMs = Long.MIN_VALUE;

    private SlotState findSlot(short controllerNumber) {
        if (controllerNumber >= 0 && controllerNumber < FAST_SLOTS) {
            return fastSlots[controllerNumber];
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                SlotState s = extraSlots.get(i);
                if (s.controllerNumber == controllerNumber) {
                    return s;
                }
            }
        }
        return null;
    }

    private SlotState slot(short controllerNumber) {
        SlotState s = findSlot(controllerNumber);
        if (s != null) {
            return s;
        }
        s = new SlotState(controllerNumber);
        if (controllerNumber >= 0 && controllerNumber < FAST_SLOTS) {
            fastSlots[controllerNumber] = s;
        } else {
            if (extraSlots == null) {
                extraSlots = new ArrayList<>(4);
            }
            extraSlots.add(s);
        }
        return s;
    }

    /** Records an incoming host standard rumble update for a controller slot. */
    public void setHostRumble(short controllerNumber, short low, short high, long nowMs) {
        SlotState s = slot(controllerNumber);
        boolean wasActive = s.hostLow != 0 || s.hostHigh != 0;
        s.hostLow = low;
        s.hostHigh = high;
        if (low != 0 || high != 0 || wasActive) {
            s.lastHostActiveMs = nowMs;
        }
    }

    /** Records synthesized Steam haptic ({@code 0x5504}) motor output for a non-SC26 controller slot. */
    public void setSteamHaptics(short controllerNumber, short low, short high, long nowMs) {
        SlotState s = slot(controllerNumber);
        boolean wasActive = s.steamLow != 0 || s.steamHigh != 0;
        s.steamLow = low;
        s.steamHigh = high;
        if (low != 0 || high != 0 || wasActive) {
            s.lastSteamActiveMs = nowMs;
        }
    }

    /** Clears synthesized Steam haptic state across all slots. */
    public void clearSteamHaptics() {
        for (int i = 0; i < FAST_SLOTS; i++) {
            SlotState s = fastSlots[i];
            if (s != null) {
                s.steamLow = 0;
                s.steamHigh = 0;
                s.lastSteamActiveMs = Long.MIN_VALUE;
            }
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                SlotState s = extraSlots.get(i);
                s.steamLow = 0;
                s.steamHigh = 0;
                s.lastSteamActiveMs = Long.MIN_VALUE;
            }
        }
    }

    /** Records whether the host is actively routing rumble to the Android device vibrator. */
    public void setDeviceHostRumble(boolean active, long nowMs) {
        boolean wasActive = deviceHostActive;
        deviceHostActive = active;
        if (active || wasActive) {
            lastDeviceHostActiveMs = nowMs;
        }
    }

    /** Returns true when real host rumble owns the device vibrator or is within its cooldown window. */
    public boolean isDeviceVibratorBlockedByHost(long nowMs) {
        if (deviceHostActive) {
            return true;
        }
        return lastDeviceHostActiveMs != Long.MIN_VALUE
                && (nowMs - lastDeviceHostActiveMs) >= 0L
                && (nowMs - lastDeviceHostActiveMs) < AUTHORED_COOLDOWN_MS;
    }

    /** Records whether a hardware waveform sink (DualSense / Kishi) is actively playing on a slot. */
    public void setHardwareWaveformActive(short controllerNumber, boolean active) {
        slot(controllerNumber).hardwareWaveformActive = active;
    }

    /** Updates the authored waveform-to-rumble fallback motor targets for a controller slot. */
    public void setAuthoredFallback(short controllerNumber, short low, short high, long nowMs) {
        SlotState s = slot(controllerNumber);
        s.authoredFallbackLow = low;
        s.authoredFallbackHigh = high;
        if (low != 0 || high != 0) {
            s.authoredFallbackExpiresMs = nowMs + AUTHORED_FALLBACK_EXPIRY_MS;
        } else {
            s.authoredFallbackExpiresMs = Long.MIN_VALUE;
        }
    }

    /** Clears authored fallback on any slot whose expiry deadline has elapsed, returning true if changed. */
    public boolean expireAuthoredFallbacks(long nowMs) {
        boolean expiredAny = false;
        for (int i = 0; i < FAST_SLOTS; i++) {
            if (expireSlotFallback(fastSlots[i], nowMs)) {
                expiredAny = true;
            }
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                if (expireSlotFallback(extraSlots.get(i), nowMs)) {
                    expiredAny = true;
                }
            }
        }
        return expiredAny;
    }

    /** When the next slot's authored fallback runs out, {@link Long#MAX_VALUE} with none running. */
    public long nextAuthoredFallbackExpiry() {
        long next = Long.MAX_VALUE;
        for (int i = 0; i < FAST_SLOTS; i++) {
            next = Math.min(next, slotFallbackExpiry(fastSlots[i]));
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                next = Math.min(next, slotFallbackExpiry(extraSlots.get(i)));
            }
        }
        return next;
    }

    private static long slotFallbackExpiry(SlotState s) {
        return s == null || s.authoredFallbackExpiresMs == Long.MIN_VALUE ? Long.MAX_VALUE : s.authoredFallbackExpiresMs;
    }

    private static boolean expireSlotFallback(SlotState s, long nowMs) {
        if (s != null
                && (s.authoredFallbackLow != 0 || s.authoredFallbackHigh != 0)
                && s.authoredFallbackExpiresMs != Long.MIN_VALUE
                && nowMs >= s.authoredFallbackExpiresMs) {
            s.authoredFallbackLow = 0;
            s.authoredFallbackHigh = 0;
            s.authoredFallbackExpiresMs = Long.MIN_VALUE;
            return true;
        }
        return false;
    }

    /** Updates the client-side audio-to-haptics motor request. */
    public void setAudioHaptics(short low, short high) {
        audioLow = low;
        audioHigh = high;
    }

    /** Resolves the effective motor target and winning source for a controller slot at {@code nowMs}. */
    public ResolvedRumble resolve(short controllerNumber, long nowMs) {
        ResolvedRumble out = new ResolvedRumble((short) 0, (short) 0, Source.NONE);
        resolveInto(controllerNumber, nowMs, out);
        return out;
    }

    /** Zero-allocation resolution writing the winning target and source into {@code out}. */
    public void resolveInto(short controllerNumber, long nowMs, ResolvedRumble out) {
        SlotState s = findSlot(controllerNumber);
        if (s != null) {
            if (s.hostLow != 0 || s.hostHigh != 0) {
                out.low = s.hostLow;
                out.high = s.hostHigh;
                out.source = Source.HOST;
                return;
            }
            if (s.steamLow != 0 || s.steamHigh != 0) {
                out.low = s.steamLow;
                out.high = s.steamHigh;
                out.source = Source.STEAM_HAPTICS;
                return;
            }
            if (s.hardwareWaveformActive) {
                out.low = 0;
                out.high = 0;
                out.source = Source.HARDWARE_WAVEFORM;
                return;
            }
            if ((s.authoredFallbackLow != 0 || s.authoredFallbackHigh != 0)
                    && s.authoredFallbackExpiresMs != Long.MIN_VALUE
                    && nowMs < s.authoredFallbackExpiresMs) {
                out.low = s.authoredFallbackLow;
                out.high = s.authoredFallbackHigh;
                out.source = Source.AUTHORED_FALLBACK;
                return;
            }
            if (inCooldown(s.lastHostActiveMs, nowMs) || inCooldown(s.lastSteamActiveMs, nowMs)) {
                out.low = 0;
                out.high = 0;
                out.source = Source.COOLDOWN;
                return;
            }
        }
        if (audioLow != 0 || audioHigh != 0) {
            out.low = audioLow;
            out.high = audioHigh;
            out.source = Source.AUDIO_HAPTICS;
            return;
        }
        out.low = 0;
        out.high = 0;
        out.source = Source.NONE;
    }

    private static boolean inCooldown(long lastActiveMs, long nowMs) {
        return lastActiveMs != Long.MIN_VALUE
                && (nowMs - lastActiveMs) >= 0L
                && (nowMs - lastActiveMs) < AUTHORED_COOLDOWN_MS;
    }

    /** Clears secondary (audio-to-haptics + fallback + Steam haptics) state across all slots. */
    public void clearSecondary() {
        audioLow = 0;
        audioHigh = 0;
        for (int i = 0; i < FAST_SLOTS; i++) {
            clearSlotSecondary(fastSlots[i]);
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                clearSlotSecondary(extraSlots.get(i));
            }
        }
    }

    private static void clearSlotSecondary(SlotState s) {
        if (s == null) return;
        s.steamLow = 0;
        s.steamHigh = 0;
        s.lastSteamActiveMs = Long.MIN_VALUE;
        s.authoredFallbackLow = 0;
        s.authoredFallbackHigh = 0;
        s.authoredFallbackExpiresMs = Long.MIN_VALUE;
        s.hardwareWaveformActive = false;
    }

    /** Clears host and secondary state for a single released controller slot. */
    public void resetSlot(short controllerNumber) {
        if (controllerNumber >= 0 && controllerNumber < FAST_SLOTS) {
            fastSlots[controllerNumber] = null;
            return;
        }
        if (extraSlots != null) {
            for (int i = 0; i < extraSlots.size(); i++) {
                if (extraSlots.get(i).controllerNumber == controllerNumber) {
                    extraSlots.remove(i);
                    return;
                }
            }
        }
    }
}
