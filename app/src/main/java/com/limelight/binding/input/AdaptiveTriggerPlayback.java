package com.limelight.binding.input;

/**
 * One pad's DualSense adaptive-trigger effect state, on the outputs thread. Input threads may track
 * the newest trigger position and signal an active effect through the lock-free queue; every state
 * change and every motor level is computed and applied on the outputs thread only.
 */
final class AdaptiveTriggerPlayback {
    static final int CHANGED = 1;
    static final int TICK_STARTED = 2;

    private final AdaptiveTriggerQueue triggerMoves = new AdaptiveTriggerQueue();
    private volatile boolean active;
    private volatile int trackedTrigger;

    private AdaptiveTriggerEffect leftEffect = AdaptiveTriggerEffect.OFF;
    private AdaptiveTriggerEffect rightEffect = AdaptiveTriggerEffect.OFF;
    private int leftPosition, rightPosition;
    private long leftTickUntilMs = Long.MIN_VALUE, rightTickUntilMs = Long.MIN_VALUE;
    private short leftMotor, rightMotor;

    void setLeftEffect(AdaptiveTriggerEffect effect) {
        leftEffect = effect;
        refreshActive();
    }

    void setRightEffect(AdaptiveTriggerEffect effect) {
        rightEffect = effect;
        refreshActive();
    }

    private void refreshActive() {
        active = leftEffect.kind != AdaptiveTriggerEffect.NONE || rightEffect.kind != AdaptiveTriggerEffect.NONE
                || leftMotor != 0 || rightMotor != 0;
    }

    boolean isActive() {
        return active;
    }

    short leftMotor() {
        return leftMotor;
    }

    short rightMotor() {
        return rightMotor;
    }

    boolean hasMotorLevels() {
        return leftMotor != 0 || rightMotor != 0;
    }

    int trackedLeft() {
        return (trackedTrigger >>> 16) & 0xFFFF;
    }

    int trackedRight() {
        return trackedTrigger & 0xFFFF;
    }

    /**
     * Input/USB thread: records the newest trigger position. Returns true when the caller must post
     * one flush; false with no allocation or lock when no effect is active.
     */
    boolean offerTrigger(int leftTrigger, int rightTrigger) {
        int packed = ((leftTrigger & 0xFFFF) << 16) | (rightTrigger & 0xFFFF);
        if (packed != trackedTrigger) {
            trackedTrigger = packed;
        }
        if (!active) {
            return false;
        }
        return triggerMoves.offer((short) leftTrigger, (short) rightTrigger);
    }

    long takeTriggerMove() {
        return triggerMoves.take();
    }

    boolean finishTriggerMoves() {
        return triggerMoves.finish();
    }

    /**
     * Outputs thread: updates tick timers and motor levels for the given trigger position. With
     * rumble disabled no level is produced and any effect state is dropped.
     *
     * @return {@link #CHANGED} when the motor levels changed, {@link #TICK_STARTED} when a resistance
     *         tick must be revisited
     */
    int update(int leftTrigger, int rightTrigger, long nowMs, boolean rumbleAllowed) {
        if (!rumbleAllowed) {
            leftEffect = AdaptiveTriggerEffect.OFF;
            rightEffect = AdaptiveTriggerEffect.OFF;
            leftMotor = rightMotor = 0;
            leftTickUntilMs = rightTickUntilMs = Long.MIN_VALUE;
            triggerMoves.reset();
            active = false;
            return 0;
        }
        if (leftEffect.kind == AdaptiveTriggerEffect.NONE && rightEffect.kind == AdaptiveTriggerEffect.NONE
                && leftMotor == 0 && rightMotor == 0) {
            active = false;
            return 0;
        }
        int flags = 0;
        if (leftEffect.ticksBetween(leftPosition, leftTrigger)) {
            leftTickUntilMs = nowMs + AdaptiveTriggerEffect.TICK_MS;
            flags |= TICK_STARTED;
        }
        if (rightEffect.ticksBetween(rightPosition, rightTrigger)) {
            rightTickUntilMs = nowMs + AdaptiveTriggerEffect.TICK_MS;
            flags |= TICK_STARTED;
        }
        leftPosition = leftTrigger;
        rightPosition = rightTrigger;
        short newLeft = (short) (nowMs < leftTickUntilMs && leftEffect.kind == AdaptiveTriggerEffect.RESISTANCE
                ? leftEffect.strength : leftEffect.vibrationAt(leftTrigger));
        short newRight = (short) (nowMs < rightTickUntilMs && rightEffect.kind == AdaptiveTriggerEffect.RESISTANCE
                ? rightEffect.strength : rightEffect.vibrationAt(rightTrigger));
        if (newLeft != leftMotor || newRight != rightMotor) {
            leftMotor = newLeft;
            rightMotor = newRight;
            flags |= CHANGED;
        }
        refreshActive();
        return flags;
    }

    /** Outputs thread: stop all rumble or hide the stream; forget effects and waiting trigger moves. */
    void clear() {
        leftEffect = AdaptiveTriggerEffect.OFF;
        rightEffect = AdaptiveTriggerEffect.OFF;
        leftMotor = rightMotor = 0;
        leftPosition = rightPosition = 0;
        leftTickUntilMs = rightTickUntilMs = Long.MIN_VALUE;
        triggerMoves.reset();
        active = false;
    }
}
