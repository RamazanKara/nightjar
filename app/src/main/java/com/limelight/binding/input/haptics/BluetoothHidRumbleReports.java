/**
 * Pure-Java Bluetooth HID output report encoders and device-matching helpers for
 * {@link BluetoothHidRumbleCompanion} and {@link BluetoothRumbleTest}.
 *
 * <p>Supported Bluetooth HID rumble protocols:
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
 *   <li>Xbox Wireless Controllers over Bluetooth ({@code 045E:0B13} Series X|S,
 *       {@code 045E:02E0}/{@code 02FD}/{@code 0B20} One S, {@code 045E:0B05}/{@code 0B22} Elite 2):
 *       9-byte output report {@code 0x03} with four motors (left trigger, right trigger, strong,
 *       weak in percent 0..100, duration 2.55 s, pause 0, 255 repeats). The report layout for
 *       {@code 045E:0B13} and the 20 ms pace are ported from {@code pabragin/moonlight-tcl} commit
 *       {@code 441c630} (Copyright (C) 2026 Pavel Bragin, GPL-3.0). Product IDs {@code 02E0},
 *       {@code 02FD}, {@code 0B20}, {@code 0B05} and {@code 0B22} are verified against Linux
 *       {@code drivers/hid/hid-microsoft.c} ({@code MS_QUIRK_FF} / {@code struct xb1s_ff_report})
 *       and {@code atar-axis/xpadneo} ({@code hid-xpadneo/src/xpadneo/core.c}, {@code xpadneo.h});
 *       the Xbox Adaptive Controller ({@code 045E:0B21}) is omitted because neither lists force
 *       feedback for it.</li>
 *   <li>8BitDo Ultimate 3 ({@code 2DC8:202F}): 5-byte output report {@code 0x05} (strong, weak,
 *       left trigger, right trigger), ported from {@code pabragin/moonlight-tcl} commit
 *       {@code 441c630} (Pavel Bragin, GPL-3.0).</li>
 *   <li>8BitDo Ultimate 2.4G in D mode ({@code 2DC8:3012}): 4-byte output report
 *       {@code A5 DB} (strong, weak), ported from {@code pabragin/moonlight-tcl} commit
 *       {@code 441c630} (command by antoniskoutsouras, GPL-3.0).</li>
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

    static final int MICROSOFT_VENDOR_ID = 0x045E;
    static final int XBOX_ONE_S_OLD_PRODUCT_ID = 0x02E0;
    static final int XBOX_ONE_S_BT_PRODUCT_ID = 0x02FD;
    static final int XBOX_ELITE_2_BT_PRODUCT_ID = 0x0B05;
    static final int XBOX_SERIES_BT_PRODUCT_ID = 0x0B13;
    static final int XBOX_ONE_S_BLE_PRODUCT_ID = 0x0B20;
    static final int XBOX_ELITE_2_BLE_PRODUCT_ID = 0x0B22;

    static final int EIGHTBITDO_VENDOR_ID = 0x2DC8;
    static final int EIGHTBITDO_ULTIMATE_3_PRODUCT_ID = 0x202F;
    static final int EIGHTBITDO_ULTIMATE_24G_PRODUCT_ID = 0x3012;

    static final int SONY_BT_REPORT_SIZE = 78;
    static final int SONY_BT_CRC_SEED = 0xA2;

    /** 60 Hz pacing used for hardware-verified PlayStation Bluetooth reports. */
    static final long PLAYSTATION_MIN_INTERVAL_MS = 16L;
    /** 50 Hz pacing used for Xbox and 8BitDo Bluetooth reports (from moonlight-tcl). */
    static final long XBOX_EIGHTBITDO_MIN_INTERVAL_MS = 20L;

    /** Default DS4 lightbar color matching Linux {@code hid-sony} Player 1 blue ({@code 0x000040}). */
    static final int DEFAULT_DS4_LED_R = 0x00;
    static final int DEFAULT_DS4_LED_G = 0x00;
    static final int DEFAULT_DS4_LED_B = 0x40;

    private static final Pattern MAC_PATTERN =
            Pattern.compile("([0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5})");
    private static final char[] HEX_DIGITS = "0123456789ABCDEF".toCharArray();

    public enum Protocol {
        DS4(false, PLAYSTATION_MIN_INTERVAL_MS),
        DUALSENSE(false, PLAYSTATION_MIN_INTERVAL_MS),
        XBOX(true, XBOX_EIGHTBITDO_MIN_INTERVAL_MS),
        EIGHTBITDO_ULTIMATE_3(true, XBOX_EIGHTBITDO_MIN_INTERVAL_MS),
        EIGHTBITDO_ULTIMATE_24G(false, XBOX_EIGHTBITDO_MIN_INTERVAL_MS);

        private final boolean triggerMotors;
        private final long minReportIntervalMs;

        Protocol(boolean triggerMotors, long minReportIntervalMs) {
            this.triggerMotors = triggerMotors;
            this.minReportIntervalMs = minReportIntervalMs;
        }

        public boolean hasTriggerMotors() {
            return triggerMotors;
        }

        public long minReportIntervalMs() {
            return minReportIntervalMs;
        }
    }

    private BluetoothHidRumbleReports() {
    }

    /** Returns the supported Bluetooth HID rumble protocol for {@code vendorId:productId}, or null. */
    public static Protocol protocolFor(int vendorId, int productId) {
        if (vendorId == SONY_VENDOR_ID) {
            if (productId == DS4_V2_PRODUCT_ID || productId == DS4_V1_PRODUCT_ID) {
                return Protocol.DS4;
            }
            if (productId == DUALSENSE_PRODUCT_ID || productId == DUALSENSE_EDGE_PRODUCT_ID) {
                return Protocol.DUALSENSE;
            }
            return null;
        }
        if (vendorId == MICROSOFT_VENDOR_ID) {
            switch (productId) {
                case XBOX_ONE_S_OLD_PRODUCT_ID:
                case XBOX_ONE_S_BT_PRODUCT_ID:
                case XBOX_ELITE_2_BT_PRODUCT_ID:
                case XBOX_SERIES_BT_PRODUCT_ID:
                case XBOX_ONE_S_BLE_PRODUCT_ID:
                case XBOX_ELITE_2_BLE_PRODUCT_ID:
                    return Protocol.XBOX;
                default:
                    return null;
            }
        }
        if (vendorId == EIGHTBITDO_VENDOR_ID) {
            if (productId == EIGHTBITDO_ULTIMATE_3_PRODUCT_ID) {
                return Protocol.EIGHTBITDO_ULTIMATE_3;
            }
            if (productId == EIGHTBITDO_ULTIMATE_24G_PRODUCT_ID) {
                return Protocol.EIGHTBITDO_ULTIMATE_24G;
            }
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

    /** Converts an unsigned 16-bit GameStream motor intensity to Xbox Bluetooth percent 0..100. */
    public static int scalePercent(short motor) {
        return ((motor & 0xFFFF) * 100 + 32767) / 65535;
    }

    /** Converts an unsigned 16-bit GameStream motor intensity to its high byte 0..255 (8BitDo). */
    public static int topByte(short motor) {
        return (motor & 0xFFFF) >>> 8;
    }

    /** Builds a 78-byte PlayStation Bluetooth HID output report signed with the {@code 0xA2} CRC-32. */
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
            throw new IllegalArgumentException("Unsupported PlayStation protocol: " + protocol);
        }
        signOutputCrc32(report);
        return report;
    }

    /**
     * Builds the Bluetooth HID output report for any supported protocol from unsigned 16-bit motor
     * levels (already shaped by vibration strength).
     */
    public static byte[] buildReport(
            Protocol protocol,
            short lowFreq,
            short highFreq,
            short leftTrigger,
            short rightTrigger,
            int seq,
            int ledR,
            int ledG,
            int ledB) {
        if (protocol == null) {
            throw new IllegalArgumentException("Protocol must not be null");
        }
        switch (protocol) {
            case DS4:
            case DUALSENSE:
                return buildReport(protocol, scaleMotor(lowFreq), scaleMotor(highFreq), seq, ledR, ledG, ledB);
            case XBOX:
                return new byte[] {
                        0x03,
                        0x0F,
                        (byte) scalePercent(leftTrigger),
                        (byte) scalePercent(rightTrigger),
                        (byte) scalePercent(lowFreq),
                        (byte) scalePercent(highFreq),
                        (byte) 0xFF,
                        0x00,
                        (byte) 0xFF
                };
            case EIGHTBITDO_ULTIMATE_3:
                return new byte[] {
                        0x05,
                        (byte) topByte(lowFreq),
                        (byte) topByte(highFreq),
                        (byte) topByte(leftTrigger),
                        (byte) topByte(rightTrigger)
                };
            case EIGHTBITDO_ULTIMATE_24G:
                return new byte[] {
                        (byte) 0xA5,
                        (byte) 0xDB,
                        (byte) topByte(lowFreq),
                        (byte) topByte(highFreq)
                };
            default:
                throw new IllegalArgumentException("Unsupported protocol: " + protocol);
        }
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
        switch (protocol) {
            case DS4:
                return lower.contains("wireless controller") || lower.contains("dualshock");
            case DUALSENSE:
                return lower.contains("dualsense") || lower.contains("wireless controller");
            case XBOX:
                return lower.contains("xbox");
            case EIGHTBITDO_ULTIMATE_3:
            case EIGHTBITDO_ULTIMATE_24G:
                return lower.contains("8bitdo");
            default:
                return false;
        }
    }

    private static int clampByte(int value) {
        return Math.max(0, Math.min(255, value));
    }
}
