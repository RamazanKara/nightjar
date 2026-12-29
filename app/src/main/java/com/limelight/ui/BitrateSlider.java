package com.limelight.ui;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.KeyEvent;
import android.view.View;
import android.widget.EditText;

import com.google.android.material.slider.Slider;

import java.math.BigDecimal;

/**
 * The bitrate slider in the stream menu's bitrate dialogs, ported from Moonlight V+
 * (qiin2333/moonlight-android, {@code gamemenu/BitrateCardController.kt}) like the desktop's:
 * V+'s piecewise scale from 500 kbps to 800 Mbps, fine steps where a few Mbps matter and coarse
 * ones above. Each step writes the dialog's bitrate field; the dialog's own OK path sends it, at
 * once when a drag ends and {@link #SETTLE_MS} after the last D-pad or key step.
 */
public final class BitrateSlider {
    static final int MIN_KBPS = 500;
    static final int MAX_KBPS = 800_000;
    static final int PYROWAVE_MAX_KBPS = com.limelight.nvstream.StreamConfiguration.PYROWAVE_MAX_BITRATE_KBPS;
    // Each segment's top and step, in kbps.
    private static final int[][] SEGMENTS = {
            {5_000, 500}, {20_000, 1_000}, {50_000, 2_000}, {100_000, 5_000},
            {200_000, 10_000}, {400_000, 50_000}, {800_000, 100_000}};
    private static final int[][] PYROWAVE_SEGMENTS = {
            {5_000, 500}, {20_000, 1_000}, {50_000, 2_000}, {100_000, 5_000},
            {200_000, 10_000}, {400_000, 50_000}, {800_000, 100_000},
            {2_000_000, 100_000}, {4_000_000, 250_000}, {PYROWAVE_MAX_KBPS, 500_000}};
    static final long SETTLE_MS = 450;
    public static final int MAX_PROGRESS = positions(SEGMENTS);
    public static final int PYROWAVE_MAX_PROGRESS = positions(PYROWAVE_SEGMENTS);

    private BitrateSlider() {
    }

    private static int[][] segments(boolean pyrowave) {
        return pyrowave ? PYROWAVE_SEGMENTS : SEGMENTS;
    }

    private static int maxKbps(boolean pyrowave) {
        return pyrowave ? PYROWAVE_MAX_KBPS : MAX_KBPS;
    }

    public static int maxProgress(boolean pyrowave) {
        return pyrowave ? PYROWAVE_MAX_PROGRESS : MAX_PROGRESS;
    }

    private static int positions(int[][] segments) {
        int at = 0, from = MIN_KBPS;
        for (int[] segment : segments) {
            at += (segment[0] - from) / segment[1];
            from = segment[0];
        }
        return at;
    }

    /** The bitrate at a slider position. */
    public static int kbps(int progress) {
        return kbps(progress, false);
    }

    /** The bitrate at a slider position, with optional PyroWave extended range up to 8 Gbps. */
    public static int kbps(int progress, boolean pyrowave) {
        int[][] segments = segments(pyrowave);
        int maxProgress = maxProgress(pyrowave);
        int at = 0, from = MIN_KBPS;
        progress = Math.max(0, Math.min(maxProgress, progress));
        for (int[] segment : segments) {
            int steps = (segment[0] - from) / segment[1];
            if (progress <= at + steps) return from + (progress - at) * segment[1];
            at += steps;
            from = segment[0];
        }
        return maxKbps(pyrowave);
    }

    /** The nearest slider position to a bitrate. */
    public static int progress(int kbps) {
        return progress(kbps, false);
    }

    /** The nearest slider position to a bitrate, with optional PyroWave extended range up to 8 Gbps. */
    public static int progress(int kbps, boolean pyrowave) {
        int[][] segments = segments(pyrowave);
        kbps = Math.max(MIN_KBPS, Math.min(maxKbps(pyrowave), kbps));
        int at = 0, from = MIN_KBPS;
        for (int[] segment : segments) {
            if (kbps <= segment[0]) return at + Math.round((kbps - from) / (float) segment[1]);
            at += (segment[0] - from) / segment[1];
            from = segment[0];
        }
        return maxProgress(pyrowave);
    }

    /** The bitrate as the dialogs' fields take it, in Mbps. */
    static String mbpsText(int kbps) {
        return BigDecimal.valueOf(kbps, 3).stripTrailingZeros().toPlainString();
    }

    /** A modal dialog slider at {@code kbps} that syncs {@code field} without auto-submitting; the user confirms with OK or Cancel. */
    public static StepSlider create(Context context, EditText field, int kbps) {
        return create(context, field, kbps, false);
    }

    /** A modal dialog slider at {@code kbps} with optional PyroWave extended range up to 8 Gbps. */
    public static StepSlider create(Context context, EditText field, int kbps, boolean pyrowave) {
        StepSlider bar = new StepSlider(context);
        bar.setMax(maxProgress(pyrowave));
        bar.setPosition(progress(kbps, pyrowave));
        bar.setKeyStep(1);
        String mbps = context.getString(com.limelight.R.string.suffix_seekbar_bitrate_mbps);
        bar.setPositionText(progress -> mbpsText(kbps(progress, pyrowave)) + " " + mbps);
        bar.setOnPositionChangeListener((slider, progress) -> field.setText(mbpsText(kbps(progress, pyrowave))));
        return bar;
    }

    /** A modal dialog slider at {@code kbps} that syncs {@code field}; {@code commit} is intentionally ignored so modal dialogs wait for OK. */
    public static StepSlider create(Context context, EditText field, int kbps, Runnable commit) {
        return create(context, field, kbps, false);
    }

    /**
     * A slider at {@code kbps} in the stream menu itself: {@code shown} hears each step in the text the menu shows, and
     * {@code commit} the bitrate once it settles. A rate {@code commit} could not send snaps the slider back to the one it answers.
     */
    public static StepSlider inline(Context context, int kbps, java.util.function.Consumer<String> shown, java.util.function.IntUnaryOperator commit) {
        return inline(context, kbps, false, shown, commit);
    }

    /** {@link #inline(Context, int, java.util.function.Consumer, java.util.function.IntUnaryOperator)} with optional PyroWave extended range. */
    public static StepSlider inline(Context context, int kbps, boolean pyrowave, java.util.function.Consumer<String> shown, java.util.function.IntUnaryOperator commit) {
        StepSlider bar = new StepSlider(context);
        bar.setMax(maxProgress(pyrowave));
        bar.setPosition(progress(kbps, pyrowave));
        bar.setKeyStep(1);
        bar.setPositionText(progress -> text(context, kbps(progress, pyrowave)));
        Settle settle = new Settle(chosen -> shown.accept(text(context, chosen)), () -> {
            int chosen = kbps(bar.getPosition(), pyrowave);
            int applied = commit.applyAsInt(chosen);
            if (applied != chosen && !closed(bar)) {
                bar.setPosition(progress(applied, pyrowave));
                shown.accept(text(context, applied));
            }
        }, new Handler(Looper.getMainLooper()), pyrowave);
        bar.setOnPositionChangeListener(settle);
        bar.addOnSliderTouchListener(settle);
        return bar;
    }

    /**
     * Moves a bitrate slider for the app (the stream's number changed), dropping a settle still waiting for the
     * player's last move: only a position the player set is ever sent.
     */
    public static void moveTo(StepSlider bar, int kbps) {
        moveTo(bar, kbps, bar.getMax() > MAX_PROGRESS);
    }

    /** {@link #moveTo(StepSlider, int)} with explicit PyroWave extended range flag. */
    public static void moveTo(StepSlider bar, int kbps, boolean pyrowave) {
        if (bar.positionChangeListener() instanceof Settle settle) settle.cancel();
        bar.setPosition(progress(kbps, pyrowave));
    }

    /** A previous answer must not move a newer step still under the player's finger or D-pad. */
    static boolean editing(StepSlider bar) {
        return bar.positionChangeListener() instanceof Settle settle && (settle.pending || settle.tracking);
    }

    /** Sends a step that still waits to settle now, for what shows it is about to go. False with none. */
    static boolean flush(StepSlider bar) {
        return bar.positionChangeListener() instanceof Settle settle && settle.flush();
    }

    /** The slider's page is gone: a step still waiting is dropped, and nothing of it is sent or shown any more. */
    static void close(StepSlider bar) {
        if (bar.positionChangeListener() instanceof Settle settle) settle.close();
    }

    private static boolean closed(StepSlider bar) {
        return bar.positionChangeListener() instanceof Settle settle && settle.closed;
    }

    /** Ends a slider at this device's limit for mobile data; 0 leaves it as it is. */
    public static void limit(StepSlider bar, int limitKbps) {
        if (limitKbps <= 0) return;
        bar.setMax(Math.min(bar.getMax(), progress(limitKbps, bar.getMax() > MAX_PROGRESS)));
        bar.setKeyStep(1);
    }

    /** What the bitrate's editors say about that limit; null without one. */
    public static String limitText(Context context, int limitKbps) {
        return limitKbps <= 0 ? null
                : context.getString(com.limelight.R.string.title_mobile_bitrate) + ": " + text(context, limitKbps);
    }

    /** A bitrate as the menu shows it, {@code 80 Mbps}. */
    public static String text(Context context, int kbps) {
        return mbpsText(kbps) + " " + context.getString(com.limelight.R.string.suffix_seekbar_bitrate_mbps);
    }

    /**
     * D-pad Up and Down on a one-line number field move the focus to the row above or below, like on
     * the slider, rather than first moving the text cursor to an end of the field (nightjar #65).
     */
    public static void moveFocusOnUpDown(EditText field) {
        field.setOnKeyListener((view, keyCode, event) -> {
            if ((keyCode != KeyEvent.KEYCODE_DPAD_UP && keyCode != KeyEvent.KEYCODE_DPAD_DOWN) ||
                    !event.hasNoModifiers()) return false;
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                View next = keyCode == KeyEvent.KEYCODE_DPAD_UP ? view.focusSearch(View.FOCUS_UP) :
                        view.focusSearch(View.FOCUS_DOWN);
                if (next != null) next.requestFocus();
            }
            return true;
        });
    }

    static final class Settle implements StepSlider.OnPositionChangeListener, Slider.OnSliderTouchListener {
        private final java.util.function.IntConsumer chosen;
        private final Handler handler;
        private final Runnable settled;
        private final boolean pyrowave;
        private boolean tracking, pending, closed;

        Settle(EditText field, Runnable commit, Handler handler) {
            this(kbps -> field.setText(mbpsText(kbps)), commit, handler, false);
        }

        Settle(java.util.function.IntConsumer chosen, Runnable commit, Handler handler, boolean pyrowave) {
            this.chosen = chosen;
            this.handler = handler;
            this.pyrowave = pyrowave;
            this.settled = () -> {
                if (!pending) return;
                pending = false;
                commit.run();
            };
        }

        // The app moved the slider: a settle still waiting is dropped.
        void cancel() {
            pending = false;
            handler.removeCallbacks(settled);
        }

        boolean flush() {
            handler.removeCallbacks(settled);
            if (!pending) return false;
            settled.run();
            return true;
        }

        void close() {
            closed = true;
            cancel();
        }

        // Only the user's own changes arrive here.
        @Override
        public void onPositionChanged(StepSlider bar, int progress) {
            if (closed) return;
            chosen.accept(kbps(progress, pyrowave));
            pending = true;
            handler.removeCallbacks(settled);
            if (!tracking) handler.postDelayed(settled, SETTLE_MS);
        }

        @Override
        public void onStartTrackingTouch(Slider bar) {
            tracking = true;
            handler.removeCallbacks(settled);
        }

        @Override
        public void onStopTrackingTouch(Slider bar) {
            tracking = false;
            handler.removeCallbacks(settled);
            settled.run();
        }
    }
}
