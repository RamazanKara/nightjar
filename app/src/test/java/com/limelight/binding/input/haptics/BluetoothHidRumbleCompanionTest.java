/**
 * Unit tests for {@link BluetoothHidRumbleCompanion}: hidden {@code BluetoothHidHost} method
 * classification, transport preference and fallback ordering, graceful degradation when hidden
 * methods or permissions are unavailable, multi-controller ambiguity guards, and non-gamepad
 * peripheral exclusion (TV remotes, keyboards, mice).
 */
package com.limelight.binding.input.haptics;

import android.app.Application;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothClass;
import android.bluetooth.BluetoothDevice;

import com.limelight.binding.input.ControllerHandler;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class BluetoothHidRumbleCompanionTest {

    public static final class FakeHidHostProxy {
        final List<String> calls = new ArrayList<>();
        boolean sendDataHexResult = true;
        boolean setReportHexResult = true;
        boolean throwOnSendData = false;

        public boolean sendData(BluetoothDevice device, String hex) {
            calls.add("sendDataHex:" + hex.length());
            if (throwOnSendData) {
                throw new SecurityException("blocked");
            }
            return sendDataHexResult;
        }

        public boolean setReport(BluetoothDevice device, byte reportType, String hex) {
            calls.add("setReportHex:" + reportType + ":" + hex.length());
            return setReportHexResult;
        }
    }

    public static final class FakeByteHidHostProxy {
        final List<String> calls = new ArrayList<>();

        public boolean sendData(BluetoothDevice device, byte[] report) {
            calls.add("sendDataBytes:" + report.length);
            return true;
        }

        public boolean setReport(BluetoothDevice device, int reportType, byte[] report) {
            calls.add("setReportBytes:" + reportType + ":" + report.length);
            return true;
        }
    }

    @Test
    public void classifiesAllFourHidHostMethodSignatures() throws Exception {
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SEND_DATA_HEX,
                BluetoothHidRumbleCompanion.classifyMethod(
                        FakeHidHostProxy.class.getMethod("sendData", BluetoothDevice.class, String.class)));
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SET_REPORT_HEX,
                BluetoothHidRumbleCompanion.classifyMethod(
                        FakeHidHostProxy.class.getMethod("setReport", BluetoothDevice.class, byte.class, String.class)));
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SEND_DATA_BYTES,
                BluetoothHidRumbleCompanion.classifyMethod(
                        FakeByteHidHostProxy.class.getMethod("sendData", BluetoothDevice.class, byte[].class)));
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SET_REPORT_BYTES,
                BluetoothHidRumbleCompanion.classifyMethod(
                        FakeByteHidHostProxy.class.getMethod("setReport", BluetoothDevice.class, int.class, byte[].class)));
    }

    @Test
    public void prefersSendDataOverSetReportAndFallsBackGracefully() throws Exception {
        BluetoothDevice device = BluetoothAdapter.getDefaultAdapter().getRemoteDevice("00:11:22:33:44:55");
        FakeHidHostProxy proxy = new FakeHidHostProxy();
        Map<BluetoothHidRumbleCompanion.SendForm, Method> methods = new LinkedHashMap<>();
        methods.put(BluetoothHidRumbleCompanion.SendForm.SET_REPORT_HEX,
                FakeHidHostProxy.class.getMethod("setReport", BluetoothDevice.class, byte.class, String.class));
        methods.put(BluetoothHidRumbleCompanion.SendForm.SEND_DATA_HEX,
                FakeHidHostProxy.class.getMethod("sendData", BluetoothDevice.class, String.class));

        byte[] report = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DS4, 200, 100, 0, 0, 0, 0x40);

        BluetoothHidRumbleCompanion.SendForm used = BluetoothHidRumbleCompanion.invokeFirstWorking(
                methods, null, proxy, device, report);
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SEND_DATA_HEX, used);
        assertEquals(1, proxy.calls.size());
        assertEquals("sendDataHex:156", proxy.calls.get(0));

        // When sendData throws SecurityException, invokeFirstWorking degrades cleanly to setReport.
        proxy.calls.clear();
        proxy.throwOnSendData = true;
        BluetoothHidRumbleCompanion.SendForm fallback = BluetoothHidRumbleCompanion.invokeFirstWorking(
                methods, BluetoothHidRumbleCompanion.SendForm.SEND_DATA_HEX, proxy, device, report);
        assertEquals(BluetoothHidRumbleCompanion.SendForm.SET_REPORT_HEX, fallback);
        assertEquals(2, proxy.calls.size());
        assertEquals("setReportHex:2:156", proxy.calls.get(1));

        // When both transports fail, returns null without throwing.
        proxy.calls.clear();
        proxy.setReportHexResult = false;
        assertNull(BluetoothHidRumbleCompanion.invokeFirstWorking(methods, null, proxy, device, report));
    }

    @Test
    public void returnsNullWhenNoMethodsOrProxyAvailable() {
        BluetoothDevice device = BluetoothAdapter.getDefaultAdapter().getRemoteDevice("00:11:22:33:44:55");
        byte[] report = BluetoothHidRumbleReports.buildReport(
                BluetoothHidRumbleReports.Protocol.DUALSENSE, 128, 0, 1, 0, 0, 0);
        assertNull(BluetoothHidRumbleCompanion.invokeFirstWorking(new LinkedHashMap<>(), null, new Object(), device, report));
        assertNull(BluetoothHidRumbleCompanion.invokeFirstWorking(null, null, null, device, report));
    }

    @Test
    public void refusesAmbiguousIdenticalNamePadsWithoutMacAndMatchesWhenMacPresent() {
        BluetoothAdapter adapter = BluetoothAdapter.getDefaultAdapter();
        BluetoothDevice padA = adapter.getRemoteDevice("00:11:22:33:44:01");
        BluetoothDevice padB = adapter.getRemoteDevice("00:11:22:33:44:02");
        Shadows.shadowOf(padA).setName("Wireless Controller");
        Shadows.shadowOf(padB).setName("Wireless Controller");

        // Android 12-13 case: two identical-name DS4 pads without exposed Bluetooth MACs.
        ControllerHandler.BtHidSlotCandidate c0NoMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 0, 0x054C, 0x09CC, "Wireless Controller Touchpad", "hash-a", "InputDevice{}");
        ControllerHandler.BtHidSlotCandidate c1NoMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 1, 0x054C, 0x05C4, "Wireless Controller Touchpad", "hash-b", "InputDevice{}");

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> ambiguous =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Arrays.asList(c0NoMac, c1NoMac), Arrays.asList(padA, padB));
        assertTrue("Must not guess when two identical-name pads lack MACs", ambiguous.isEmpty());

        // Android 14+ case: Bluetooth MAC exposed in InputDevice details -> deterministic 1:1 mapping.
        ControllerHandler.BtHidSlotCandidate c0WithMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 0, 0x054C, 0x09CC, "Wireless Controller", "hash-a",
                "InputDevice{bluetoothAddress=00:11:22:33:44:02}");
        ControllerHandler.BtHidSlotCandidate c1WithMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 1, 0x054C, 0x05C4, "Wireless Controller", "hash-b",
                "InputDevice{bluetoothAddress=00:11:22:33:44:01}");

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> exact =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Arrays.asList(c0WithMac, c1WithMac), Arrays.asList(padA, padB));
        assertEquals(2, exact.size());
        assertEquals("00:11:22:33:44:02", exact.get(c0WithMac).getAddress());
        assertEquals("00:11:22:33:44:01", exact.get(c1WithMac).getAddress());

        // Direct getBluetoothAddress() MAC takes precedence even when deviceDetails omits it.
        ControllerHandler.BtHidSlotCandidate c0DirectMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 0, 7, 0x054C, 0x09CC, "Wireless Controller", "hash-a", "InputDevice{}",
                "00:11:22:33:44:02");
        ControllerHandler.BtHidSlotCandidate c1DirectMac = new ControllerHandler.BtHidSlotCandidate(
                (short) 1, 8, 0x054C, 0x05C4, "Wireless Controller", "hash-b", "InputDevice{}",
                "00:11:22:33:44:01");
        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> direct =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Arrays.asList(c0DirectMac, c1DirectMac), Arrays.asList(padA, padB));
        assertEquals("00:11:22:33:44:02", direct.get(c0DirectMac).getAddress());
        assertEquals("00:11:22:33:44:01", direct.get(c1DirectMac).getAddress());

        // Distinct names (e.g. DS4 + DualSense on Android 13 without MAC) still match cleanly.
        BluetoothDevice ds5 = adapter.getRemoteDevice("00:11:22:33:44:03");
        Shadows.shadowOf(ds5).setName("DualSense Wireless Controller");
        ControllerHandler.BtHidSlotCandidate ds5Cand = new ControllerHandler.BtHidSlotCandidate(
                (short) 1, 0x054C, 0x0CE6, "DualSense Wireless Controller", "hash-c", "InputDevice{}");

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> distinct =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Arrays.asList(c0NoMac, ds5Cand), Arrays.asList(padA, ds5));
        assertEquals(2, distinct.size());
        assertEquals("00:11:22:33:44:01", distinct.get(c0NoMac).getAddress());
        assertEquals("00:11:22:33:44:03", distinct.get(ds5Cand).getAddress());
    }

    @Test
    public void passFourSkipsNonGamepadPeripheralsLikeTvRemotesAndKeyboards() {
        BluetoothAdapter adapter = BluetoothAdapter.getDefaultAdapter();
        BluetoothDevice tvRemote = adapter.getRemoteDevice("AA:BB:CC:DD:EE:01");
        Shadows.shadowOf(tvRemote).setName("TCL RC902V");
        BluetoothClass remoteClass = ReflectionHelpers.callConstructor(
                BluetoothClass.class,
                ReflectionHelpers.ClassParameter.from(int.class, 0x00050C)); // Peripheral / Remote Control
        Shadows.shadowOf(tvRemote).setBluetoothClass(remoteClass);

        ControllerHandler.BtHidSlotCandidate xbox = new ControllerHandler.BtHidSlotCandidate(
                (short) 0, 5, 0x045E, 0x0B13, "Xbox Wireless Controller", "hash", "InputDevice{}", null);

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> matched =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Collections.singletonList(xbox), Collections.singletonList(tvRemote));
        assertTrue("TV remote must not be bound as a controller in Pass 4", matched.isEmpty());

        // A peripheral with gamepad CoD (0x0508) and custom brand name still matches in Pass 4.
        BluetoothDevice thirdPartyPad = adapter.getRemoteDevice("AA:BB:CC:DD:EE:02");
        Shadows.shadowOf(thirdPartyPad).setName("Custom Pad");
        BluetoothClass gamepadClass = ReflectionHelpers.callConstructor(
                BluetoothClass.class,
                ReflectionHelpers.ClassParameter.from(int.class, 0x000508)); // Peripheral / Gamepad
        Shadows.shadowOf(thirdPartyPad).setBluetoothClass(gamepadClass);

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> padMatched =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Collections.singletonList(xbox), Collections.singletonList(thirdPartyPad));
        assertEquals(thirdPartyPad, padMatched.get(xbox));
    }

    @Test
    public void matchCandidatesToleratesNullEntriesAndMissingNameWithoutCrashing() {
        BluetoothAdapter adapter = BluetoothAdapter.getDefaultAdapter();
        BluetoothDevice unnamed = adapter.getRemoteDevice("AA:BB:CC:DD:EE:09");
        ControllerHandler.BtHidSlotCandidate xbox = new ControllerHandler.BtHidSlotCandidate(
                (short) 0, 5, 0x045E, 0x0B13, "Xbox Wireless Controller", "hash", "InputDevice{}", null);

        Map<ControllerHandler.BtHidSlotCandidate, BluetoothDevice> matched =
                BluetoothHidRumbleCompanion.matchCandidates(
                        Collections.singletonList(xbox), Arrays.asList(null, unnamed));
        assertEquals(unnamed, matched.get(xbox));
    }
}
