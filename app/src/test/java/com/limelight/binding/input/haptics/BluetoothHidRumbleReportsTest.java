/**
 * Unit tests for {@link BluetoothHidRumbleReports}: VID/PID protocol selection (Sony, Xbox,
 * 8BitDo), 16-bit motor scaling, DualShock 4, DualSense, Xbox and 8BitDo Bluetooth HID output
 * report encoding byte for byte, PlayStation {@code 0xA2} CRC-32, rolling sequence wrap, MAC
 * parsing, and pad name matching.
 */
package com.limelight.binding.input.haptics;

import org.junit.Test;

import java.util.zip.CRC32;

import static org.junit.Assert.*;

public class BluetoothHidRumbleReportsTest {
    private static final short OFF = 0;
    private static final short FULL = (short) 0xFFFF;
    private static final short HALF = (short) 0x8000;

    @Test
    public void protocolSelectionCoversSonyXboxAndEightBitDoAndSkipsUnsupported() {
        // Sony PlayStation (hardware-verified in #596)
        assertEquals(BluetoothHidRumbleReports.Protocol.DS4,
                BluetoothHidRumbleReports.protocolFor(0x054C, 0x05C4));
        assertEquals(BluetoothHidRumbleReports.Protocol.DS4,
                BluetoothHidRumbleReports.protocolFor(0x054C, 0x09CC));
        assertEquals(BluetoothHidRumbleReports.Protocol.DUALSENSE,
                BluetoothHidRumbleReports.protocolFor(0x054C, 0x0CE6));
        assertEquals(BluetoothHidRumbleReports.Protocol.DUALSENSE,
                BluetoothHidRumbleReports.protocolFor(0x054C, 0x0DF2));

        // Microsoft Xbox Wireless Controllers confirmed by moonlight-tcl, Linux hid-microsoft.c and xpadneo
        for (int pid : new int[] {0x02E0, 0x02FD, 0x0B05, 0x0B13, 0x0B20, 0x0B22}) {
            assertEquals("Xbox PID 0x" + Integer.toHexString(pid),
                    BluetoothHidRumbleReports.Protocol.XBOX,
                    BluetoothHidRumbleReports.protocolFor(0x045E, pid));
        }
        // Xbox Adaptive Controller (045E:0B21) has no force feedback in hid-microsoft.c or xpadneo
        assertNull(BluetoothHidRumbleReports.protocolFor(0x045E, 0x0B21));

        // 8BitDo (from moonlight-tcl)
        assertEquals(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3,
                BluetoothHidRumbleReports.protocolFor(0x2DC8, 0x202F));
        assertEquals(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G,
                BluetoothHidRumbleReports.protocolFor(0x2DC8, 0x3012));

        // Sony USB wireless dongle (054C:0BA0) and unknown controllers must return null.
        assertNull(BluetoothHidRumbleReports.protocolFor(0x054C, 0x0BA0));
        assertNull(BluetoothHidRumbleReports.protocolFor(0x054C, 0x0000));
        assertNull(BluetoothHidRumbleReports.protocolFor(0x2DC8, 0x9999));
    }

    @Test
    public void protocolCapabilitiesAndPacingMatchHardwareProvenValues() {
        assertFalse(BluetoothHidRumbleReports.Protocol.DS4.hasTriggerMotors());
        assertEquals(16L, BluetoothHidRumbleReports.Protocol.DS4.minReportIntervalMs());

        assertFalse(BluetoothHidRumbleReports.Protocol.DUALSENSE.hasTriggerMotors());
        assertEquals(16L, BluetoothHidRumbleReports.Protocol.DUALSENSE.minReportIntervalMs());

        assertTrue(BluetoothHidRumbleReports.Protocol.XBOX.hasTriggerMotors());
        assertEquals(20L, BluetoothHidRumbleReports.Protocol.XBOX.minReportIntervalMs());

        assertTrue(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3.hasTriggerMotors());
        assertEquals(20L, BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3.minReportIntervalMs());

        assertFalse(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G.hasTriggerMotors());
        assertEquals(20L, BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G.minReportIntervalMs());
    }

    @Test
    public void scaleMotorMapsUnsigned16BitWithNonZeroFloor() {
        assertEquals(0, BluetoothHidRumbleReports.scaleMotor((short) 0x0000));
        assertEquals(1, BluetoothHidRumbleReports.scaleMotor((short) 0x0001));
        assertEquals(1, BluetoothHidRumbleReports.scaleMotor((short) 0x00FF));
        assertEquals(128, BluetoothHidRumbleReports.scaleMotor((short) 0x8000));
        assertEquals(220, BluetoothHidRumbleReports.scaleMotor((short) 0xDC00));
        assertEquals(255, BluetoothHidRumbleReports.scaleMotor((short) 0xFFFF));
    }

    @Test
    public void ds4ReportMatchesLinuxHidPlaystationLayoutAndCrc32() {
        byte[] report = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DS4,
                220, 45, 0,
                0x10, 0x20, 0x40);

        assertEquals(78, report.length);
        assertEquals((byte) 0x11, report[0]);
        assertEquals((byte) 0xC0, report[1]);
        assertEquals((byte) 0x00, report[2]);
        assertEquals((byte) 0x03, report[3]); // MOTOR | LED
        assertEquals((byte) 45, report[6]);   // right/weak
        assertEquals((byte) 220, report[7]);  // left/strong
        assertEquals((byte) 0x10, report[8]); // LED R
        assertEquals((byte) 0x20, report[9]); // LED G
        assertEquals((byte) 0x40, report[10]);// LED B
        assertValidPlayStationCrc32(report);

        // 16-bit overload produces byte-identical DS4 report.
        byte[] viaShorts = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DS4,
                (short) (220 << 8), (short) (45 << 8), FULL, FULL,
                0, 0x10, 0x20, 0x40);
        assertArrayEquals(report, viaShorts);
    }

    @Test
    public void dualSenseReportMatchesLinuxHidPlaystationLayoutAndRollingSequence() {
        byte[] report = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DUALSENSE,
                255, 160, 0x1F,
                0, 0, 0);

        assertEquals(78, report.length);
        assertEquals((byte) 0x31, report[0]);
        assertEquals((byte) 0xF0, report[1]); // seq 0x1F masked to 0x0F in high nibble
        assertEquals((byte) 0x10, report[2]); // DS_OUTPUT_TAG
        assertEquals((byte) 0x03, report[3]); // COMPATIBLE_VIBRATION | HAPTICS_SELECT
        assertEquals((byte) 0x00, report[4]);
        assertEquals((byte) 160, report[5]);  // right/weak
        assertEquals((byte) 255, report[6]);  // left/strong
        assertValidPlayStationCrc32(report);

        byte[] viaShorts = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DUALSENSE,
                FULL, (short) (160 << 8), OFF, OFF,
                0x1F, 0, 0, 0);
        assertArrayEquals(report, viaShorts);

        byte[] wrapped = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DUALSENSE, 0, 0, 16, 0, 0, 0);
        assertEquals((byte) 0x00, wrapped[1]);
        assertValidPlayStationCrc32(wrapped);
    }

    @Test
    public void xboxReportMatchesReport0x03ByteForByte() {
        assertEquals("030F00006464FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, FULL, FULL, OFF, OFF));
        assertEquals("030F00003232FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, HALF, HALF, OFF, OFF));
        assertEquals("030F64000000FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, OFF, OFF, FULL, OFF));
        assertEquals("030F00640000FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, OFF, OFF, OFF, FULL));
        assertEquals("030F00006400FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, FULL, OFF, OFF, OFF));
        assertEquals("030F00000000FF00FF", hex(BluetoothHidRumbleReports.Protocol.XBOX, OFF, OFF, OFF, OFF));
    }

    @Test
    public void eightBitDoReportsMatchByteForByte() {
        assertEquals("05FF000000", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3, FULL, OFF, OFF, OFF));
        assertEquals("0500FF0000", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3, OFF, FULL, OFF, OFF));
        assertEquals("0500008000", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3, OFF, OFF, HALF, OFF));
        assertEquals("05000000FF", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3, OFF, OFF, OFF, FULL));
        assertEquals("0500000000", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_3, OFF, OFF, OFF, OFF));

        assertEquals("A5DBFF00", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G, FULL, OFF, FULL, FULL));
        assertEquals("A5DB0080", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G, OFF, HALF, OFF, OFF));
        assertEquals("A5DB0000", hex(BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G, OFF, OFF, OFF, OFF));
    }

    @Test
    public void macExtractionAndPadNameNormalizationWork() {
        assertEquals("AA:BB:CC:DD:EE:FF",
                BluetoothHidRumbleReports.extractMac("InputDevice{bluetoothAddress=aa:bb:cc:dd:ee:ff}"));
        assertNull(BluetoothHidRumbleReports.extractMac("no-address-here"));
        assertNull(BluetoothHidRumbleReports.extractMac(null));

        assertEquals("Wireless Controller",
                BluetoothHidRumbleReports.normalizePadName("Wireless Controller Touchpad"));
        assertEquals("DualSense Wireless Controller",
                BluetoothHidRumbleReports.normalizePadName("DualSense Wireless Controller Motion Sensors"));
        assertTrue(BluetoothHidRumbleReports.nameMatchesProtocolFamily(
                "Wireless Controller", BluetoothHidRumbleReports.Protocol.DS4));
        assertTrue(BluetoothHidRumbleReports.nameMatchesProtocolFamily(
                "DualSense Wireless Controller", BluetoothHidRumbleReports.Protocol.DUALSENSE));
        assertTrue(BluetoothHidRumbleReports.nameMatchesProtocolFamily(
                "Xbox Wireless Controller", BluetoothHidRumbleReports.Protocol.XBOX));
        assertTrue(BluetoothHidRumbleReports.nameMatchesProtocolFamily(
                "8BitDo Ultimate wireless", BluetoothHidRumbleReports.Protocol.EIGHTBITDO_ULTIMATE_24G));
        assertFalse(BluetoothHidRumbleReports.nameMatchesProtocolFamily(
                "8BitDo Ultimate wireless", BluetoothHidRumbleReports.Protocol.DS4));
    }

    @Test
    public void toHexProducesUppercasePairs() {
        assertEquals("11C00003FF",
                BluetoothHidRumbleReports.toHex(new byte[] {0x11, (byte) 0xC0, 0x00, 0x03, (byte) 0xFF}));
    }

    private static String hex(
            BluetoothHidRumbleReports.Protocol protocol, short low, short high, short left, short right) {
        return BluetoothHidRumbleReports.toHex(
                BluetoothHidRumbleReports.buildReport(protocol, low, high, left, right, 0, 0, 0, 0));
    }

    private static void assertValidPlayStationCrc32(byte[] report) {
        CRC32 crc = new CRC32();
        crc.update(0xA2);
        crc.update(report, 0, report.length - 4);
        int expected = (int) crc.getValue();
        int actual = (report[74] & 0xFF)
                | ((report[75] & 0xFF) << 8)
                | ((report[76] & 0xFF) << 16)
                | ((report[77] & 0xFF) << 24);
        assertEquals(expected, actual);
    }
}
