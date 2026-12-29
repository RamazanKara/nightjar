/**
 * 8-sector radial quick wheel overlay rendered over the stream when holding Start.
 *
 * <p>Inspired by Moonlight V+'s Start-hold wheel overlay (qiin2333/moonlight-vplus, GPL-3.0).
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.text.TextPaint;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;

import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.binding.input.StartRadialWheelState;
import com.limelight.binding.input.WheelSlots;

import java.util.Locale;

/**
 * Draws the 8-sector radial quick wheel, the pointed-at sector, center cancel hub,
 * and 2-second cancelable disconnect confirmation countdown ring.
 */
public final class RadialQuickWheelView extends View {
    /** Touch interaction callback when a user taps a sector or cancels via touch. */
    public interface Listener {
        void onTouchSelectSector(int sectorIndex);
        void onTouchCancel();
    }

    private static final float SWEEP_DEG = 360f / StartRadialWheelState.SECTOR_COUNT;
    private static final float GAP_DEG = 2.6f;
    /** What cannot be done now stands back this far. */
    private static final float DISABLED = 0.45f;

    private final Paint scrimPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorDisabledFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorSelectedFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorDangerSelectedFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sectorAccentArcPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hubFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hubStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint countdownTrackPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint countdownArcPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint labelPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint disabledLabelPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint selectedLabelPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint dangerSelectedLabelPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint hubTitlePaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint hubSubPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);

    private boolean highContrast;
    private float density;

    private final RectF outerOval = new RectF();
    private final RectF innerOval = new RectF();
    private final RectF hubOval = new RectF();
    private final Path sectorPath = new Path();

    private final String[] labels = new String[StartRadialWheelState.SECTOR_COUNT];
    private final boolean[] enabled = new boolean[StartRadialWheelState.SECTOR_COUNT];
    /** The places that end the stream or the game: red, and counted down. */
    private final boolean[] danger = new boolean[StartRadialWheelState.SECTOR_COUNT];
    /** In the settings: no scrim, and the hub only names the place. */
    private boolean editing;
    /** Whether Guide (rather than Start) is the button held to open the wheel. */
    private boolean holdGuide;
    private int selectedSector = StartRadialWheelState.SECTOR_NONE;
    private boolean disconnectCountdown;
    private long disconnectRemainingMs;
    private float disconnectProgress;
    private Listener listener;

    private float centerX;
    private float centerY;
    private float outerRadius;
    private float innerRadius;
    private float hubRadius;

    public RadialQuickWheelView(Context context) {
        this(context, null);
    }

    public RadialQuickWheelView(Context context, AttributeSet attrs) {
        this(context, attrs, 0);
    }

    public RadialQuickWheelView(Context context, AttributeSet attrs, int defStyleAttr) {
        super(context, attrs, defStyleAttr);
        density = context.getResources().getDisplayMetrics().density;

        scrimPaint.setStyle(Paint.Style.FILL);
        sectorFillPaint.setStyle(Paint.Style.FILL);
        sectorDisabledFillPaint.setStyle(Paint.Style.FILL);
        sectorSelectedFillPaint.setStyle(Paint.Style.FILL);
        sectorDangerSelectedFillPaint.setStyle(Paint.Style.FILL);
        sectorStrokePaint.setStyle(Paint.Style.STROKE);
        sectorAccentArcPaint.setStyle(Paint.Style.STROKE);
        sectorAccentArcPaint.setStrokeCap(Paint.Cap.ROUND);
        hubFillPaint.setStyle(Paint.Style.FILL);
        hubStrokePaint.setStyle(Paint.Style.STROKE);
        countdownTrackPaint.setStyle(Paint.Style.STROKE);
        countdownArcPaint.setStyle(Paint.Style.STROKE);
        countdownArcPaint.setStrokeCap(Paint.Cap.ROUND);

        Typeface regular = AppTheme.face(context);
        Typeface bold = AppTheme.boldFace(context);
        labelPaint.setTextAlign(Paint.Align.CENTER);
        labelPaint.setTypeface(regular);

        disabledLabelPaint.setTextAlign(Paint.Align.CENTER);
        disabledLabelPaint.setTypeface(regular);

        selectedLabelPaint.setTextAlign(Paint.Align.CENTER);
        selectedLabelPaint.setTypeface(bold);

        dangerSelectedLabelPaint.setTextAlign(Paint.Align.CENTER);
        dangerSelectedLabelPaint.setTypeface(bold);

        hubTitlePaint.setTextAlign(Paint.Align.CENTER);
        hubTitlePaint.setTypeface(bold);

        hubSubPaint.setTextAlign(Paint.Align.CENTER);
        hubSubPaint.setTypeface(regular);

        java.util.Arrays.fill(enabled, true);
        applyThemeColors();
        refreshDefaultLabels(false, true, false);
        setClickable(true);
        setFocusable(false);
    }

    private void applyThemeColors() {
        Context ctx = getContext();
        density = ctx.getResources().getDisplayMetrics().density;
        highContrast = AppTheme.isHighContrast(ctx);
        if (highContrast) {
            int hcMoon = ContextCompat.getColor(ctx, R.color.nj_hc_color_moon);
            int hcRim = ContextCompat.getColor(ctx, R.color.nj_hc_color_rim);
            scrimPaint.setColor(0xCC000000);
            sectorFillPaint.setColor(Color.BLACK);
            sectorDisabledFillPaint.setColor(0xFF141414);
            sectorSelectedFillPaint.setColor(hcMoon);
            // Deep crimson gives >= 7.8:1 contrast with pure white ink in High Contrast mode.
            sectorDangerSelectedFillPaint.setColor(0xFF8C1D18);
            sectorStrokePaint.setColor(hcRim);
            sectorStrokePaint.setStrokeWidth(Math.max(2f, 2f * density));
            sectorAccentArcPaint.setColor(Color.WHITE);
            sectorAccentArcPaint.setStrokeWidth(Math.max(3f, 3.5f * density));
            hubFillPaint.setColor(Color.BLACK);
            hubStrokePaint.setColor(Color.WHITE);
            hubStrokePaint.setStrokeWidth(Math.max(2f, 2.5f * density));
            countdownTrackPaint.setColor(0x66FFFFFF);
            countdownTrackPaint.setStrokeWidth(Math.max(3f, 4.5f * density));
            countdownArcPaint.setColor(hcMoon);
            countdownArcPaint.setStrokeWidth(Math.max(3f, 4.5f * density));
            labelPaint.setColor(Color.WHITE);
            disabledLabelPaint.setColor(0xFF9E9E9E);
            selectedLabelPaint.setColor(Color.BLACK);
            dangerSelectedLabelPaint.setColor(Color.WHITE);
            hubTitlePaint.setColor(Color.WHITE);
            hubSubPaint.setColor(Color.WHITE);
        } else {
            int ink = ContextCompat.getColor(ctx, R.color.nj_surface_control_center_label);
            int moonInk = ContextCompat.getColor(ctx, R.color.nj_color_moon_ink);
            scrimPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_scrim));
            sectorFillPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_fill));
            sectorDisabledFillPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_rail_fill));
            sectorSelectedFillPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_color_moon));
            sectorDangerSelectedFillPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_color_danger_fill));
            sectorStrokePaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_rim_top));
            sectorStrokePaint.setStrokeWidth(Math.max(1f, density));
            sectorAccentArcPaint.setColor(moonInk);
            sectorAccentArcPaint.setStrokeWidth(Math.max(2f, 3f * density));
            hubFillPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_fill));
            hubStrokePaint.setStrokeWidth(Math.max(1.5f, 2f * density));
            countdownTrackPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_card_fill));
            countdownTrackPaint.setStrokeWidth(Math.max(3f, 4.5f * density));
            countdownArcPaint.setColor(moonInk);
            countdownArcPaint.setStrokeWidth(Math.max(3f, 4.5f * density));
            labelPaint.setColor(ink);
            disabledLabelPaint.setColor(androidx.core.graphics.ColorUtils.setAlphaComponent(ink, Math.round(255 * DISABLED)));
            selectedLabelPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_color_on_moon));
            dangerSelectedLabelPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_color_on_danger_fill));
            hubTitlePaint.setColor(ink);
            hubSubPaint.setColor(ContextCompat.getColor(ctx, R.color.nj_surface_control_center_label_secondary));
        }
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        applyThemeColors();
    }

    @Override
    protected void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        applyThemeColors();
        updateGeometry(getWidth(), getHeight());
        invalidate();
    }

    public void setListener(Listener listener) {
        this.listener = listener;
    }

    /** Updates localized sector labels and availability for Desktop-parity 8 sectors. */
    public void refreshDefaultLabels(boolean screenshotAvailable, boolean dvrAvailable,
                                     boolean micAvailable, boolean micMuted) {
        Context ctx = getContext();
        for (StartRadialWheelState.Sector sector : StartRadialWheelState.Sector.values()) {
            labels[sector.index] = ctx.getString(actionLabel(sector, micMuted));
            danger[sector.index] = sector == StartRadialWheelState.Sector.DISCONNECT;
        }

        enabled[StartRadialWheelState.Sector.CONTROL_CENTER.index] = true;
        enabled[StartRadialWheelState.Sector.MOUSE_EMULATION.index] = true;
        enabled[StartRadialWheelState.Sector.KEYBOARD.index] = true;
        enabled[StartRadialWheelState.Sector.HUD_CYCLE.index] = true;
        enabled[StartRadialWheelState.Sector.SCREENSHOT.index] = screenshotAvailable;
        enabled[StartRadialWheelState.Sector.SAVE_CLIP.index] = dvrAvailable;
        enabled[StartRadialWheelState.Sector.MIC_MUTE.index] = micAvailable;
        enabled[StartRadialWheelState.Sector.DISCONNECT.index] = true;
        updateAccessibilityDescription();
        invalidate();
    }

    private static int actionLabel(StartRadialWheelState.Sector sector, boolean micMuted) {
        switch (sector) {
            case CONTROL_CENTER: return R.string.radial_wheel_control_center;
            case MOUSE_EMULATION: return R.string.radial_wheel_mouse;
            case KEYBOARD: return R.string.radial_wheel_keyboard;
            case HUD_CYCLE: return R.string.radial_wheel_hud;
            case SCREENSHOT: return R.string.radial_wheel_screenshot;
            case SAVE_CLIP: return R.string.radial_wheel_save_clip;
            case MIC_MUTE: return micMuted ? R.string.radial_wheel_mic_unmute : R.string.radial_wheel_mic_mute;
            default: return R.string.radial_wheel_disconnect;
        }
    }

    /** What a place says, as the wheel shows it: a wheel action's label may hold its own line break. */
    public static String label(Context context, WheelSlots.Seat seat, boolean micMuted) {
        switch (seat.kind) {
            case ACTION: return context.getString(actionLabel(seat.action, micMuted));
            case TILE: {
                int tile = StreamMenuCatalog.tileLabel(seat.name);
                return tile == 0 ? seat.name : context.getString(tile);
            }
            case KEYS: return context.getString(StreamMenu.builtInLabel(seat.id));
            case SHORTCUT: return seat.name;
            default: return "";
        }
    }

    /** Shows the player's own places, clockwise from the top; {@code available} dims those that do nothing now. */
    public void showPlaces(WheelSlots.Seat[] places, boolean[] available, boolean micMuted) {
        showPlaces(places, available, micMuted, false);
    }

    /** A game's saved quit-on-leave choice also changes the spoken name during the countdown. */
    public void showPlaces(WheelSlots.Seat[] places, boolean[] available, boolean micMuted, boolean quitsOnLeave) {
        for (int i = 0; i < labels.length; i++) {
            labels[i] = quitsOnLeave && places[i].action == StartRadialWheelState.Sector.DISCONNECT
                    ? getContext().getString(R.string.stream_quit_game) : label(getContext(), places[i], micMuted);
            enabled[i] = available[i];
            danger[i] = places[i].countdown;
        }
        updateAccessibilityDescription();
        invalidate();
    }

    /** Sets whether Guide (true) or Start (false) is held to open the wheel, updating the hub release hint. */
    public void setHoldButton(boolean useGuide) {
        if (this.holdGuide != useGuide) {
            this.holdGuide = useGuide;
            invalidate();
        }
    }

    /** Draws the wheel as a picture for the settings: every place can be tapped, and nothing runs. */
    public void setEditing(boolean editing) {
        this.editing = editing;
        invalidate();
    }

    /** What the hub and TalkBack call a place: an empty one has no label of its own. */
    private String spoken(int sector) {
        return labels[sector].isEmpty() ? getContext().getString(R.string.controller_mapping_disabled) : labels[sector];
    }

    /** Convenience overload deriving screenshot availability from {@link com.limelight.StreamScreenshot#isSupported()}. */
    public void refreshDefaultLabels(boolean dvrAvailable, boolean micAvailable, boolean micMuted) {
        refreshDefaultLabels(com.limelight.StreamScreenshot.isSupported(), dvrAvailable, micAvailable, micMuted);
    }

    /** Convenience overload assuming microphone mute is available. */
    public void refreshDefaultLabels(boolean dvrAvailable, boolean micMuted) {
        refreshDefaultLabels(dvrAvailable, true, micMuted);
    }

    /** Whether sector {@code sector} is currently available to invoke. */
    public boolean isSectorEnabled(int sector) {
        return sector >= 0 && sector < enabled.length && enabled[sector];
    }

    public void setSelectedSector(int sector) {
        if (this.selectedSector != sector || this.disconnectCountdown) {
            this.selectedSector = sector;
            this.disconnectCountdown = false;
            updateAccessibilityDescription();
            invalidate();
        }
    }

    public void setDisconnectCountdown(boolean active, long remainingMs, float progress) {
        setDisconnectCountdown(StartRadialWheelState.Sector.DISCONNECT.index, active, remainingMs, progress);
    }

    /** The countdown of the way out in {@code place}. */
    public void setDisconnectCountdown(int place, boolean active, long remainingMs, float progress) {
        this.disconnectCountdown = active;
        this.disconnectRemainingMs = Math.max(0L, remainingMs);
        this.disconnectProgress = Math.max(0f, Math.min(1f, progress));
        if (active) {
            this.selectedSector = place;
        }
        updateAccessibilityDescription();
        invalidate();
    }

    private void updateAccessibilityDescription() {
        if (disconnectCountdown) {
            String seconds = String.format(Locale.getDefault(), "%.1fs", disconnectRemainingMs / 1000f);
            setContentDescription(spoken(selectedSector) + ", " + seconds);
        } else if (selectedSector >= 0 && selectedSector < labels.length) {
            String desc = spoken(selectedSector);
            if (!enabled[selectedSector] && !labels[selectedSector].isEmpty()) {
                desc = desc + ", " + getContext().getString(R.string.radial_wheel_unavailable);
            }
            setContentDescription(desc);
        } else {
            setContentDescription(getContext().getString(R.string.radial_wheel_cancel));
        }
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        updateGeometry(w, h);
    }

    private void updateGeometry(int w, int h) {
        int padL = getPaddingLeft();
        int padT = getPaddingTop();
        int padR = getPaddingRight();
        int padB = getPaddingBottom();
        float availW = Math.max(0f, w - padL - padR);
        float availH = Math.max(0f, h - padT - padB);
        centerX = padL + availW * 0.5f;
        centerY = padT + availH * 0.5f;
        float minDim = Math.min(availW, availH);
        float maxDiameter = Math.min(minDim * 0.84f, 380f * density);
        float floorRadius = Math.min(96f * density, minDim * 0.45f);
        outerRadius = Math.max(floorRadius, maxDiameter * 0.5f);
        innerRadius = outerRadius * 0.42f;
        hubRadius = innerRadius * 0.88f;

        outerOval.set(centerX - outerRadius, centerY - outerRadius, centerX + outerRadius, centerY + outerRadius);
        innerOval.set(centerX - innerRadius, centerY - innerRadius, centerX + innerRadius, centerY + innerRadius);
        hubOval.set(centerX - hubRadius, centerY - hubRadius, centerX + hubRadius, centerY + hubRadius);

        float fontScale = Math.max(1f, Math.min(1.45f, getResources().getConfiguration().fontScale));
        float baseText = Math.max(10f * density, outerRadius * 0.082f) * fontScale;
        labelPaint.setTextSize(baseText);
        disabledLabelPaint.setTextSize(baseText);
        selectedLabelPaint.setTextSize(baseText * 1.05f);
        dangerSelectedLabelPaint.setTextSize(baseText * 1.05f);
        hubTitlePaint.setTextSize(Math.max(12f * density, outerRadius * 0.098f) * fontScale);
        hubSubPaint.setTextSize(Math.max(10f * density, outerRadius * 0.074f) * fontScale);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (!editing) canvas.drawRect(0, 0, getWidth(), getHeight(), scrimPaint);

        if (outerRadius <= 0f) {
            return;
        }

        float textRadius = (innerRadius + outerRadius) * 0.53f;
        float sectorTextMaxWidth = Math.max(24f * density, textRadius * 0.68f);
        float hubTextMaxWidth = Math.max(24f * density, hubRadius * 1.65f);
        for (int i = 0; i < StartRadialWheelState.SECTOR_COUNT; i++) {
            // Canvas 0 deg is East (3 o'clock); North (sector 0) is -90 deg.
            float centerDeg = -90f + i * SWEEP_DEG;
            float startDeg = centerDeg - (SWEEP_DEG * 0.5f) + (GAP_DEG * 0.5f);
            float sweep = SWEEP_DEG - GAP_DEG;
            boolean sectorEnabled = enabled[i];
            boolean selected = (i == selectedSector);
            boolean danger = this.danger[i];

            sectorPath.reset();
            sectorPath.arcTo(outerOval, startDeg, sweep, true);
            sectorPath.arcTo(innerOval, startDeg + sweep, -sweep, false);
            sectorPath.close();

            Paint fill = !sectorEnabled
                    ? sectorDisabledFillPaint
                    : selected
                    ? (danger ? sectorDangerSelectedFillPaint : sectorSelectedFillPaint)
                    : sectorFillPaint;
            canvas.drawPath(sectorPath, fill);
            canvas.drawPath(sectorPath, sectorStrokePaint);

            if (selected && sectorEnabled) {
                canvas.drawArc(outerOval, startDeg + 2f, sweep - 4f, false, sectorAccentArcPaint);
            }

            double rad = Math.toRadians(centerDeg);
            // Words lie flat: in the left and right slice they fill the ring from side to side and stand in its middle.
            boolean across = Math.abs(Math.cos(rad)) > .99;
            float from = across ? (innerRadius + outerRadius) * 0.5f : textRadius;
            float lx = centerX + (float) Math.cos(rad) * from;
            float ly = centerY + (float) Math.sin(rad) * from;
            TextPaint textPaint = !sectorEnabled
                    ? disabledLabelPaint
                    : selected
                    ? (danger ? dangerSelectedLabelPaint : selectedLabelPaint)
                    : labelPaint;
            drawFittedMultiline(canvas, labels[i], lx, ly, sectorTextMaxWidth, 2, textPaint, 8.5f * density);
        }

        // Center hub
        canvas.drawCircle(centerX, centerY, hubRadius, hubFillPaint);
        if (disconnectCountdown) {
            canvas.drawOval(hubOval, countdownTrackPaint);
            float remainingSweep = 360f * (1f - disconnectProgress);
            canvas.drawArc(hubOval, -90f, remainingSweep, false, countdownArcPaint);

            String seconds = String.format(Locale.getDefault(), "%.1fs", disconnectRemainingMs / 1000f);
            drawFittedMultiline(canvas, seconds, centerX, centerY - hubSubPaint.getTextSize() * 0.55f,
                    hubTextMaxWidth, 1, hubTitlePaint, 10f * density);
            drawFittedMultiline(canvas, getContext().getString(R.string.radial_wheel_disconnect_cancel_hint),
                    centerX, centerY + hubSubPaint.getTextSize() * 0.95f, hubTextMaxWidth, 2, hubSubPaint, 8.5f * density);
        } else {
            if (!highContrast) {
                hubStrokePaint.setColor(ContextCompat.getColor(getContext(), selectedSector == StartRadialWheelState.SECTOR_NONE
                        ? R.color.nj_color_moon_ink : R.color.nj_surface_control_center_card_fill));
            }
            canvas.drawCircle(centerX, centerY, hubRadius, hubStrokePaint);
            String title = selectedSector >= 0 && selectedSector < labels.length
                    ? spoken(selectedSector)
                    : editing ? "" : getContext().getString(R.string.radial_wheel_cancel);
            String sub = editing || (selectedSector >= 0 && labels[selectedSector].isEmpty()) ? "" : selectedSector >= 0
                    ? getContext().getString(isSectorEnabled(selectedSector)
                            ? (holdGuide ? R.string.radial_wheel_release_guide : R.string.radial_wheel_release_to_run)
                            : R.string.radial_wheel_unavailable)
                    : getContext().getString(R.string.radial_wheel_flick_hint);
            drawFittedMultiline(canvas, title, centerX, centerY - hubSubPaint.getTextSize() * 0.5f,
                    hubTextMaxWidth, 2, hubTitlePaint, 9.5f * density);
            drawFittedMultiline(canvas, sub, centerX, centerY + hubSubPaint.getTextSize() * 1.15f,
                    hubTextMaxWidth, 1, hubSubPaint, 8.5f * density);
        }
    }

    private static void drawCenteredText(Canvas canvas, CharSequence text, float x, float y, Paint paint) {
        if (text == null || text.length() == 0) return;
        Paint.FontMetrics fm = paint.getFontMetrics();
        float baseline = y - (fm.ascent + fm.descent) * 0.5f;
        canvas.drawText(text, 0, text.length(), x, baseline, paint);
    }

    /**
     * Fits localized/German/CJK/2.0x labels inside {@code maxWidth}: splits explicit newlines or wraps into
     * up to {@code maxLines}, scales down smoothly to {@code minTextSizePx} before ellipsizing as a last resort.
     */
    private static void drawFittedMultiline(Canvas canvas, String text, float x, float y,
                                            float maxWidth, int maxLines, TextPaint paint, float minTextSizePx) {
        if (text == null || text.isEmpty() || maxWidth <= 0f) return;
        float savedSize = paint.getTextSize();
        try {
            String[] lines = wrapForRadial(text, maxWidth, maxLines, paint);
            float widest = widest(lines, paint);
            if (widest > maxWidth && widest > 0f) {
                float scaled = Math.max(minTextSizePx, savedSize * (maxWidth / widest));
                paint.setTextSize(scaled);
                // Letters are rounded to whole pixels, so the scaled line can still be a little too wide.
                while (scaled > minTextSizePx && widest(lines, paint) > maxWidth) {
                    scaled = Math.max(minTextSizePx, scaled - 0.5f);
                    paint.setTextSize(scaled);
                }
            }
            float lineHeight = paint.getFontSpacing() * 0.92f;
            float startY = y - (lines.length - 1) * lineHeight * 0.5f;
            for (int i = 0; i < lines.length; i++) {
                CharSequence fitted = paint.measureText(lines[i]) > maxWidth
                        ? TextUtils.ellipsize(lines[i], paint, maxWidth, TextUtils.TruncateAt.END)
                        : lines[i];
                drawCenteredText(canvas, fitted, x, startY + i * lineHeight, paint);
            }
        } finally {
            paint.setTextSize(savedSize);
        }
    }

    private static float widest(String[] lines, Paint paint) {
        float widest = 0f;
        for (String line : lines) widest = Math.max(widest, paint.measureText(line));
        return widest;
    }

    private static String[] wrapForRadial(String text, float maxWidth, int maxLines, Paint paint) {
        if (text.indexOf('\n') >= 0) {
            String[] raw = text.split("\n");
            if (raw.length <= maxLines) return raw;
            String[] capped = new String[maxLines];
            System.arraycopy(raw, 0, capped, 0, maxLines - 1);
            StringBuilder tail = new StringBuilder(raw[maxLines - 1]);
            for (int i = maxLines; i < raw.length; i++) tail.append(' ').append(raw[i]);
            capped[maxLines - 1] = tail.toString();
            return capped;
        }
        if (maxLines <= 1 || paint.measureText(text) <= maxWidth) {
            return new String[]{text};
        }
        int bestSplit = -1;
        float bestMax = Float.MAX_VALUE;
        for (int i = 1; i < text.length() - 1; i++) {
            char c = text.charAt(i);
            if (c == ' ' || c == '-' || c == '/') {
                String a = c == ' ' ? text.substring(0, i) : text.substring(0, i + 1);
                String b = text.substring(i + 1).trim();
                if (a.isEmpty() || b.isEmpty()) continue;
                float widest = Math.max(paint.measureText(a), paint.measureText(b));
                if (widest < bestMax) {
                    bestMax = widest;
                    bestSplit = i;
                }
            }
        }
        if (bestSplit > 0) {
            char c = text.charAt(bestSplit);
            String a = c == ' ' ? text.substring(0, bestSplit) : text.substring(0, bestSplit + 1);
            String b = text.substring(bestSplit + 1).trim();
            return new String[]{a, b};
        }
        // Long unspaced German/CJK strings: split near the midpoint when two lines significantly reduce overflow.
        if (text.length() >= 6 && paint.measureText(text) > maxWidth * 1.35f) {
            int mid = text.length() / 2;
            return new String[]{text.substring(0, mid), text.substring(mid)};
        }
        return new String[]{text};
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (getVisibility() != VISIBLE) {
            return false;
        }
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            if (disconnectCountdown) {
                if (listener != null) listener.onTouchCancel();
                return true;
            }
            updateTouchHighlight(event.getX(), event.getY());
            return true;
        }
        if (action == MotionEvent.ACTION_MOVE) {
            if (!disconnectCountdown) {
                updateTouchHighlight(event.getX(), event.getY());
            }
            return true;
        }
        if (action == MotionEvent.ACTION_CANCEL) {
            if (!disconnectCountdown && selectedSector != StartRadialWheelState.SECTOR_NONE) {
                selectedSector = StartRadialWheelState.SECTOR_NONE;
                updateAccessibilityDescription();
                invalidate();
            }
            return true;
        }
        if (action == MotionEvent.ACTION_UP) {
            if (disconnectCountdown) {
                return true;
            }
            int hit = hitTestSector(event.getX(), event.getY());
            if (listener != null) {
                if (hit >= 0 && isSectorEnabled(hit)) {
                    listener.onTouchSelectSector(hit);
                } else if (hit < 0) {
                    listener.onTouchCancel();
                }
            }
            return true;
        }
        return true;
    }

    private void updateTouchHighlight(float x, float y) {
        int hit = hitTestSector(x, y);
        if (hit != selectedSector) {
            selectedSector = hit;
            if (hit >= 0) {
                Haptics.feedback(this, Haptics.Event.FOCUS_TICK);
            }
            updateAccessibilityDescription();
            invalidate();
        }
    }

    private int hitTestSector(float x, float y) {
        float dx = x - centerX;
        float dy = y - centerY;
        float dist = (float) Math.hypot(dx, dy);
        if (dist < innerRadius || dist > outerRadius * 1.15f) {
            return StartRadialWheelState.SECTOR_NONE;
        }
        return StartRadialWheelState.sectorFromVector(dx, dy);
    }
}
