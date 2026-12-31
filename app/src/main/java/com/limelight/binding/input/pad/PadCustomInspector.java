package com.limelight.binding.input.pad;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.text.TextPaint;
import android.text.TextUtils;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;

import androidx.appcompat.widget.SwitchCompat;
import androidx.core.content.ContextCompat;
import androidx.core.graphics.ColorUtils;
import androidx.core.view.ViewCompat;

import com.limelight.R;
import com.limelight.binding.input.touch.PointerAcceleration;
import com.limelight.ui.AppTheme;

/**
 * Coordinates the Studio editor additions for {@link PadTouchZone} and {@link PadCustomButton}:
 * builds and binds the inspector sections, constructs repeatable Add tiles, and provides shared
 * surface drawing, hit-testing, snap-dragging, and corner-resizing helpers.
 */
final class PadCustomInspector {
    private static final float SNAP_ZONE_THRESHOLD = 0.02f;

    private final Context context;
    private final PadEditor editor;
    private final ViewGroup zoneSection;
    private final ViewGroup kbmSection;
    private final float density;
    private boolean binding;

    private TextView gyroMode, gyroValue;
    private LinearLayout gyroOptions;
    private SeekBar gyroSensitivity;
    private final TextView[] gyroCurveChips = new TextView[PadGyroCurve.values().length];

    // Zone inspector widgets
    private final TextView[] kindChips = new TextView[4];
    private final TextView[] presetChips = new TextView[4];
    private View moveGroup;
    private SwitchCompat autoSprintSwitch;
    private SeekBar deadzoneBar;
    private TextView deadzoneValue;
    private LinearLayout gameDeadzoneGroup;
    private SeekBar gameDeadzoneBar;
    private TextView gameDeadzoneValue;
    private View lookGroup;
    private SeekBar sensitivityBar;
    private TextView sensitivityValue;
    private SwitchCompat invertYSwitch;
    private final TextView[] curveChips = new TextView[4];
    private View tapRow;
    private final TextView[] tapChips = new TextView[3];
    private SeekBar zoneOpacityBar;
    private TextView zoneOpacityValue;
    private SeekBar indicatorOpacityBar;
    private TextView indicatorOpacityValue;
    private TextView indicatorMatchChip;

    // Custom button inspector widgets
    private TextView keySummaryButton;
    private TextView groupButton;
    private TextView sliderButton, picture, shapeHeading;
    private LinearLayout shapeRow;
    private SwitchCompat verticalSwitch, springSwitch;
    private TextView secondarySummaryButton;
    private TextView iconSummaryButton;
    private TextView hapticSummaryButton;
    private final TextView[] shapeChips = new TextView[3];
    private SwitchCompat toggleSwitch;
    private SwitchCompat dragAimSwitch;
    private SeekBar btnOpacityBar;
    private TextView btnOpacityValue;
    private TextView duplicateButton;

    PadCustomInspector(Context context, PadEditor editor, ViewGroup zoneSection,
                       ViewGroup kbmSection, float density) {
        this.context = context;
        this.editor = editor;
        this.zoneSection = zoneSection;
        this.kbmSection = kbmSection;
        this.density = Math.max(1f, density);
        if (zoneSection != null) buildZoneSection();
        if (kbmSection != null) buildKbmSection();
    }

    void update(PadTouchZone zone, PadCustomButton button) {
        binding = true;
        try {
            if (zoneSection != null) {
                zoneSection.setVisibility(zone != null ? View.VISIBLE : View.GONE);
                if (zone != null) bindZone(zone);
            }
            if (kbmSection != null) {
                kbmSection.setVisibility(button != null ? View.VISIBLE : View.GONE);
                if (button != null) bindButton(button);
            }
        } finally {
            binding = false;
        }
    }

    private void buildZoneSection() {
        zoneSection.removeAllViews();
        int gap = dp(6);

        PadTouchZone.Kind[] kinds = PadTouchZone.Kind.values();
        int[] kindLabels = {
                R.string.pad_edit_zone_move_wasd, R.string.pad_edit_zone_move_stick,
                R.string.pad_edit_zone_look_mouse, R.string.pad_edit_zone_look_stick
        };
        zoneSection.addView(makeSectionLabel(context.getString(R.string.pad_zone_section_kind)), marginLp(0, gap, 0, dp(4)));
        LinearLayout kindRow = makeRow(gap);
        for (int i = 0; i < kinds.length; i++) {
            final PadTouchZone.Kind k = kinds[i];
            kindChips[i] = makeChip(context.getString(kindLabels[i]));
            kindChips[i].setOnClickListener(v -> {
                PadTouchZone z = editor.selectedZone();
                if (z == null || z.kind == k) return;
                editor.recordCheckpoint();
                z.kind = k;
                if (k.isMove()) z.gyro = null;
                if (k == PadTouchZone.Kind.MOVE_WASD && z.tapAction != PadTouchZone.TapAction.NONE) {
                    z.tapAction = PadTouchZone.TapAction.NONE;
                }
                editor.notifyEdited();
            });
            kindRow.addView(kindChips[i], weightLp(i < kinds.length - 1 ? gap : 0));
        }
        zoneSection.addView(kindRow, marginLp(0, 0, 0, gap));

        PadTouchZone.QuickPreset[] presets = PadTouchZone.QuickPreset.values();
        int[] presetLabels = {
                R.string.pad_zone_preset_50_50, R.string.pad_zone_preset_40_60,
                R.string.pad_zone_preset_right_cam, R.string.pad_zone_preset_custom
        };
        zoneSection.addView(makeSectionLabel(context.getString(R.string.pad_zone_section_preset)), marginLp(0, 0, 0, dp(4)));
        LinearLayout presetRow = makeRow(gap);
        for (int i = 0; i < presets.length; i++) {
            final PadTouchZone.QuickPreset p = presets[i];
            presetChips[i] = makeChip(context.getString(presetLabels[i]));
            presetChips[i].setOnClickListener(v -> editor.applyZoneQuickPreset(p));
            presetRow.addView(presetChips[i], weightLp(i < presets.length - 1 ? gap : 0));
        }
        zoneSection.addView(presetRow, marginLp(0, 0, 0, gap));

        LinearLayout moveCol = new LinearLayout(context);
        moveCol.setOrientation(LinearLayout.VERTICAL);
        autoSprintSwitch = makeSwitch(context.getString(R.string.pad_zone_auto_sprint), checked -> {
            if (binding) return;
            PadTouchZone z = editor.selectedZone();
            if (z == null) return;
            editor.recordCheckpoint();
            z.autoSprint = checked;
            editor.notifyEdited();
        });
        moveCol.addView(autoSprintSwitch);

        deadzoneValue = new TextView(context);
        deadzoneBar = makeSeekRow(moveCol, context.getString(R.string.pad_zone_deadzone), deadzoneValue, 40,
                progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null) return;
                    z.setDeadzone(progress / 100f);
                    deadzoneValue.setText(progress + "%");
                });
        moveGroup = moveCol;
        zoneSection.addView(moveCol, marginLp(0, 0, 0, gap));

        LinearLayout lookCol = new LinearLayout(context);
        lookCol.setOrientation(LinearLayout.VERTICAL);
        sensitivityValue = new TextView(context);
        sensitivityBar = makeSeekRow(lookCol, context.getString(R.string.pad_zone_sensitivity), sensitivityValue,
                PadTouchZone.MAX_SENSITIVITY - PadTouchZone.MIN_SENSITIVITY,
                progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null) return;
                    int sens = PadTouchZone.MIN_SENSITIVITY + progress;
                    z.setSensitivityPercent(sens);
                    sensitivityValue.setText(sens + "%");
                });

        gameDeadzoneGroup = new LinearLayout(context);
        gameDeadzoneGroup.setOrientation(LinearLayout.VERTICAL);
        gameDeadzoneValue = new TextView(context);
        gameDeadzoneBar = makeSeekRow(gameDeadzoneGroup, context.getString(R.string.pad_zone_game_deadzone),
                gameDeadzoneValue, PadTouchZone.MAX_GAME_DEADZONE,
                progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null) return;
                    z.setGameDeadzonePercent(progress);
                    gameDeadzoneValue.setText(progress + "%");
                });
        TextView hint = new TextView(context);
        hint.setText(R.string.pad_zone_game_deadzone_hint);
        hint.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        gameDeadzoneGroup.addView(hint, marginLp(0, 0, 0, gap));
        lookCol.addView(gameDeadzoneGroup);

        invertYSwitch = makeSwitch(context.getString(R.string.pad_zone_invert_y), checked -> {
            if (binding) return;
            PadTouchZone z = editor.selectedZone();
            if (z == null) return;
            editor.recordCheckpoint();
            z.invertY = checked;
            editor.notifyEdited();
        });
        lookCol.addView(invertYSwitch);

        String[] curves = {
                PointerAcceleration.LINEAR, PointerAcceleration.GENTLE,
                PointerAcceleration.MEDIUM, PointerAcceleration.STRONG
        };
        int[] curveLabels = {
                R.string.pad_zone_accel_linear, R.string.pad_zone_accel_gentle,
                R.string.pad_zone_accel_medium, R.string.pad_zone_accel_strong
        };
        lookCol.addView(makeSectionLabel(context.getString(R.string.pad_zone_section_curve)), marginLp(0, gap, 0, dp(4)));
        LinearLayout curveRow = makeRow(gap);
        for (int i = 0; i < curves.length; i++) {
            final String c = curves[i];
            curveChips[i] = makeChip(context.getString(curveLabels[i]));
            curveChips[i].setOnClickListener(v -> {
                PadTouchZone z = editor.selectedZone();
                if (z == null) return;
                editor.recordCheckpoint();
                z.setAccelerationCurve(c);
                editor.notifyEdited();
            });
            curveRow.addView(curveChips[i], weightLp(i < curves.length - 1 ? gap : 0));
        }
        lookCol.addView(curveRow, marginLp(0, 0, 0, gap));

        PadTouchZone.TapAction[] taps = PadTouchZone.TapAction.values();
        int[] tapLabels = {
                R.string.pad_zone_tap_none, R.string.pad_zone_tap_left, R.string.pad_zone_tap_right
        };
        LinearLayout tapBlock = new LinearLayout(context);
        tapBlock.setOrientation(LinearLayout.VERTICAL);
        tapBlock.addView(makeSectionLabel(context.getString(R.string.pad_zone_section_tap)), marginLp(0, 0, 0, dp(4)));
        LinearLayout tRow = makeRow(gap);
        for (int i = 0; i < taps.length; i++) {
            final PadTouchZone.TapAction t = taps[i];
            tapChips[i] = makeChip(context.getString(tapLabels[i]));
            tapChips[i].setOnClickListener(v -> {
                PadTouchZone z = editor.selectedZone();
                if (z == null) return;
                editor.recordCheckpoint();
                z.tapAction = t;
                editor.notifyEdited();
            });
            tRow.addView(tapChips[i], weightLp(i < taps.length - 1 ? gap : 0));
        }
        tapBlock.addView(tRow);
        tapRow = tapBlock;
        lookCol.addView(tapBlock, marginLp(0, 0, 0, gap));
        gyroMode = makeChip("");
        gyroMode.setMaxLines(3);
        gyroMode.setOnClickListener(v -> PadGyroPicker.show(context, editor));
        lookCol.addView(gyroMode);
        gyroOptions = new LinearLayout(context);
        gyroOptions.setOrientation(LinearLayout.VERTICAL);
        gyroValue = new TextView(context);
        gyroSensitivity = makeSeekRow(gyroOptions, context.getString(R.string.touch_gyro_sensitivity),
                gyroValue, PadGyroConfig.MAX_SENSITIVITY - PadGyroConfig.MIN_SENSITIVITY, progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null || z.gyro == null) return;
                    z.gyro = z.gyro.tune(progress + PadGyroConfig.MIN_SENSITIVITY, z.gyro.curve);
                });
        String gyroCurveTitle = context.getString(R.string.touch_gyro_accel);
        gyroOptions.addView(makeSectionLabel(gyroCurveTitle), marginLp(0, gap, 0, dp(4)));
        LinearLayout gyroCurveRow = makeRow(gap);
        for (PadGyroCurve curve : PadGyroCurve.values()) {
            int i = curve.ordinal();
            TextView chip = makeChip(context.getString(curveLabels[i]));
            // The zone's own acceleration has the same four names just above.
            chip.setContentDescription(gyroCurveTitle + ", " + chip.getText());
            chip.setOnClickListener(v -> {
                PadTouchZone z = editor.selectedZone();
                if (z == null || z.gyro == null || z.gyro.curve == curve) return;
                editor.recordCheckpoint();
                z.gyro = z.gyro.tune(z.gyro.sensitivity, curve);
                editor.notifyEdited();
            });
            gyroCurveChips[i] = chip;
            gyroCurveRow.addView(chip, weightLp(i < gyroCurveChips.length - 1 ? gap : 0));
        }
        gyroOptions.addView(gyroCurveRow, marginLp(0, 0, 0, gap));
        lookCol.addView(gyroOptions);
        lookGroup = lookCol;
        zoneSection.addView(lookCol);

        zoneOpacityValue = new TextView(context);
        zoneOpacityBar = makeSeekRow(zoneSection, context.getString(R.string.pad_zone_box_opacity), zoneOpacityValue, 100,
                progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null) return;
                    z.setOpacity(progress);
                    zoneOpacityValue.setText(progress + "%");
                    if (z.indicatorOpacity == PadTouchZone.INDICATOR_OPACITY_INHERIT && indicatorOpacityBar != null) {
                        indicatorOpacityBar.setProgress(progress);
                        indicatorOpacityValue.setText(context.getString(R.string.pad_zone_indicator_match_value, progress));
                    }
                });

        indicatorOpacityValue = new TextView(context);
        indicatorOpacityBar = makeSeekRow(zoneSection, context.getString(R.string.pad_zone_indicator_opacity),
                indicatorOpacityValue, 100,
                progress -> {
                    PadTouchZone z = editor.selectedZone();
                    if (z == null) return;
                    z.setIndicatorOpacity(progress);
                    indicatorOpacityValue.setText(progress + "%");
                    if (indicatorMatchChip != null) indicatorMatchChip.setVisibility(View.VISIBLE);
                });
        indicatorMatchChip = makeChip(context.getString(R.string.pad_zone_indicator_match));
        indicatorMatchChip.setOnClickListener(v -> {
            PadTouchZone z = editor.selectedZone();
            if (z == null) return;
            editor.recordCheckpoint();
            z.setIndicatorOpacity(PadTouchZone.INDICATOR_OPACITY_INHERIT);
            editor.notifyEdited();
        });
        zoneSection.addView(indicatorMatchChip, marginLp(0, 0, 0, gap));

        TextView deleteZone = makeDestructiveChip(context.getString(R.string.pad_kbm_delete));
        deleteZone.setOnClickListener(v -> editor.deleteSelected());
        zoneSection.addView(deleteZone, marginLp(0, gap, 0, 0));
    }

    private void buildKbmSection() {
        kbmSection.removeAllViews();
        int gap = dp(6);

        keySummaryButton = makeChip(context.getString(R.string.pad_kbm_change_key));
        keySummaryButton.setBackground(chipBackground(context, density, true));
        keySummaryButton.setOnClickListener(v -> {
            PadCustomButton current = editor.selectedButton();
            if (current == null) return;
            androidx.appcompat.app.AlertDialog dialog = PadKeyPickerSheet.create(
                    context, editor.store(), current, updated -> editor.applyKeyEdit(current, updated));
            if (dialog != null) editor.showSubDialog(dialog);
        });
        kbmSection.addView(keySummaryButton, marginLp(0, gap, 0, gap));

        groupButton = makeChip(context.getString(R.string.pad_group));
        groupButton.setOnClickListener(v -> chooseGroup());
        kbmSection.addView(groupButton, marginLp(0, 0, 0, gap));

        sliderButton = makeChip(context.getString(R.string.pad_slider));
        sliderButton.setOnClickListener(v -> chooseSlider());
        kbmSection.addView(sliderButton, marginLp(0, 0, 0, gap));
        verticalSwitch = makeSwitch(context.getString(R.string.pad_slider_vertical), vertical -> {
            PadCustomButton b = editor.selectedButton();
            if (binding || b == null || b.vertical == vertical) return;
            editor.recordCheckpoint();
            b.vertical = vertical;
            b.setSize(b.heightScale, b.widthScale);
            editor.notifyEdited();
        });
        springSwitch = makeSwitch(context.getString(R.string.pad_slider_spring), spring -> {
            PadCustomButton b = editor.selectedButton();
            if (binding || b == null || b.spring == spring) return;
            editor.recordCheckpoint();
            b.spring = spring;
            editor.notifyEdited();
        });
        kbmSection.addView(verticalSwitch);
        kbmSection.addView(springSwitch);

        secondarySummaryButton = makeChip(context.getString(R.string.pad_kbm_secondary_action));
        secondarySummaryButton.setOnClickListener(v -> {
            PadCustomButton current = editor.selectedButton();
            if (current == null) return;
            androidx.appcompat.app.AlertDialog dialog = PadKeyPickerSheet.createForAction(
                    context, editor.store(), current.secondary, action -> {
                        PadCustomButton target = editor.selectedButton();
                        if (target == null) return;
                        editor.recordCheckpoint();
                        target.setSecondary(action);
                        editor.notifyEdited();
                    });
            if (dialog != null) editor.showSubDialog(dialog);
        });
        kbmSection.addView(secondarySummaryButton, marginLp(0, 0, 0, gap));

        LinearLayout styleRow = makeRow(gap);
        iconSummaryButton = makeChip(context.getString(R.string.pad_icon_title));
        iconSummaryButton.setOnClickListener(v -> {
            PadCustomButton current = editor.selectedButton();
            if (current == null) return;
            editor.showSubDialog(PadStylePickers.createIconDialog(context, current.icon, editor.skin(), picked -> {
                PadCustomButton target = editor.selectedButton();
                if (target == null) return;
                editor.recordCheckpoint();
                target.setIcon(picked);
                target.setPicture(null);
                editor.notifyEdited();
            }));
        });
        hapticSummaryButton = makeChip(context.getString(R.string.pad_haptic_title));
        hapticSummaryButton.setOnClickListener(v -> {
            PadCustomButton current = editor.selectedButton();
            if (current == null) return;
            editor.showSubDialog(PadStylePickers.createHapticDialog(context, current.haptic, picked -> {
                PadCustomButton target = editor.selectedButton();
                if (target == null) return;
                editor.recordCheckpoint();
                target.setHaptic(picked);
                editor.notifyEdited();
            }));
        });
        styleRow.addView(iconSummaryButton, weightLp(gap));
        styleRow.addView(hapticSummaryButton, weightLp(0));
        kbmSection.addView(styleRow, marginLp(0, 0, 0, gap));

        picture = makeChip(context.getString(R.string.pad_picture_choose));
        picture.setOnClickListener(v -> editor.choosePicture());
        kbmSection.addView(picture, marginLp(0, 0, 0, gap));

        PadCustomButton.Shape[] shapes = PadCustomButton.Shape.values();
        int[] shapeLabels = {
                R.string.pad_kbm_shape_round, R.string.pad_kbm_shape_pill, R.string.pad_kbm_shape_rect
        };
        shapeHeading = makeSectionLabel(context.getString(R.string.pad_kbm_section_shape));
        kbmSection.addView(shapeHeading, marginLp(0, 0, 0, dp(4)));
        shapeRow = makeRow(gap);
        for (int i = 0; i < shapes.length; i++) {
            final PadCustomButton.Shape s = shapes[i];
            shapeChips[i] = makeChip(context.getString(shapeLabels[i]));
            shapeChips[i].setOnClickListener(v -> {
                PadCustomButton b = editor.selectedButton();
                if (b == null || b.shape == s) return;
                editor.recordCheckpoint();
                b.shape = s;
                editor.notifyEdited();
            });
            shapeRow.addView(shapeChips[i], weightLp(i < shapes.length - 1 ? gap : 0));
        }
        kbmSection.addView(shapeRow, marginLp(0, 0, 0, gap));

        toggleSwitch = makeSwitch(context.getString(R.string.pad_kbm_toggle_mode), checked -> {
            if (binding) return;
            PadCustomButton b = editor.selectedButton();
            if (b == null) return;
            editor.recordCheckpoint();
            b.toggle = checked;
            editor.notifyEdited();
        });
        kbmSection.addView(toggleSwitch);

        dragAimSwitch = makeSwitch(context.getString(R.string.pad_kbm_drag_aim), checked -> {
            if (binding) return;
            PadCustomButton b = editor.selectedButton();
            if (b == null) return;
            editor.recordCheckpoint();
            b.dragAim = checked;
            editor.notifyEdited();
        });
        kbmSection.addView(dragAimSwitch);

        btnOpacityValue = new TextView(context);
        btnOpacityBar = makeSeekRow(kbmSection, context.getString(R.string.title_osc_opacity), btnOpacityValue, 100,
                progress -> {
                    PadCustomButton b = editor.selectedButton();
                    if (b == null) return;
                    b.setOpacity(progress);
                    btnOpacityValue.setText(progress + "%");
                });

        LinearLayout actions = makeRow(gap);
        duplicateButton = makeChip(context.getString(R.string.pad_kbm_duplicate));
        duplicateButton.setOnClickListener(v -> editor.duplicateSelectedButton());
        TextView deleteButton = makeDestructiveChip(context.getString(R.string.pad_kbm_delete));
        deleteButton.setOnClickListener(v -> editor.deleteSelected());
        actions.addView(duplicateButton, weightLp(gap));
        actions.addView(deleteButton, weightLp(0));
        kbmSection.addView(actions, marginLp(0, gap, 0, 0));
    }

    private void bindZone(PadTouchZone zone) {
        PadTouchZone.Kind[] kinds = PadTouchZone.Kind.values();
        for (int i = 0; i < kinds.length; i++) {
            setChipSelected(kindChips[i], kinds[i] == zone.kind);
        }
        boolean move = zone.kind.isMove();
        moveGroup.setVisibility(move ? View.VISIBLE : View.GONE);
        lookGroup.setVisibility(move ? View.GONE : View.VISIBLE);
        if (move) {
            autoSprintSwitch.setVisibility(zone.kind == PadTouchZone.Kind.MOVE_WASD ? View.VISIBLE : View.GONE);
            autoSprintSwitch.setChecked(zone.autoSprint);
            int dz = Math.max(0, Math.min(40, Math.round(zone.deadzone * 100f)));
            deadzoneBar.setProgress(dz);
            deadzoneValue.setText(dz + "%");
        } else {
            gyroMode.setText(PadGyroPicker.label(context, zone.gyro));
            gyroOptions.setVisibility(zone.gyro == null ? View.GONE : View.VISIBLE);
            if (zone.gyro != null) {
                gyroSensitivity.setProgress(zone.gyro.sensitivity - PadGyroConfig.MIN_SENSITIVITY);
                gyroValue.setText(java.text.NumberFormat.getPercentInstance().format(zone.gyro.sensitivity / 100d));
                for (PadGyroCurve curve : PadGyroCurve.values()) {
                    setChipSelected(gyroCurveChips[curve.ordinal()], curve == zone.gyro.curve);
                }
            }
            int sensProg = Math.max(0, Math.min(
                    PadTouchZone.MAX_SENSITIVITY - PadTouchZone.MIN_SENSITIVITY,
                    zone.sensitivityPercent - PadTouchZone.MIN_SENSITIVITY));
            sensitivityBar.setProgress(sensProg);
            sensitivityValue.setText(zone.sensitivityPercent + "%");
            gameDeadzoneGroup.setVisibility(zone.kind == PadTouchZone.Kind.LOOK_STICK ? View.VISIBLE : View.GONE);
            gameDeadzoneBar.setProgress(zone.gameDeadzonePercent);
            gameDeadzoneValue.setText(zone.gameDeadzonePercent + "%");
            invertYSwitch.setChecked(zone.invertY);
            String[] curves = {
                    PointerAcceleration.LINEAR, PointerAcceleration.GENTLE,
                    PointerAcceleration.MEDIUM, PointerAcceleration.STRONG
            };
            String normalized = PadTouchZone.normalizeCurve(zone.accelerationCurve);
            for (int i = 0; i < curves.length; i++) {
                setChipSelected(curveChips[i], curves[i].equals(normalized));
            }
            tapRow.setVisibility(zone.kind == PadTouchZone.Kind.LOOK_MOUSE ? View.VISIBLE : View.GONE);
            PadTouchZone.TapAction[] taps = PadTouchZone.TapAction.values();
            for (int i = 0; i < taps.length; i++) {
                setChipSelected(tapChips[i], taps[i] == zone.tapAction);
            }
        }
        zoneOpacityBar.setProgress(zone.opacity);
        zoneOpacityValue.setText(zone.opacity + "%");
        int indOp = zone.effectiveIndicatorOpacity();
        indicatorOpacityBar.setProgress(indOp);
        boolean inherited = zone.indicatorOpacity == PadTouchZone.INDICATOR_OPACITY_INHERIT;
        indicatorOpacityValue.setText(inherited
                ? context.getString(R.string.pad_zone_indicator_match_value, indOp)
                : indOp + "%");
        indicatorMatchChip.setVisibility(inherited ? View.GONE : View.VISIBLE);
    }

    private void chooseSlider() {
        PadCustomButton b = editor.selectedButton();
        if (b == null) return;
        PadCustomButton.Axis[] axes = PadCustomButton.Axis.values();
        String[] names = new String[axes.length];
        for (int i = 0; i < axes.length; i++) names[i] = PadSlider.name(context, axes[i]);
        editor.showSubDialog(new com.limelight.ui.NavigationDialogBuilder(context)
                .setTitle(R.string.pad_slider)
                .setItems(names, (dialog, which) -> {
                    editor.recordCheckpoint();
                    if (b.bindingKind != PadCustomButton.BindingKind.SLIDER) {
                        b.shape = PadCustomButton.Shape.PILL;
                        b.setSize(2.4f, 1f);
                        b.setSlider(axes[which], false, true);
                        editor.draft().resolveGroups();
                    } else b.setSlider(axes[which], b.vertical, b.spring);
                    editor.notifyEdited();
                }).create());
    }

    private void chooseGroup() {
        PadCustomButton button = editor.selectedButton();
        if (button == null) return;
        java.util.List<String> labels = new java.util.ArrayList<>();
        java.util.List<String> ids = new java.util.ArrayList<>();
        labels.add(context.getString(R.string.pad_group_press));
        labels.add(context.getString(R.string.pad_group_outside));
        if (button.bindingKind != PadCustomButton.BindingKind.GROUP) {
            labels.add(context.getString(R.string.pad_kbm_secondary_none));
            ids.add("");
            for (PadCustomButton other : editor.draft().customButtons()) {
                if (other.bindingKind != PadCustomButton.BindingKind.GROUP) continue;
                labels.add(other.groupName());
                ids.add(other.id);
            }
        }
        editor.showSubDialog(new com.limelight.ui.NavigationDialogBuilder(context)
                .setTitle(R.string.pad_group)
                .setItems(labels.toArray(new String[0]), (dialog, which) -> {
                    editor.recordCheckpoint();
                    if (which < 2) button.setGroup(which == 0);
                    else button.groupId = ids.get(which - 2);
                    editor.notifyEdited();
                }).create());
    }

    private void bindButton(PadCustomButton button) {
        boolean opener = button.bindingKind == PadCustomButton.BindingKind.GROUP;
        boolean slider = button.bindingKind == PadCustomButton.BindingKind.SLIDER;
        sliderButton.setText(slider ? context.getString(R.string.pad_slider) + ": " + PadSlider.name(context, button.axis)
                : context.getString(R.string.pad_slider));
        verticalSwitch.setVisibility(slider ? View.VISIBLE : View.GONE);
        verticalSwitch.setChecked(button.vertical);
        springSwitch.setVisibility(slider ? View.VISIBLE : View.GONE);
        springSwitch.setChecked(button.spring);
        picture.setVisibility(slider ? View.GONE : View.VISIBLE);
        iconSummaryButton.setVisibility(slider ? View.GONE : View.VISIBLE);
        shapeHeading.setVisibility(slider ? View.GONE : View.VISIBLE);
        shapeRow.setVisibility(slider ? View.GONE : View.VISIBLE);
        PadCustomButton parent = editor.draft().customButton(button.groupId);
        String group = opener ? context.getString(button.closeAfterPress
                ? R.string.pad_group_press : R.string.pad_group_outside)
                : parent != null ? parent.groupName() : context.getString(R.string.pad_kbm_secondary_none);
        groupButton.setText(context.getString(R.string.pad_group) + ": " + group);
        groupButton.setSingleLine(false);
        groupButton.setMaxLines(5);
        secondarySummaryButton.setVisibility(opener || slider ? View.GONE : View.VISIBLE);
        dragAimSwitch.setVisibility(opener || slider ? View.GONE : View.VISIBLE);
        toggleSwitch.setVisibility(opener || slider ? View.GONE : View.VISIBLE);
        String title = context.getString(R.string.pad_kbm_change_key) + ": " + button.effectiveLabel();
        keySummaryButton.setText(title);
        String secText;
        if (button.secondary == null) {
            secText = context.getString(R.string.pad_kbm_secondary_none);
        } else if (button.secondary.bindingKind == PadCustomButton.BindingKind.SWITCH_LAYOUT) {
            PadNamedPresets.Entry preset = PadNamedPresets.meta(editor.store(), button.secondary.targetPresetId);
            String pName = preset != null ? preset.name : button.secondary.targetPresetId;
            secText = context.getString(R.string.pad_picker_switch_summary, pName);
        } else {
            secText = button.secondary.defaultLabel();
        }
        secondarySummaryButton.setText(context.getString(R.string.pad_kbm_secondary_action) + ": " + secText);
        iconSummaryButton.setText(context.getString(R.string.pad_icon_title) + ": "
                + (button.picture.isEmpty() ? PadStylePickers.iconLabel(context, button.icon)
                : context.getString(R.string.pad_picture)));
        hapticSummaryButton.setText(context.getString(R.string.pad_haptic_title) + ": "
                + PadStylePickers.hapticSummary(context, button.haptic));
        PadCustomButton.Shape[] shapes = PadCustomButton.Shape.values();
        for (int i = 0; i < shapes.length; i++) {
            setChipSelected(shapeChips[i], shapes[i] == button.shape);
        }
        toggleSwitch.setChecked(button.toggle);
        dragAimSwitch.setChecked(button.dragAim);
        btnOpacityBar.setProgress(button.opacity);
        btnOpacityValue.setText(button.opacity + "%");
        boolean canDup = editor.draft().customButtons().size() < PadCustomButton.MAX_CUSTOM_BUTTONS;
        duplicateButton.setEnabled(canDup);
        duplicateButton.setAlpha(canDup ? 1f : 0.4f);
    }

    static String kindName(Context context, PadTouchZone.Kind kind) {
        if (kind == null) return context.getString(R.string.pad_edit_touch_zone);
        switch (kind) {
            case MOVE_WASD: return context.getString(R.string.pad_edit_zone_move_wasd);
            case MOVE_STICK: return context.getString(R.string.pad_edit_zone_move_stick);
            case LOOK_STICK: return context.getString(R.string.pad_edit_zone_look_stick);
            case LOOK_MOUSE:
            default:
                return context.getString(R.string.pad_edit_zone_look_mouse);
        }
    }

    static boolean hasAddableExtras(PadLayout draft) {
        if (draft == null) return false;
        return draft.touchZones().size() < PadTouchZone.MAX_ZONES
                || draft.customButtons().size() < PadCustomButton.MAX_CUSTOM_BUTTONS;
    }

    static String addStateKey(PadLayout draft) {
        if (draft == null) return "";
        return (draft.touchZones().size() < PadTouchZone.MAX_ZONES ? "Z" : "")
                + (draft.customButtons().size() < PadCustomButton.MAX_CUSTOM_BUTTONS ? "K" : "");
    }

    static View makeAddTile(Context context, PadEditor editor, float density, boolean isZone) {
        float d = Math.max(1f, density);
        int padH = Math.round(12 * d);
        int padV = Math.round(10 * d);
        TextView tile = new TextView(context);
        String label = context.getString(isZone ? R.string.pad_edit_touch_zone : R.string.pad_edit_kbm_button);
        tile.setText("+ " + label);
        tile.setContentDescription(context.getString(R.string.pad_edit_add_control, label));
        tile.setGravity(Gravity.CENTER);
        tile.setMaxLines(1);
        tile.setHorizontallyScrolling(false);
        tile.setEllipsize(TextUtils.TruncateAt.END);
        tile.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        tile.setTypeface(AppTheme.boldFace(context));
        tile.setMinHeight(Math.round(48 * d));
        tile.setMinWidth(Math.round(96 * d));
        tile.setPadding(padH, padV, padH, padV);
        tile.setClickable(true);
        tile.setFocusable(true);
        tile.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label));
        tile.setBackground(chipBackground(context, d, false));
        tile.setOnClickListener(v -> {
            if (isZone) editor.addTouchZone();
            else editor.addCustomButton();
        });
        return tile;
    }

    static final class TouchZoneDrawer {
        private final boolean hc;
        private final int accent;
        private final float density;
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint badgeBg = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint badgeRim = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final TextPaint text = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        private final float[] box = new float[4];
        private final RectF rect = new RectF();
        private final RectF badgeRect = new RectF();

        TouchZoneDrawer(Context context, float density) {
            this.density = density;
            this.hc = AppTheme.isHighContrast(context);
            this.accent = ContextCompat.getColor(context, hc ? R.color.nj_hc_color_moon : R.color.nj_pad_studio_selected_rim);
            stroke.setStyle(Paint.Style.STROKE);
            stroke.setPathEffect(new DashPathEffect(new float[] {6f * density, 4f * density}, 0f));
            badgeRim.setStyle(Paint.Style.STROKE);
            text.setTextSize(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12f,
                    context.getResources().getDisplayMetrics()));
            text.setTypeface(AppTheme.boldFace(context));
        }

        void draw(Context context, Canvas canvas, PadLayout draft, float w, float h, String selectedZoneId) {
            if (draft == null || w <= 0f || h <= 0f || draft.touchZones().isEmpty()) return;
            float radius = 12f * density;
            float badgePadH = 8f * density;
            float badgePadV = 4f * density;
            for (PadTouchZone z : draft.touchZones()) {
                z.pixelBounds(w, h, box);
                rect.set(box[0], box[1], box[0] + box[2], box[1] + box[3]);
                boolean selected = z.id.equals(selectedZoneId);
                boolean move = z.kind.isMove();
                if (hc) {
                    fill.setColor(Color.argb(selected ? 76 : 44, 0, 0, 0));
                } else {
                    // Distinct cool-cyan tint for Move zones and warm-ruby tint for Look zones.
                    fill.setColor(move
                            ? Color.argb(selected ? 52 : 28, 56, 189, 248)
                            : ColorUtils.setAlphaComponent(accent, selected ? 52 : 28));
                }
                canvas.drawRoundRect(rect, radius, radius, fill);
                stroke.setStrokeWidth((selected ? 2.25f : hc ? 1.75f : 1.25f) * density);
                stroke.setColor(selected ? accent : hc ? Color.WHITE : Color.argb(150, 255, 255, 255));
                canvas.drawRoundRect(rect, radius, radius, stroke);

                // High-contrast scrim pill behind the zone badge so text stays >= 4.5:1 over bright game frames.
                String rawBadge = kindName(context, z.kind) + (z.opacity == 0 ? " (0%)" : "");
                float maxTextW = Math.max(0f, rect.width() - 16f * density - badgePadH * 2f);
                if (maxTextW >= 16f * density) {
                    String badge = TextUtils.ellipsize(rawBadge, text, maxTextW, TextUtils.TruncateAt.END).toString();
                    float textW = text.measureText(badge);
                    Paint.FontMetrics fm = text.getFontMetrics();
                    float textH = fm.descent - fm.ascent;
                    float bx = rect.left + 8f * density;
                    float by = rect.top + 8f * density;
                    badgeRect.set(bx, by, bx + textW + badgePadH * 2f, by + textH + badgePadV * 2f);
                    badgeBg.setColor(hc ? 0xFF000000 : 0xD9111318);
                    canvas.drawRoundRect(badgeRect, 8f * density, 8f * density, badgeBg);
                    badgeRim.setStrokeWidth((hc ? 1.5f : 1f) * density);
                    badgeRim.setColor(selected ? accent : hc ? Color.WHITE : Color.argb(90, 255, 255, 255));
                    canvas.drawRoundRect(badgeRect, 8f * density, 8f * density, badgeRim);
                    text.setColor(selected && hc ? accent : Color.WHITE);
                    canvas.drawText(badge, bx + badgePadH, by + badgePadV - fm.ascent, text);
                }
            }
        }
    }

    static void drawCustomButtons(PadSkin70 skin, Canvas canvas, PadLayout draft,
                                  float w, float h, float density, float baseOpacity) {
        drawCustomButtons(skin, canvas, draft, w, h, density, baseOpacity, new float[4]);
    }

    static void drawCustomButtons(PadSkin70 skin, Canvas canvas, PadLayout draft,
                                  float w, float h, float density, float baseOpacity, float[] box) {
        if (draft == null || skin == null || w <= 0f || h <= 0f || draft.customButtons().isEmpty()) return;
        try {
            for (PadCustomButton button : draft.customButtons()) {
                button.bounds(w, h, density, box);
                skin.setOpacity(Math.max(0.35f, baseOpacity * button.opacity / 100f));
                PadCustomButtonView.drawButton(canvas, skin, button, box[0], box[1], box[2], box[3], 0f, false);
            }
        } finally {
            skin.setOpacity(1f);
        }
    }

    static float[] selectedBox(PadEditor editor, float w, float h, float density, float[] out) {
        PadTouchZone zone = editor.selectedZone();
        if (zone != null) return zone.pixelBounds(w, h, out);
        PadCustomButton button = editor.selectedButton();
        if (button != null) return button.bounds(w, h, density, out);
        return null;
    }

    static PadCustomButton hitButton(PadLayout draft, float x, float y, float w, float h, float density, float[] box) {
        return hitButton(draft, x, y, w, h, density, box, null);
    }

    /** Null shows every button while editing, empty selects only the top level during a test. */
    static PadCustomButton hitButton(PadLayout draft, float x, float y, float w, float h, float density,
                                     float[] box, String group) {
        if (draft == null) return null;
        java.util.List<PadCustomButton> buttons = draft.customButtons();
        for (int i = buttons.size() - 1; i >= 0; i--) {
            PadCustomButton b = buttons.get(i);
            if (group != null && !group.equals(b.groupId)) continue;
            b.bounds(w, h, density, box);
            if (x >= box[0] && x <= box[0] + box[2] && y >= box[1] && y <= box[1] + box[3]) {
                return b;
            }
        }
        return null;
    }

    static PadTouchZone hitZone(PadLayout draft, float x, float y, float w, float h, float[] box) {
        if (draft == null) return null;
        java.util.List<PadTouchZone> zones = draft.touchZones();
        for (int i = zones.size() - 1; i >= 0; i--) {
            PadTouchZone z = zones.get(i);
            z.pixelBounds(w, h, box);
            if (x >= box[0] && x <= box[0] + box[2] && y >= box[1] && y <= box[1] + box[3]) {
                return z;
            }
        }
        return null;
    }

    static void dragZone(PadTouchZone zone, float dxNorm, float dyNorm,
                         float startL, float startT, float startR, float startB) {
        float w = startR - startL;
        float h = startB - startT;
        float nl = Math.max(0f, Math.min(1f - w, startL + dxNorm));
        float nt = Math.max(0f, Math.min(1f - h, startT + dyNorm));
        nl = snapZoneEdge(nl, w);
        nt = snapZoneEdge(nt, h);
        zone.setBounds(nl, nt, nl + w, nt + h);
    }

    private static float snapZoneEdge(float start, float span) {
        if (Math.abs(start) < SNAP_ZONE_THRESHOLD) return 0f;
        if (Math.abs(start + span - 1f) < SNAP_ZONE_THRESHOLD) return Math.max(0f, 1f - span);
        if (Math.abs(start + span / 2f - 0.5f) < SNAP_ZONE_THRESHOLD) return Math.max(0f, 0.5f - span / 2f);
        return start;
    }

    private interface IntAction { void accept(int value); }
    private interface BoolAction { void accept(boolean checked); }

    private LinearLayout makeRow(int gap) {
        LinearLayout row = new LinearLayout(context);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        return row;
    }

    private SwitchCompat makeSwitch(String label, BoolAction onChange) {
        SwitchCompat sw = new SwitchCompat(context);
        sw.setText(label);
        sw.setMinHeight(dp(48));
        sw.setTextColor(Color.WHITE);
        sw.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        sw.setOnCheckedChangeListener((btn, checked) -> onChange.accept(checked));
        return sw;
    }

    private SeekBar makeSeekRow(ViewGroup parent, String title, TextView valueView, int max,
                                IntAction onProgress) {
        LinearLayout header = new LinearLayout(context);
        header.setOrientation(LinearLayout.HORIZONTAL);
        TextView titleView = new TextView(context);
        titleView.setText(title);
        titleView.setTextColor(Color.WHITE);
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        header.addView(titleView, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        valueView.setTextColor(Color.argb(210, 255, 255, 255));
        valueView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        header.addView(valueView);
        parent.addView(header, marginLp(0, dp(4), 0, 0));

        SeekBar bar = new SeekBar(context);
        describe(bar, title, valueView);
        bar.setMax(max);
        bar.setMinimumHeight(dp(48));
        final Object[] activeRun = { new Object() };
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                if (fromUser && !binding) {
                    editor.checkpoint(activeRun[0]);
                    onProgress.accept(progress);
                    editor.notifyEdited();
                }
            }

            @Override
            public void onStartTrackingTouch(SeekBar seekBar) {
                if (!binding) editor.checkpoint(activeRun[0]);
            }

            @Override
            public void onStopTrackingTouch(SeekBar seekBar) {
                if (!binding) {
                    activeRun[0] = new Object();
                    editor.notifyEdited();
                }
            }
        });
        parent.addView(bar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        return bar;
    }

    /** Its title and value stand beside a slider: TalkBack reads them with it instead of a share of its range. */
    static void describe(SeekBar bar, CharSequence title, TextView value) {
        bar.setContentDescription(title);
        value.addTextChangedListener(new android.text.TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
            @Override public void afterTextChanged(android.text.Editable text) {
                ViewCompat.setStateDescription(bar, text.toString());
            }
        });
    }

    private TextView makeSectionLabel(String title) {
        TextView label = new TextView(context);
        label.setText(title);
        label.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary));
        label.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        label.setTypeface(AppTheme.boldFace(context));
        ViewCompat.setAccessibilityHeading(label, true);
        return label;
    }

    private TextView makeChip(String text) {
        TextView chip = new TextView(context);
        chip.setText(text);
        chip.setGravity(Gravity.CENTER);
        chip.setMaxLines(2);
        chip.setHorizontallyScrolling(false);
        chip.setEllipsize(TextUtils.TruncateAt.END);
        chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        chip.setMinHeight(dp(48));
        chip.setMinWidth(dp(48));
        chip.setPadding(dp(8), dp(6), dp(8), dp(6));
        chip.setClickable(true);
        chip.setFocusable(true);
        chip.setTextColor(ColorStateList.valueOf(
                ContextCompat.getColor(context, R.color.nj_surface_control_center_label)));
        chip.setBackground(chipBackground(context, density, false));
        return chip;
    }

    private TextView makeDestructiveChip(String text) {
        TextView chip = makeChip(text);
        boolean hc = AppTheme.isHighContrast(context);
        int textCol = ContextCompat.getColor(context,
                hc ? R.color.nj_surface_control_center_label : R.color.nj_color_danger_text);
        chip.setTextColor(ColorStateList.valueOf(textCol));
        chip.setTypeface(AppTheme.boldFace(context));
        chip.setBackground(destructiveChipBackground(context, density));
        return chip;
    }

    private void setChipSelected(TextView chip, boolean selected) {
        if (chip == null) return;
        chip.setSelected(selected);
        chip.setBackground(chipBackground(context, density, selected));
        boolean hc = AppTheme.isHighContrast(context);
        int textCol = selected
                ? ContextCompat.getColor(context, hc ? R.color.nj_hc_color_moon : R.color.nj_color_moon_ink)
                : ContextCompat.getColor(context, R.color.nj_surface_control_center_label);
        chip.setTextColor(ColorStateList.valueOf(textCol));
        ViewCompat.setStateDescription(chip, context.getString(selected
                ? R.string.stream_choice_selected : R.string.stream_choice_not_selected));
    }

    static StateListDrawable chipBackground(Context context, float d, boolean selected) {
        boolean hc = AppTheme.isHighContrast(context);
        int fillNormal = hc
                ? 0xFF000000
                : ContextCompat.getColor(context, selected
                        ? R.color.nj_surface_control_center_card_fill_on
                        : R.color.nj_surface_control_center_card_fill);
        int rimNormal = hc
                ? ContextCompat.getColor(context, selected ? R.color.nj_hc_color_moon : R.color.nj_hc_color_rim)
                : ContextCompat.getColor(context, selected
                        ? R.color.nj_surface_control_center_card_rim_on
                        : R.color.nj_surface_control_center_card_rim);
        int focusRing = ContextCompat.getColor(context, R.color.nj_focus_ring_color);
        int lift = ContextCompat.getColor(context, R.color.nj_focus_fill_lift);
        StateListDrawable states = new StateListDrawable();
        float r = 10f * d;
        GradientDrawable focused = rectDrawable(r,
                hc ? 0xFF000000 : ColorUtils.compositeColors(lift, fillNormal),
                Math.round(2 * d), focusRing);
        GradientDrawable pressed = rectDrawable(r,
                hc ? 0xFF000000 : ColorUtils.compositeColors(lift, fillNormal),
                Math.round((hc ? 2 : 1) * d), rimNormal);
        GradientDrawable normal = rectDrawable(r, fillNormal, Math.round((hc ? 2 : 1) * d), rimNormal);
        states.addState(new int[] {android.R.attr.state_pressed}, pressed);
        states.addState(new int[] {android.R.attr.state_focused}, focused);
        states.addState(new int[0], normal);
        return states;
    }

    private static StateListDrawable destructiveChipBackground(Context context, float d) {
        boolean hc = AppTheme.isHighContrast(context);
        int fill = hc ? 0xFF000000 : ContextCompat.getColor(context, R.color.nj_color_danger_soft_fill);
        int rim = hc ? ContextCompat.getColor(context, R.color.nj_hc_color_rim)
                : ContextCompat.getColor(context, R.color.nj_color_danger_border);
        int focusRing = ContextCompat.getColor(context, R.color.nj_focus_ring_color);
        int lift = ContextCompat.getColor(context, R.color.nj_focus_fill_lift);
        StateListDrawable states = new StateListDrawable();
        float r = 10f * d;
        states.addState(new int[] {android.R.attr.state_pressed},
                rectDrawable(r, hc ? 0xFF000000 : ColorUtils.compositeColors(lift, fill), Math.round((hc ? 2 : 1) * d), rim));
        states.addState(new int[] {android.R.attr.state_focused},
                rectDrawable(r, fill, Math.round(2 * d), focusRing));
        states.addState(new int[0], rectDrawable(r, fill, Math.round((hc ? 2 : 1) * d), rim));
        return states;
    }

    private static GradientDrawable rectDrawable(float r, int fill, int strokeW, int stroke) {
        GradientDrawable d = new GradientDrawable();
        d.setCornerRadius(r);
        d.setColor(fill);
        d.setStroke(strokeW, stroke);
        return d;
    }

    private LinearLayout.LayoutParams weightLp(int rightMargin) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        if (rightMargin > 0) lp.setMargins(0, 0, rightMargin, 0);
        return lp;
    }

    private static LinearLayout.LayoutParams marginLp(int l, int t, int r, int b) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.setMargins(l, t, r, b);
        return lp;
    }

    private int dp(int value) {
        return Math.round(value * density);
    }
}
