/**
 * Pure-Java state machine, single-owner gate, 8-sector stick/D-pad geometry, and 2-second
 * cancelable disconnect countdown for Nightjar's "Hold Start" radial quick wheel.
 *
 * <p>Inspired by Moonlight V+'s Start-hold wheel and owner gate (qiin2333/moonlight-vplus, GPL-3.0).
 */
package com.limelight.binding.input;

/**
 * Coordinates Start hold-vs-tap detection, active wheel ownership across multiple controllers,
 * 8-sector selection with hysteresis, and the cancelable disconnect confirmation countdown.
 */
public final class StartRadialWheelState {
    /** Hold duration required to open the radial wheel when enabled. */
    public static final long HOLD_DELAY_MS = 400L;
    /** Cancelable confirmation countdown before executing Disconnect. */
    public static final long DISCONNECT_COUNTDOWN_MS = 2000L;
    /** Stick radial magnitude required to highlight a sector from neutral. */
    public static final float STICK_ACTIVATE_RADIUS = 0.42f;
    /** Stick radial magnitude below which selection returns to neutral (cancel). */
    public static final float STICK_CANCEL_RADIUS = 0.28f;
    /** Neutral / cancel sentinel. */
    public static final int SECTOR_NONE = -1;
    /** Total number of sectors on the radial quick wheel. */
    public static final int SECTOR_COUNT = 8;

    /**
     * The wheel's own 8 actions, aligned 1:1 with Nightjar Desktop; {@code index} is the place each has until the player
     * moves it ({@link WheelSlots}). Everything else in this class counts places, clockwise from North (0 deg).
     */
    public enum Sector {
        CONTROL_CENTER(0),
        MOUSE_EMULATION(1),
        KEYBOARD(2),
        HUD_CYCLE(3),
        SCREENSHOT(4),
        SAVE_CLIP(5),
        MIC_MUTE(6),
        DISCONNECT(7);

        public final int index;

        Sector(int index) {
            this.index = index;
        }

        public static Sector fromIndex(int index) {
            for (Sector sector : values()) {
                if (sector.index == index) {
                    return sector;
                }
            }
            return null;
        }
    }

    /** Lifecycle phase of the Start-hold state machine. */
    public enum Phase {
        IDLE,
        HOLD_PENDING,
        WHEEL_OPEN,
        DISCONNECT_COUNTDOWN,
        SWALLOW_UNTIL_UP
    }

    /** Action the caller should take on a Start button press. */
    public enum StartDownAction {
        /** Feature disabled or another controller owns the wheel: forward Start normally. */
        PASS,
        /** Hold timer started: withhold Start from the host and schedule {@link #HOLD_DELAY_MS}. */
        HOLD_START,
        /** Already pending, open, or swallowing: do not forward to the host. */
        SWALLOW
    }

    /** Action the caller should take on a Start button release. */
    public enum StartUpAction {
        /** Start was not held back by the wheel: forward release normally. */
        PASS,
        /** Released before {@link #HOLD_DELAY_MS}: emit a short Start tap to the host. */
        TAP,
        /** Released while the wheel was open on a place: run what sits in {@link #lastCommittedPlace()}. */
        COMMIT_SECTOR,
        /** Released while wheel was open at neutral (or canceled): close wheel cleanly. */
        CANCEL,
        /** Consumed silently (e.g. after dismiss while Start remained held). */
        SWALLOW
    }

    private Phase phase = Phase.IDLE;
    private Object owner;
    private int selectedSector = SECTOR_NONE;
    private int lastCommittedPlace = SECTOR_NONE;
    private long disconnectDeadlineMs;
    private int dpadMask;
    private boolean countdownCanceledByStart;

    private static final int DPAD_UP = 1;
    private static final int DPAD_DOWN = 1 << 1;
    private static final int DPAD_LEFT = 1 << 2;
    private static final int DPAD_RIGHT = 1 << 3;

    public synchronized Phase phase() {
        return phase;
    }

    public synchronized boolean isWheelOpen() {
        return phase == Phase.WHEEL_OPEN;
    }

    public synchronized boolean isDisconnectCountdownActive() {
        return phase == Phase.DISCONNECT_COUNTDOWN;
    }

    public synchronized boolean isOverlayVisible() {
        return phase == Phase.WHEEL_OPEN || phase == Phase.DISCONNECT_COUNTDOWN;
    }

    public synchronized boolean isOwner(Object candidate) {
        return owner != null && owner == candidate;
    }

    public synchronized int selectedSector() {
        return selectedSector;
    }

    public synchronized int lastCommittedPlace() {
        return lastCommittedPlace;
    }

    /**
     * Handles a Start button press for {@code candidate}. When {@code enabled} is false, Start
     * always passes straight through with zero delay.
     */
    public synchronized StartDownAction onStartDown(boolean enabled, Object candidate, boolean repeat) {
        if (phase == Phase.DISCONNECT_COUNTDOWN) {
            if (!repeat) {
                cancelDisconnectCountdown();
                countdownCanceledByStart = true;
                phase = Phase.SWALLOW_UNTIL_UP;
                owner = candidate;
            }
            return StartDownAction.SWALLOW;
        }
        if (!enabled) {
            if (phase == Phase.SWALLOW_UNTIL_UP && owner == candidate) {
                return StartDownAction.SWALLOW;
            }
            return StartDownAction.PASS;
        }
        if (candidate == null) {
            return StartDownAction.PASS;
        }
        if (phase == Phase.IDLE) {
            if (repeat) {
                return StartDownAction.PASS;
            }
            owner = candidate;
            phase = Phase.HOLD_PENDING;
            selectedSector = SECTOR_NONE;
            dpadMask = 0;
            return StartDownAction.HOLD_START;
        }
        if (owner == candidate) {
            return StartDownAction.SWALLOW;
        }
        // Another controller holds the wheel; swallow if wheel is actively open so game gets no input.
        return phase == Phase.WHEEL_OPEN ? StartDownAction.SWALLOW : StartDownAction.PASS;
    }

    /**
     * Called when {@link #HOLD_DELAY_MS} elapses for {@code candidate}.
     *
     * @return true if the wheel transitioned from {@link Phase#HOLD_PENDING} to {@link Phase#WHEEL_OPEN}.
     */
    public synchronized boolean onHoldExpired(Object candidate) {
        if (phase == Phase.HOLD_PENDING && owner == candidate) {
            phase = Phase.WHEEL_OPEN;
            selectedSector = SECTOR_NONE;
            dpadMask = 0;
            return true;
        }
        return false;
    }

    /**
     * Another button was pressed on {@code candidate} while Start was waiting for its hold timer
     * (e.g. Start+Select+LB+RB menu chord). Releases ownership so the caller can replay Start down
     * immediately before that button.
     */
    public synchronized boolean onChord(Object candidate) {
        if (phase == Phase.HOLD_PENDING && owner == candidate) {
            phase = Phase.IDLE;
            owner = null;
            selectedSector = SECTOR_NONE;
            dpadMask = 0;
            return true;
        }
        return false;
    }

    /**
     * Handles a Start button release for {@code candidate}.
     */
    public synchronized StartUpAction onStartUp(Object candidate) {
        if (owner != candidate) {
            return phase == Phase.WHEEL_OPEN ? StartUpAction.SWALLOW : StartUpAction.PASS;
        }
        dpadMask = 0;
        if (phase == Phase.HOLD_PENDING) {
            phase = Phase.IDLE;
            owner = null;
            selectedSector = SECTOR_NONE;
            return StartUpAction.TAP;
        }
        if (phase == Phase.WHEEL_OPEN) {
            int committed = selectedSector;
            phase = Phase.IDLE;
            owner = null;
            selectedSector = SECTOR_NONE;
            if (committed != SECTOR_NONE) {
                lastCommittedPlace = committed;
                return StartUpAction.COMMIT_SECTOR;
            }
            return StartUpAction.CANCEL;
        }
        if (phase == Phase.SWALLOW_UNTIL_UP) {
            phase = Phase.IDLE;
            owner = null;
            selectedSector = SECTOR_NONE;
            return StartUpAction.SWALLOW;
        }
        return StartUpAction.PASS;
    }

    /** Returns true once if the most recent Start press canceled an active disconnect countdown. */
    public synchronized boolean consumeCountdownCanceledByStart() {
        boolean canceled = countdownCanceledByStart;
        countdownCanceledByStart = false;
        return canceled;
    }

    /**
     * Updates the highlighted sector from raw joystick coordinates ({@code x} right positive,
     * {@code y} down positive as in Android {@link android.view.MotionEvent}).
     *
     * @return true if the selected sector changed.
     */
    public synchronized boolean updateFromStick(float x, float y) {
        if (phase != Phase.WHEEL_OPEN || dpadMask != 0) {
            return false;
        }
        int next = sectorForStick(x, y, selectedSector);
        if (next != selectedSector) {
            selectedSector = next;
            return true;
        }
        return false;
    }

    /**
     * Updates the highlighted sector from analog hat axes ({@code hatX} right positive,
     * {@code hatY} down positive).
     */
    public synchronized boolean updateFromHat(float hatX, float hatY) {
        if (phase != Phase.WHEEL_OPEN) {
            return false;
        }
        int next = sectorForDpad(hatX, hatY);
        if (next != selectedSector) {
            selectedSector = next;
            return true;
        }
        return false;
    }

    /**
     * Updates the highlighted sector from digital D-pad button presses while the wheel is open.
     */
    public synchronized boolean updateFromDpadKey(boolean up, boolean down, boolean left, boolean right, boolean pressed) {
        if (phase != Phase.WHEEL_OPEN) {
            return false;
        }
        int bit = (up ? DPAD_UP : 0) | (down ? DPAD_DOWN : 0) | (left ? DPAD_LEFT : 0) | (right ? DPAD_RIGHT : 0);
        if (bit == 0) {
            return false;
        }
        if (pressed) {
            dpadMask |= bit;
        } else {
            dpadMask &= ~bit;
        }
        float hx = ((dpadMask & DPAD_RIGHT) != 0 ? 1f : 0f) - ((dpadMask & DPAD_LEFT) != 0 ? 1f : 0f);
        float hy = ((dpadMask & DPAD_DOWN) != 0 ? 1f : 0f) - ((dpadMask & DPAD_UP) != 0 ? 1f : 0f);
        int next = sectorForDpad(hx, hy);
        if (next != selectedSector) {
            selectedSector = next;
            return true;
        }
        return false;
    }

    /** Sets the highlighted sector directly (e.g. from touch hover/tap). */
    public synchronized boolean setSelectedSector(int sector) {
        if (phase != Phase.WHEEL_OPEN) {
            return false;
        }
        int clamped = (sector >= 0 && sector < SECTOR_COUNT) ? sector : SECTOR_NONE;
        if (clamped != selectedSector) {
            selectedSector = clamped;
            return true;
        }
        return false;
    }

    /** Begins the 2-second cancelable confirmation countdown for the way out in {@code place}. */
    public synchronized void startDisconnectCountdown(int place, long nowMs) {
        phase = Phase.DISCONNECT_COUNTDOWN;
        owner = null;
        selectedSector = place;
        dpadMask = 0;
        disconnectDeadlineMs = nowMs + DISCONNECT_COUNTDOWN_MS;
    }

    /** Remaining milliseconds in the disconnect countdown, clamped to {@code [0, DISCONNECT_COUNTDOWN_MS]}. */
    public synchronized long disconnectRemainingMs(long nowMs) {
        if (phase != Phase.DISCONNECT_COUNTDOWN) {
            return 0L;
        }
        return Math.max(0L, Math.min(DISCONNECT_COUNTDOWN_MS, disconnectDeadlineMs - nowMs));
    }

    /** Progress fraction in {@code [0f, 1f]} elapsed in the disconnect countdown. */
    public synchronized float disconnectProgress(long nowMs) {
        if (phase != Phase.DISCONNECT_COUNTDOWN) {
            return 0f;
        }
        long remaining = disconnectRemainingMs(nowMs);
        return Math.max(0f, Math.min(1f, 1f - (remaining / (float) DISCONNECT_COUNTDOWN_MS)));
    }

    /**
     * Checks whether the disconnect countdown has elapsed and transitions back to {@link Phase#IDLE}.
     */
    public synchronized boolean pollDisconnectCountdownComplete(long nowMs) {
        if (phase == Phase.DISCONNECT_COUNTDOWN && nowMs >= disconnectDeadlineMs) {
            phase = Phase.IDLE;
            owner = null;
            selectedSector = SECTOR_NONE;
            disconnectDeadlineMs = 0L;
            return true;
        }
        return false;
    }

    /** Cancels an active disconnect countdown cleanly. */
    public synchronized boolean cancelDisconnectCountdown() {
        if (phase != Phase.DISCONNECT_COUNTDOWN) {
            return false;
        }
        phase = Phase.IDLE;
        owner = null;
        selectedSector = SECTOR_NONE;
        disconnectDeadlineMs = 0L;
        return true;
    }

    /**
     * Dismisses the wheel or cancels any pending hold/countdown (e.g. on pause, focus loss,
     * disconnect, or menu open). When {@code keepSwallowingIfHeld} is true and Start was currently
     * held, transitions to {@link Phase#SWALLOW_UNTIL_UP} so releasing Start later never leaks.
     */
    public synchronized boolean dismiss(boolean keepSwallowingIfHeld) {
        boolean wasActive = phase != Phase.IDLE;
        if (keepSwallowingIfHeld && phase == Phase.SWALLOW_UNTIL_UP) {
            // Already dismissed while Start is held: keep swallowing its release.
        } else if (keepSwallowingIfHeld && (phase == Phase.HOLD_PENDING || phase == Phase.WHEEL_OPEN) && owner != null) {
            phase = Phase.SWALLOW_UNTIL_UP;
        } else {
            phase = Phase.IDLE;
            owner = null;
        }
        selectedSector = SECTOR_NONE;
        dpadMask = 0;
        disconnectDeadlineMs = 0L;
        return wasActive;
    }

    /**
     * Computes the 8-sector index ({@code 0..7}, clockwise from North = 0 deg) for a stick vector
     * ({@code x} right positive, {@code y} down positive) with inner hysteresis against
     * {@code currentSector}. Returns {@link #SECTOR_NONE} inside the deadzone.
     */
    public static int sectorForStick(float x, float y, int currentSector) {
        if (!Float.isFinite(x) || !Float.isFinite(y)) {
            return SECTOR_NONE;
        }
        float mag = (float) Math.hypot(x, y);
        float threshold = currentSector == SECTOR_NONE ? STICK_ACTIVATE_RADIUS : STICK_CANCEL_RADIUS;
        if (mag < threshold) {
            return SECTOR_NONE;
        }
        return sectorFromVector(x, y);
    }

    /**
     * Computes the 8-sector index for D-pad/hat axes ({@code hatX} right positive,
     * {@code hatY} down positive). Returns {@link #SECTOR_NONE} when centered.
     */
    public static int sectorForDpad(float hatX, float hatY) {
        if (!Float.isFinite(hatX) || !Float.isFinite(hatY)) {
            return SECTOR_NONE;
        }
        if (Math.abs(hatX) < 0.5f && Math.abs(hatY) < 0.5f) {
            return SECTOR_NONE;
        }
        return sectorFromVector(hatX, hatY);
    }

    /**
     * Maps any non-zero vector ({@code x} right positive, {@code y} down positive) to one of the
     * 8 clockwise sectors starting at North (0 deg: {@code x=0, y=-1}).
     */
    public static int sectorFromVector(float x, float y) {
        // Angle clockwise from North (0,-1): atan2(x, -y) gives 0 at N, +90 at E, +/-180 at S, -90 at W.
        double angleDeg = Math.toDegrees(Math.atan2(x, -y));
        if (angleDeg < 0.0) {
            angleDeg += 360.0;
        }
        return ((int) Math.floor((angleDeg + 22.5) / 45.0)) % SECTOR_COUNT;
    }
}
