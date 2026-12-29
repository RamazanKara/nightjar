/**
 * Opt-in GitHub-only {@link android.accessibilityservice.AccessibilityService} that intercepts
 * hardware keyboard events (such as Windows, Alt+Tab, Esc-mapped-to-Back, and Home) strictly while
 * a Nightjar stream activity is focused and Send system keys is active.
 *
 * Adapted on 2026-12-29 by RamazanKara's Rubylight (formerly Butterpollo,
 * https://github.com/RamazanKara/Rubylight, GPL-3.0-only) from Artemis
 * (https://github.com/ClassicOldSong/moonlight-android, branch moonlight-noir, commit 030c79fd9f,
 * axi, ClassicOldSong and contributors, GPL-3.0): KeyboardAccessibilityService.java and
 * keyboard_accessibility_service.xml. Modified for Nightjar to omit window-content retrieval,
 * gate to GitHub builds only (stripped in store builds), restrict interception strictly to focused
 * streams with Send system keys enabled, leave device/gamepad/remote/mouse/virtual keys untouched,
 * and preserve full key metadata when normalizing Linux KEY_ESC scan code 1 events.
 */
package com.limelight.binding.input;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.AccessibilityServiceInfo;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.provider.Settings;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.accessibility.AccessibilityEvent;

import androidx.annotation.VisibleForTesting;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;

import java.lang.ref.WeakReference;

/**
 * Intercepts hardware keyboard events strictly while a focused {@code Game} activity is streaming
 * with Send system keys enabled. Stripped from store builds ({@code -PgithubUpdates=false}).
 */
public class KeyboardAccessibilityService extends AccessibilityService {
    /** Linux input scan code for physical {@code KEY_ESC}. */
    static final int LINUX_SCAN_CODE_ESC = 1;

    /** Callback implemented by {@code Game} while it holds window focus during a stream. */
    public interface StreamKeyTarget {
        /** Returns true strictly while the stream is active, focused, grabbed, and sending system keys. */
        boolean isCapturingSystemKeys();

        /** Leave keyboard Back intact when the stream maps it to the Windows key. */
        default boolean mapsKeyboardBack() { return false; }

        /** Forwards an intercepted hardware key press to the stream. */
        boolean onAccessibilityKeyDown(KeyEvent event);

        /** Forwards an intercepted hardware key release to the stream. */
        boolean onAccessibilityKeyUp(KeyEvent event);
    }

    private static volatile WeakReference<StreamKeyTarget> activeTarget;
    private static volatile boolean serviceConnected;

    /** Registers the currently focused stream activity as the sole target for key interception. */
    public static void setActiveTarget(StreamKeyTarget target) {
        if (!BuildConfig.KEYBOARD_ACCESSIBILITY || target == null) {
            return;
        }
        activeTarget = new WeakReference<>(target);
    }

    /** Clears {@code target} if it is still the registered target, leaving any newer stream untouched. */
    public static void clearActiveTarget(StreamKeyTarget target) {
        WeakReference<StreamKeyTarget> current = activeTarget;
        if (current == null) {
            return;
        }
        StreamKeyTarget existing = current.get();
        if (existing == null || existing == target) {
            activeTarget = null;
        }
    }

    static StreamKeyTarget currentTarget() {
        WeakReference<StreamKeyTarget> ref = activeTarget;
        return ref != null ? ref.get() : null;
    }

    @VisibleForTesting
    static void resetForTest() {
        activeTarget = null;
        serviceConnected = false;
    }

    @VisibleForTesting
    static void setServiceConnectedForTest(boolean connected) {
        serviceConnected = connected;
    }

    /** Returns true when this build includes the service and the user has enabled it in Android Settings. */
    public static boolean isEnabled(Context context) {
        if (!BuildConfig.KEYBOARD_ACCESSIBILITY || context == null) {
            return false;
        }
        if (serviceConnected) {
            return true;
        }
        try {
            int accessibilityEnabled = Settings.Secure.getInt(
                    context.getContentResolver(), Settings.Secure.ACCESSIBILITY_ENABLED, 0);
            if (accessibilityEnabled != 1) {
                return false;
            }
            String enabledServices = Settings.Secure.getString(
                    context.getContentResolver(), Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
            return isServiceListedInEnabledSetting(
                    enabledServices, new ComponentName(context, KeyboardAccessibilityService.class));
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    /** Checks whether {@code expected} appears in Android's colon-separated {@code ENABLED_ACCESSIBILITY_SERVICES} setting. */
    public static boolean isServiceListedInEnabledSetting(String enabledServices, ComponentName expected) {
        if (enabledServices == null || enabledServices.isEmpty() || expected == null) {
            return false;
        }
        int start = 0;
        int length = enabledServices.length();
        while (start <= length) {
            int colon = enabledServices.indexOf(':', start);
            int end = colon < 0 ? length : colon;
            if (end > start) {
                String entry = enabledServices.substring(start, end).trim();
                ComponentName parsed = ComponentName.unflattenFromString(entry);
                if (expected.equals(parsed)) {
                    return true;
                }
            }
            if (colon < 0) {
                break;
            }
            start = colon + 1;
        }
        return false;
    }

    /** Device-control keys that always stay with Android (volume, power, brightness, calls). */
    public static boolean isExcludedSystemKey(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_VOLUME_UP:
            case KeyEvent.KEYCODE_VOLUME_DOWN:
            case KeyEvent.KEYCODE_VOLUME_MUTE:
            case KeyEvent.KEYCODE_POWER:
            case KeyEvent.KEYCODE_SLEEP:
            case KeyEvent.KEYCODE_WAKEUP:
            case KeyEvent.KEYCODE_BRIGHTNESS_UP:
            case KeyEvent.KEYCODE_BRIGHTNESS_DOWN:
            case KeyEvent.KEYCODE_CAMERA:
            case KeyEvent.KEYCODE_HEADSETHOOK:
            case KeyEvent.KEYCODE_CALL:
            case KeyEvent.KEYCODE_ENDCALL:
                return true;
            default:
                return false;
        }
    }

    /**
     * Returns whether {@code event} originates from a physical hardware keyboard (including an
     * external keyboard's HID consumer-control interface for keys such as Home), excluding virtual
     * navigation keys, soft keyboards, gamepads, TV remotes, built-in gpio-keys, and mouse buttons.
     */
    public static boolean isHardwareKeyboardEvent(KeyEvent event) {
        if (event == null) {
            return false;
        }
        InputDevice device = event.getDevice();
        boolean hasDevice = device != null;
        boolean virtualDevice = !hasDevice || device.isVirtual();
        boolean externalDevice = hasDevice && (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || device.isExternal());
        int keyboardType = hasDevice ? device.getKeyboardType() : InputDevice.KEYBOARD_TYPE_NONE;
        boolean gamepadDevice = hasDevice && ControllerDeviceClassifier.isGamepadDevice(device);
        boolean remoteControl = ControllerHandler.isRemoteControlEvent(event);
        return isHardwareKeyboardEvent(
                event.getAction(),
                event.getKeyCode(),
                event.getScanCode(),
                event.getFlags(),
                event.getDeviceId(),
                event.getSource(),
                hasDevice,
                virtualDevice,
                externalDevice,
                keyboardType,
                gamepadDevice,
                remoteControl);
    }

    static boolean isHardwareKeyboardEvent(int action, int keyCode, int scanCode, int flags,
                                           int deviceId, int source, boolean hasDevice,
                                           boolean virtualDevice, boolean externalDevice,
                                           int keyboardType, boolean gamepadDevice,
                                           boolean remoteControl) {
        if (action != KeyEvent.ACTION_DOWN && action != KeyEvent.ACTION_UP) {
            return false;
        }
        if ((flags & (KeyEvent.FLAG_VIRTUAL_HARD_KEY | KeyEvent.FLAG_SOFT_KEYBOARD)) != 0) {
            return false;
        }
        if (deviceId < 0 || !hasDevice || virtualDevice) {
            return false;
        }
        if (KeyEvent.isGamepadButton(keyCode) || gamepadDevice || remoteControl) {
            return false;
        }
        if ((source & InputDevice.SOURCE_KEYBOARD) != InputDevice.SOURCE_KEYBOARD) {
            return false;
        }
        if ((source & InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
                || (source & InputDevice.SOURCE_MOUSE_RELATIVE) == InputDevice.SOURCE_MOUSE_RELATIVE) {
            return false;
        }
        if (keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
            return true;
        }
        // External keyboard HID consumer interfaces (for example KEY_HOMEPAGE -> KEYCODE_HOME)
        // report KEYBOARD_TYPE_NON_ALPHABETIC. Keep built-in gpio-keys and mouse Back/Forward
        // consumer interfaces out of interception.
        if (!externalDevice) {
            return false;
        }
        if ((keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_FORWARD)
                && scanCode != LINUX_SCAN_CODE_ESC) {
            return false;
        }
        return true;
    }

    /**
     * Normalizes keyboards that map physical Linux {@code KEY_ESC} (scan code 1) to Android Back
     * or Home into {@link KeyEvent#KEYCODE_ESCAPE} while preserving event timestamps and metadata.
     */
    static KeyEvent normalizeEvent(KeyEvent event) {
        int keyCode = event.getKeyCode();
        if (event.getScanCode() == LINUX_SCAN_CODE_ESC
                && (keyCode == KeyEvent.KEYCODE_BACK || keyCode == KeyEvent.KEYCODE_HOME)) {
            return new KeyEvent(
                    event.getDownTime(),
                    event.getEventTime(),
                    event.getAction(),
                    KeyEvent.KEYCODE_ESCAPE,
                    event.getRepeatCount(),
                    event.getMetaState(),
                    event.getDeviceId(),
                    event.getScanCode(),
                    event.getFlags(),
                    event.getSource());
        }
        return event;
    }

    static boolean handleKeyEvent(KeyEvent event, StreamKeyTarget target) {
        return handleKeyEvent(BuildConfig.KEYBOARD_ACCESSIBILITY, event, target);
    }

    static boolean handleKeyEvent(boolean buildEnabled, KeyEvent event, StreamKeyTarget target) {
        if (!buildEnabled || event == null || target == null) {
            return false;
        }
        int action = event.getAction();
        if (action != KeyEvent.ACTION_DOWN && action != KeyEvent.ACTION_UP) {
            return false;
        }
        if (!target.isCapturingSystemKeys()) {
            return false;
        }
        if (isExcludedSystemKey(event.getKeyCode()) || !isHardwareKeyboardEvent(event)) {
            return false;
        }
        InputDevice device = event.getDevice();
        KeyEvent forwarded = event.getKeyCode() == KeyEvent.KEYCODE_BACK && target.mapsKeyboardBack()
                && device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC
                ? event : normalizeEvent(event);
        return action == KeyEvent.ACTION_DOWN
                ? target.onAccessibilityKeyDown(forwarded)
                : target.onAccessibilityKeyUp(forwarded);
    }

    static AccessibilityServiceInfo buildServiceInfo(String packageName, AccessibilityServiceInfo base) {
        AccessibilityServiceInfo info = base != null ? base : new AccessibilityServiceInfo();
        info.packageNames = packageName != null ? new String[] { packageName } : null;
        info.eventTypes = 0;
        info.feedbackType = AccessibilityServiceInfo.FEEDBACK_GENERIC;
        info.flags = AccessibilityServiceInfo.FLAG_REQUEST_FILTER_KEY_EVENTS;
        info.notificationTimeout = 100;
        return info;
    }

    @Override
    protected void onServiceConnected() {
        super.onServiceConnected();
        if (!BuildConfig.KEYBOARD_ACCESSIBILITY) {
            return;
        }
        serviceConnected = true;
        setServiceInfo(buildServiceInfo(getPackageName(), getServiceInfo()));
        LimeLog.info("KeyboardAccessibilityService connected");
    }

    @Override
    public boolean onKeyEvent(KeyEvent event) {
        if (!BuildConfig.KEYBOARD_ACCESSIBILITY) {
            return false;
        }
        if (handleKeyEvent(event, currentTarget())) {
            return true;
        }
        return super.onKeyEvent(event);
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        // Key-event filter only; no accessibility events are processed.
    }

    @Override
    public void onInterrupt() {
        // No spoken or haptic feedback to interrupt.
    }

    @Override
    public boolean onUnbind(Intent intent) {
        serviceConnected = false;
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        serviceConnected = false;
        super.onDestroy();
    }
}
