/**
 * Passive output-only rumble sink for an Android-owned controller whose motors are driven
 * through an auxiliary channel without taking ownership of gamepad input (for example a vendor
 * USB HID interface or Android's Bluetooth HID host).
 */
package com.limelight.binding.input.haptics;

public interface UsbRumbleSink {
    void rumble(short lowFreqMotor, short highFreqMotor);

    /** Whether this sink also drives left and right trigger motors. */
    default boolean hasTriggerMotors() {
        return false;
    }

    /** Drives all four motors (already shaped by vibration strength) when {@link #hasTriggerMotors()} is true. */
    default void rumble(short lowFreqMotor, short highFreqMotor, short leftTrigger, short rightTrigger) {
        rumble(lowFreqMotor, highFreqMotor);
    }

    /** Optional RGB lightbar update so Bluetooth HID companions preserve game-selected LED colors. */
    default void setLed(byte r, byte g, byte b) {
    }

    void stop();
}
