/**
 * Unit and Robolectric tests for {@link KeyboardAccessibilityService}: strict stream-focus and
 * Send-system-keys gating, device/key exclusions, KEY_ESC scan code normalization, enabled-setting
 * parsing, service lifecycle, and build-config store-build gating.
 */
package com.limelight.binding.input;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.provider.Settings;
import android.view.InputDevice;
import android.view.KeyEvent;

import com.limelight.BuildConfig;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class KeyboardAccessibilityServiceTest {

    private static final class RecordingTarget implements KeyboardAccessibilityService.StreamKeyTarget {
        boolean capturing = true;
        boolean backAsMeta;
        @Override public boolean mapsKeyboardBack() { return backAsMeta; }
        boolean handled = true;
        final List<KeyEvent> downs = new ArrayList<>();
        final List<KeyEvent> ups = new ArrayList<>();

        @Override
        public boolean isCapturingSystemKeys() {
            return capturing;
        }

        @Override
        public boolean onAccessibilityKeyDown(KeyEvent event) {
            downs.add(event);
            return handled;
        }

        @Override
        public boolean onAccessibilityKeyUp(KeyEvent event) {
            ups.add(event);
            return handled;
        }
    }

    @Before
    public void setUp() {
        KeyboardAccessibilityService.resetForTest();
    }

    @After
    public void tearDown() {
        KeyboardAccessibilityService.resetForTest();
    }

    private static InputDevice hardwareDevice(int id, String name, boolean external, int sources, int keyboardType) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(device, "mId", id);
        ReflectionHelpers.setField(device, "mDescriptor", "test-device-" + id);
        ReflectionHelpers.setField(device, "mIsExternal", external);
        ReflectionHelpers.setField(device, "mSources", sources);
        ReflectionHelpers.setField(device, "mKeyboardType", keyboardType);
        ReflectionHelpers.setField(device, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        return device;
    }

    private static KeyEvent keyEvent(int action, int keyCode, int scanCode, int flags, int source, InputDevice device) {
        int deviceId = device != null ? device.getId() : -1;
        KeyEvent event = new KeyEvent(100L, 120L, action, keyCode, 0, KeyEvent.META_ALT_ON, deviceId, scanCode, flags, source);
        if (device != null) {
            Shadows.shadowOf(event).setDevice(device);
        }
        return event;
    }

    @Test
    public void targetRegistrationNeverClearsNewerTarget() {
        assertTrue("Default debug build is a GitHub build", BuildConfig.KEYBOARD_ACCESSIBILITY);
        RecordingTarget first = new RecordingTarget();
        RecordingTarget second = new RecordingTarget();

        KeyboardAccessibilityService.setActiveTarget(first);
        assertSame(first, KeyboardAccessibilityService.currentTarget());

        KeyboardAccessibilityService.setActiveTarget(second);
        assertSame(second, KeyboardAccessibilityService.currentTarget());

        // Old stream tearing down after handoff must not clear the newly focused stream.
        KeyboardAccessibilityService.clearActiveTarget(first);
        assertSame(second, KeyboardAccessibilityService.currentTarget());

        KeyboardAccessibilityService.clearActiveTarget(second);
        assertNull(KeyboardAccessibilityService.currentTarget());
    }

    @Test
    public void unhandledKeysPassThroughInBothDirections() {
        InputDevice keyboard = hardwareDevice(
                7, "USB Keyboard", true, InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        RecordingTarget target = new RecordingTarget();
        target.handled = false;
        for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
            KeyEvent event = keyEvent(action, KeyEvent.KEYCODE_HOME, 172, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
            assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, event, target));
        }
        assertEquals(1, target.downs.size());
        assertEquals(1, target.ups.size());
    }

    @Test
    public void interceptsHardwareKeyboardKeysStrictlyWhenFocusedAndEnabled() {
        InputDevice keyboard = hardwareDevice(
                7, "USB Keyboard", true, InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        KeyEvent metaDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 125, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent metaUp = keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_META_LEFT, 125, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent homeDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent escAsBackDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 1, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent volDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_VOLUME_UP, 115, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent virtualHome = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 0,
                KeyEvent.FLAG_VIRTUAL_HARD_KEY, InputDevice.SOURCE_KEYBOARD, keyboard);

        // No active stream target -> never intercept.
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, metaDown, null));

        // Store build (buildEnabled == false) -> never intercept even with a focused target.
        RecordingTarget target = new RecordingTarget();
        target.capturing = true;
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(false, metaDown, target));
        assertTrue(target.downs.isEmpty());

        // Stream unfocused or Send system keys disabled -> never intercept.
        target.capturing = false;
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, metaDown, target));
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, homeDown, target));
        assertTrue(target.downs.isEmpty());

        // Focused stream with Send system keys enabled -> intercept Win, Home, and scan-code-1 Esc.
        target.capturing = true;
        assertTrue(KeyboardAccessibilityService.handleKeyEvent(true, metaDown, target));
        assertTrue(KeyboardAccessibilityService.handleKeyEvent(true, metaUp, target));
        assertTrue(KeyboardAccessibilityService.handleKeyEvent(true, homeDown, target));
        assertTrue(KeyboardAccessibilityService.handleKeyEvent(true, escAsBackDown, target));
        assertEquals(3, target.downs.size());
        assertEquals(KeyEvent.KEYCODE_META_LEFT, target.downs.get(0).getKeyCode());
        assertEquals(KeyEvent.KEYCODE_HOME, target.downs.get(1).getKeyCode());
        assertEquals(KeyEvent.KEYCODE_ESCAPE, target.downs.get(2).getKeyCode());
        assertEquals(1, target.ups.size());
        assertEquals(KeyEvent.KEYCODE_META_LEFT, target.ups.get(0).getKeyCode());

        // Device volume and virtual navigation bar keys are still never intercepted.
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, volDown, target));
        assertFalse(KeyboardAccessibilityService.handleKeyEvent(true, virtualHome, target));
        assertEquals(3, target.downs.size());
    }

    @Test
    public void serviceLifecycleConfiguresMinimalKeyFilterAndUpdatesEnabledState() {
        ServiceController<KeyboardAccessibilityService> controller =
                Robolectric.buildService(KeyboardAccessibilityService.class).create();
        KeyboardAccessibilityService service = controller.get();
        Context context = RuntimeEnvironment.getApplication();
        assertFalse(KeyboardAccessibilityService.isEnabled(context));

        AccessibilityServiceInfo info = KeyboardAccessibilityService.buildServiceInfo(context.getPackageName(), null);
        assertNotNull(info);
        assertEquals(0, info.eventTypes);
        assertEquals(AccessibilityServiceInfo.FEEDBACK_GENERIC, info.feedbackType);
        assertEquals(AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS, info.flags);
        assertNotNull(info.packageNames);
        assertEquals(1, info.packageNames.length);
        assertEquals(context.getPackageName(), info.packageNames[0]);

        service.onServiceConnected();
        assertTrue(KeyboardAccessibilityService.isEnabled(context));

        InputDevice keyboard = hardwareDevice(
                7, "USB Keyboard", true, InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        KeyEvent homeDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        assertFalse("Must pass through when no stream is focused", service.onKeyEvent(homeDown));

        RecordingTarget target = new RecordingTarget();
        KeyboardAccessibilityService.setActiveTarget(target);
        assertTrue("Must swallow hardware keyboard Home during focused stream", service.onKeyEvent(homeDown));
        assertEquals(1, target.downs.size());

        KeyboardAccessibilityService.clearActiveTarget(target);
        assertFalse("Must stop intercepting immediately after target clears", service.onKeyEvent(homeDown));

        service.onUnbind(null);
        assertFalse(KeyboardAccessibilityService.isEnabled(context));
        controller.destroy();
    }

    @Test
    public void deviceControlKeysAreNeverIntercepted() {
        for (int keyCode : new int[] {
                KeyEvent.KEYCODE_VOLUME_UP,
                KeyEvent.KEYCODE_VOLUME_DOWN,
                KeyEvent.KEYCODE_VOLUME_MUTE,
                KeyEvent.KEYCODE_POWER,
                KeyEvent.KEYCODE_SLEEP,
                KeyEvent.KEYCODE_WAKEUP,
                KeyEvent.KEYCODE_BRIGHTNESS_UP,
                KeyEvent.KEYCODE_BRIGHTNESS_DOWN,
                KeyEvent.KEYCODE_CAMERA,
                KeyEvent.KEYCODE_HEADSETHOOK,
                KeyEvent.KEYCODE_CALL,
                KeyEvent.KEYCODE_ENDCALL
        }) {
            assertTrue("Expected excluded system key: " + keyCode,
                    KeyboardAccessibilityService.isExcludedSystemKey(keyCode));
        }
        assertFalse(KeyboardAccessibilityService.isExcludedSystemKey(KeyEvent.KEYCODE_META_LEFT));
        assertFalse(KeyboardAccessibilityService.isExcludedSystemKey(KeyEvent.KEYCODE_HOME));
        assertFalse(KeyboardAccessibilityService.isExcludedSystemKey(KeyEvent.KEYCODE_TAB));
        assertFalse(KeyboardAccessibilityService.isExcludedSystemKey(KeyEvent.KEYCODE_ESCAPE));
    }

    @Test
    public void hardwareKeyboardClassifierAcceptsKeyboardsAndRejectsOtherDevices() {
        // Standard alphabetic hardware keyboard: Win, Home, Esc, Back, Alt+Tab.
        assertTrue(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 125, 0, 5,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));
        assertTrue(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, 5,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));

        // External keyboard secondary HID consumer interface sending Home.
        assertTrue(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, 6,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, false, false));

        // External keyboard consumer interface with Linux KEY_ESC scan code 1 mapped to Back.
        assertTrue(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 1, 0, 6,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, false, false));

        // Reject virtual hard keys (nav bar Home/Back/Recents) and soft keyboard events.
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 0, KeyEvent.FLAG_VIRTUAL_HARD_KEY, 5,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A, 0, KeyEvent.FLAG_SOFT_KEYBOARD, 5,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));

        // Reject virtual / missing device and synthetic deviceId < 0.
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 0, 0, -1,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 0, 0, 5,
                InputDevice.SOURCE_KEYBOARD, true, true, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));

        // Reject gamepads, TV remotes, mouse buttons, mouse consumer Back/Forward, and built-in gpio-keys.
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_MODE, 0, 0, 8,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_GAMEPAD, true, false, true,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, true, false));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 0, 0, 9,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_DPAD, true, false, true,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, false, true));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, 0, 10,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 275, 0, 11,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, false, false));
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, 12,
                InputDevice.SOURCE_KEYBOARD, true, false, false,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC, false, false));

        // Reject ACTION_MULTIPLE.
        assertFalse(KeyboardAccessibilityService.isHardwareKeyboardEvent(
                KeyEvent.ACTION_MULTIPLE, KeyEvent.KEYCODE_A, 30, 0, 5,
                InputDevice.SOURCE_KEYBOARD, true, false, true,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC, false, false));
    }

    @Test
    public void explicitKeyboardBackMappingPrecedesEscapeNormalization() {
        InputDevice keyboard = hardwareDevice(
                5, "Keyboard", true, InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        RecordingTarget target = new RecordingTarget();
        target.backAsMeta = true;
        for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
            KeyEvent event = keyEvent(action, KeyEvent.KEYCODE_BACK, 1, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
            assertTrue(KeyboardAccessibilityService.handleKeyEvent(true, event, target));
        }
        assertEquals(KeyEvent.KEYCODE_BACK, target.downs.get(0).getKeyCode());
        assertEquals(KeyEvent.KEYCODE_BACK, target.ups.get(0).getKeyCode());
    }

    @Test
    public void normalizesScanCode1BackAndHomeToEscapePreservingMetadata() {
        InputDevice keyboard = hardwareDevice(
                5, "USB Keyboard", true, InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        KeyEvent escAsBack = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 1, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent normalizedBack = KeyboardAccessibilityService.normalizeEvent(escAsBack);
        assertEquals(KeyEvent.KEYCODE_ESCAPE, normalizedBack.getKeyCode());
        assertEquals(100L, normalizedBack.getDownTime());
        assertEquals(120L, normalizedBack.getEventTime());
        assertEquals(KeyEvent.META_ALT_ON, normalizedBack.getMetaState());
        assertEquals(5, normalizedBack.getDeviceId());
        assertEquals(1, normalizedBack.getScanCode());
        assertEquals(InputDevice.SOURCE_KEYBOARD, normalizedBack.getSource());

        KeyEvent escAsHome = keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_HOME, 1, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        KeyEvent normalizedHome = KeyboardAccessibilityService.normalizeEvent(escAsHome);
        assertEquals(KeyEvent.KEYCODE_ESCAPE, normalizedHome.getKeyCode());
        assertEquals(KeyEvent.ACTION_UP, normalizedHome.getAction());

        // Dedicated Home key (scan code 172) keeps KEYCODE_HOME for Browser Home translation.
        KeyEvent home = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_HOME, 172, 0, InputDevice.SOURCE_KEYBOARD, keyboard);
        assertSame(home, KeyboardAccessibilityService.normalizeEvent(home));
    }

    @Test
    public void parsesEnabledAccessibilityServicesSetting() {
        Context context = RuntimeEnvironment.getApplication();
        ComponentName expected = new ComponentName(context, KeyboardAccessibilityService.class);
        String pkg = context.getPackageName();

        assertFalse(KeyboardAccessibilityService.isServiceListedInEnabledSetting(null, expected));
        assertFalse(KeyboardAccessibilityService.isServiceListedInEnabledSetting("", expected));
        assertFalse(KeyboardAccessibilityService.isServiceListedInEnabledSetting(
                "com.example.other/.Service", expected));
        assertTrue(KeyboardAccessibilityService.isServiceListedInEnabledSetting(
                pkg + "/com.limelight.binding.input.KeyboardAccessibilityService", expected));
        assertTrue(KeyboardAccessibilityService.isServiceListedInEnabledSetting(
                "com.example.other/.Service:" + pkg + "/com.limelight.binding.input.KeyboardAccessibilityService",
                expected));

        // Verify Context-backed Settings.Secure lookup as well.
        Settings.Secure.putInt(context.getContentResolver(), Settings.Secure.ACCESSIBILITY_ENABLED, 0);
        Settings.Secure.putString(context.getContentResolver(), Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                expected.flattenToString());
        assertFalse(KeyboardAccessibilityService.isEnabled(context));

        Settings.Secure.putInt(context.getContentResolver(), Settings.Secure.ACCESSIBILITY_ENABLED, 1);
        assertTrue(KeyboardAccessibilityService.isEnabled(context));

        Settings.Secure.putString(context.getContentResolver(), Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES, "");
        assertFalse(KeyboardAccessibilityService.isEnabled(context));

        KeyboardAccessibilityService.setServiceConnectedForTest(true);
        assertTrue(KeyboardAccessibilityService.isEnabled(context));
    }
}
