/**
 * Interactive 3-step display HDR calibration flow (minimum luminance / black floor, 10% window
 * peak luminance, and full-frame sustained luminance). Navigable by TV remote D-pad, gamepad,
 * keyboard, and touch; saves the measured luminance volume per display for Rubylight HDR streaming.
 */
package com.limelight;

import android.content.Context;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AppCompatActivity;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.binding.video.HdrDisplayDiagnostics;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamScreen;
import com.limelight.ui.DpadEchoFilter;
import com.limelight.ui.HdrCalibrationPatternView;
import com.limelight.ui.HdrCalibrationSurfaceView;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.HdrCalibrationStore;
import com.limelight.utils.UiHelper;

import java.util.Locale;

public class HdrCalibrationActivity extends AppCompatActivity {
    private static final float STICK_THRESHOLD = 0.6f;
    private static final float STICK_RELEASE = 0.3f;
    private static final int COARSE_REPEAT_THRESHOLD = 6;

    private final DpadEchoFilter dpadEchoes = new DpadEchoFilter();

    private View rootContainer;
    private HdrCalibrationSurfaceView hdrSurfaceView;
    private HdrCalibrationPatternView patternView;
    private View hudCard;
    private TextView stepBadge;
    private TextView displayBadge;
    private TextView stepTitle;
    private TextView sdrNotice;
    private TextView stepHint;
    private TextView valueReadout;
    private TextView pqReadout;
    private TextView summaryReadout;
    private SeekBar valueSlider;
    private Button btnCoarseDown;
    private Button btnFineDown;
    private Button btnFineUp;
    private Button btnCoarseUp;
    private Button btnBack;
    private Button btnReset;
    private Button btnEnterValues;
    private Button btnClear;
    private Button btnNext;

    private String displayId = StreamScreen.BUILT_IN;
    private String displayLabel = "";
    private boolean hdrDisplaySupported;
    private boolean hdrSurfaceActive;
    private boolean hdrSurfaceFailed;
    private boolean hasSavedCalibration;
    private boolean updatingSlider;
    private int currentStep = HdrCalibrationStore.STEP_MIN_LUMINANCE;
    private HdrCalibrationStore.Volume volume = HdrCalibrationStore.Volume.DEFAULT;
    private HdrCalibrationStore.PatternState pattern;
    private int lastStickAxisX;

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(UiHelper.localeContext(base));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UiHelper.setLocale(this);
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams lp = getWindow().getAttributes();
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(lp);
        }
        hideSystemBars();

        setContentView(R.layout.hdr_calibration);

        rootContainer = findViewById(R.id.hdr_cal_root);
        hdrSurfaceView = findViewById(R.id.hdr_cal_surface);
        patternView = findViewById(R.id.hdr_cal_pattern);
        hudCard = findViewById(R.id.hdr_cal_hud);
        stepBadge = findViewById(R.id.hdr_cal_step_badge);
        displayBadge = findViewById(R.id.hdr_cal_display_badge);
        stepTitle = findViewById(R.id.hdr_cal_step_title);
        sdrNotice = findViewById(R.id.hdr_cal_sdr_notice);
        stepHint = findViewById(R.id.hdr_cal_step_hint);
        valueReadout = findViewById(R.id.hdr_cal_value_readout);
        pqReadout = findViewById(R.id.hdr_cal_pq_readout);
        summaryReadout = findViewById(R.id.hdr_cal_summary_readout);
        valueSlider = findViewById(R.id.hdr_cal_slider);
        btnCoarseDown = findViewById(R.id.hdr_cal_coarse_down);
        btnFineDown = findViewById(R.id.hdr_cal_fine_down);
        btnFineUp = findViewById(R.id.hdr_cal_fine_up);
        btnCoarseUp = findViewById(R.id.hdr_cal_coarse_up);
        btnBack = findViewById(R.id.hdr_cal_back);
        btnReset = findViewById(R.id.hdr_cal_reset);
        btnEnterValues = findViewById(R.id.hdr_cal_enter_values);
        btnClear = findViewById(R.id.hdr_cal_clear);
        btnNext = findViewById(R.id.hdr_cal_next);

        hdrSurfaceView.setHdrSurfaceListener(new HdrCalibrationSurfaceView.HdrSurfaceListener() {
            @Override
            public void onHdrSurfaceReady() {
                if (isDestroyed() || isFinishing() || !hdrDisplaySupported || hdrSurfaceFailed) {
                    return;
                }
                hdrSurfaceActive = true;
                patternView.setVisibility(View.GONE);
                updatePreviewNotice();
                updateWindowColorMode();
            }

            @Override
            public void onHdrSurfaceUnavailable(String reason) {
                hdrSurfaceActive = false;
                hdrSurfaceFailed = true;
                updateWindowColorMode();
                patternView.setHdrOutputEnabled(hdrDisplaySupported);
                patternView.setVisibility(View.VISIBLE);
                if (pattern != null) {
                    patternView.setPatternState(pattern);
                }
                updatePreviewNotice();
                hdrSurfaceView.post(() -> {
                    if (hdrSurfaceFailed && !isDestroyed()) {
                        hdrSurfaceView.setVisibility(View.GONE);
                    }
                });
            }
        });

        refreshDisplayContext(true);

        // A stop for a remote or a pad only while some of the words are out of sight: with the focus there, Up and Down scroll them.
        findViewById(R.id.hdr_cal_words).addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) ->
                v.setFocusable(v.canScrollVertically(1) || v.canScrollVertically(-1)));
        hudCard.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            int containerHeight = rootContainer != null ? rootContainer.getHeight() : patternView.getHeight();
            int insetPx = Math.max(0, containerHeight - hudCard.getTop());
            patternView.setHudBottomInsetPx(insetPx);
            hdrSurfaceView.setHudBottomInsetPx(insetPx);
        });
        ViewCompat.setOnApplyWindowInsetsListener(hudCard, (view, windowInsets) -> {
            Insets bars = windowInsets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            int base = getResources().getDimensionPixelSize(R.dimen.space_m);
            view.setPadding(base + bars.left, base, base + bars.right, base + bars.bottom);
            return windowInsets;
        });

        valueSlider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                if (!fromUser || updatingSlider || pattern == null) return;
                applyState(HdrCalibrationStore.setRaw(currentStep, volume, pattern.minRaw + progress));
            }

            @Override public void onStartTrackingTouch(SeekBar seekBar) {}
            @Override public void onStopTrackingTouch(SeekBar seekBar) {}
        });

        btnCoarseDown.setOnClickListener(v -> stepValue(-1, true));
        btnFineDown.setOnClickListener(v -> stepValue(-1, false));
        btnFineUp.setOnClickListener(v -> stepValue(1, false));
        btnCoarseUp.setOnClickListener(v -> stepValue(1, true));
        btnBack.setOnClickListener(v -> goBackOrCancel());
        btnReset.setOnClickListener(v -> resetCurrentStep());
        btnEnterValues.setOnClickListener(v -> showNumericInputDialog());
        valueReadout.setOnClickListener(v -> showNumericInputDialog());
        summaryReadout.setOnClickListener(v -> showNumericInputDialog());
        btnClear.setOnClickListener(v -> clearSavedCalibration());
        btnNext.setOnClickListener(v -> goNextOrSave());

        applyState(HdrCalibrationStore.pattern(currentStep, volume));
        valueSlider.requestFocus();
    }

    private void hideSystemBars() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_FULLSCREEN);
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        hideSystemBars();
        if (refreshDisplayContext(false)) {
            applyState(HdrCalibrationStore.pattern(currentStep, volume));
        }
    }

    /**
     * Refreshes the active display ID, label, and HDR capability (for example when a foldable
     * device folds or unfolds mid-calibration). Returns true if the active display identity
     * changed and saved calibration state was reloaded for the new panel.
     */
    private boolean refreshDisplayContext(boolean initialLoad) {
        StreamScreen screen = StreamScreen.of(this);
        String nextDisplayId = screen != null ? screen.id : StreamScreen.BUILT_IN;
        String nextDisplayLabel = screen != null ? screen.label(this) : getString(R.string.profiles_screen_built_in);
        boolean displayChanged = initialLoad || !nextDisplayId.equals(displayId);

        displayId = nextDisplayId;
        displayLabel = nextDisplayLabel;
        displayBadge.setText(displayLabel);

        hdrDisplaySupported = detectHdrDisplaySupport();
        if (displayChanged) {
            hdrSurfaceFailed = false;
        }
        updateWindowColorMode();
        boolean wantHdrSurface = hdrDisplaySupported && !hdrSurfaceFailed;
        if (wantHdrSurface) {
            hdrSurfaceView.setVisibility(View.VISIBLE);
            patternView.setHdrOutputEnabled(true);
            hdrSurfaceActive = hdrSurfaceActive && hdrSurfaceView.isHdrSurfaceActive();
            patternView.setVisibility(hdrSurfaceActive ? View.GONE : View.VISIBLE);
        } else {
            hdrSurfaceActive = false;
            hdrSurfaceView.setVisibility(View.GONE);
            patternView.setHdrOutputEnabled(hdrDisplaySupported);
            patternView.setVisibility(View.VISIBLE);
        }
        updatePreviewNotice();

        if (displayChanged) {
            HdrCalibrationStore.Volume saved = HdrCalibrationStore.get(this, displayId);
            hasSavedCalibration = saved != null;
            volume = saved != null ? saved : HdrCalibrationStore.Volume.DEFAULT;
        }
        return displayChanged;
    }

    /**
     * Selects window color mode for the active calibration renderer. On API 34+, {@code COLOR_MODE_HDR}
     * coordinates SDR HUD brightness alongside HDR content; on API 26–33, keep {@code COLOR_MODE_DEFAULT}
     * while the PQ {@link HdrCalibrationSurfaceView} drives HDR10 directly (avoiding blown-out HUD chrome) and enable
     * {@code COLOR_MODE_HDR} only when falling back to {@link HdrCalibrationPatternView}.
     */
    private void updateWindowColorMode() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        boolean wantWindowHdr = hdrDisplaySupported
                && (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE || hdrSurfaceFailed);
        getWindow().setColorMode(wantWindowHdr
                ? ActivityInfo.COLOR_MODE_HDR : ActivityInfo.COLOR_MODE_DEFAULT);
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) hideSystemBars();
        else dpadEchoes.reset();
    }

    @Override
    protected void onPause() {
        logCalibrationStep();
        dpadEchoes.reset();
        super.onPause();
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (dpadEchoes.drop(event)) return true;
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        boolean coarseRepeat = event.getRepeatCount() >= COARSE_REPEAT_THRESHOLD || event.isShiftPressed();
        boolean buttonFocused = isActionButtonFocused();
        switch (keyCode) {
            case KeyEvent.KEYCODE_DPAD_LEFT:
                if (!buttonFocused) {
                    stepValue(-1, coarseRepeat);
                    return true;
                }
                return super.onKeyDown(keyCode, event);
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                if (!buttonFocused) {
                    stepValue(1, coarseRepeat);
                    return true;
                }
                return super.onKeyDown(keyCode, event);
            case KeyEvent.KEYCODE_MINUS:
            case KeyEvent.KEYCODE_NUMPAD_SUBTRACT:
                stepValue(-1, coarseRepeat);
                return true;
            case KeyEvent.KEYCODE_PLUS:
            case KeyEvent.KEYCODE_EQUALS:
            case KeyEvent.KEYCODE_NUMPAD_ADD:
                stepValue(1, coarseRepeat);
                return true;
            case KeyEvent.KEYCODE_BUTTON_L1:
            case KeyEvent.KEYCODE_PAGE_DOWN:
                stepValue(-1, true);
                return true;
            case KeyEvent.KEYCODE_BUTTON_R1:
            case KeyEvent.KEYCODE_PAGE_UP:
                stepValue(1, true);
                return true;
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_ENTER:
            case KeyEvent.KEYCODE_NUMPAD_ENTER:
            case KeyEvent.KEYCODE_BUTTON_A:
                if (!buttonFocused) {
                    goNextOrSave();
                    return true;
                }
                return super.onKeyDown(keyCode, event);
            case KeyEvent.KEYCODE_BACK:
            case KeyEvent.KEYCODE_ESCAPE:
            case KeyEvent.KEYCODE_BUTTON_B:
                goBackOrCancel();
                return true;
            case KeyEvent.KEYCODE_BUTTON_X:
            case KeyEvent.KEYCODE_R:
                resetCurrentStep();
                return true;
            default:
                return super.onKeyDown(keyCode, event);
        }
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        if ((event.getSource() & InputDevice.SOURCE_JOYSTICK) != 0
                && event.getAction() == MotionEvent.ACTION_MOVE) {
            float axis = event.getAxisValue(MotionEvent.AXIS_X);
            if (Math.abs(axis) < STICK_RELEASE) {
                axis = event.getAxisValue(MotionEvent.AXIS_HAT_X);
            }
            int dir = axis >= STICK_THRESHOLD ? 1 : (axis <= -STICK_THRESHOLD ? -1 : 0);
            if (dir != 0 && dir != lastStickAxisX) {
                stepValue(dir, false);
                lastStickAxisX = dir;
                return true;
            }
            if (Math.abs(axis) < STICK_RELEASE) {
                lastStickAxisX = 0;
            }
        }
        return super.onGenericMotionEvent(event);
    }

    private boolean isActionButtonFocused() {
        View focused = getCurrentFocus();
        return focused == btnCoarseDown || focused == btnFineDown
                || focused == btnFineUp || focused == btnCoarseUp
                || focused == btnBack || focused == btnReset
                || focused == btnEnterValues || focused == btnClear || focused == btnNext;
    }

    private boolean detectHdrDisplaySupport() {
        Display display = PreferenceConfiguration.activeDisplay(this);
        // The calibration surface always draws HDR10 PQ, even on a host that can stream HLG.
        return display != null && HdrPolicy.hasHdr10(HdrPolicy.displayHdrTypes(display));
    }

    private void updatePreviewNotice() {
        // While EGL is starting the fallback view may briefly be visible. Wait for the probe
        // before reporting a failure, then follow the renderer actually drawing the pattern.
        boolean preview = !hdrDisplaySupported || (hdrSurfaceFailed && !patternView.hasHdrSwatches());
        sdrNotice.setVisibility(preview ? View.VISIBLE : View.GONE);
    }

    /** Capture the displayed levels on leaving each step, including a test cancelled without saving. */
    private void logCalibrationStep() {
        if (pattern == null) return;
        String renderer = hdrSurfaceActive && hdrSurfaceView.isHdrSurfaceActive() ? "EGL PQ"
                : patternView.getVisibility() != View.VISIBLE ? "no surface"
                : patternView.hasHdrSwatches() ? "F16" : "SDR preview";
        HdrDisplayDiagnostics diagnostics = new HdrDisplayDiagnostics();
        Display display = PreferenceConfiguration.activeDisplay(this);
        diagnostics.sample(display, getWindow());
        LimeLog.info("HDR calibration step " + (pattern.step + 1) + " " + renderer
                + ", requested " + volume.summary() + ", PQ " + pattern.outerPatch.pq10
                + "/" + pattern.innerTarget.pq10 + ", " + diagnostics.summary(display));
    }

    void stepValue(int delta, boolean coarse) {
        applyState(HdrCalibrationStore.step(currentStep, volume, delta, coarse));
    }

    void resetCurrentStep() {
        applyState(HdrCalibrationStore.resetStep(currentStep, volume));
    }

    void goNextOrSave() {
        if (currentStep < HdrCalibrationStore.STEP_MAX_FULL_FRAME) {
            logCalibrationStep();
            currentStep++;
            applyState(HdrCalibrationStore.pattern(currentStep, volume));
            return;
        }
        HdrCalibrationStore.save(this, displayId, displayLabel, volume);
        hasSavedCalibration = true;
        setResult(RESULT_OK);
        finish();
    }

    void goBackOrCancel() {
        if (currentStep > HdrCalibrationStore.STEP_MIN_LUMINANCE) {
            logCalibrationStep();
            currentStep--;
            applyState(HdrCalibrationStore.pattern(currentStep, volume));
            return;
        }
        setResult(RESULT_CANCELED);
        finish();
    }

    void clearSavedCalibration() {
        HdrCalibrationStore.clear(this, displayId);
        hasSavedCalibration = false;
        volume = HdrCalibrationStore.Volume.DEFAULT;
        applyState(HdrCalibrationStore.pattern(currentStep, volume));
    }

    /** Parses direct numeric nits entries (accepting '.' or ','); returns null on invalid numbers. */
    static HdrCalibrationStore.Volume parseNumericVolume(
            String minText, String peakText, String fallText, HdrCalibrationStore.Volume fallback) {
        HdrCalibrationStore.Volume base = fallback == null ? HdrCalibrationStore.Volume.DEFAULT : fallback;
        Double minNits = parseNonNegative(minText, base.minNits());
        Double peakNits = parseNonNegative(peakText, base.peakNits);
        Double fallNits = parseNonNegative(fallText, base.maxFallNits);
        if (minNits == null || peakNits == null || fallNits == null) {
            return null;
        }
        int minMillinits = (int) Math.min(Integer.MAX_VALUE, Math.round(minNits * 1000.0));
        int peak = (int) Math.min(Integer.MAX_VALUE, Math.round(peakNits));
        int fall = (int) Math.min(Integer.MAX_VALUE, Math.round(fallNits));
        return new HdrCalibrationStore.Volume(minMillinits, peak, fall);
    }

    private static Double parseNonNegative(String raw, double fallback) {
        if (raw == null) return fallback;
        String trimmed = raw.trim().replace(',', '.');
        if (trimmed.isEmpty()) return fallback;
        try {
            double value = Double.parseDouble(trimmed);
            if (!Double.isFinite(value) || value < 0.0) return null;
            return value;
        } catch (NumberFormatException e) {
            return null;
        }
    }

    boolean applyNumericValues(String minText, String peakText, String fallText) {
        HdrCalibrationStore.Volume parsed = parseNumericVolume(minText, peakText, fallText, volume);
        if (parsed == null) {
            Toast.makeText(this, R.string.hdr_calibration_enter_invalid, Toast.LENGTH_SHORT).show();
            return false;
        }
        applyState(HdrCalibrationStore.pattern(currentStep, parsed));
        return true;
    }

    void showNumericInputDialog() {
        int padH = getResources().getDimensionPixelSize(R.dimen.space_l);
        int padV = getResources().getDimensionPixelSize(R.dimen.space_s);
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setPadding(padH, padV, padH, padV);

        EditText minInput = addNumericField(container, R.string.hdr_calibration_enter_min_label,
                String.format(Locale.US, "%.3f", volume.minNits()), true);
        EditText peakInput = addNumericField(container, R.string.hdr_calibration_enter_peak_label,
                Integer.toString(volume.peakNits), false);
        EditText fallInput = addNumericField(container, R.string.hdr_calibration_enter_fall_label,
                Integer.toString(volume.maxFallNits), false);

        EditText initial = currentStep == HdrCalibrationStore.STEP_MIN_LUMINANCE ? minInput
                : (currentStep == HdrCalibrationStore.STEP_PEAK_LUMINANCE ? peakInput : fallInput);
        initial.requestFocus();
        initial.selectAll();

        new NavigationDialogBuilder(this)
                .setTitle(R.string.hdr_calibration_enter_values_title)
                .setView(container)
                .setPositiveButton(R.string.hdr_calibration_enter_apply, (dialog, which) ->
                        applyNumericValues(
                                minInput.getText().toString(),
                                peakInput.getText().toString(),
                                fallInput.getText().toString()))
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }

    private EditText addNumericField(LinearLayout parent, int labelRes, String initialValue, boolean decimal) {
        TextView label = new TextView(this);
        label.setText(labelRes);
        label.setPadding(0, getResources().getDimensionPixelSize(R.dimen.space_xs), 0, 0);
        parent.addView(label);

        EditText input = new EditText(this);
        input.setInputType(InputType.TYPE_CLASS_NUMBER
                | (decimal ? InputType.TYPE_NUMBER_FLAG_DECIMAL : 0));
        input.setSingleLine(true);
        input.setText(initialValue);
        com.limelight.ui.FieldLook.add(parent, input);
        return input;
    }

    private void applyState(HdrCalibrationStore.PatternState next) {
        if (next == null) return;
        this.pattern = next;
        this.currentStep = next.step;
        this.volume = next.volume;
        patternView.setPatternState(next);
        updatePreviewNotice();
        hdrSurfaceView.setPatternState(next);

        stepBadge.setText(getString(R.string.hdr_calibration_step_badge, currentStep + 1));
        switch (currentStep) {
            case HdrCalibrationStore.STEP_MIN_LUMINANCE:
                stepTitle.setText(R.string.hdr_calibration_step_min_title);
                stepHint.setText(R.string.hdr_calibration_step_min_hint);
                valueReadout.setText(getString(R.string.hdr_calibration_nits_fine, volume.minNits()));
                break;
            case HdrCalibrationStore.STEP_PEAK_LUMINANCE:
                stepTitle.setText(R.string.hdr_calibration_step_peak_title);
                stepHint.setText(R.string.hdr_calibration_step_peak_hint);
                valueReadout.setText(getString(R.string.hdr_calibration_nits_int, volume.peakNits));
                break;
            default:
                stepTitle.setText(R.string.hdr_calibration_step_fall_title);
                stepHint.setText(R.string.hdr_calibration_step_fall_hint);
                valueReadout.setText(getString(R.string.hdr_calibration_nits_int, volume.maxFallNits));
                break;
        }
        // TalkBack reads what the slider sets and its nits, not a share of its range.
        valueSlider.setContentDescription(stepTitle.getText());
        ViewCompat.setStateDescription(valueSlider, valueReadout.getText());
        pqReadout.setText(getString(R.string.hdr_calibration_pq_code, next.outerPatch.pq10));
        summaryReadout.setText(volume.summary());

        updatingSlider = true;
        int span = Math.max(1, next.maxRaw - next.minRaw);
        valueSlider.setMax(span);
        valueSlider.setProgress(Math.max(0, Math.min(span, next.currentRaw - next.minRaw)));
        updatingSlider = false;

        btnBack.setText(currentStep == HdrCalibrationStore.STEP_MIN_LUMINANCE
                ? R.string.hdr_calibration_cancel : R.string.hdr_calibration_previous);
        btnNext.setText(currentStep == HdrCalibrationStore.STEP_MAX_FULL_FRAME
                ? R.string.hdr_calibration_save : R.string.hdr_calibration_next);
        btnClear.setVisibility(hasSavedCalibration ? View.VISIBLE : View.GONE);
    }

    int currentStep() {
        return currentStep;
    }

    HdrCalibrationStore.Volume currentVolume() {
        return volume;
    }
}
