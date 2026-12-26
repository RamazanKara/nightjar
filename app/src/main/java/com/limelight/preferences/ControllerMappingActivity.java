package com.limelight.preferences;

import com.limelight.ui.NightjarActivity;
import androidx.core.view.ViewCompat;
import com.google.android.material.button.MaterialButton;
import com.limelight.ui.NavigationDialogBuilder;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.ControllerStudioCardView;
import com.limelight.utils.UiHelper;

import java.util.Map;

/** Lets the user choose what each physical controller button sends to the host. */
public class ControllerMappingActivity extends NightjarActivity {
    private TextView deviceView;
    private RowPage rows;
    private LinearLayout mappingList;
    private Button resetButton;
    private String deviceKey;
    private String deviceName;
    private ControllerButtonMap map;
    private ControllerAxisMap axisMap;
    private MaterialButton axisButton;
    private ControllerStudioCardView studio;
    static final String EXTRA_KEY = "controller.key";
    static final String EXTRA_NAME = "controller.name";
    private boolean capturing;
    private int previewId = Integer.MIN_VALUE;
    private final androidx.activity.OnBackPressedCallback captureBack =
            new androidx.activity.OnBackPressedCallback(false) {
                @Override
                public void handleOnBackPressed() {
                    setCapturing(false);
                    refresh();
                }
            };

    private void setCapturing(boolean active) {
        capturing = active;
        captureBack.setEnabled(active);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getOnBackPressedDispatcher().addCallback(this, captureBack);
        UiHelper.setLocale(this);
        android.widget.FrameLayout page = SubPage.alone(this, R.string.controller_mapping_title, this::finish);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        rows = new RowPage(root);
        rows.text(getText(R.string.controller_mapping_intro));

        deviceView = rows.heading("");
        ViewCompat.setAccessibilityLiveRegion(deviceView, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE);

        studio = new ControllerStudioCardView(this);
        // The card keeps 8 dp free around it, for its place in a list; here it stands on the page's margin.
        LinearLayout.LayoutParams card = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        card.setMarginStart(getResources().getDimensionPixelOffset(R.dimen.settings_list_outset));
        card.setMarginEnd(getResources().getDimensionPixelOffset(R.dimen.settings_list_outset));
        root.addView(studio, card);

        com.limelight.ui.WrapRow buttons = rows.buttons();
        rows.button(buttons, R.string.controller_mapping_capture, true, () -> {
            setCapturing(true);
            deviceView.setText(R.string.controller_mapping_press);
        }).setId(R.id.controller_mapping_capture);
        axisButton = rows.button(buttons, R.string.controller_axes_title, false, this::chooseAxis);

        mappingList = rows.group(null);

        com.limelight.ui.RowGroup more = rows.group(null);
        rows.action(more, getText(R.string.controller_test_open), null, rows.open(more),
                () -> startActivity(ControllerTestActivity.testNow(this)
                        .addFlags(android.content.Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)));
        rows.action(more, getText(R.string.stick_calibration_title), null, rows.open(more),
                () -> startActivity(new android.content.Intent(this, StickCalibrationActivity.class)));

        com.limelight.ui.GlassButton reset = rows.button(rows.buttons(), R.string.controller_mapping_reset, false, () -> {
            map = new ControllerButtonMap();
            map.save(this, deviceKey);
            axisMap = new ControllerAxisMap();
            axisMap.save(this, deviceKey);
            refresh();
        });
        reset.setDanger();
        resetButton = reset;

        TopAppBar.addScrollingBody(page, root);
        UiHelper.notifyNewRootView(this);

        if (!selectFromTester(getIntent())) selectSingleConnectedController();
    }

    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        setCapturing(false);
        if (selectFromTester(intent)) refresh();
    }

    private boolean selectFromTester(android.content.Intent intent) {
        String key = intent.getStringExtra(EXTRA_KEY);
        if (key == null) return false;
        previewId = Integer.MIN_VALUE;
        deviceKey = key;
        deviceName = intent.getStringExtra(EXTRA_NAME);
        reloadMaps();
        return true;
    }

    @Override protected void onResume() {
        super.onResume();
        if (deviceKey != null) reloadMaps();
        studio.syncFromPreferences(android.preference.PreferenceManager.getDefaultSharedPreferences(this));
        refresh();
    }

    @Override protected void onPause() {
        setCapturing(false);
        previewId = Integer.MIN_VALUE;
        studio.clearInput();
        super.onPause();
    }

    private void editControl(int key) {
        if (capturing) {
            setCapturing(false);
            refresh();
        }
        if (key == KeyEvent.KEYCODE_BUTTON_L2) chooseAxisSource(ControllerAxisMap.LT);
        else if (key == KeyEvent.KEYCODE_BUTTON_R2) chooseAxisSource(ControllerAxisMap.RT);
        else if (key == KeyEvent.KEYCODE_DPAD_UP) chooseDpadTarget(0);
        else if (key == KeyEvent.KEYCODE_DPAD_DOWN) chooseDpadTarget(1);
        else if (key == KeyEvent.KEYCODE_DPAD_LEFT) chooseDpadTarget(2);
        else if (key == KeyEvent.KEYCODE_DPAD_RIGHT) chooseDpadTarget(3);
        else if (ControllerButtonMap.isRemappableSource(key)) chooseTarget(key);
    }

    protected void selectSingleConnectedController() {
        InputDevice found = null;
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null || device.isVirtual() ||
                    (device.getSources() & InputDevice.SOURCE_GAMEPAD) != InputDevice.SOURCE_GAMEPAD) {
                continue;
            }
            if (found != null) {
                return; // Several controllers: wait for a button press to pick one
            }
            found = device;
        }
        if (found != null) {
            select(found.getVendorId(), found.getProductId(), found.getName());
        }
    }

    protected void select(int vendorId, int productId, String name) {
        previewId = Integer.MIN_VALUE;
        deviceName = name == null || name.trim().isEmpty() ? getString(R.string.controller_mapping_unnamed) : name.trim();
        deviceKey = ControllerButtonMap.deviceKey(vendorId, productId, name);
        reloadMaps();
    }

    private void reloadMaps() {
        map = ControllerButtonMap.load(this, deviceKey);
        axisMap = ControllerAxisMap.load(this, deviceKey);
    }

    private void refresh() {
        studio.showMappings(deviceKey);
        studio.setEditor(deviceKey == null ? null : this::editControl);
        rebuild();
        com.limelight.ui.SubPageFocus.apply(this, findViewById(R.id.page_content));
    }

    private void rebuild() {
        mappingList.removeAllViews();
        axisButton.setEnabled(deviceKey != null);
        if (deviceKey == null) {
            deviceView.setText(R.string.controller_mapping_waiting);
            resetButton.setVisibility(View.GONE);
            mappingList.setVisibility(View.GONE);
            return;
        }
        deviceView.setText(deviceName);
        resetButton.setVisibility(map.isEmpty() && axisMap.isEmpty() ? View.GONE : View.VISIBLE);
        mappingList.setVisibility(View.VISIBLE);
        rows.choice(mappingList, getText(R.string.controller_connect_as), connectAsName(map.connectAs()), this::chooseConnectAs);
        if (!axisMap.isEmpty()) {
            rows.choice(mappingList, getText(R.string.controller_axes_title), getText(R.string.controller_axes_configured), this::chooseAxis);
        }
        if (map.entries().isEmpty()) {
            rows.row(mappingList, getText(R.string.controller_mapping_none), null, null);
            return;
        }
        for (Map.Entry<Integer, Integer> entry : map.entries().entrySet()) {
            int source = entry.getKey();
            rows.choice(mappingList, buttonName(source),
                    getString(R.string.controller_mapping_row, targetName(entry.getValue())), () -> chooseTarget(source));
        }
    }

    private void chooseConnectAs() {
        if (deviceKey == null) return;
        byte[] choices = ControllerButtonMap.CONNECT_AS_CHOICES;
        CharSequence[] labels = new CharSequence[choices.length];
        int selected = 0;
        for (int i = 0; i < choices.length; i++) {
            labels[i] = connectAsName(choices[i]);
            if (choices[i] == map.connectAs()) selected = i;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_connect_as)
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    map.setConnectAs(choices[which]);
                    map.save(this, deviceKey); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private String connectAsName(byte type) {
        switch (type) {
            // An Xbox pad has no motion or touchpad, so a pad pinned as Xbox leaves them out
            case ControllerButtonMap.CONNECT_AS_XBOX: return getString(R.string.controller_connect_as_xbox_summary);
            case ControllerButtonMap.CONNECT_AS_PLAYSTATION: return getString(R.string.controller_connect_as_playstation);
            case ControllerButtonMap.CONNECT_AS_NINTENDO: return getString(R.string.controller_connect_as_nintendo);
            case ControllerButtonMap.CONNECT_AS_STEAM: return getString(R.string.controller_connect_as_steam);
            default: return getString(R.string.controller_connect_as_automatic);
        }
    }

    private void chooseAxis() {
        if (deviceKey == null) return;
        String[] names = getResources().getStringArray(R.array.controller_axes);
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_axes_title)
                .setItems(names, (dialog, which) -> {
                    if (which < 6) chooseAxisSource(which);
                    else chooseDpadTarget(which - 6);
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void chooseAxisSource(int destination) {
        String[] names = getResources().getStringArray(R.array.controller_axes);
        boolean stick = destination < 4;
        int first = stick ? 0 : 4, count = stick ? 4 : 2;
        String[] choices = new String[1 + count * (stick ? 2 : 1)];
        choices[0] = getString(R.string.controller_mapping_disabled);
        int selected = 0;
        for (int i = 0; i < count; i++) {
            choices[1 + i] = names[first + i];
            if (stick) choices[1 + count + i] = getString(R.string.controller_axes_inverted, names[first + i]);
            if (axisMap.source(destination) == first + i) selected = 1 + i + (axisMap.inverted(destination) ? count : 0);
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.controller_axes_source, names[destination]))
                .setSingleChoiceItems(choices, selected, (dialog, which) -> {
                    axisMap.setAxis(destination, which == 0 ? -1 : first + (which - 1) % count, which > count);
                    axisMap.save(this, deviceKey); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void chooseDpadTarget(int direction) {
        String[] labels = getResources().getStringArray(R.array.controller_dpad_targets);
        int selected = 0;
        for (int i = 0; i < ControllerAxisMap.DPAD_TARGETS.length; i++)
            if (axisMap.dpadTarget(direction) == ControllerAxisMap.DPAD_TARGETS[i]) selected = i;
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getResources().getStringArray(R.array.controller_axes)[direction + 6])
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    axisMap.setDpad(direction, ControllerAxisMap.DPAD_TARGETS[which]);
                    axisMap.save(this, deviceKey); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private static boolean isControllerEvent(KeyEvent event) {
        int source = event.getSource();
        if ((source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) {
            return true;
        }
        InputDevice dev = event.getDevice();
        return dev != null &&
                ((dev.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                        (dev.getSources() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) &&
                ControllerButtonMap.isScanCodeSource(
                        ControllerButtonMap.sourceForKey(event.getKeyCode(), event.getScanCode()));
    }

    private boolean selectForPreview(InputDevice device, boolean pressed) {
        if (device == null || device.isVirtual()) return false;
        if (device.getId() == previewId) return true;
        // A second controller's stick drift must never switch which model gets edited.
        if (!pressed && previewId != Integer.MIN_VALUE) return false;
        String key = ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName());
        if (!key.equals(deviceKey)) {
            if (!pressed) return false;
            select(device.getVendorId(), device.getProductId(), device.getName());
            refresh();
        }
        previewId = device.getId();
        return true;
    }

    @Override public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        if (!capturing && event.isFromSource(InputDevice.SOURCE_JOYSTICK) &&
                selectForPreview(event.getDevice(), false)) {
            studio.observe(event);
        }
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if ((event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0) {
            return capturing || super.dispatchKeyEvent(event);
        }
        int source = ControllerButtonMap.sourceForKey(event.getKeyCode(), event.getScanCode());
        boolean chooseDevice = event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0 &&
                ControllerButtonMap.isRemappableSource(source) && source != KeyEvent.KEYCODE_BUTTON_A &&
                source != KeyEvent.KEYCODE_BUTTON_B;
        if (!capturing && isControllerEvent(event) && selectForPreview(event.getDevice(), chooseDevice)) {
            studio.observe(event);
        }
        if (capturing && (event.getKeyCode() == KeyEvent.KEYCODE_BACK || event.getKeyCode() == KeyEvent.KEYCODE_ESCAPE)) {
            if (event.getAction() == KeyEvent.ACTION_UP) {
                setCapturing(false);
                refresh();
            }
            return true;
        }
        if (!capturing || !isControllerEvent(event) || !ControllerButtonMap.isRemappableSource(source)) {
            return super.dispatchKeyEvent(event);
        }
        // Act on release so the press cannot leak into the dialog that opens next
        if (event.getAction() == KeyEvent.ACTION_UP) {
            setCapturing(false);
            InputDevice device = event.getDevice();
            if (device != null) {
                select(device.getVendorId(), device.getProductId(), device.getName());
            }
            else {
                select(0, 0, null);
            }
            refresh();
            chooseTarget(source);
        }
        return true;
    }

    private void chooseTarget(int source) {
        // The button itself is offered once, as the default entry
        int[] targets = new int[ControllerButtonMap.TARGETS.length];
        int count = 0;
        for (int target : ControllerButtonMap.TARGETS) {
            if (target != source) {
                targets[count++] = target;
            }
        }
        CharSequence[] labels = new CharSequence[count + 1];
        labels[0] = getString(R.string.controller_mapping_default, buttonName(source));
        for (int i = 0; i < count; i++) {
            labels[i + 1] = targetName(targets[i]);
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.controller_mapping_choose, buttonName(source)))
                .setItems(labels, (dialog, which) -> {
                    if (which == 0) {
                        map.remove(source);
                    }
                    else {
                        map.put(source, targets[which - 1]);
                    }
                    map.save(this, deviceKey);
                    refresh();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    private String targetName(int keyCode) {
        return keyCode == ControllerButtonMap.DISABLED ?
                getString(R.string.controller_mapping_disabled) : buttonName(keyCode);
    }

    private String buttonName(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_A: return "A";
            case KeyEvent.KEYCODE_BUTTON_B: return "B";
            case KeyEvent.KEYCODE_BUTTON_C: return "C";
            case KeyEvent.KEYCODE_BUTTON_X: return "X";
            case KeyEvent.KEYCODE_BUTTON_Y: return "Y";
            case KeyEvent.KEYCODE_BUTTON_Z: return "Z";
            case KeyEvent.KEYCODE_BUTTON_L1: return "LB";
            case KeyEvent.KEYCODE_BUTTON_R1: return "RB";
            case KeyEvent.KEYCODE_BUTTON_THUMBL: return getString(R.string.controller_button_left_stick);
            case KeyEvent.KEYCODE_BUTTON_THUMBR: return getString(R.string.controller_button_right_stick);
            case KeyEvent.KEYCODE_BUTTON_START: return getString(R.string.controller_button_start);
            case KeyEvent.KEYCODE_BUTTON_SELECT: return getString(R.string.controller_button_select);
            case KeyEvent.KEYCODE_BUTTON_MODE: return getString(R.string.controller_button_guide);
            case ControllerButtonMap.TARGET_TOUCHPAD: return getString(R.string.controller_button_touchpad);
            case KeyEvent.KEYCODE_MEDIA_RECORD:
            case ControllerButtonMap.TARGET_MISC: return getString(R.string.controller_button_misc);
            case ControllerButtonMap.TARGET_PADDLE1: return getString(R.string.controller_button_paddle, 1);
            case ControllerButtonMap.TARGET_PADDLE2: return getString(R.string.controller_button_paddle, 2);
            case ControllerButtonMap.TARGET_PADDLE3: return getString(R.string.controller_button_paddle, 3);
            case ControllerButtonMap.TARGET_PADDLE4: return getString(R.string.controller_button_paddle, 4);
            default:
                if (keyCode >= KeyEvent.KEYCODE_BUTTON_1 && keyCode <= KeyEvent.KEYCODE_BUTTON_16) {
                    return getString(R.string.controller_button_number, keyCode - KeyEvent.KEYCODE_BUTTON_1 + 1);
                }
                int scanCode = ControllerButtonMap.scanCodeOf(keyCode);
                if (scanCode != 0) {
                    switch (scanCode) {
                        case 306: return "C";
                        case 309: return "Z";
                        case 0x2c0: return "L4";
                        case 0x2c1: return "R4";
                        default:
                            return getString(R.string.controller_button_scan,
                                    String.format(java.util.Locale.ROOT, "0x%x", scanCode));
                    }
                }
                return KeyEvent.keyCodeToString(keyCode);
        }
    }
}
