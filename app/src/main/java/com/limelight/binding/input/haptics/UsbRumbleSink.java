/**
 * Transport-neutral rumble sink implemented by output-only USB companions
 * (such as {@link GameSirHidRumbleSink}).
 */
package com.limelight.binding.input.haptics;

/**
 * Output-only USB rumble sink paired alongside an Android kernel-owned gamepad.
 */
public interface UsbRumbleSink {
    void rumble(short lowFreqMotor, short highFreqMotor);

    /** Optional RGB lightbar update so Bluetooth HID companions preserve game-selected LED colors. */
    default void setLed(byte r, byte g, byte b) {
    }

    void stop();
}
