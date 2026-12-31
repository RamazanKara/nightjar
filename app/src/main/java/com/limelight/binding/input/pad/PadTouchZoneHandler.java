package com.limelight.binding.input.pad;

import com.limelight.binding.input.LayoutStick;
import com.limelight.binding.input.MouseDeltaAccumulator;
import com.limelight.binding.input.touch.PointerAcceleration;
import com.limelight.nvstream.input.MouseButtonPacket;

/**
 * Pure-JVM, zero-hot-path-allocation motion and gesture engine for {@link PadTouchZone}:
 * floating-origin WASD + forward-arc {@code VK_LSHIFT} auto-sprint with hysteresis, floating
 * analog movement stick, mouse/stick camera look with acceleration and Y inversion, tap clicks,
 * and the 2-slot {@link AimForwarder} for jump-free simultaneous Look + Fire drag handoff.
 */
public final class PadTouchZoneHandler {
    public static final int VK_LSHIFT = 0xA0;
    public static final float SPRINT_ENGAGE_ARC_DEG = 50f;
    public static final float SPRINT_RELEASE_ARC_DEG = 62f;
    public static final float SPRINT_THRESHOLD_HYSTERESIS = 0.08f;

    /** Receives analog stick updates for {@code MOVE_STICK} (left) and {@code LOOK_STICK} (right). */
    public interface StickSink {
        void onStick(boolean right, float x, float y);
    }

    /** Receives relative pointer deltas and tap mouse clicks for {@code LOOK_MOUSE} / {@code TapAction}. */
    public interface PointerOut {
        default float gain(boolean horizontal) { return 1; }
        void move(int dx, int dy);
        void tap(int mouseButton);
    }

    /**
     * Two-slot primitive aim arbitrator shared between {@code LOOK_*} zones and {@code dragAim}
     * custom buttons so simultaneous aiming and pointer lift hand off cleanly with zero camera jump.
     * Both fingers' movements add up, as mouse counts or on the one {@link PadCameraStick}, which is sent once for
     * each touch event.
     */
    public static final class AimForwarder {
        private static final int SLOTS = PadCameraStick.FINGERS;

        private final int[] tokens = {-1, -1};
        private final float[] lastX = new float[SLOTS];
        private final float[] lastY = new float[SLOTS];
        private final MouseDeltaAccumulator accumX = new MouseDeltaAccumulator();
        private final MouseDeltaAccumulator accumY = new MouseDeltaAccumulator();
        private final PointerAcceleration[] accels = new PointerAcceleration[SLOTS];
        private final PadCameraStick camera = new PadCameraStick();
        /** Keeps {@link #tickDecay} running while the camera stick is pushed; null where a test does. */
        private Runnable ticker;

        private String curve = PointerAcceleration.LINEAR;
        private int sensitivityPercent = PadTouchZone.DEFAULT_SENSITIVITY;
        private boolean invertY;
        private boolean stickMode;
        private PointerOut pointerOut;
        private StickSink stickSink;
        /** The last finger to move the stick, whose cancelled touch also ends the turn it left behind. */
        private int turnToken = -1;
        /** The stick has a movement that was not sent yet. */
        private boolean pendingStick;
        /** The touch event being read, and the slots that have reported it, as bits. */
        private long eventNs;
        private int reported;
        /** The slot whose finger landed last, as a bit, until the event it landed in is read. */
        private int landed;
        private int pendingOutX;
        private int pendingOutY;

        public AimForwarder() {
            reconfigure(PointerAcceleration.LINEAR, PadTouchZone.DEFAULT_SENSITIVITY, false, false);
        }

        public void setSinks(PointerOut pointerOut, StickSink stickSink) {
            this.pointerOut = pointerOut;
            this.stickSink = stickSink;
        }

        void setTicker(Runnable ticker) {
            this.ticker = ticker;
        }

        void mergeSinks(PointerOut pointerOut, StickSink stickSink) {
            if (pointerOut != null) this.pointerOut = pointerOut;
            if (stickSink != null && stickSink != this.stickSink) {
                // Another zone's stick takes over; the one before must not stay pushed.
                if (this.stickSink != null && maybePushed()) this.stickSink.onStick(true, 0f, 0f);
                this.stickSink = stickSink;
            }
        }

        /** Aims the way {@code zone} is set. */
        void reconfigure(PadTouchZone zone) {
            reconfigure(zone.accelerationCurve, zone.sensitivityPercent, zone.invertY,
                    zone.kind == PadTouchZone.Kind.LOOK_STICK);
            camera.setGameDeadzone(zone.gameDeadzonePercent / 100f);
        }

        public void reconfigure(String curve, int sensitivityPercent, boolean invertY, boolean stickMode) {
            String normalized = PadTouchZone.normalizeCurve(curve);
            int clampedSens = Math.max(PadTouchZone.MIN_SENSITIVITY,
                    Math.min(PadTouchZone.MAX_SENSITIVITY, sensitivityPercent));
            boolean changedCurve = !normalized.equals(this.curve);
            this.curve = normalized;
            this.sensitivityPercent = clampedSens;
            this.invertY = invertY;
            if (this.stickMode && !stickMode) centerCamera();
            camera.setGameDeadzone(PadCameraStick.GAME_DEADZONE);
            this.stickMode = stickMode;
            for (int i = 0; i < SLOTS; i++) {
                if (accels[i] == null || changedCurve) accels[i] = PointerAcceleration.forCurve(normalized);
            }
        }

        /** A finger lands to aim. It catches the turn a lifted finger left behind, but no swipe still going on. */
        public boolean begin(int token, float frameX, float frameY) {
            int slot = slotOf(token);
            if (slot < 0) {
                slot = tokens[0] == -1 ? 0 : tokens[1] == -1 ? 1 : -1;
                if (slot < 0) return false;
                tokens[slot] = token;
                accels[slot].reset();
                // What was reported before there was this finger to wait for says nothing about the events to come.
                reported = 0;
                landed = 1 << slot;
            }
            lastX[slot] = frameX;
            lastY[slot] = frameY;
            if (stickMode && camera.isTurning()) {
                camera.land();
                pushStick();
            }
            return true;
        }

        public boolean move(int token, float frameX, float frameY, long eventTimeNs, float density) {
            return move(token, frameX, frameY, eventTimeNs, density, false);
        }

        /**
         * A historical sample only adds up; the touch event's last sample sends what they came to. The camera stick
         * waits for the other finger's report of the same event: each control gets its own part of it, one after the
         * other, and the push of the first alone may point anywhere.
         */
        public boolean move(int token, float frameX, float frameY, long eventTimeNs, float density, boolean historical) {
            int slot = slotOf(token);
            if (slot < 0) return false;
            boolean moved = false;
            if (Float.isFinite(frameX) && Float.isFinite(frameY)) {
                float dx = frameX - lastX[slot];
                float dy = frameY - lastY[slot];
                lastX[slot] = frameX;
                lastY[slot] = frameY;
                moved = (dx != 0f || dy != 0f) && Float.isFinite(dx) && Float.isFinite(dy);
                if (moved) add(slot, dx, invertY ? -dy : dy, eventTimeNs, density);
            }
            return historical ? moved : flush(slot, eventTimeNs) || moved;
        }

        private void add(int slot, float dx, float dy, long eventTimeNs, float density) {
            float scale = accels[slot].gain(dx, dy, eventTimeNs, density) * (sensitivityPercent / 100f);
            if (stickMode) {
                if (density > 0) scale /= density;
                camera.move(dx * scale, dy * scale);
                turnToken = tokens[slot];
                pendingStick = true;
            } else {
                pendingOutX += accumX.scale(dx, pointerOut == null ? scale : scale * pointerOut.gain(true));
                pendingOutY += accumY.scale(dy, pointerOut == null ? scale : scale * pointerOut.gain(false));
            }
        }

        private boolean flush(int slot, long eventTimeNs) {
            if (stickMode) {
                boolean complete = report(slot, eventTimeNs);
                if (!pendingStick) return false;
                camera.aim(slot, eventTimeNs);
                if (complete) pushStick();
                else if (ticker != null) ticker.run();
                return true;
            }
            if (pendingOutX == 0 && pendingOutY == 0) return false;
            if (pointerOut != null) pointerOut.move(pendingOutX, pendingOutY);
            pendingOutX = 0;
            pendingOutY = 0;
            return true;
        }

        /** Notes a finger's report of a touch event. Returns whether every finger that aims has reported it now. */
        private boolean report(int slot, long eventTimeNs) {
            // Before Android 14 times are whole milliseconds, but no finger reports the same event twice.
            if (eventTimeNs != eventNs || (reported & 1 << slot) != 0) reported = 0;
            eventNs = eventTimeNs;
            reported |= 1 << slot;
            // The event a finger lands in also tells the other finger's control that its finger rests. Landing was the
            // new one's part of it.
            if (!pendingStick) reported |= landed;
            landed = 0;
            for (int i = 0; i < SLOTS; i++) {
                if (tokens[i] != -1 && (reported & 1 << i) == 0) return false;
            }
            return true;
        }

        /** Lifts a finger. Returns true while the camera stick still turns what the last one left. */
        public boolean end(int token) {
            int slot = slotOf(token);
            if (slot < 0) return false;
            tokens[slot] = -1;
            if (!stickMode) return false;
            camera.lift(slot, activeCount() == 0);
            pushStick();
            return isDecaying();
        }

        /**
         * Lets {@code elapsedNs} pass since the last move or tick, so the camera stick finishes its turn after the
         * finger lifts or rests on the screen; returns true while further ticks are needed.
         */
        public boolean tickDecay(long elapsedNs) {
            if (pendingStick) {
                // The other finger's control sent no report of the last event. The movement waits no longer.
                pushStick();
                return camera.isTurning();
            }
            if (!camera.isTurning()) return false;
            float x = camera.x(), y = camera.y();
            camera.tick(elapsedNs);
            if ((x != camera.x() || y != camera.y()) && stickSink != null) {
                stickSink.onStick(true, camera.x(), camera.y());
            }
            return camera.isTurning();
        }

        /** Takes a finger away with the turn it left behind. The camera stick centers at once if no other finger aims. */
        public void cancel(int token) {
            int slot = slotOf(token);
            if (slot < 0 && token != turnToken) return;
            if (slot >= 0) {
                tokens[slot] = -1;
                accels[slot].reset();
            }
            if (activeCount() == 0) {
                centerCamera();
            } else if (stickMode && camera.isTurning()) {
                if (slot >= 0) camera.lift(slot, false);
                camera.land();
                pushStick();
            }
        }

        /** Whether the camera stick still turns with every finger lifted. */
        public boolean isDecaying() {
            return activeCount() == 0 && camera.isTurning();
        }

        public int activeCount() {
            return (tokens[0] != -1 ? 1 : 0) + (tokens[1] != -1 ? 1 : 0);
        }

        public void cancelAll() {
            tokens[0] = tokens[1] = -1;
            pendingOutX = 0;
            pendingOutY = 0;
            accumX.reset();
            accumY.reset();
            for (PointerAcceleration accel : accels) accel.reset();
            centerCamera();
        }

        private void pushStick() {
            pendingStick = false;
            if (stickSink != null) stickSink.onStick(true, camera.x(), camera.y());
            if (ticker != null && camera.isTurning()) ticker.run();
        }

        /** Whether the game may see the stick pushed: what it was sent last can differ until an event is complete. */
        private boolean maybePushed() {
            return pendingStick || camera.isTurning();
        }

        private void centerCamera() {
            boolean pushed = maybePushed();
            camera.stop();
            pendingStick = false;
            if (pushed && stickSink != null) stickSink.onStick(true, 0f, 0f);
        }

        private int slotOf(int token) {
            return token == -1 ? -1 : tokens[0] == token ? 0 : tokens[1] == token ? 1 : -1;
        }
    }

    private final PadTouchZone zone;
    private final PadHeldInputs heldInputs;
    private final WasdKeys wasd;
    private final AimForwarder aim;
    private final int aimToken;
    private StickSink stickSink;
    private PointerOut pointerOut;
    private LayoutStick stick;
    private boolean sprinting;
    private int activePointer = -1;
    private float downLocalX, downLocalY, originLocalX, originLocalY, touchLocalX, touchLocalY;
    private long downTimeMs;
    private float travelPx;
    private boolean tapEligible;

    public PadTouchZoneHandler(PadTouchZone zone, PadHeldInputs heldInputs, AimForwarder aim, int aimToken) {
        this.zone = zone;
        this.heldInputs = heldInputs;
        this.wasd = heldInputs != null ? new WasdKeys(heldInputs.asWasdKeys()) : null;
        this.aim = aim != null ? aim : new AimForwarder();
        this.aimToken = aimToken;
        configure();
    }

    public void setSinks(PointerOut pointerOut, StickSink stickSink) {
        this.pointerOut = pointerOut;
        this.stickSink = stickSink;
        if (zone.kind.isLook()) {
            aim.mergeSinks(pointerOut, stickSink);
        }
    }

    /** Re-applies zone configuration (deadzone, sensitivity, invertY, acceleration curve, mode). */
    public void configure() {
        float dz = Math.max(0f, Math.min(PadTouchZone.MAX_DEADZONE, zone.deadzone));
        stick = new LayoutStick(true, dz);
        if (zone.kind.isLook()) {
            aim.reconfigure(zone);
        }
        if (!zone.autoSprint || zone.kind != PadTouchZone.Kind.MOVE_WASD) {
            setSprinting(false);
        }
    }

    public void down(int pointerId, float localX, float localY, float frameX, float frameY,
                     float width, float height, float travelRadiusPx, long timeMs) {
        if (activePointer != -1) return;
        activePointer = pointerId;
        downLocalX = localX;
        downLocalY = localY;
        originLocalX = localX;
        originLocalY = localY;
        touchLocalX = localX;
        touchLocalY = localY;
        downTimeMs = timeMs;
        travelPx = 0f;
        tapEligible = zone.kind.isLook() && zone.tapAction != PadTouchZone.TapAction.NONE;
        if (zone.kind.isMove()) {
            stick.down(localX, localY, width, height, Math.max(1f, travelRadiusPx));
            emitMoveState();
        } else {
            aim.mergeSinks(pointerOut, stickSink);
            aim.reconfigure(zone);
            aim.begin(aimToken, frameX, frameY);
        }
    }

    public void move(int pointerId, float localX, float localY, float frameX, float frameY,
                     long eventTimeNs, float density) {
        move(pointerId, localX, localY, frameX, frameY, eventTimeNs, density, false);
    }

    public void move(int pointerId, float localX, float localY, float frameX, float frameY,
                     long eventTimeNs, float density, boolean historical) {
        if (pointerId != activePointer) return;
        float dx = localX - touchLocalX;
        float dy = localY - touchLocalY;
        touchLocalX = localX;
        touchLocalY = localY;
        if (zone.kind.isMove()) {
            if (historical) return;
            stick.move(localX, localY);
            emitMoveState();
            return;
        }
        if (tapEligible) {
            travelPx += (float) Math.hypot(dx, dy);
            if (travelPx > PadInput.TOUCHPAD_TAP_SLOP_DP * Math.max(1f, density)) {
                tapEligible = false;
            }
        }
        aim.move(aimToken, frameX, frameY, eventTimeNs, density, historical);
    }

    public void up(int pointerId, long timeMs) {
        if (pointerId != activePointer) return;
        activePointer = -1;
        if (zone.kind.isMove()) {
            stick.release();
            setSprinting(false);
            if (wasd != null) wasd.release();
            if (zone.kind == PadTouchZone.Kind.MOVE_STICK && stickSink != null) {
                stickSink.onStick(false, 0f, 0f);
            }
            return;
        }
        aim.end(aimToken);
        if (tapEligible && zone.tapAction != PadTouchZone.TapAction.NONE && pointerOut != null
                && timeMs >= downTimeMs && timeMs - downTimeMs <= PadInput.TOUCHPAD_TAP_MS) {
            int button = zone.tapAction == PadTouchZone.TapAction.RIGHT_CLICK
                    ? MouseButtonPacket.BUTTON_RIGHT : MouseButtonPacket.BUTTON_LEFT;
            pointerOut.tap(button);
        }
        tapEligible = false;
    }

    public void release() {
        activePointer = -1;
        tapEligible = false;
        stick.release();
        setSprinting(false);
        if (wasd != null) wasd.release();
        if (zone.kind == PadTouchZone.Kind.MOVE_STICK && stickSink != null) {
            stickSink.onStick(false, 0f, 0f);
        }
        if (zone.kind.isLook()) {
            aim.cancel(aimToken);
        }
    }

    private void emitMoveState() {
        if (zone.kind == PadTouchZone.Kind.MOVE_WASD) {
            if (wasd != null) wasd.update(stick.x, stick.y);
            updateAutoSprint(stick.x, stick.y);
        } else if (stickSink != null) {
            stickSink.onStick(false, stick.x, stick.y);
        }
    }

    private void updateAutoSprint(float x, float y) {
        if (!zone.autoSprint) {
            setSprinting(false);
            return;
        }
        float mag = (float) Math.hypot(x, y);
        if (mag <= 0f) {
            setSprinting(false);
            return;
        }
        double angle = Math.toDegrees(Math.atan2(y, x));
        double fromUp = Math.abs(angleDifference(angle, 90.0));
        if (!sprinting) {
            if (mag >= zone.sprintThreshold && fromUp <= SPRINT_ENGAGE_ARC_DEG) {
                setSprinting(true);
            }
        } else {
            float keepThreshold = Math.max(0.10f, zone.sprintThreshold - SPRINT_THRESHOLD_HYSTERESIS);
            if (mag < keepThreshold || fromUp > SPRINT_RELEASE_ARC_DEG) {
                setSprinting(false);
            }
        }
    }

    private void setSprinting(boolean on) {
        if (sprinting == on) return;
        sprinting = on;
        if (heldInputs != null) {
            heldInputs.key(VK_LSHIFT, on);
        }
    }

    private static double angleDifference(double angle, double target) {
        double value = (angle - target) % 360.0;
        if (value > 180.0) value -= 360.0;
        if (value < -180.0) value += 360.0;
        return value;
    }

    public boolean isActive() {
        return activePointer != -1;
    }

    public boolean isSprinting() {
        return sprinting;
    }

    public float originX() {
        return originLocalX;
    }

    public float originY() {
        return originLocalY;
    }

    public float touchX() {
        return touchLocalX;
    }

    public float touchY() {
        return touchLocalY;
    }

    public float stickX() {
        return stick.x;
    }

    public float stickY() {
        return stick.y;
    }

    public float downX() {
        return downLocalX;
    }

    public float downY() {
        return downLocalY;
    }

    /** Computes a comfortable floating-stick travel radius in pixels for a zone of {@code width} x {@code height}. */
    public static float defaultTravelRadius(float width, float height, float density) {
        float d = Math.max(1f, density);
        float minSide = Math.min(Math.max(1f, width), Math.max(1f, height));
        return Math.min(minSide * 0.30f, 72f * d);
    }
}
