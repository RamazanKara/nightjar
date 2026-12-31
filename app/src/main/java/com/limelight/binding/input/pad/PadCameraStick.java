package com.limelight.binding.input.pad;

/**
 * A right stick that turns a game's camera with a finger. A game turns no faster than at a full push, so a stick that
 * only shows the finger's speed cuts every fast swipe short: the quicker the swipe, the shorter the push and the
 * smaller the turn (Nightjar #497). Here the finger's movement is owed to the game. The stick follows the finger's
 * speed, and what a full push could not turn in time follows once the finger slows, stops or lifts, for a fraction of
 * a second at most. A fast swipe turns further that way, though still less than the same way swiped slowly.
 *
 * <p>Movement comes in dp after sensitivity and acceleration, a touch event at a time: its reports add up in
 * {@link #move}, and {@link #aim} turns them into a push. Time comes from the events themselves and, while none
 * arrive, from {@link #tick}. Plain Java, no Android types and nothing allocated after construction.
 */
final class PadCameraStick {
    /** How many fingers may aim at once. */
    static final int FINGERS = 2;
    /** The finger speed, in dp per second, that pushes the stick to its rim. */
    static final float FULL_SPEED = 300f;
    /** Below this share of a full push a finished turn is over. */
    static final float STOP = .02f;
    /**
     * Games ignore the middle of a stick, most by 10 to 25 %. The push starts past the smallest of those deadzones,
     * reached within the first {@link #LIFTED_AT} of the finger's range so that the start is a slope, not a step. A
     * touch zone can name its game's own ({@link PadTouchZone#gameDeadzonePercent}).
     */
    static final float GAME_DEADZONE = .10f;
    private static final float LIFTED_AT = .04f;

    // All of these are milliseconds. Owed movement is counted in milliseconds of a full push.
    private static final float MS_PER_DP = 1000 / FULL_SPEED;
    /** Speed is the movement of this long, so whole-millisecond event times and one late event do not shake it. */
    private static final float WINDOW_MS = 24;
    /** An event after a longer gap says nothing about speed: the finger had stopped. */
    private static final float GAP_MS = 60;
    /** The most a turn can owe. Movement counts for less the closer it gets, so a longer flick still turns further. */
    private static final float MOST_OWED_MS = 250;
    /** Count the first tenth of a second in full before compressing the rest towards the limit. */
    private static final float LINEAR_MS = 100;
    /** Owed movement also fades by e in this time: a long, fast drag must not coast as if it had been one flick. */
    private static final float FADE_MS = 150;
    /** The push eases off over the last of what is owed instead of snapping to the center. */
    private static final float EASE_MS = 16;
    /** Turning back calls off this many times its own length of what is owed the other way. */
    private static final float TURN_BACK = 8;
    private static final int SAMPLES = 16;

    /** What a finger moved in the touch event being read, stick up positive as in everything below. */
    private float readX, readY;
    // The movements of the latest events, and the time each took.
    private final float[] movedX = new float[SAMPLES], movedY = new float[SAMPLES], tookMs = new float[SAMPLES];
    private int samples;
    private boolean started;
    private long lastEventNs;
    /** How long the last event has stood, and how much time {@link #tick} has paid for ahead of the events. */
    private float idleMs, aheadMs;
    /** The finger's speed as a push, and how long it stands without another event. */
    private float speedX, speedY, holdMs;
    private float owedX, owedY;
    /** What was owed before the last event, and what all its fingers moved. */
    private float beforeX, beforeY, eventX, eventY;
    /** Whose movement is owed: each finger's on the screen, and what lifted ones left. Only their proportion counts. */
    private final float[] carried = new float[FINGERS];
    private float left;
    /** The push the game is meant to feel, and the same push as the stick shows it. */
    private float pushX, pushY;
    private float x, y;
    private float gameDeadzone = GAME_DEADZONE;

    void setGameDeadzone(float share) {
        gameDeadzone = share;
    }

    float x() {
        return x;
    }

    float y() {
        return y;
    }

    boolean isTurning() {
        return x != 0 || y != 0;
    }

    /** Adds a finger's movement in dp, down positive as on the screen, to the touch event being read. */
    void move(float dx, float dy) {
        if (!(length(dx, dy) <= Float.MAX_VALUE)) return;
        readX += dx * MS_PER_DP;
        readY -= dy * MS_PER_DP;
    }

    /**
     * Points the stick after a finger's part of a touch event. Two fingers on different controls report the same event
     * one after the other. What they moved in it adds up before any of it is owed, so opposite movements cancel out
     * and it does not matter who reports first.
     */
    void aim(int finger, long timeNs) {
        float mx = readX, my = readY;
        readX = readY = 0;
        float ms = started ? (timeNs - lastEventNs) / 1e6f : 0;
        if (!started || ms > 0) {
            // The ticks have paid for some of this time, or for more of it when the event was long on its way.
            pay(ms - aheadMs);
            aheadMs = started ? Math.max(0, aheadMs - ms) : 0;
            started = true;
            lastEventNs = timeNs;
            // Without an event shortly before it there is no telling how long this movement took.
            if (ms > 0 && ms <= GAP_MS) sample(mx, my, ms);
            else forgetSpeed();
        } else if (samples > 0) {
            movedX[samples - 1] += mx;
            movedY[samples - 1] += my;
        }
        idleMs = 0;
        measureSpeed();
        eventX += mx;
        eventY += my;
        owedX = beforeX;
        owedY = beforeY;
        owe(eventX, eventY);
        carried[finger] += length(mx, my);
        point();
    }

    /** Pushes the stick by the finger's speed and by what is still owed. */
    private void point() {
        float speed = length(speedX, speedY), owed = length(owedX, owedY);
        pushX = speedX;
        pushY = speedY;
        // The finger's speed makes up for what is owed within its hold; only the rest needs a further push.
        float overdue = owed - speed * holdMs;
        if (overdue > 0) {
            // After lift spend more of the same brief turn at the rim and less easing to center.
            float push = overdue / (started ? EASE_MS : EASE_MS / 2) / owed;
            pushX += owedX * push;
            pushY += owedY * push;
        }
        float push = length(pushX, pushY);
        if (push == 0 || (speed == 0 && push < STOP)) {
            owedX = owedY = pushX = pushY = x = y = 0;
            carried[0] = carried[1] = left = 0;
            return;
        }
        if (push > 1) {
            pushX /= push;
            pushY /= push;
            push = 1;
        }
        float shown = (gameDeadzone * Math.min(1, push / LIFTED_AT) + (1 - gameDeadzone) * push) / push;
        x = pushX * shown;
        y = pushY * shown;
    }

    /** Lets {@code elapsedNs} pass without a movement and points the stick anew. */
    void tick(long elapsedNs) {
        float ms = elapsedNs / 1e6f;
        if (!(ms > 0)) return;
        pay(ms);
        aheadMs += ms;
        idleMs += ms;
        if (idleMs >= holdMs) forgetSpeed();
        point();
    }

    /**
     * A finger lifts. What it left owed still turns. After the {@code last} one there is no more speed, and the next
     * touch starts a movement of its own.
     */
    void lift(int finger, boolean last) {
        left += carried[finger];
        carried[finger] = 0;
        if (!last) return;
        forgetSpeed();
        started = false;
        point();
    }

    /**
     * A finger lands and catches what lifted fingers left of a turn: only its easing off remains. What a finger still
     * on the screen moved stays owed, so a button pressed during a swipe does not cut the swipe short.
     */
    void land() {
        if (left == 0) return;
        float owed = length(owedX, owedY), held = carried[0] + carried[1];
        float keep = Math.max(EASE_MS, owed * held / (held + left));
        left = 0;
        if (owed > keep) {
            owedX *= keep / owed;
            owedY *= keep / owed;
        }
        newEvent();
        point();
    }

    /** Centers the stick at once and owes nothing more. */
    void stop() {
        forgetSpeed();
        started = false;
        aheadMs = readX = readY = 0;
        owedX = owedY = pushX = pushY = x = y = 0;
        carried[0] = carried[1] = left = 0;
        newEvent();
    }

    /** From here on, a movement adds to what is owed now. */
    private void newEvent() {
        beforeX = owedX;
        beforeY = owedY;
        eventX = eventY = 0;
    }

    private void sample(float mx, float my, float ms) {
        float window = 0;
        for (int i = 1; i < samples; i++) window += tookMs[i];
        // The oldest goes once the others and the new one fill the window, and when there is no room.
        int drop = 0;
        while (samples - drop > 1 && (window + ms >= WINDOW_MS || samples - drop == SAMPLES)) {
            drop++;
            if (drop < samples) window -= tookMs[drop];
        }
        if (drop > 0) {
            samples -= drop;
            System.arraycopy(movedX, drop, movedX, 0, samples);
            System.arraycopy(movedY, drop, movedY, 0, samples);
            System.arraycopy(tookMs, drop, tookMs, 0, samples);
        }
        movedX[samples] = mx;
        movedY[samples] = my;
        tookMs[samples++] = ms;
    }

    private void measureSpeed() {
        if (samples == 0) return;
        float sumX = 0, sumY = 0, time = 0, longest = 0;
        for (int i = 0; i < samples; i++) {
            sumX += movedX[i];
            sumY += movedY[i];
            time += tookMs[i];
            longest = Math.max(longest, tookMs[i]);
        }
        speedX = sumX / time;
        speedY = sumY / time;
        // Until the next event is clearly late, the finger still moves.
        holdMs = Math.min(GAP_MS, longest * 1.5f + 4);
    }

    private void forgetSpeed() {
        samples = 0;
        speedX = speedY = holdMs = 0;
    }

    private void owe(float mx, float my) {
        float length = length(mx, my);
        if (length == 0) return;
        float against = (mx * owedX + my * owedY) / length;
        if (against < 0) {
            float off = Math.min(-against, length * TURN_BACK) / length;
            owedX += mx * off;
            owedY += my * off;
        }
        float room = MOST_OWED_MS - length(owedX, owedY);
        float shoulder = MOST_OWED_MS - LINEAR_MS;
        float direct = Math.min(length, Math.max(0, room - shoulder));
        float counted = (direct + (room - direct) * (1 - (float) Math.exp((direct - length) / shoulder))) / length;
        owedX += mx * counted;
        owedY += my * counted;
    }

    /** Takes off what the push turned in {@code ms}. */
    private void pay(float ms) {
        if (ms > 0) {
            float owed = length(owedX, owedY);
            float turned = owed == 0 ? 0 : Math.max(0, (pushX * owedX + pushY * owedY) / owed) * ms;
            float rest = turned >= owed ? 0 : (owed - turned) * (float) Math.exp(-ms / FADE_MS) / owed;
            owedX *= rest;
            owedY *= rest;
            carried[0] *= rest;
            carried[1] *= rest;
            left *= rest;
        }
        newEvent();
    }

    private static float length(float x, float y) {
        return (float) Math.sqrt(x * x + y * y);
    }
}
