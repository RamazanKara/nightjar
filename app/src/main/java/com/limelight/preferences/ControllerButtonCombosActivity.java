package com.limelight.preferences;

import android.graphics.drawable.Drawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.binding.input.PadCombos;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.ui.GlassButton;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.RowGroup;
import com.limelight.ui.SubPageFocus;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.WrapRow;
import com.limelight.utils.UiHelper;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;

/**
 * Settings → Controller → Controller shortcuts → Button combinations (nightjar#471).
 *
 * <p>Lists saved combinations (empty by default), lets the player add one by holding 2 to 4 buttons together on a
 * controller (or picking them with a remote, mouse or touch) and choosing what the PC receives, lets them remove
 * entries (keeping focus on the next row or Add combination), and shows a live test line with a green online dot
 * whenever a saved combination is recognised.
 */
public final class ControllerButtonCombosActivity extends NightjarActivity {
    private static final int FOCUS_INITIAL = -2;
    private static final int FOCUS_ADD = -1;
    private static final int FOCUS_TEST_TOGGLE = -3;
    private static final long HOLD_B_STOP_MS = 1000L;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private Runnable holdBRunnable;
    private LinearLayout content;
    private GlassButton addButton;
    private ImageView testDot;
    private TextView testLine;
    private TextView testStopHint;
    private TextView emptyTextView;
    private final List<View> removeButtons = new ArrayList<>();
    private AlertDialog activeDialog;

    private PadCombos.EditResult current;
    private int vendor;
    private int paddleStyle;

    // Capture dialog state when waiting for a controller chord.
    private boolean capturing;
    private int captureHeld;
    private int captureHat;
    private int capturePeak;
    private TextView captureStatus;
    private TextView captureStopHint;
    private TextView captureError;
    private View captureNext;

    // Live test gate for the test line at the bottom of the page.
    private final int[] testGateState = new int[15];
    private final int[] testGateOut = new int[6];
    private int[] testRules = new int[0];
    private int testHeld;
    private int testSwallowed;
    private boolean testing;
    private GlassButton testToggle;
    private String lastRecognisedButtons;
    private String lastRecognisedTarget;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        detectConnectedController();

        android.widget.FrameLayout frame = SubPage.alone(this, R.string.title_controller_button_combos, this::finish);
        content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        TopAppBar.addScrollingBody(frame, content);

        reload(FOCUS_INITIAL);
        UiHelper.notifyNewRootView(this);
    }

    @Override
    protected void onDestroy() {
        dismissDialog();
        super.onDestroy();
    }

    private void dismissDialog() {
        cancelHoldB();
        capturing = false;
        captureHat = 0;
        if (activeDialog != null) {
            activeDialog.dismiss();
            activeDialog = null;
        }
    }

    private void cancelHoldB() {
        if (holdBRunnable != null) {
            mainHandler.removeCallbacks(holdBRunnable);
            holdBRunnable = null;
        }
    }

    private void armHoldB(Runnable onComplete) {
        cancelHoldB();
        holdBRunnable = () -> {
            holdBRunnable = null;
            onComplete.run();
        };
        mainHandler.postDelayed(holdBRunnable, HOLD_B_STOP_MS);
    }

    private void reload(int focusAfter) {
        current = PadCombos.list(this, vendor, paddleStyle);
        rebuildRules();
        content.removeAllViews();
        removeButtons.clear();
        emptyTextView = null;

        RowPage page = new RowPage(content);
        page.text(getText(R.string.pad_combos_rule));

        if (current.entries.isEmpty()) {
            emptyTextView = page.text(getText(R.string.pad_combos_empty));
        } else {
            RowGroup group = page.group(null);
            for (int i = 0; i < current.entries.size(); i++) {
                final int index = i;
                PadCombos.Entry entry = current.entries.get(i);
                String title = entry.buttonsLabel + " → " + entry.targetLabel;
                String hint = entry.needsSteam ? getString(R.string.pad_combos_quick_access_note) : null;

                LinearLayout holder = new LinearLayout(this);
                holder.setOrientation(LinearLayout.HORIZONTAL);
                holder.setGravity(Gravity.CENTER_VERTICAL);
                GlassButton remove = (GlassButton) getLayoutInflater().inflate(R.layout.settings_button, holder, false);
                remove.setText(R.string.pad_combos_remove);
                remove.setContentDescription(title + ", " + getString(R.string.pad_combos_remove));
                remove.setOnClickListener(v -> confirmRemove(index, title));
                holder.addView(remove);

                page.row(group, title, hint, holder);
                removeButtons.add(remove);
            }
        }

        WrapRow actions = page.buttons();
        addButton = page.button(actions, R.string.pad_combos_add, true, this::startAdd);
        addButton.setEnabled(current.entries.size() < 16);
        testToggle = null;
        if (!current.entries.isEmpty()) {
            testToggle = page.button(actions,
                    testing ? R.string.pad_combos_stop_testing : R.string.pad_combos_test_on_controller,
                    false, () -> {
                        cancelHoldB();
                        testing = !testing;
                        testSwallowed = 0;
                        reload(FOCUS_TEST_TOGGLE);
                    });
        } else {
            cancelHoldB();
            testing = false;
        }
        if (!removeButtons.isEmpty()) {
            RowPage.downTo(removeButtons.get(removeButtons.size() - 1), addButton);
        }

        RowGroup testGroup = page.group(getString(R.string.pad_combos_test_title));
        buildTestRow(testGroup);

        if (focusAfter == FOCUS_INITIAL) {
            SubPageFocus.apply(this, findViewById(R.id.page_content));
        } else if (focusAfter == FOCUS_TEST_TOGGLE && testToggle != null) {
            testToggle.requestFocus();
        } else if (removeButtons.isEmpty() || focusAfter == FOCUS_ADD) {
            addButton.requestFocus();
        } else {
            int targetIdx = Math.max(0, Math.min(focusAfter, removeButtons.size() - 1));
            removeButtons.get(targetIdx).requestFocus();
        }
    }

    private void buildTestRow(RowGroup group) {
        LinearLayout container = new LinearLayout(this);
        container.setOrientation(LinearLayout.VERTICAL);
        int inset = getResources().getDimensionPixelSize(R.dimen.settings_row_inset);
        int padV = getResources().getDimensionPixelSize(R.dimen.settings_line_padding);
        container.setPaddingRelative(inset, padV, inset, padV);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(getResources().getDimensionPixelSize(R.dimen.settings_line_height));

        testDot = new ImageView(this);
        int dotSize = getResources().getDimensionPixelSize(R.dimen.space_s);
        LinearLayout.LayoutParams dotParams = new LinearLayout.LayoutParams(dotSize, dotSize);
        dotParams.setMarginEnd(getResources().getDimensionPixelSize(R.dimen.space_s));
        row.addView(testDot, dotParams);

        testLine = new TextView(this);
        LinearLayout.LayoutParams textParams = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        row.addView(testLine, textParams);
        container.addView(row, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        testStopHint = new TextView(this);
        testStopHint.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
        testStopHint.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface_variant));
        testStopHint.setText(R.string.pad_combos_hold_b_stop);
        testStopHint.setVisibility(testing ? View.VISIBLE : View.GONE);
        container.addView(testStopHint);

        group.addView(container, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        renderTestLine();
    }

    private void renderTestLine() {
        if (testLine == null || testDot == null) return;
        if (lastRecognisedButtons != null && lastRecognisedTarget != null) {
            Drawable ok = ContextCompat.getDrawable(this, R.drawable.dot_ok);
            testDot.setImageDrawable(ok);
            testLine.setTextAppearance(this, R.style.TextAppearance_Nightjar_RowName);
            testLine.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface));
            testLine.setText(getString(R.string.pad_combos_test_recognized,
                    lastRecognisedButtons, lastRecognisedTarget));
        } else {
            Drawable idle = ContextCompat.getDrawable(this, R.drawable.dot_off);
            testDot.setImageDrawable(idle);
            testLine.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
            testLine.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface_variant));
            testLine.setText(R.string.pad_combos_test_idle);
        }
    }

    private void rebuildRules() {
        List<PadCombos.Entry> entries = current.entries;
        testRules = new int[entries.size() * 2];
        for (int i = 0; i < entries.size(); i++) {
            testRules[i * 2] = entries.get(i).buttons;
            testRules[i * 2 + 1] = entries.get(i).targetFlag;
        }
        java.util.Arrays.fill(testGateState, 0);
        testHeld = 0;
        if (entries.isEmpty()) {
            lastRecognisedButtons = null;
            lastRecognisedTarget = null;
        }
    }

    private void confirmRemove(int index, String title) {
        dismissDialog();
        activeDialog = new NavigationDialogBuilder(this)
                .startOnCancel()
                .setTitle(title)
                .setPositiveButton(R.string.pad_combos_remove, (d, which) -> removeAt(index))
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        UiHelper.showDialog(this, activeDialog);
    }

    /** Removes the entry at {@code index} and moves focus to the next row or Add combination. */
    void removeAt(int index) {
        PadCombos.remove(this, index, vendor, paddleStyle);
        lastRecognisedButtons = null;
        lastRecognisedTarget = null;
        reload(index);
    }

    private void startAdd() {
        openAddDialog(0);
    }

    void openAddDialog(int initialMask) {
        dismissDialog();
        capturing = true;
        captureHeld = 0;
        captureHat = 0;
        capturePeak = initialMask;

        LinearLayout body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        int edge = getResources().getDimensionPixelSize(R.dimen.space_l);
        int padTop = getResources().getDimensionPixelSize(R.dimen.space_s);
        int padGap = getResources().getDimensionPixelSize(R.dimen.space_m);
        body.setPaddingRelative(edge, padTop, edge, padTop);

        TextView prompt = new TextView(this);
        prompt.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
        prompt.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface_variant));
        prompt.setText(R.string.pad_combos_hold_prompt);
        body.addView(prompt);

        captureStatus = new TextView(this);
        captureStatus.setPadding(0, padGap, 0, 0);
        captureStatus.setTextAppearance(this, R.style.TextAppearance_Nightjar_RowName);
        captureStatus.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface));
        if (initialMask != 0) {
            String formatted = PadCombos.localizeLabel(this, PadCombos.formatButtons(initialMask, vendor, paddleStyle));
            captureStatus.setText(getString(R.string.pad_combos_holding, formatted));
        } else {
            captureStatus.setText(R.string.pad_combos_waiting_buttons);
        }
        body.addView(captureStatus);

        captureStopHint = new TextView(this);
        captureStopHint.setPadding(0, padTop, 0, 0);
        captureStopHint.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
        captureStopHint.setTextColor(ContextCompat.getColor(this, R.color.text_on_surface_variant));
        captureStopHint.setText(R.string.pad_combos_hold_b_stop);
        captureStopHint.setVisibility(View.VISIBLE);
        body.addView(captureStopHint);

        captureError = new TextView(this);
        captureError.setPadding(0, padTop, 0, 0);
        captureError.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
        captureError.setTextColor(ContextCompat.getColor(this, R.color.error));
        captureError.setVisibility(View.GONE);
        body.addView(captureError);

        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.pad_combos_add)
                .setView(body)
                .setNeutralButton(R.string.pad_combos_pick_buttons, (d, w) -> {
                    cancelHoldB();
                    capturing = false;
                    openButtonPicker();
                })
                .setPositiveButton(R.string.pad_combos_next, null)
                .setNegativeButton(android.R.string.cancel, (d, w) -> {
                    cancelHoldB();
                    capturing = false;
                })
                .create();
        dialog.setOnKeyListener((d, keyCode, event) -> handleCaptureKey(event));
        dialog.setOnDismissListener(d -> {
            cancelHoldB();
            capturing = false;
        });
        activeDialog = dialog;
        UiHelper.showDialog(this, dialog);
        alignAddDialogEdges(dialog, edge);
        installCaptureMotionCallback(dialog);
        captureNext = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
        if (captureNext != null) {
            captureNext.setEnabled(Integer.bitCount(capturePeak) >= 2);
            captureNext.setOnClickListener(v -> validateAndPickTarget(capturePeak));
        }
    }

    /** Aligns title, prompt text, "Holding" line, and first button to one shared left edge ({@code edge}). */
    private void alignAddDialogEdges(AlertDialog dialog, int edge) {
        View titleTemplate = dialog.findViewById(androidx.appcompat.R.id.title_template);
        if (titleTemplate != null) {
            titleTemplate.setPaddingRelative(edge, titleTemplate.getPaddingTop(), edge, titleTemplate.getPaddingBottom());
        }
        View alertTitle = dialog.findViewById(androidx.appcompat.R.id.alertTitle);
        if (alertTitle != null) {
            alertTitle.setPaddingRelative(0, alertTitle.getPaddingTop(), 0, alertTitle.getPaddingBottom());
        }
        Button neutral = dialog.getButton(AlertDialog.BUTTON_NEUTRAL);
        if (neutral != null && neutral.getLayoutParams() instanceof ViewGroup.MarginLayoutParams) {
            ViewGroup.MarginLayoutParams lp = (ViewGroup.MarginLayoutParams) neutral.getLayoutParams();
            lp.setMarginStart(0);
            neutral.setLayoutParams(lp);
        }
    }

    /** Forwards joystick hat D-pad motion into capture state while the Add dialog is listening (I3). */
    private void installCaptureMotionCallback(AlertDialog dialog) {
        Window window = dialog.getWindow();
        if (window == null) return;
        Window.Callback base = window.getCallback();
        if (base == null) return;
        window.setCallback((Window.Callback) Proxy.newProxyInstance(Window.Callback.class.getClassLoader(),
                new Class<?>[] {Window.Callback.class}, (proxy, method, args) -> {
                    if ("dispatchGenericMotionEvent".equals(method.getName())
                            && capturing && handleCaptureMotion((MotionEvent) args[0])) {
                        return true;
                    }
                    try {
                        return method.invoke(base, args);
                    } catch (InvocationTargetException e) {
                        throw e.getCause();
                    }
                }));
    }

    boolean handleCaptureMotion(MotionEvent event) {
        if (!capturing || (event.getSource() & InputDevice.SOURCE_JOYSTICK) == 0) return false;
        int hat = hatFlagsOf(event);
        if (hat == captureHat) return false;
        int added = hat & ~captureHat;
        captureHat = hat;
        int allHeld = captureHeld | captureHat;
        if (added != 0) {
            cancelHoldB();
            capturePeak |= added;
            updateCaptureStatusUi();
        } else if (allHeld == 0 && capturePeak != 0) {
            validateAndPickTarget(capturePeak);
        }
        return true;
    }

    private void updateCaptureStatusUi() {
        if (captureError != null) captureError.setVisibility(View.GONE);
        String formatted = PadCombos.localizeLabel(this, PadCombos.formatButtons(capturePeak, vendor, paddleStyle));
        if (captureStatus != null) {
            captureStatus.setText(getString(R.string.pad_combos_holding, formatted));
        }
        if (captureNext != null) {
            captureNext.setEnabled(Integer.bitCount(capturePeak) >= 2);
        }
    }

    private void openButtonPicker() {
        dismissDialog();
        List<PadCombos.ButtonOption> options = current != null ? current.pickable : java.util.Collections.emptyList();
        String[] labels = new String[options.size()];
        boolean[] checked = new boolean[options.size()];
        for (int i = 0; i < options.size(); i++) {
            labels[i] = options.get(i).label;
            checked[i] = (capturePeak & options.get(i).flag) != 0;
        }
        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.pad_combos_pick_buttons)
                .setMultiChoiceItems(labels, checked, (d, which, isChecked) -> {
                    int flag = options.get(which).flag;
                    if (isChecked) capturePeak |= flag;
                    else capturePeak &= ~flag;
                })
                .setPositiveButton(R.string.pad_combos_next, (d, w) -> validateAndPickTarget(capturePeak))
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        activeDialog = dialog;
        UiHelper.showDialog(this, dialog);
    }

    private void validateAndPickTarget(int mask) {
        PadCombos.EditResult check = PadCombos.validate(this, mask, vendor, paddleStyle);
        if (!check.ok) {
            if (capturing && captureError != null) {
                captureError.setText(check.error != null ? check.error : "");
                captureError.setVisibility(View.VISIBLE);
                capturePeak = 0;
                if (captureStatus != null) captureStatus.setText(R.string.pad_combos_waiting_buttons);
                if (captureNext != null) captureNext.setEnabled(false);
            } else {
                dismissDialog();
                activeDialog = new NavigationDialogBuilder(this)
                        .setTitle(R.string.pad_combos_add)
                        .setMessage(check.error != null ? check.error : "")
                        .setPositiveButton(android.R.string.ok, (d, w) -> startAdd())
                        .create();
                UiHelper.showDialog(this, activeDialog);
            }
            return;
        }
        List<PadCombos.TargetOption> targets = current != null && !current.targets.isEmpty()
                ? current.targets
                : PadCombos.list(this, vendor, paddleStyle).targets;
        chooseTarget(mask, check.buttonsLabel, targets);
    }

    private void chooseTarget(int buttonsMask, String buttonsLabel, List<PadCombos.TargetOption> targets) {
        dismissDialog();
        String[] labels = new String[targets.size()];
        for (int i = 0; i < targets.size(); i++) {
            PadCombos.TargetOption option = targets.get(i);
            labels[i] = option.needsSteam
                    ? option.label + " — " + getString(R.string.pad_combos_quick_access_note)
                    : option.label;
        }
        activeDialog = new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.pad_combos_choose_target) + " (" + buttonsLabel + ")")
                .setItems(labels, (d, which) -> {
                    PadCombos.TargetOption picked = targets.get(which);
                    PadCombos.EditResult saved = PadCombos.add(this, buttonsMask, picked.index, vendor, paddleStyle);
                    if (!saved.ok && saved.error != null) {
                        activeDialog = new NavigationDialogBuilder(this)
                                .setTitle(R.string.pad_combos_add)
                                .setMessage(saved.error)
                                .setPositiveButton(android.R.string.ok, null)
                                .create();
                        UiHelper.showDialog(this, activeDialog);
                    } else {
                        reload(FOCUS_ADD);
                    }
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        UiHelper.showDialog(this, activeDialog);
    }

    private boolean handleCaptureKey(KeyEvent event) {
        if (!capturing || !isGamepadEvent(event)) return false;
        int flag = NightjarInputJni.padComboButtonFlag(event.getKeyCode(), event.getScanCode(), true);
        if (flag == 0) return false;
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            if (event.getRepeatCount() == 0) {
                captureHeld |= flag;
                int allHeld = captureHeld | captureHat;
                if (allHeld == ControllerPacket.B_FLAG && capturePeak == 0) {
                    armHoldB(this::stopCaptureByHoldB);
                } else {
                    cancelHoldB();
                }
                capturePeak |= flag;
                updateCaptureStatusUi();
            }
            return true;
        } else if (event.getAction() == KeyEvent.ACTION_UP) {
            captureHeld &= ~flag;
            if ((captureHeld | captureHat) != ControllerPacket.B_FLAG) {
                cancelHoldB();
            }
            if ((captureHeld | captureHat) == 0 && capturePeak != 0) {
                int captured = capturePeak;
                validateAndPickTarget(captured);
            }
            return true;
        }
        return false;
    }

    private void stopCaptureByHoldB() {
        capturing = false;
        captureHeld = 0;
        captureHat = 0;
        capturePeak = 0;
        if (captureStopHint != null) captureStopHint.setVisibility(View.GONE);
        if (captureStatus != null) captureStatus.setText(R.string.pad_combos_waiting_buttons);
        if (captureNext != null) captureNext.setEnabled(false);
        if (activeDialog != null) {
            Button pick = activeDialog.getButton(AlertDialog.BUTTON_NEUTRAL);
            if (pick != null) pick.requestFocus();
        }
    }

    private static final int NAV_FLAGS = ControllerPacket.A_FLAG | ControllerPacket.B_FLAG
            | ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
            | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (!capturing && testRules.length > 0 && isGamepadEvent(event)) {
            int flag = NightjarInputJni.padComboButtonFlag(event.getKeyCode(), event.getScanCode(), true);
            if (flag != 0) {
                int memberMask = 0;
                for (int i = 0; i + 1 < testRules.length; i += 2) memberMask |= testRules[i];
                boolean inCombo = (flag & memberMask) != 0;
                boolean eat = testing || (inCombo && (flag & NAV_FLAGS) == 0);
                if (event.getAction() == KeyEvent.ACTION_DOWN) {
                    if (event.getRepeatCount() == 0) {
                        int nextHeld = testHeld | flag;
                        if (testing && nextHeld == ControllerPacket.B_FLAG) {
                            armHoldB(() -> {
                                testing = false;
                                testSwallowed = 0;
                                reload(FOCUS_TEST_TOGGLE);
                            });
                        } else {
                            cancelHoldB();
                        }
                        boolean recognised = stepTest(nextHeld);
                        if (recognised || eat) {
                            testSwallowed |= flag;
                            return true;
                        }
                    } else if ((testSwallowed & flag) != 0 || eat) {
                        return true;
                    }
                } else if (event.getAction() == KeyEvent.ACTION_UP) {
                    int nextHeld = testHeld & ~flag;
                    if (nextHeld != ControllerPacket.B_FLAG) {
                        cancelHoldB();
                    }
                    stepTest(nextHeld);
                    boolean wasSwallowed = (testSwallowed & flag) != 0;
                    testSwallowed &= ~flag;
                    if (wasSwallowed || eat) return true;
                }
            }
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (capturing && handleCaptureMotion(event)) {
            return true;
        }
        if (!capturing && testRules.length > 0 && (event.getSource() & InputDevice.SOURCE_JOYSTICK) != 0) {
            int hat = hatFlagsOf(event);
            int hatMask = ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
                    | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;
            int next = (testHeld & ~hatMask) | hat;
            if (next != testHeld) stepTest(next);
        }
        return super.dispatchGenericMotionEvent(event);
    }

    private static int hatFlagsOf(MotionEvent event) {
        float hx = event.getAxisValue(MotionEvent.AXIS_HAT_X);
        float hy = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
        return (hx < -0.5f ? ControllerPacket.LEFT_FLAG : hx > 0.5f ? ControllerPacket.RIGHT_FLAG : 0)
                | (hy < -0.5f ? ControllerPacket.UP_FLAG : hy > 0.5f ? ControllerPacket.DOWN_FLAG : 0);
    }

    private boolean stepTest(int held) {
        testHeld = held;
        NightjarInputJni.padComboGate(
                testGateState, NightjarInputJni.PAD_SHORTCUT_STEP, held, testRules,
                SystemClock.uptimeMillis(), testGateOut);
        int injected = testGateOut[1];
        if (injected != 0 && current != null) {
            for (PadCombos.Entry entry : current.entries) {
                if (entry.targetFlag == injected && (held & entry.buttons) == entry.buttons) {
                    showRecognised(entry.buttonsLabel, entry.targetLabel);
                    return true;
                }
            }
        }
        return false;
    }

    private void showRecognised(String buttonsLabel, String targetLabel) {
        lastRecognisedButtons = buttonsLabel;
        lastRecognisedTarget = targetLabel;
        renderTestLine();
    }

    AlertDialog activeDialogForTest() {
        return activeDialog;
    }

    View addButtonForTest() {
        return addButton;
    }

    List<View> removeButtonsForTest() {
        return removeButtons;
    }

    TextView emptyTextForTest() {
        return emptyTextView;
    }

    /** Current text of the live test line (used by unit tests). */
    public CharSequence getTestLineText() {
        return testLine != null ? testLine.getText() : "";
    }

    private static boolean isGamepadEvent(KeyEvent event) {
        int source = event.getSource();
        return (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
    }

    private void detectConnectedController() {
        vendor = 0;
        paddleStyle = 0;
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice dev = InputDevice.getDevice(id);
            if (dev != null && (dev.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD) {
                int v = dev.getVendorId();
                int p = dev.getProductId();
                String name = dev.getName();
                int style = PadCombos.paddleStyle(v, p, name);
                if (vendor == 0) vendor = v;
                if (style != 0) {
                    vendor = v;
                    paddleStyle = style;
                    return;
                }
            }
        }
    }
}
