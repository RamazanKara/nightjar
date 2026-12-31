package com.limelight.binding.input.capture;

import android.app.Activity;
import android.app.Application;
import android.os.Looper;
import android.view.InputDevice;
import android.view.View;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;

import java.time.Duration;

import static org.junit.Assert.assertEquals;
import static org.robolectric.Shadows.shadowOf;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = PointerCaptureLifecycleTest.Mouse.class)
public class PointerCaptureLifecycleTest {
    @Implements(InputDevice.class)
    public static class Mouse {
        static int sources = InputDevice.SOURCE_MOUSE;

        @Implementation protected static int[] getDeviceIds() { return new int[]{1}; }
        @Implementation protected static InputDevice getDevice(int id) {
            return Shadow.newInstanceOf(InputDevice.class);
        }
        @Implementation protected boolean supportsSource(int source) {
            return (sources & source) == source;
        }
    }

    @After
    public void plainMouseAgain() {
        Mouse.sources = InputDevice.SOURCE_MOUSE;
    }

    /** A keyboard cover may call itself a touchscreen as well; Samsung's pen device does too, but names no touchpad. */
    @Test
    public void aKeyboardCoverThatAlsoReportsATouchscreenIsCaptured() {
        int penDevice = InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE;
        assertEquals(0, capturesWith(penDevice));
        assertEquals(1, capturesWith(penDevice | InputDevice.SOURCE_TOUCHPAD));
        assertEquals(1, capturesWith(penDevice | InputDevice.SOURCE_TOUCHPAD | InputDevice.SOURCE_JOYSTICK));
        assertEquals("a screen with a touchpad source has no keyboard", 0, capturesWith(
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_TOUCHPAD | InputDevice.SOURCE_MOUSE));
    }

    private static int capturesWith(int sources) {
        Mouse.sources = sources;
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        CaptureView view = new CaptureView(activity);
        AndroidNativePointerCaptureProvider provider = new AndroidNativePointerCaptureProvider(activity, view);
        provider.enableCapture();
        int requests = view.requests;
        provider.disableCapture();
        return requests;
    }

    private static class CaptureView extends View {
        int requests;
        CaptureView(android.content.Context context) { super(context); }
        @Override public void requestPointerCapture() { requests++; }
        @Override public boolean hasWindowFocus() { return true; }
    }

    @Test
    public void legacyCaptureUsesTheSameRequestAfterFocusAndDeviceChanges() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        CaptureView view = new CaptureView(activity);
        AndroidNativePointerCaptureProvider provider = new AndroidNativePointerCaptureProvider(activity, view);
        provider.enableCapture();
        provider.onWindowFocusChanged(false);
        provider.onWindowFocusChanged(true);
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
        assertEquals(2, view.requests);
        provider.onInputDeviceAdded(2);
        assertEquals(3, view.requests);
        provider.disableCapture();
    }

    @Test
    public void delayedFocusCallbackCannotCaptureAfterInputWasDisabled() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        CaptureView view = new CaptureView(activity);
        AndroidNativePointerCaptureProvider provider = new AndroidNativePointerCaptureProvider(activity, view);
        provider.enableCapture();
        assertEquals(1, view.requests);
        provider.onWindowFocusChanged(true);
        provider.disableCapture();
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
        assertEquals(1, view.requests);
    }

    @Test
    public void chromeOsFeatureCheckRunsOnceInConstructorNotPerHotplugOrDeviceLoop() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        shadowOf(activity.getPackageManager())
                .setSystemFeature("org.chromium.arc.device_management", false);
        int[] pmLookups = {0};
        android.content.ContextWrapper wrapped = new android.content.ContextWrapper(activity) {
            @Override
            public android.content.pm.PackageManager getPackageManager() {
                pmLookups[0]++;
                return super.getPackageManager();
            }
        };
        CaptureView view = new CaptureView(wrapped);
        pmLookups[0] = 0;

        AndroidNativePointerCaptureProvider nonChrome =
                new AndroidNativePointerCaptureProvider(activity, view);
        assertEquals("isChromeOs lookup must happen once in constructor", 1, pmLookups[0]);
        assertEquals(false, (boolean) org.robolectric.util.ReflectionHelpers.getField(nonChrome, "isChromeOs"));

        // Flip system feature after construction and exercise hotplug + capture methods.
        shadowOf(activity.getPackageManager())
                .setSystemFeature("org.chromium.arc.device_management", true);
        nonChrome.enableCapture();
        nonChrome.hideCursor();
        nonChrome.onInputDeviceAdded(1);
        nonChrome.onInputDeviceChanged(1);
        nonChrome.onInputDeviceRemoved(1);
        nonChrome.showCursor();
        nonChrome.disableCapture();
        assertEquals("hotplug and capture lifecycle must not re-query PackageManager", 1, pmLookups[0]);
        assertEquals(false, (boolean) org.robolectric.util.ReflectionHelpers.getField(nonChrome, "isChromeOs"));

        // A freshly constructed provider observes the updated ChromeOS feature flag.
        AndroidNativePointerCaptureProvider chrome =
                new AndroidNativePointerCaptureProvider(activity, view);
        assertEquals(2, pmLookups[0]);
        assertEquals(true, (boolean) org.robolectric.util.ReflectionHelpers.getField(chrome, "isChromeOs"));
    }
}
