package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;

import com.limelight.binding.input.ControllerPreparationTestSupport.Connection;
import com.limelight.binding.input.ControllerPreparationTestSupport.Pad;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static com.limelight.binding.input.ControllerPreparationTestSupport.*;
import static org.junit.Assert.*;

/** Who is Player 1, changed while a stream runs: what the PC gets, and which controller the PC's answers reach. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {ControllerPreparationTestSupport.ControllerBridge.class, UsbPads.Connection.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerPlayersTest {
    private ActivityController<Activity> activity;
    private Connection connection;
    private PreferenceConfiguration prefs;
    private ControllerHandler handler;

    /** A DualSense that notes what it is told. */
    private static final class Felt extends Pad {
        final List<String> felt = new ArrayList<>();

        Felt(int id) { super(id, (short) (MoonBridge.LI_CCAP_RUMBLE | MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL)); }

        @Override public synchronized void rumble(short low, short high) { felt.add("rumble " + low); }
        @Override public synchronized void setLed(byte r, byte g, byte b) { felt.add("light " + r); }
        @Override public synchronized void setMotionEventState(byte type, short rate) { felt.add("motion " + type + " " + rate); }

        synchronized List<String> take() {
            List<String> out = new ArrayList<>(felt);
            felt.clear();
            return out;
        }
    }

    @Before public void start() {
        NightjarInputJni.playersForget();
        activity = Robolectric.buildActivity(Activity.class).create();
        connection = new Connection(73) {
            @Override public ComputerDetails getHostDetails() { return new ComputerDetails(); }
            @Override public int sendControllerMotionEvent(byte slot, byte type, float x, float y, float z) {
                events.add("still " + slot);
                return 0;
            }
        };
        prefs = new PreferenceConfiguration();
        prefs.sendControllers = true;
        prefs.multiController = true;
    }

    @After public void end() {
        if (handler != null) handler.destroy();
        activity.close();
        NightjarInputJni.playersForget();
    }

    private void stream() {
        handler = new ControllerHandler(activity.get(), connection, null, prefs);
        handler.resendControllerArrivals();
        connection.events.clear();
    }

    private ControllerHandler.InputDeviceContext pad(int id) { return contexts(handler).get(id); }

    private List<String> lines() {
        List<String> out = new ArrayList<>();
        for (PlayerSource.Row row : handler.players().rows()) out.add(row.player + " " + row.name + " to " + row.to);
        return out;
    }

    @Test public void twoChangePlacesWithNothingHeldOnEither() {
        addInputDevice(activity.get(), 2, true, JOYPAD);
        addInputDevice(activity.get(), 4, true, JOYPAD);
        stream();
        assertEquals(Arrays.asList("0 Controller 2 to -1", "1 Controller 4 to 0"), lines());
        pad(2).inputMap = ControllerPacket.A_FLAG;
        handler.sendControllerInputPacket(pad(2));
        pad(4).inputMap = ControllerPacket.B_FLAG;
        handler.sendControllerInputPacket(pad(4));
        connection.events.clear();

        handler.players().change(4);

        int arrival = connection.events.indexOf("arrival 1");
        assertTrue(connection.events.toString(), arrival > 0);
        List<String> before = connection.events.subList(0, arrival);
        assertTrue(before.toString(), before.contains("input 0 0") && before.contains("input 1 0"));
        assertTrue(connection.events.contains("arrival 0"));
        for (String event : connection.events) assertFalse(event, event.endsWith(" " + ControllerPacket.A_FLAG));
        assertEquals("both stay there", 3, connection.activeMask);
        assertEquals(Arrays.asList("0 Controller 4 to -1", "1 Controller 2 to 0"), lines());

        connection.events.clear();
        pad(4).inputMap = ControllerPacket.B_FLAG;
        handler.sendControllerInputPacket(pad(4));
        assertEquals(Arrays.asList("input 0 " + ControllerPacket.B_FLAG), connection.events);
    }

    @Test public void oneThatDropsOutComesBackToItsNumber() {
        addInputDevice(activity.get(), 2, true, JOYPAD);
        addInputDevice(activity.get(), 4, true, JOYPAD);
        addInputDevice(activity.get(), 6, true, JOYPAD);
        stream();
        handler.players().change(6);
        assertEquals(0, pad(6).controllerNumber);
        assertEquals("Player 1 takes its place", 2, pad(2).controllerNumber);
        ControllerHandler.InputDeviceContext first = pad(6);
        handler.onInputDeviceRemoved(6);
        handler.onInputDeviceRemoved(2);
        // The one that had it last comes first, and doesn't take the other's.
        handler.onInputDeviceAdded(2);
        assertEquals(2, pad(2).controllerNumber);
        handler.onInputDeviceAdded(6);
        assertNotSame(first, pad(6));
        assertEquals(0, pad(6).controllerNumber);
    }

    @Test public void theNextStreamStartsInThatOrder() {
        addInputDevice(activity.get(), 2, true, JOYPAD);
        addInputDevice(activity.get(), 4, true, JOYPAD);
        stream();
        handler.players().change(4);
        handler.destroy();
        connection.events.clear();
        stream();
        assertEquals(Arrays.asList("0 Controller 4 to -1", "1 Controller 2 to 0"), lines());
        // Alone it is Player 1, whatever number it had.
        handler.destroy();
        java.util.function.IntPredicate everyone = ControllerHandler.padsOfThisProcess;
        ControllerHandler.padsOfThisProcess = id -> id != 4;
        try {
            stream();
            assertEquals(0, pad(2).controllerNumber);
        } finally {
            ControllerHandler.padsOfThisProcess = everyone;
        }
    }

    @Test public void whatThePcAnswersReachesWhoeverHasTheNumberNow() {
        prefs.gamepadMotionSensors = true;
        Felt one = new Felt(101), two = new Felt(102);
        stream();
        handler.deviceAdded(one);
        handler.deviceAdded(two);
        handler.handleSetControllerLED((short) 0, (byte) 9, (byte) 0, (byte) 0);
        handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
        handler.handleRumble((short) 0, (short) 500, (short) 500);
        one.take();
        two.take();

        handler.players().change(~102);

        List<String> left = one.take(), came = two.take();
        assertTrue(left.toString(), left.contains("rumble 0") && left.contains("motion 2 0") && !left.contains("light 9"));
        assertTrue(came.toString(), came.contains("light 9") && came.contains("motion 2 100") && came.contains("rumble 500"));
        assertTrue(connection.events.toString(), connection.events.contains("still 0"));
        handler.handleRumble((short) 0, (short) 700, (short) 700);
        handler.handleRumble((short) 1, (short) 300, (short) 300);
        assertEquals(Arrays.asList("rumble 700"), two.take());
        assertEquals(Arrays.asList("rumble 300"), one.take());
    }

    @Test public void nobodyChangesWithOnePlayerOrControllersOff() {
        addInputDevice(activity.get(), 2, true, JOYPAD);
        addInputDevice(activity.get(), 4, true, JOYPAD);
        prefs.multiController = false;
        stream();
        handler.players().change(4);
        assertTrue(lines().isEmpty() && connection.events.isEmpty());
        prefs.multiController = true;
        prefs.sendControllers = false;
        assertTrue(lines().isEmpty());
    }

    @Test public void onscreenControlsOfTheirOwnStayPlayerOne() {
        addInputDevice(activity.get(), 2, true, JOYPAD);
        addInputDevice(activity.get(), 4, true, JOYPAD);
        prefs = onscreenOwnPlayerPrefs(activity.get());
        stream();
        assertEquals(Arrays.asList("1 Controller 2 to -1", "2 Controller 4 to 1"), lines());
        handler.players().change(4);
        assertEquals(1, pad(4).controllerNumber);
        assertEquals(0, handler.defaultContext.controllerNumber);
    }

    @Test public void onlyTheOneAskedForSaysHello() throws Exception {
        Felt one = new Felt(101), two = new Felt(102);
        stream();
        handler.deviceAdded(one);
        handler.deviceAdded(two);
        one.take();
        two.take();
        // The menu holds the game's vibration back; this one comes through.
        handler.rumble.pauseRumble(true);
        one.take();
        two.take();
        handler.players().hello(~102);
        java.util.concurrent.CountDownLatch played = new java.util.concurrent.CountDownLatch(1);
        handler.hostOutputs.post(played::countDown);
        assertTrue(played.await(5, java.util.concurrent.TimeUnit.SECONDS));
        List<String> felt = two.take();
        assertEquals(felt.toString(), "rumble " + 0x6000, felt.get(0));
        assertTrue(one.take().isEmpty());
    }
}
