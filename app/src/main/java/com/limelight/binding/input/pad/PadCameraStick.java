package com.limelight.binding.input.pad;

/**
 * A right stick that turns a game's camera as far as a finger moves. A game turns no faster than at a full push,
 * so a stick that only shows the finger's speed cuts every fast swipe short: the quicker the swipe, the shorter the
 * push and the smaller the turn (Nightjar #497). Here the finger's movement is owed to the game. The stick follows
 * the finger's speed, and what a full push could not turn in time follows once the finger slows, stops or lifts,
 * for a fraction of a second at most.
 *
 * <p>Movement comes in dp after sensitivity and acceleration. Time comes from the touch events themselves and, while
 * none arrive, from {@link #tick}. Plain Java, no Android types and nothing allocated after construction.
 */
final class PadCameraStick {
    /** The finger speed, in dp per second, that pushes the stick to its rim. */
    static final float FULL_SPEED = 300f;
    /** Below this share of a full push a finished turn is over. */
    static final float STOP = .02f;
    /**
     * Games ignore the middle of a stick, most by 10 to 25 %. The push starts past the smallest of those deadzones,
     * reached within the first {@link #LIFTED_AT} of the finger's range so that the start is a slope, not a step.
     */
    static final float GAME_DEADZONE = .10f;
    private static final float LIFTED_AT = .04f;

    // All of these are milliseconds. Owed movement is counted in milliseconds of a full push.
    private static final float MS_PER_DP = 1000 / FULL_SPEED;
    /** Speed is the movement of this long, so whole-millisecond event times and one late report do not shake it. */
    private static final float WINDOW_MS = 24;
    /** A report after a longer gap says nothing about speed: the finger had stopped. */
    private static final float GAP_MS = 60;
    /** The most a turn can owe. Movement counts for less the closer it gets, so a longer flick still turns further. */
    private static final float MOST_OWED_MS = 250;
    /** Owed movement also fades by e in this time: a long, fast drag must not coast as if it had been one flick. */
    private static final float FADE_MS = 150;
    /** The push eases off over the last of what is owed instead of snapping to the center. */
    private static final float EASE_MS = 16;
    /** Turning back calls off this many times its own length of what is owed the other way. */
    private static final float TURN_BACK = 8;
    private static final int SAMPLES = 16;

    // The latest movements, stick up positive, and the time each took.
    private final float[] movedX = new float[SAMPLES], movedY = new float[SAMPLES], tookMs = new float[SAMPLES];
    private int samples;
    private boolean started;
    private long lastMoveNs;
    /** How much of the time since the last move {@link #tick} has already counted. */
    private float tickedMs;
    /** The finger's speed as a push, and how long it stands without another touch event. */
    private float speedX, speedY, holdMs;
    /** When the last touch event was, and how long after the one before it. */
    private long lastEventNs;
    private float eventMs;
    private float owedX, owedY;
    /** The push the game is meant to feel, and the same push as the stick shows it. */
    private float pushX, pushY;
    private float x, y;

    float x() {
        return x;
    }

    float y() {
        return y;
    }

    boolean isTurning() {
        return x != 0 || y != 0;
    }

    /**
     * Adds a finger's movement in dp, down positive as on the screen, at its event time. Two fingers' movements add
     * up. {@link #aim} follows once for all the movements of one touch event.
     */
    void move(float dx, float dy, long timeNs) {
        float mx = dx * MS_PER_DP, my = -dy * MS_PER_DP;
        float length = length(mx, my);
        if (!(length > 0) || length > Float.MAX_VALUE) return;
        float ms = started ? (timeNs - lastMoveNs) / 1e6f : 0;
        if (!started || ms > 0) {
            pay(ms - tickedMs);
            if (!started) lastEventNs = timeNs;
            started = true;
            lastMoveNs = timeNs;
            // Without a report shortly before it there is no telling how long this movement took.
            if (ms > 0 && ms <= GAP_MS) sample(mx, my, ms);
            else forgetSpeed();
            tickedMs = 0;
        } else if (samples > 0) {
            // A second finger's movement in the same time, or a time the event could not tell apart.
            movedX[samples - 1] += mx;
            movedY[samples - 1] += my;
        }
        measureSpeed();
        owe(mx, my, length);
    }

    /** Points the stick after a touch event's movements. */
    void aim() {
        float before = eventMs;
        eventMs = (lastMoveNs - lastEventNs) / 1e6f;
        if (!(eventMs <= GAP_MS)) eventMs = 0;
        lastEventNs = lastMoveNs;
        if (samples > 0) {
            // Until the next event is clearly late, the finger still moves. Android may hand over several reports at once.
            float longest = Math.max(before, eventMs);
            for (int i = 0; i < samples; i++) longest = Math.max(longest, tookMs[i]);
            holdMs = Math.min(GAP_MS, longest * 1.5f + 4);
        }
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
            float push = overdue / EASE_MS / owed;
            pushX += owedX * push;
            pushY += owedY * push;
        }
        float push = length(pushX, pushY);
        if (push == 0 || (speed == 0 && push < STOP)) {
            stop();
            return;
        }
        if (push > 1) {
            pushX /= push;
            pushY /= push;
            push = 1;
        }
        float shown = (GAME_DEADZONE * Math.min(1, push / LIFTED_AT) + (1 - GAME_DEADZONE) * push) / push;
        x = pushX * shown;
        y = pushY * shown;
    }

    /** Lets {@code elapsedNs} pass without a movement and points the stick anew. */
    void tick(long elapsedNs) {
        float ms = elapsedNs / 1e6f;
        if (!(ms > 0)) return;
        pay(ms);
        tickedMs += ms;
        if (tickedMs >= holdMs) forgetSpeed();
        point();
    }

    /** The last finger lifted: what is owed still turns, and the next touch starts a movement of its own. */
    void lift() {
        forgetSpeed();
        started = false;
        tickedMs = eventMs = 0;
        point();
    }

    /** A finger lands on the turning camera and catches it: only the easing off remains. */
    void settle() {
        float owed = length(owedX, owedY);
        if (owed > EASE_MS) {
            owedX *= EASE_MS / owed;
            owedY *= EASE_MS / owed;
        }
        forgetSpeed();
        point();
    }

    /** Centers the stick at once and owes nothing more. */
    void stop() {
        forgetSpeed();
        owedX = owedY = pushX = pushY = x = y = 0;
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
        float sumX = 0, sumY = 0, time = 0;
        for (int i = 0; i < samples; i++) {
            sumX += movedX[i];
            sumY += movedY[i];
            time += tookMs[i];
        }
        speedX = sumX / time;
        speedY = sumY / time;
    }

    private void forgetSpeed() {
        samples = 0;
        speedX = speedY = holdMs = 0;
    }

    private void owe(float mx, float my, float length) {
        float against = (mx * owedX + my * owedY) / length;
        if (against < 0) {
            float off = Math.min(-against, length * TURN_BACK) / length;
            owedX += mx * off;
            owedY += my * off;
        }
        float room = MOST_OWED_MS - length(owedX, owedY);
        float counted = room * (1 - (float) Math.exp(-length / MOST_OWED_MS)) / length;
        owedX += mx * counted;
        owedY += my * counted;
    }

    /** Takes off what the push turned in {@code ms}. */
    private void pay(float ms) {
        float owed = length(owedX, owedY);
        if (!(ms > 0) || owed == 0) return;
        float turned = Math.max(0, (pushX * owedX + pushY * owedY) / owed) * ms;
        float left = Math.max(0, owed - turned) * (float) Math.exp(-ms / FADE_MS) / owed;
        owedX *= left;
        owedY *= left;
    }

    private static float length(float x, float y) {
        return (float) Math.sqrt(x * x + y * y);
    }
}
