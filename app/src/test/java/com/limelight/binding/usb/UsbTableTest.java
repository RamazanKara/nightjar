package com.limelight.binding.usb;

import android.app.Application;
import android.content.Context;
import android.hardware.usb.UsbDevice;

import com.limelight.binding.input.driver.UsbPads;
import com.limelight.binding.usb.UsbTable.Act;
import com.limelight.binding.usb.UsbTable.Kind;
import com.limelight.binding.usb.UsbTable.Row;
import com.limelight.binding.usb.UsbTable.Stand;
import com.limelight.binding.usb.UsbTable.State;
import com.limelight.binding.usb.UsbTable.Way;
import com.limelight.binding.usb.UsbTable.Weight;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

/** The table of kinds as Java sees it: the rules themselves have their tests in nightjar-policy's {@code usb_devices}. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbTableTest {
    private final Context context = RuntimeEnvironment.getApplication();
    private final UsbAnswers answers = new UsbAnswers(context);

    @After
    public void forget() {
        UsbAnswers.streamStarts(false, "pc");
        UsbAnswers.before(context, "pc");
    }

    private List<Row> rows(Stand stand, boolean ask, String pc, UsbDevice... devices) {
        return UsbTable.rows(Arrays.asList(devices), answers, device -> stand, ask, pc, false);
    }

    private Row row(UsbDevice device) {
        return rows(Stand.HERE, true, "ready", device).get(0);
    }

    @Test
    public void everyWayFromAskingToStaying() {
        List<Row> rows = rows(Stand.HERE, true, "ready", UsbGear.wheel("/1"), UsbGear.stick("/2"), UsbGear.drive("/3"), UsbGear.keyboard("/4"),
                UsbGear.network("/5"), UsbPads.xboxOne("/6"));
        // The network adapter stays, so the list leaves it out.
        assertEquals(Arrays.asList("/1", "/2", "/3", "/4", "/6"), rows.stream().map(row -> row.device.getDeviceName()).toList());
        assertEquals(Arrays.asList(Kind.WHEEL, Kind.STICK, Kind.DRIVE, Kind.KEYBOARD, Kind.CONTROLLER), rows.stream().map(row -> row.kind).toList());
        assertEquals(Arrays.asList(Way.ASK, Way.ASK, Way.LIST, Way.BEHIND, Way.STREAM), rows.stream().map(row -> row.way).toList());
        assertEquals(Arrays.asList(true, true, false, false, false), rows.stream().map(row -> row.asks).toList());
        assertEquals(Arrays.asList(Act.USE, Act.USE, Act.USE, null, null), rows.stream().map(row -> row.act).toList());
        assertTrue("a keyboard stops working here", rows.get(3).stopsHere);
        assertEquals("046d:c24f", rows.get(0).key);
    }

    @Test
    public void nobodyIsAskedWithTheSettingOffOrAPcThatTakesNone() {
        assertTrue(rows(Stand.HERE, true, "needs_setup", UsbGear.wheel("/1")).get(0).asks);
        assertFalse(rows(Stand.HERE, false, "ready", UsbGear.wheel("/1")).get(0).asks);
        for (String pc : new String[] {"off", "not_allowed", null}) assertFalse("" + pc, rows(Stand.HERE, true, pc, UsbGear.wheel("/1")).get(0).asks);
    }

    @Test
    public void theAnswerStaysWithTheModelAndADriveComesOnce() {
        Row wheel = row(UsbGear.wheel("/1")), drive = row(UsbGear.drive("/2"));
        assertTrue(wheel.remembers);
        assertFalse(drive.remembers);
        answers.answer(wheel.key, wheel.remembers, true);
        answers.answer(drive.key, drive.remembers, true);
        // Plugged in again it has another path.
        wheel = row(UsbGear.wheel("/7"));
        assertEquals(State.COMES_ALONG, wheel.state);
        assertEquals(Act.KEEP, wheel.act);
        assertFalse(wheel.asks);
        assertEquals(State.COMES_ONCE, row(UsbGear.drive("/2")).state);
        answers.answer(wheel.key, wheel.remembers, false);
        wheel = row(UsbGear.wheel("/8"));
        assertEquals(State.STAYS_HERE, wheel.state);
        assertEquals(Act.USE, wheel.act);
        assertFalse(wheel.asks);
        assertEquals("another model has its own answer", true, row(UsbGear.otherWheel("/1")).asks);
    }

    @Test
    public void whereADeviceStandsWithThePc() {
        State[] states = {null, State.ON_ITS_WAY, State.ON_PC, State.WAITING, State.FAILED};
        Weight[] weights = {null, Weight.QUIET, Weight.FULL, Weight.WARN, Weight.WARN};
        for (Stand stand : Stand.values()) {
            if (stand == Stand.HERE) continue;
            Row row = rows(stand, true, "ready", UsbGear.wheel("/1")).get(0);
            assertEquals(states[stand.ordinal()], row.state);
            assertEquals(stand.name(), weights[stand.ordinal()], row.weight);
            assertFalse(row.asks);
        }
        assertEquals(Act.GIVE_BACK, rows(Stand.ON_PC, true, "ready", UsbGear.keyboard("/1")).get(0).act);
        assertEquals(Act.USE, rows(Stand.FAILED, true, "ready", UsbGear.wheel("/1")).get(0).act);
    }

    @Test
    public void withoutDevicesNothingIsAsked() {
        assertEquals(Collections.emptyList(), rows(Stand.HERE, true, "ready"));
    }

    /** 8.3.0 could mark a network adapter: its row stays until that is taken back. */
    @Test
    public void whatStaysIsListedWhileItIsMarked() {
        UsbDevice network = UsbGear.network("/5");
        assertTrue(rows(Stand.HERE, true, "ready", network).isEmpty());
        answers.bringAlong("0bda:8153", false, true);
        Row row = row(network);
        assertEquals(Way.STAYS, row.way);
        assertEquals(Act.KEEP, row.act);
        assertEquals(Act.KEEP, UsbTable.rows(List.of(network), answers, device -> Stand.HERE, false, "ready", true).get(0).act);
        answers.answer(row.key, row.remembers, false);
        assertTrue(rows(Stand.HERE, true, "ready", network).isEmpty());
    }
}
