package com.limelight.preferences;

import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.media.AudioManager;
import android.os.Build;
import android.view.InputDevice;

import com.limelight.binding.audio.MicRoute;

/**
 * What this device has that some settings act on, for the rows Settings shows only where they can do something
 * (SettingRules.whenApplies). Asked each time the rows are placed: an attached mouse or keyboard shows its rows at once.
 * Where Android cannot tell, the answer is yes, so a row stays rather than hiding on a guess.
 */
interface SettingDevices {
    /** A physical touchpad (a laptop's or keyboard cover's, or a controller's): SOURCE_TOUCHPAD, as TrackpadContext reads it. */
    boolean touchpad();

    /** A mouse: its speed and Back and Forward buttons (GameTouchInput, GameKeyboardInput). */
    boolean mouse();

    /** A stylus or Bluetooth pen: its barrel and tail button mappings (StylusButtonMapper). */
    default boolean stylus() { return false; }

    /** A physical keyboard whose Back key KeyboardTranslator.isKeyboardBack takes. */
    boolean keyboard();

    /** Bluetooth LE Audio earbuds or a headset, whose microphone Android can open for a game's sound (AudioOutputSupport.pcmAttributes). */
    default boolean leAudioEarbuds() { return false; }

    /** A hinge (Android 11 and later): its panels are what Ready the decoder for folding sizes for (GameVideoOutput.coveringStreamSize). */
    boolean folds();

    /** A TV, Android TV or Fire TV: its MediaTek decoders know Full frame rate (StreamSettingsRowBindings.updateMtkTuningEntries). */
    boolean television();

    /**
     * A touch screen, which the touch modes, the on-screen controller and an external display's trackpad all take
     * their touches from; it cannot come or go during a stream.
     */
    boolean touchscreen();

    /** This device as Android reports it now. */
    static SettingDevices of(Context context) {
        Context app = context.getApplicationContext();
        return new SettingDevices() {
            @Override public boolean touchscreen() {
                return app.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN);
            }

            @Override public boolean touchpad() {
                return any(app, device -> device.supportsSource(InputDevice.SOURCE_TOUCHPAD));
            }

            @Override public boolean mouse() {
                return any(app, device -> device.supportsSource(InputDevice.SOURCE_MOUSE) ||
                        device.supportsSource(InputDevice.SOURCE_MOUSE_RELATIVE));
            }

            @Override public boolean stylus() {
                return any(app, device -> device.supportsSource(InputDevice.SOURCE_STYLUS) ||
                        device.supportsSource(InputDevice.SOURCE_BLUETOOTH_STYLUS));
            }

            @Override public boolean keyboard() {
                // Keyboards and gamepads share SOURCE_CLASS_BUTTON. Match each complete source.
                return any(app, device -> device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC &&
                        device.supportsSource(InputDevice.SOURCE_KEYBOARD) &&
                        !device.supportsSource(InputDevice.SOURCE_GAMEPAD) &&
                        !device.supportsSource(InputDevice.SOURCE_JOYSTICK));
            }

            @Override public boolean leAudioEarbuds() {
                AudioManager audio = (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
                return audio != null && MicRoute.leHeadsetConnected(audio);
            }

            @Override public boolean folds() {
                return Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
                        app.getPackageManager().hasSystemFeature(PackageManager.FEATURE_SENSOR_HINGE_ANGLE);
            }

            @Override public boolean television() {
                PackageManager pm = app.getPackageManager();
                return pm.hasSystemFeature(PackageManager.FEATURE_LEANBACK) || pm.hasSystemFeature("amazon.hardware.fire_tv");
            }
        };
    }

    /** Whether any non-virtual input device matches. */
    static boolean any(Context context, java.util.function.Predicate<InputDevice> matches) {
        InputManager input = (InputManager) context.getSystemService(Context.INPUT_SERVICE);
        if (input == null) return true;
        for (int id : input.getInputDeviceIds()) {
            InputDevice device = input.getInputDevice(id);
            if (device != null && !device.isVirtual() && matches.test(device)) return true;
        }
        return false;
    }
}
