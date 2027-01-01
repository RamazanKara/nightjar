/**
 * Pure-Java Bluetooth HID output report encoders and device-matching helpers for
 * {@link BluetoothHidRumbleCompanion}.
 *
 * <p>Only hardware-verified Bluetooth HID rumble protocols are enabled here:
 * <ul>
 *   <li>DualShock 4 (v1 {@code 054C:05C4}, v2 {@code 054C:09CC}):
 *       78-byte report {@code 0x11} with {@code hw_control = 0xC0}, {@code valid_flag0 = 0x03}
 *       (rumble + lightbar together for third-party DS4 compatibility per Linux
 *       {@code drivers/hid/hid-playstation.c}), and little-endian CRC-32 seeded with {@code 0xA2}.</li>
 *   <li>DualSense ({@code 054C:0CE6}, DualSense Edge {@code 054C:0DF2}): 78-byte report
 *       {@code 0x31} with 4-bit rolling sequence in byte 1, tag {@code 0x10} in byte 2,
 *       {@code valid_flag0 = 0x03} (compatible vibration + haptics select), and little-endian
 *       CRC-32 seeded with {@code 0xA2} per Linux {@code drivers/hid/hid-playstation.c} and
 *       SDL {@code src/joystick/hidapi/SDL_hidapi_ps5.c}.</li>
 * </ul>
 */
package com.limelight.binding.input.haptics;

import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.zip.CRC32;

public final class BluetoothHidRumbleReports {
    static final int SONY_VENDOR_ID = 0x054C;
    static final int DS4_V1_PRODUCT_ID = 0x05C4;
    static final int DS4_V2_PRODUCT_ID = 0x09CC;
    static final int DUALSENSE_PRODUCT_ID = 0x0CE6;
    static final int DUALSENSE_EDGE_PRODUCT_ID = 0x0DF2;

    static final int SONY_BT_REPORT_SIZE = 78;
    static final int SONY_BT_CRC_SEED = 0xA2;

    /** Default DS4 lightbar color matching Linux {@code hid-sony} Player 1 blue ({@code 0x000040}). */
    static final int DEFAULT_DS4_LED_R = 0x00;
    static final int DEFAULT_DS4_LED_G = 0x00;
    static final int DEFAULT_DS4_LED_B = 0x40;

    private static final Pattern MAC_PATTERN =
            Pattern.compile("([0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5})");
    private static final char[] HEX_DIGITS = "0123456789ABCDEF".toCharArray();

    public enum Protocol {
        DS4,
        DUALSENSE
    }

    private BluetoothHidRumbleReports() {
    }

    /** Returns the supported Bluetooth HID rumble protocol for {@code vendorId:productId}, or null. */
    public static Protocol protocolFor(int vendorId, int productId) {
        if (vendorId != SONY_VENDOR_ID) {
            return null;
        }
        if (productId == DS4_V2_PRODUCT_ID || productId == DS4_V1_PRODUCT_ID) {
            return Protocol.DS4;
        }
        if (productId == DUALSENSE_PRODUCT_ID || productId == DUALSENSE_EDGE_PRODUCT_ID) {
            return Protocol.DUALSENSE;
        }
        return null;
    }

    /** Converts an unsigned 16-bit GameStream motor intensity to 0..255, keeping any non-zero level at >= 1. */
    public static int scaleMotor(short motor) {
        int unsigned = motor & 0xFFFF;
        if (unsigned == 0) {
            return 0;
        }
        int scaled = unsigned >>> 8;
        return scaled == 0 ? 1 : scaled;
    }

    /** Builds a 78-byte Bluetooth HID output report signed with the PlayStation {@code 0xA2} CRC-32. */
    public static byte[] buildReport(
            Protocol protocol, int leftStrong, int rightWeak, int seq, int ledR, int ledG, int ledB) {
        int l = clampByte(leftStrong);
        int r = clampByte(rightWeak);
        byte[] report = new byte[SONY_BT_REPORT_SIZE];
        if (protocol == Protocol.DS4) {
            report[0] = 0x11;                   // DS4 BT output report ID
            report[1] = (byte) 0xC0;            // DS4_OUTPUT_HWCTL_HID (0x80) | CRC32 (0x40)
            report[2] = 0x00;                   // audio_control
            report[3] = 0x03;                   // valid_flag0: MOTOR (0x01) | LED (0x02)
            report[6] = (byte) r;               // motor_right (weak / high-frequency)
            report[7] = (byte) l;               // motor_left (strong / low-frequency)
            report[8] = (byte) clampByte(ledR); // lightbar R
            report[9] = (byte) clampByte(ledG); // lightbar G
            report[10] = (byte) clampByte(ledB);// lightbar B
        } else if (protocol == Protocol.DUALSENSE) {
            report[0] = 0x31;                        // DS_OUTPUT_REPORT_BT
            report[1] = (byte) ((seq & 0x0F) << 4);  // 4-bit rolling sequence in high nibble
            report[2] = 0x10;                        // DS_OUTPUT_TAG
            report[3] = 0x03;                        // common.valid_flag0: COMPATIBLE_VIBRATION | HAPTICS_SELECT
            report[4] = 0x00;                        // common.valid_flag1
            report[5] = (byte) r;                    // common.motor_right (weak / high-frequency)
            report[6] = (byte) l;                    // common.motor_left (strong / low-frequency)
        } else {
            throw new IllegalArgumentException("Unsupported protocol: " + protocol);
        }
        signOutputCrc32(report);
        return report;
    }

    /** Computes CRC-32 over {@code 0xA2} followed by {@code report[0..len-5]} and writes it little-endian. */
    public static void signOutputCrc32(byte[] report) {
        int crcOffset = report.length - 4;
        CRC32 crc = new CRC32();
        crc.update(SONY_BT_CRC_SEED);
        crc.update(report, 0, crcOffset);
        int value = (int) crc.getValue();
        report[crcOffset] = (byte) value;
        report[crcOffset + 1] = (byte) (value >>> 8);
        report[crcOffset + 2] = (byte) (value >>> 16);
        report[crcOffset + 3] = (byte) (value >>> 24);
    }

    public static String toHex(byte[] data) {
        char[] out = new char[data.length * 2];
        for (int i = 0; i < data.length; i++) {
            int v = data[i] & 0xFF;
            out[i * 2] = HEX_DIGITS[v >>> 4];
            out[i * 2 + 1] = HEX_DIGITS[v & 0x0F];
        }
        return new String(out);
    }

    public static String extractMac(String text) {
        if (text == null || text.isEmpty()) {
            return null;
        }
        Matcher matcher = MAC_PATTERN.matcher(text);
        return matcher.find() ? matcher.group(1).toUpperCase(Locale.US) : null;
    }

    public static String normalizePadName(String name) {
        if (name == null) {
            return "";
        }
        String trimmed = name.trim();
        if (trimmed.endsWith(" Touchpad")) {
            trimmed = trimmed.substring(0, trimmed.length() - " Touchpad".length()).trim();
        } else if (trimmed.endsWith(" Motion Sensors")) {
            trimmed = trimmed.substring(0, trimmed.length() - " Motion Sensors".length()).trim();
        }
        return trimmed;
    }

    public static boolean nameMatchesProtocolFamily(String btDeviceName, Protocol protocol) {
        if (btDeviceName == null || protocol == null) {
            return false;
        }
        String lower = btDeviceName.toLowerCase(Locale.US);
        if (protocol == Protocol.DS4) {
            return lower.contains("wireless controller") || lower.contains("dualshock");
        }
        return lower.contains("dualsense") || lower.contains("wireless controller");
    }

    private static int clampByte(int value) {
        return Math.max(0, Math.min(255, value));
    }
}
