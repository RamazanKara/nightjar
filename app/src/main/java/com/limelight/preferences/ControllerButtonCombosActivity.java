package com.limelight.preferences;

import android.os.Bundle;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.binding.input.PadCombos;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.RowGroup;
import com.limelight.ui.SubPageFocus;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.WrapRow;
import com.limelight.utils.UiHelper;

import java.util.List;

/**
 * Settings → Controller → Controller shortcuts → Button combinations (nightjar#471).
 *
 * <p>Lists saved combinations (empty by default), lets the player add one by holding 2 to 4 buttons together on a
 * controller (or picking them with a remote, mouse or touch) and choosing what the PC receives, lets them remove
 * entries, and shows a live test line whenever a saved combination is recognised.
 */
public final class ControllerButtonCombosActivity extends NightjarActivity {
    private static final int[] PICKABLE_FLAGS = {
            ControllerPacket.PADDLE1_FLAG, ControllerPacket.PADDLE2_FLAG,
            ControllerPacket.PADDLE3_FLAG, ControllerPacket.PADDLE4_FLAG,
            ControllerPacket.LB_FLAG, ControllerPacket.RB_FLAG,
            ControllerPacket.LS_CLK_FLAG, ControllerPacket.RS_CLK_FLAG,
            ControllerPacket.BACK_FLAG, ControllerPacket.PLAY_FLAG, ControllerPacket.SPECIAL_BUTTON_FLAG,
            ControllerPacket.A_FLAG, ControllerPacket.B_FLAG, ControllerPacket.X_FLAG, ControllerPacket.Y_FLAG,
            ControllerPacket.UP_FLAG, ControllerPacket.DOWN_FLAG,
            ControllerPacket.LEFT_FLAG, ControllerPacket.RIGHT_FLAG,
            ControllerPacket.MISC_FLAG, ControllerPacket.TOUCHPAD_FLAG
    };

    private LinearLayout listHolder;
    private View addButton;
    private TextView testLine;
    private AlertDialog activeDialog;

    private PadCombos.EditResult current;
    private int vendor;

    // Capture dialog state when waiting for a controller chord.
    private boolean capturing;
    private int captureHeld;
    private int capturePeak;
    private TextView captureStatus;
    private TextView captureError;
    private View captureNext;

    // Live test gate for the test line at the bottom of the page.
    private final int[] testGateState = new int[15];
    private final int[] testGateOut = new int[6];
    private int[] testRules = new int[0];
    private int testHeld;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        vendor = connectedVendor();

        android.widget.FrameLayout frame = SubPage.inFrame(this, R.string.title_controller_button_combos, this::finish);
        LinearLayout content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        TopAppBar.addScrollingBody(frame, content);

        RowPage page = new RowPage(content);
        page.text(getText(R.string.pad_combos_rule));

        listHolder = new LinearLayout(this);
        listHolder.setOrientation(LinearLayout.VERTICAL);
        content.addView(listHolder);

        WrapRow actions = page.buttons();
        addButton = page.button(actions, R.string.pad_combos_add, true, this::startAdd);

        RowGroup testGroup = page.group(getString(R.string.pad_combos_test_title));
        View testRow = page.choice(testGroup, getString(R.string.pad_combos_test_idle), "", null);
        testRow.setClickable(false);
        testRow.setFocusable(false);
        testLine = testRow.findViewById(android.R.id.title);

        reload();
        SubPageFocus.apply(this, findViewById(R.id.page_content));
        UiHelper.notifyNewRootView(this);
    }

    @Override
    protected void onDestroy() {
        dismissDialog();
        super.onDestroy();
    }

    private void dismissDialog() {
        capturing = false;
        if (activeDialog != null) {
            activeDialog.dismiss();
            activeDialog = null;
        }
    }

    private void reload() {
        current = PadCombos.list(this, vendor);
        rebuildRules();
        listHolder.removeAllViews();
        RowPage section = new RowPage(listHolder);
        if (current.entries.isEmpty()) {
            section.text(getText(R.string.pad_combos_empty));
        } else {
            RowGroup group = section.group(null);
            for (int i = 0; i < current.entries.size(); i++) {
                final int index = i;
                PadCombos.Entry entry = current.entries.get(i);
                String title = entry.buttonsLabel + " → " + entry.targetLabel;
                String summary = entry.needsSteam
                        ? getString(R.string.pad_combos_quick_access_note)
                        : getString(R.string.pad_combos_remove);
                section.choice(group, title, summary, () -> confirmRemove(index, title));
            }
        }
        addButton.setEnabled(current.entries.size() < 16);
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
    }

    private void confirmRemove(int index, String title) {
        dismissDialog();
        activeDialog = new NavigationDialogBuilder(this)
                .setTitle(title)
                .setPositiveButton(R.string.pad_combos_remove, (d, which) -> {
                    PadCombos.remove(this, index, vendor);
                    reload();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        UiHelper.showDialog(this, activeDialog);
    }

    private void startAdd() {
        dismissDialog();
        capturing = true;
        captureHeld = 0;
        capturePeak = 0;

        LinearLayout body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        int pad = getResources().getDimensionPixelSize(R.dimen.space_m);
        body.setPadding(pad, pad / 2, pad, 0);

        TextView prompt = new TextView(this);
        prompt.setText(R.string.pad_combos_hold_prompt);
        body.addView(prompt);

        captureStatus = new TextView(this);
        captureStatus.setPadding(0, pad / 2, 0, 0);
        captureStatus.setText("");
        body.addView(captureStatus);

        captureError = new TextView(this);
        captureError.setPadding(0, pad / 4, 0, 0);
        captureError.setVisibility(View.GONE);
        body.addView(captureError);

        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.pad_combos_add)
                .setView(body)
                .setNeutralButton(R.string.pad_combos_pick_buttons, (d, w) -> {
                    capturing = false;
                    openButtonPicker();
                })
                .setPositiveButton(R.string.pad_combos_next, null)
                .setNegativeButton(android.R.string.cancel, (d, w) -> capturing = false)
                .create();
        dialog.setOnKeyListener((d, keyCode, event) -> handleCaptureKey(event));
        dialog.setOnDismissListener(d -> capturing = false);
        activeDialog = dialog;
        UiHelper.showDialog(this, dialog);
        captureNext = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
        if (captureNext != null) {
            captureNext.setEnabled(false);
            captureNext.setOnClickListener(v -> validateAndPickTarget(capturePeak));
        }
    }

    private void openButtonPicker() {
        dismissDialog();
        String[] labels = new String[PICKABLE_FLAGS.length];
        boolean[] checked = new boolean[PICKABLE_FLAGS.length];
        for (int i = 0; i < PICKABLE_FLAGS.length; i++) {
            labels[i] = PadCombos.formatButtons(PICKABLE_FLAGS[i], vendor);
            checked[i] = (capturePeak & PICKABLE_FLAGS[i]) != 0;
        }
        AlertDialog dialog = new NavigationDialogBuilder(this)
                .setTitle(R.string.pad_combos_pick_buttons)
                .setMultiChoiceItems(labels, checked, (d, which, isChecked) -> {
                    if (isChecked) capturePeak |= PICKABLE_FLAGS[which];
                    else capturePeak &= ~PICKABLE_FLAGS[which];
                })
                .setPositiveButton(R.string.pad_combos_next, (d, w) -> validateAndPickTarget(capturePeak))
                .setNegativeButton(android.R.string.cancel, null)
                .create();
        activeDialog = dialog;
        UiHelper.showDialog(this, dialog);
    }

    private void validateAndPickTarget(int mask) {
        PadCombos.EditResult check = PadCombos.validate(this, mask, vendor);
        if (!check.ok) {
            if (capturing && captureError != null) {
                captureError.setText(check.error != null ? check.error : "");
                captureError.setVisibility(View.VISIBLE);
                capturePeak = 0;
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
        chooseTarget(mask, check.buttonsLabel, check.targets);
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
                    PadCombos.EditResult saved = PadCombos.add(this, buttonsMask, picked.index, vendor);
                    if (!saved.ok && saved.error != null) {
                        activeDialog = new NavigationDialogBuilder(this)
                                .setTitle(R.string.pad_combos_add)
                                .setMessage(saved.error)
                                .setPositiveButton(android.R.string.ok, null)
                                .create();
                        UiHelper.showDialog(this, activeDialog);
                    } else {
                        reload();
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
                capturePeak |= flag;
                if (captureError != null) captureError.setVisibility(View.GONE);
                String formatted = PadCombos.formatButtons(capturePeak, vendor);
                if (captureStatus != null) {
                    captureStatus.setText(getString(R.string.pad_combos_holding, formatted));
                }
                if (captureNext != null) {
                    captureNext.setEnabled(Integer.bitCount(capturePeak) >= 2);
                }
            }
            return true;
        } else if (event.getAction() == KeyEvent.ACTION_UP) {
            captureHeld &= ~flag;
            if (captureHeld == 0 && capturePeak != 0) {
                int captured = capturePeak;
                validateAndPickTarget(captured);
            }
            return true;
        }
        return false;
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (!capturing && testRules.length > 0 && isGamepadEvent(event)) {
            int flag = NightjarInputJni.padComboButtonFlag(event.getKeyCode(), event.getScanCode(), true);
            if (flag != 0) {
                boolean recognised = false;
                if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                    recognised = stepTest(testHeld | flag);
                } else if (event.getAction() == KeyEvent.ACTION_UP) {
                    recognised = stepTest(testHeld & ~flag);
                }
                if (recognised) {
                    return true;
                }
            }
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (!capturing && testRules.length > 0 && (event.getSource() & InputDevice.SOURCE_JOYSTICK) != 0) {
            float hx = event.getAxisValue(MotionEvent.AXIS_HAT_X);
            float hy = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
            int hat = (hx < -0.5f ? ControllerPacket.LEFT_FLAG : hx > 0.5f ? ControllerPacket.RIGHT_FLAG : 0)
                    | (hy < -0.5f ? ControllerPacket.UP_FLAG : hy > 0.5f ? ControllerPacket.DOWN_FLAG : 0);
            int hatMask = ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
                    | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG;
            int next = (testHeld & ~hatMask) | hat;
            if (next != testHeld) stepTest(next);
        }
        return super.dispatchGenericMotionEvent(event);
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

    /** Current text of the live test line (used by unit tests). */
    public CharSequence getTestLineText() {
        return testLine != null ? testLine.getText() : "";
    }

    /** Updates the live test line (package-private for UI/screenshot tests). */
    void showRecognised(String buttonsLabel, String targetLabel) {
        if (testLine != null) {
            testLine.setText(getString(R.string.pad_combos_test_recognized, buttonsLabel, targetLabel));
        }
    }

    private static boolean isGamepadEvent(KeyEvent event) {
        int source = event.getSource();
        return (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
    }

    private static int connectedVendor() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice dev = InputDevice.getDevice(id);
            if (dev != null && (dev.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD) {
                return dev.getVendorId();
            }
        }
        return 0;
    }
}
