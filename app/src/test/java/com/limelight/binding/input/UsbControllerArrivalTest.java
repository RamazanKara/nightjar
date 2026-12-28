package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowSystemClock;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.TimeUnit;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbControllerArrivalTest {
    @Test
    public void rejectedAnnouncementIsRetriedBeforeInputWithoutReservingAnotherSlot() {
        checkRecovery(false);
    }

    @Test
    public void connectionStartedResendsCapabilitiesWithoutWaitingForTheRetryTimer() {
        checkRecovery(true);
    }

    @Test
    public void restoredInputPermissionAnnouncesCapabilitiesBeforeFirstInput() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            connection.inputAllowed = false;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                input(handler);
                assertTrue(connection.events.isEmpty());
                assertEquals(0, pad.audioBindings);
                int permissionChecks = connection.permissionChecks;
                for (int i = 0; i < 10; i++) input(handler);
                assertEquals(permissionChecks, connection.permissionChecks);

                // A denied retry must also stay pending and respect the retry interval.
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                input(handler);
                assertTrue(connection.events.isEmpty());
                assertEquals(0, pad.audioBindings);
                connection.inputAllowed = true;
                input(handler);
                assertTrue(connection.events.isEmpty());
                assertEquals(0, pad.audioBindings);

                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                input(handler);
                assertEquals(Arrays.asList("arrival", "input"), connection.events);
                assertEquals(0, connection.slot);
                assertEquals(1, connection.activeMask);
                assertEquals(MoonBridge.LI_CTYPE_PS, connection.type);
                assertEquals((short)(MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE),
                        connection.capabilities);
                assertEquals(1, pad.audioBindings);
                input(handler);
                assertEquals(1, connection.arrivals);
                assertEquals(2, connection.inputs);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void onlyAPlayStationArrivalOffersTheControllerSpeaker() {
        byte[] types = {MoonBridge.LI_CTYPE_PS, MoonBridge.LI_CTYPE_PS, MoonBridge.LI_CTYPE_XBOX, MoonBridge.LI_CTYPE_STEAM};
        boolean[] speakers = {true, false, true, true};
        for (int i = 0; i < types.length; i++) {
            boolean speaker = speakers[i];
            byte wanted = types[i];
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                Connection connection = new Connection();
                connection.ready = true;
                PreferenceConfiguration preferences = new PreferenceConfiguration();
                preferences.multiController = true;
                ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
                try {
                    handler.deviceAdded(new Pad() {
                        { type = wanted; }
                        @Override public boolean playsSpeaker() { return speaker; }
                    });
                    input(handler);
                    assertEquals(wanted, connection.type);
                    // On a Steam arrival the same bit means something else.
                    assertEquals(wanted == MoonBridge.LI_CTYPE_PS && speaker,
                            (connection.capabilities & MoonBridge.LI_CCAP_PS_SPEAKER_PCM) != 0);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    @Test
    public void menuReleaseWaitsForArrivalAndStillClearsAnnouncedInput() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            try {
                handler.deviceAdded(new Pad());
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                connection.ready = true;
                handler.setInputEnabled(false);
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.releaseInput();
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.inputs);

                handler.setInputEnabled(true);
                input(handler);
                assertEquals(Arrays.asList("arrival", "arrival", "input"), connection.events);
                assertEquals(0, connection.lastButtons);
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                assertEquals(ControllerPacket.A_FLAG, connection.lastButtons);
                handler.setInputEnabled(false);
                // Both USB and default contexts release their shared, announced slot.
                assertEquals(4, connection.inputs);
                assertEquals(0, connection.lastButtons);
                assertEquals(1, connection.lastInputMask);
                assertEquals(2, connection.arrivals);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void sharedOnscreenInputWaitsForUsbCapabilities() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = false;
            preferences.onscreenController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            try {
                handler.deviceAdded(new Pad());
                input(handler);
                connection.ready = true;
                handler.reportOscState(ControllerPacket.B_FLAG,
                        (short) 0, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.inputs);
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportOscState(ControllerPacket.B_FLAG,
                        (short) 0, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
                assertEquals(Arrays.asList("arrival", "arrival", "input"), connection.events);
                assertEquals(MoonBridge.LI_CTYPE_PS, connection.type);
                assertEquals(ControllerPacket.B_FLAG, connection.lastButtons);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void existingOnscreenInputStillReleasesWhenNewUsbArrivalFails() {
        for (String release : new String[] {"buttonUp", "menu", "removal"}) {
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                Connection connection = new Connection();
                connection.ready = true;
                PreferenceConfiguration preferences = new PreferenceConfiguration();
                preferences.multiController = false;
                preferences.onscreenController = true;
                ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
                Pad pad = new Pad();
                try {
                    handler.reportOscState(ControllerPacket.B_FLAG,
                            (short) 12000, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
                    assertEquals(1, connection.inputs);
                    assertEquals(ControllerPacket.B_FLAG, connection.lastButtons);
                    connection.ready = false;
                    handler.deviceAdded(pad);
                    handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                    assertEquals(1, connection.arrivals);
                    assertEquals(1, connection.inputs);

                    if (release.equals("buttonUp")) {
                        handler.reportOscState(0,
                                (short) 0, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
                    } else {
                        // Lifecycle releases must not retry an expired announcement.
                        ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                        if (release.equals("menu")) handler.setInputEnabled(false);
                        else handler.deviceRemoved(pad);
                    }
                    assertEquals(release, release.equals("menu") ? 3 : 2, connection.inputs);
                    // The pending USB button and axis must not leak into the OSC button-up.
                    assertEquals(release, 0, connection.lastButtons);
                    assertEquals(release, 0, connection.lastLeftX);
                    assertEquals(release, 1, connection.lastInputMask);
                    assertEquals(release, 1, connection.arrivals);
                    assertEquals(release, 0, pad.audioBindings);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    @Test
    public void removedSlotDoesNotAuthorizeInputBeforeItsReplacementArrival() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                handler.deviceRemoved(pad);
                assertEquals(2, connection.inputs);
                assertEquals(0, connection.lastInputMask);

                connection.ready = false;
                handler.deviceAdded(new Pad());
                input(handler);
                handler.setInputEnabled(false);
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.releaseInput();
                assertEquals(2, connection.arrivals);
                assertEquals(2, connection.inputs);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void sharedUsbRemovalOnlySendsNeutralAfterAnnouncement() {
        for (boolean announced : new boolean[] {false, true}) {
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                Connection connection = new Connection();
                connection.ready = announced;
                PreferenceConfiguration preferences = new PreferenceConfiguration();
                preferences.multiController = false;
                ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
                Pad pad = new Pad();
                try {
                    handler.deviceAdded(pad);
                    handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                    connection.ready = true;
                    ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                    handler.deviceRemoved(pad);
                    assertEquals(announced ? 2 : 0, connection.inputs);
                    if (announced) {
                        assertEquals(1, connection.lastInputMask);
                        assertEquals(0, connection.lastButtons);
                    }
                    handler.stop();
                    handler.resendControllerArrivals();
                    handler.releaseInput();
                    assertEquals(1, connection.arrivals);
                    assertEquals(announced ? 1 : 0, pad.audioBindings);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    @Test
    public void pendingReservedUsbRemovalStillClearsTheHostPreparedSlot() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                input(handler);
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.deviceRemoved(pad);
                assertEquals(1, connection.inputs);
                assertEquals(0, connection.lastInputMask);
                assertEquals(0, connection.lastButtons);
                assertEquals(1, connection.arrivals);
                assertEquals(0, pad.audioBindings);
            } finally {
                handler.destroy();
            }
        }
    }

    private void checkRecovery(boolean connectionStarted) {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                input(handler);
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.inputs);
                assertEquals(0, pad.audioBindings);
                // A 250 Hz USB input stream must not flood the connection with retries.
                for (int i = 0; i < 10; i++) input(handler);
                assertEquals(1, connection.arrivals);
                connection.ready = true;
                if (connectionStarted) handler.resendControllerArrivals();
                else ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                input(handler);
                assertEquals(2, connection.arrivals);
                assertEquals(connectionStarted ? 2 : 1, connection.inputs);
                assertEquals(0, connection.slot);
                assertEquals(1, connection.activeMask);
                assertEquals(MoonBridge.LI_CTYPE_PS, connection.type);
                assertEquals((short)(MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE),
                        connection.capabilities);
                assertEquals(1, pad.audioBindings);
                input(handler);
                assertEquals(2, connection.arrivals);
                assertEquals(connectionStarted ? 3 : 2, connection.inputs);
                handler.handleControllerHaptics((short)0, 0, new byte[4]);
                handler.handleSetAdaptiveTriggers((short)0, (byte)12, (byte)1, (byte)1,
                        new byte[10], new byte[10]);
                assertEquals(1, pad.waveforms);
                assertEquals(1, pad.triggers);
                handler.stop();
                handler.resendControllerArrivals();
                assertEquals(2, connection.arrivals);
            } finally {
                handler.destroy();
            }
        }
    }

    private static void input(ControllerHandler handler) {
        handler.reportControllerState(42, 0, 0, 0, 0, 0, 0, 0);
    }

    private static class Connection extends NvConnection {
        boolean ready;
        boolean inputAllowed = true;
        int arrivals, inputs, touches, motions, batteries, permissionChecks, lastButtons;
        final List<String> events = java.util.Collections.synchronizedList(new ArrayList<>());
        byte slot, type, lastBatterySlot, lastBatteryState, lastBatteryPct;
        short activeMask, capabilities, lastInputMask, lastLeftX;
        Connection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }
        @Override public boolean canSendInput() {
            permissionChecks++;
            return inputAllowed;
        }
        @Override public int sendControllerArrivalEvent(byte slot, short activeMask, byte type,
                                                       int buttons, short capabilities) {
            arrivals++;
            events.add("arrival");
            this.slot = slot; this.activeMask = activeMask; this.type = type; this.capabilities = capabilities;
            return ready ? 0 : -2;
        }
        @Override public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                                 byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
            inputs++;
            lastInputMask = mask;
            lastButtons = buttons;
            lastLeftX = leftX;
            events.add("input");
        }
        @Override public int sendControllerTouchEvent(byte slot, byte eventType, int pointerId,
                                                      float x, float y, float pressure) {
            touches++;
            events.add("touch");
            return 0;
        }
        @Override public int sendControllerTouchEvent(byte slot, byte eventType, byte touchpad, int pointerId,
                                                      float x, float y, float pressure) {
            touches++;
            events.add("touch");
            return 0;
        }
        @Override public int sendControllerMotionEvent(byte slot, byte motionType, float x, float y, float z) {
            motions++;
            events.add("motion");
            return 0;
        }
        @Override public void sendControllerBatteryEvent(byte slot, byte state, byte pct) {
            batteries++;
            lastBatterySlot = slot;
            lastBatteryState = state;
            lastBatteryPct = pct;
            events.add("battery");
        }
    }

    private static class Pad extends AbstractController {
        int audioBindings, waveforms, triggers;
        Pad() {
            this((short)(MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE));
        }
        Pad(short capabilities) {
            this(42, capabilities);
        }
        Pad(int controllerId, short capabilities) {
            super(controllerId, null, 0x054c, 0x0ce6);
            type = MoonBridge.LI_CTYPE_PS;
            this.capabilities = capabilities;
        }
        @Override public void bindAudio(NvConnection connection, int number) { audioBindings++; }
        @Override public void controllerHaptics(int sequence, byte[] pcm) { waveforms++; }
        @Override public void setAdaptiveTriggers(byte flags, byte leftType, byte rightType, byte[] left, byte[] right) { triggers++; }
        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { }
        @Override public void rumbleTriggers(short left, short right) { }
    }

    @Test
    public void deviceRemovedClearsUsbContextBeforeSlotReleaseChecksPendingArrival() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 1, 0, 0, 0, 0, 0);
                // Slot 0 now has an un-announced pending arrival for this controller? Force arrivalPending on context
                // while removing the USB device: it must still release the controller number cleanly.
                java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        org.robolectric.util.ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext ctx = usb.get(42);
                assertNotNull(ctx);
                int inputsBeforeRemoval = connection.inputs;
                final boolean[] hadUsbOnNotify = new boolean[] {true};
                handler.addSlotTopologyListener(() -> hadUsbOnNotify[0] = handler.hasUsbControllers());
                handler.deviceRemoved(pad);
                assertNull(usb.get(42));
                assertFalse("USB context must be cleared before releaseControllerNumber notifies topology",
                        hadUsbOnNotify[0]);
                assertEquals("Disconnecting an announced active USB slot must send neutral release",
                        inputsBeforeRemoval + 1, connection.inputs);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void concurrentUsbReportDuringFailedInitialArrivalNeverBypassesCapabilities() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            java.util.concurrent.CountDownLatch insideInitialArrival = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.CountDownLatch releaseInitialArrival = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.atomic.AtomicBoolean blockFirstArrival = new java.util.concurrent.atomic.AtomicBoolean(true);

            Connection connection = new Connection() {
                @Override public synchronized int sendControllerArrivalEvent(byte slot, short activeMask, byte type,
                                                                            int buttons, short capabilities) {
                    if (blockFirstArrival.compareAndSet(true, false)) {
                        insideInitialArrival.countDown();
                        try {
                            assertTrue(releaseInitialArrival.await(5, TimeUnit.SECONDS));
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt();
                        }
                    }
                    return super.sendControllerArrivalEvent(slot, activeMask, type, buttons, capabilities);
                }
            };
            connection.ready = false; // Initial arrival will fail with rc = -2.
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = false;
            preferences.onscreenController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);

                // Thread 1 starts launch preparation, assigning the slot and blocking inside initial arrival.
                Thread preparer = new Thread(handler::prepareControllersForLaunch);
                preparer.start();
                assertTrue(insideInitialArrival.await(5, TimeUnit.SECONDS));

                // Slot is published, but arrivalPending MUST already be true before arrival completes.
                java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        org.robolectric.util.ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext ctx = usb.get(42);
                assertNotNull(ctx);
                assertTrue(ctx.assignedControllerNumber);
                assertTrue("arrivalPending must be armed before assignedControllerNumber is published",
                        ctx.arrivalPending);

                // Concurrent USB report and shared OSC report arrive while initial arrival is still in flight.
                Thread usbReporter = new Thread(() ->
                        handler.reportControllerState(42, ControllerPacket.A_FLAG, 1f, 0f, 0f, 0f, 0f, 0f));
                Thread oscReporter = new Thread(() ->
                        handler.reportOscState(ControllerPacket.B_FLAG, (short) 0, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0));
                usbReporter.start();
                oscReporter.start();

                // Let the concurrent reporters enter ensureUsbControllerArrival and wait on synchronized(handler).
                Thread.sleep(50);
                assertEquals("No input may bypass while initial arrival is in flight", 0, connection.inputs);

                // Release initial arrival so it fails (rc = -2).
                releaseInitialArrival.countDown();
                preparer.join(5000);
                usbReporter.join(5000);
                oscReporter.join(5000);
                assertFalse(preparer.isAlive());
                assertFalse(usbReporter.isAlive());
                assertFalse(oscReporter.isAlive());

                // Both concurrent reports MUST have rechecked arrivalPending and dropped without bypassing!
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.inputs);
                assertEquals(Arrays.asList("arrival"), connection.events);

                // Once connection becomes ready and retry timer expires, arrival succeeds ahead of input.
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 1f, 0f, 0f, 0f, 0f, 0f);
                assertEquals(Arrays.asList("arrival", "arrival", "input"), connection.events);
                assertEquals(ControllerPacket.A_FLAG | ControllerPacket.B_FLAG, connection.lastButtons);
            } finally {
                releaseInitialArrival.countDown();
                handler.destroy();
            }
        }
    }

    @Test
    public void concurrentUsbReportDuringSuccessfulInitialArrivalWaitsAndDeliversAfterArrival() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            java.util.concurrent.CountDownLatch insideInitialArrival = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.CountDownLatch releaseInitialArrival = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.atomic.AtomicBoolean blockFirstArrival = new java.util.concurrent.atomic.AtomicBoolean(true);

            Connection connection = new Connection() {
                @Override public synchronized int sendControllerArrivalEvent(byte slot, short activeMask, byte type,
                                                                            int buttons, short capabilities) {
                    if (blockFirstArrival.compareAndSet(true, false)) {
                        insideInitialArrival.countDown();
                        try {
                            assertTrue(releaseInitialArrival.await(5, TimeUnit.SECONDS));
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt();
                        }
                    }
                    return super.sendControllerArrivalEvent(slot, activeMask, type, buttons, capabilities);
                }
            };
            connection.ready = true; // Initial arrival will succeed (rc = 0).
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);

                Thread preparer = new Thread(handler::prepareControllersForLaunch);
                preparer.start();
                assertTrue(insideInitialArrival.await(5, TimeUnit.SECONDS));

                Thread usbReporter = new Thread(() ->
                        handler.reportControllerState(42, ControllerPacket.X_FLAG, 0f, 0f, 0f, 0f, 0f, 0f));
                usbReporter.start();
                Thread.sleep(50);
                assertEquals("Waiting report must not overtake in-flight initial arrival", 0, connection.inputs);

                releaseInitialArrival.countDown();
                preparer.join(5000);
                usbReporter.join(5000);
                assertFalse(preparer.isAlive());
                assertFalse(usbReporter.isAlive());

                assertEquals(Arrays.asList("arrival", "input"), connection.events);
                assertEquals(ControllerPacket.X_FLAG, connection.lastButtons);
            } finally {
                releaseInitialArrival.countDown();
                handler.destroy();
            }
        }
    }

    @Test
    public void sharedOnscreenInputRacingUnassignedUsbAssignmentAndFailedArrivalNeverBypasses() throws Exception {
        for (boolean multiController : new boolean[] {false, true}) {
            for (boolean warmMaskCache : new boolean[] {false, true}) {
                try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                    Connection connection = new Connection();
                    connection.ready = false; // Initial USB arrival fails with rc = -2.
                    PreferenceConfiguration preferences = new PreferenceConfiguration();
                    preferences.multiController = multiController;
                    preferences.onscreenController = true;
                    ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
                    Pad pad = new Pad();
                    try {
                        handler.deviceAdded(pad);
                        if (warmMaskCache) {
                            handler.getActiveControllerMask();
                        }
                        java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                                org.robolectric.util.ReflectionHelpers.getField(handler, "usbDeviceContexts");
                        ControllerHandler.UsbDeviceContext usbCtx = usb.get(42);
                        assertNotNull(usbCtx);
                        assertFalse("USB context starts unassigned", usbCtx.assignedControllerNumber);

                        Thread oscThread;
                        synchronized (handler) {
                            // Start OSC report while handler monitor is held: OSC observes the
                            // unassigned USB context in its lock-free pre-check, then blocks on
                            // synchronized(handler) for first-input admission.
                            oscThread = new Thread(() -> handler.reportOscState(
                                    ControllerPacket.B_FLAG, (short) 0, (short) 0,
                                    (short) 0, (short) 0, (byte) 0, (byte) 0));
                            oscThread.start();
                            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
                            while (oscThread.getState() != Thread.State.BLOCKED && System.nanoTime() < deadline) {
                                Thread.sleep(2);
                            }
                            assertEquals("OSC first-input admission must serialize on handler lock",
                                    Thread.State.BLOCKED, oscThread.getState());

                            // Concurrent USB assignment publishes slot 0 and fails initial arrival
                            // before OSC enters the critical section.
                            handler.assignControllerNumberIfNeeded(usbCtx);
                            assertTrue(usbCtx.assignedControllerNumber);
                            assertEquals(0, usbCtx.controllerNumber);
                            assertTrue(usbCtx.arrivalPending);
                        }

                        oscThread.join(5000);
                        assertFalse(oscThread.isAlive());
                        String label = "multi=" + multiController + ", warm=" + warmMaskCache;
                        assertEquals(label, 1, connection.arrivals);
                        assertEquals(label + ": OSC must recheck pending arrival and not bypass", 0, connection.inputs);
                        assertEquals(label, Arrays.asList("arrival"), connection.events);

                        // Once connection becomes ready and retry timer expires, arrival succeeds ahead of input.
                        connection.ready = true;
                        ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                        handler.reportOscState(ControllerPacket.B_FLAG, (short) 0, (short) 0,
                                (short) 0, (short) 0, (byte) 0, (byte) 0);
                        assertEquals(label, Arrays.asList("arrival", "arrival", "input"), connection.events);
                        assertEquals(label, ControllerPacket.B_FLAG, connection.lastButtons);
                    } finally {
                        handler.destroy();
                    }
                }
            }
        }
    }

    @Test
    public void sharedOnscreenInputConcurrentWithUsbAssignmentNeverOvertakesFailedArrival() throws Exception {
        for (int iter = 0; iter < 25; iter++) {
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                Connection connection = new Connection();
                connection.ready = false;
                PreferenceConfiguration preferences = new PreferenceConfiguration();
                preferences.multiController = (iter & 1) == 0;
                preferences.onscreenController = true;
                ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
                Pad pad = new Pad();
                try {
                    handler.deviceAdded(pad);
                    java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                            org.robolectric.util.ReflectionHelpers.getField(handler, "usbDeviceContexts");
                    ControllerHandler.UsbDeviceContext usbCtx = usb.get(42);
                    assertNotNull(usbCtx);

                    java.util.concurrent.CyclicBarrier start = new java.util.concurrent.CyclicBarrier(2);
                    Thread osc = new Thread(() -> {
                        try {
                            start.await(5, TimeUnit.SECONDS);
                        } catch (Exception e) {
                            throw new RuntimeException(e);
                        }
                        handler.reportOscState(ControllerPacket.B_FLAG, (short) 0, (short) 0,
                                (short) 0, (short) 0, (byte) 0, (byte) 0);
                    });
                    Thread assign = new Thread(() -> {
                        try {
                            start.await(5, TimeUnit.SECONDS);
                        } catch (Exception e) {
                            throw new RuntimeException(e);
                        }
                        handler.assignControllerNumberIfNeeded(usbCtx);
                    });
                    osc.start();
                    assign.start();
                    osc.join(5000);
                    assign.join(5000);
                    assertFalse(osc.isAlive());
                    assertFalse(assign.isAlive());
                    assertNotEquals("Failed arrival must never be followed by bypassing OSC input (iter " + iter + ")",
                            Arrays.asList("arrival", "input"), connection.events);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    @Test
    public void usbTouchMotionAndBatteryWaitForSuccessfulArrivalAndDeliverRetainedBattery() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = false;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            preferences.gamepadMotionSensors = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad((short)(MoonBridge.LI_CCAP_TOUCHPAD | MoonBridge.LI_CCAP_GYRO
                    | MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_BATTERY_STATE | MoonBridge.LI_CCAP_RUMBLE));
            try {
                handler.deviceAdded(pad);
                // First report assigns slot 0 and fails initial arrival (rc = -2).
                input(handler);
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.inputs);

                // Auxiliary touch, motion, and battery reports must all be suppressed while arrival is pending.
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_DOWN, 0, 0.5f, 0.5f, 1.0f);
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_MOVE, (byte) 1, 1, 0.25f, 0.75f, 0.8f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_GYRO, 1.0f, 2.0f, 3.0f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_ACCEL, 0.0f, 9.8f, 0.0f);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 80);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 72);

                assertEquals("touch must not bypass failed arrival", 0, connection.touches);
                assertEquals("motion must not bypass failed arrival", 0, connection.motions);
                assertEquals("battery must not bypass failed arrival", 0, connection.batteries);
                assertEquals(1, connection.arrivals);
                assertEquals(Arrays.asList("arrival"), connection.events);

                // When arrival later succeeds on input retry, the latest retained battery reading (72%)
                // is delivered immediately after arrival without needing another driver battery callback.
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                input(handler);
                assertEquals(Arrays.asList("arrival", "arrival", "battery", "input"), connection.events);
                assertEquals(1, connection.batteries);
                assertEquals(0, connection.lastBatterySlot);
                assertEquals(MoonBridge.LI_BATTERY_STATE_DISCHARGING, connection.lastBatteryState);
                assertEquals((byte) 72, connection.lastBatteryPct);

                // Once announced, touch, motion, and live battery updates flow normally.
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_DOWN, 0, 0.4f, 0.6f, 0.9f);
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_UP, (byte) 1, 1, 0.4f, 0.6f, 0.0f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_GYRO, 0.5f, -0.5f, 0.25f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_ACCEL, 0.1f, 9.7f, -0.2f);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 70);
                assertEquals(2, connection.touches);
                assertEquals(2, connection.motions);
                assertEquals(2, connection.batteries);
                assertEquals((byte) 70, connection.lastBatteryPct);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void usbPreAssignmentBatteryTouchRetryAndPendingRemovalRespectArrivalGate() {
        short auxCaps = (short)(MoonBridge.LI_CCAP_TOUCHPAD | MoonBridge.LI_CCAP_DUAL_TOUCHPAD
                | MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_BATTERY_STATE | MoonBridge.LI_CCAP_RUMBLE);

        // 1) Battery reported before slot assignment is retained and flushed upon initial arrival.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad(auxCaps);
            try {
                handler.deviceAdded(pad);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_CHARGING, (byte) 91);
                assertEquals("pre-assignment battery must wait for arrival", 0, connection.batteries);
                input(handler);
                assertEquals(Arrays.asList("arrival", "battery", "input"), connection.events);
                assertEquals(MoonBridge.LI_BATTERY_STATE_CHARGING, connection.lastBatteryState);
                assertEquals((byte) 91, connection.lastBatteryPct);
            } finally {
                handler.destroy();
            }
        }

        // 2) Removing an unannounced USB touchpad pad must not emit CANCEL_ALL touch packets.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = false;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad(auxCaps);
            try {
                handler.deviceAdded(pad);
                input(handler);
                assertEquals(1, connection.arrivals);
                handler.deviceRemoved(pad);
                assertEquals("unannounced removal must not send touch CANCEL_ALL", 0, connection.touches);
            } finally {
                handler.destroy();
            }
        }

        // 3) After cooldown expires, touch retry succeeds, flushes retained battery, then sends touch.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = false;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad(auxCaps);
            try {
                handler.deviceAdded(pad);
                input(handler);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 65);
                assertEquals(0, connection.batteries);
                assertEquals(0, connection.touches);

                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportControllerTouch(42, MoonBridge.LI_TOUCH_EVENT_DOWN, 0, 0.5f, 0.5f, 1.0f);
                assertEquals(Arrays.asList("arrival", "arrival", "battery", "touch"), connection.events);
                assertEquals((byte) 65, connection.lastBatteryPct);
                assertEquals(1, connection.touches);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void unlockedFastPathAfterSlotRemovalCannotReEstablishSlotOrBypassReplacementArrival() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            java.util.concurrent.atomic.AtomicBoolean triggerRemovalOnNextInput =
                    new java.util.concurrent.atomic.AtomicBoolean(false);
            java.util.concurrent.atomic.AtomicBoolean hookRan =
                    new java.util.concurrent.atomic.AtomicBoolean(false);
            final ControllerHandler[] handlerRef = new ControllerHandler[1];
            final Pad pad1 = new Pad(42, (short)(MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE));
            final Pad pad2 = new Pad(43, (short)(MoonBridge.LI_CCAP_HAPTICS_PCM | MoonBridge.LI_CCAP_RUMBLE));

            Connection connection = new Connection() {
                @Override
                public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                                byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
                    super.sendControllerInput(slot, mask, buttons, leftTrigger, rightTrigger, leftX, leftY, rightX, rightY);
                    if (triggerRemovalOnNextInput.compareAndSet(true, false)) {
                        ControllerHandler h = handlerRef[0];
                        assertFalse("Steady-state input must execute on the unlocked fast path",
                                Thread.holdsLock(h));
                        // Concurrent removal clears slotHasInput + controllerSlotsWithInput while
                        // the old unlocked sender is past the topology check and about to finish.
                        h.deviceRemoved(pad1);
                        // A replacement USB pad immediately takes slot 0 with a failing arrival.
                        ready = false;
                        h.deviceAdded(pad2);
                        java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                                org.robolectric.util.ReflectionHelpers.getField(h, "usbDeviceContexts");
                        ControllerHandler.UsbDeviceContext pad2Ctx = usb.get(43);
                        assertNotNull(pad2Ctx);
                        h.assignControllerNumberIfNeeded(pad2Ctx);
                        assertTrue(pad2Ctx.assignedControllerNumber);
                        assertEquals(0, pad2Ctx.controllerNumber);
                        assertTrue(pad2Ctx.arrivalPending);
                        hookRan.set(true);
                    }
                }
            };
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            handlerRef[0] = handler;
            try {
                handler.deviceAdded(pad1);
                // First report establishes slot 0 under locked first-input admission.
                handler.reportControllerState(42, ControllerPacket.A_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                java.util.concurrent.atomic.AtomicIntegerArray slotsWithInput =
                        org.robolectric.util.ReflectionHelpers.getField(handler, "controllerSlotsWithInput");
                assertEquals(1, slotsWithInput.get(0));
                assertTrue(com.limelight.nvstream.jni.NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));

                // Next report enters the unlocked fast path; mid-send, pad1 is removed and pad2
                // takes slot 0 with arrivalPending = true.
                triggerRemovalOnNextInput.set(true);
                handler.reportControllerState(42, ControllerPacket.B_FLAG, 0f, 0f, 0f, 0f, 0f, 0f);
                assertTrue(hookRan.get());

                // Returning from the unlocked fast path MUST NOT re-establish slot 0!
                assertEquals("Unlocked fast path must not re-set controllerSlotsWithInput after removal",
                        0, slotsWithInput.get(0));
                assertFalse("Unlocked fast path must not re-set Rust slotHasInput after removal",
                        com.limelight.nvstream.jni.NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));

                // Because slot 0 stayed unestablished, a shared-slot OSC report cannot bypass pad2's pending arrival.
                int inputsAfterRace = connection.inputs;
                handler.reportOscState(ControllerPacket.X_FLAG, (short) 0, (short) 0,
                        (short) 0, (short) 0, (byte) 0, (byte) 0);
                assertEquals("Shared OSC report must not bypass replacement USB pad's pending arrival",
                        inputsAfterRace, connection.inputs);
                assertEquals(0, slotsWithInput.get(0));
                assertFalse(com.limelight.nvstream.jni.NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));

                // Once pad2's arrival succeeds on retry, locked first-input admission establishes slot 0 cleanly.
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportOscState(ControllerPacket.X_FLAG, (short) 0, (short) 0,
                        (short) 0, (short) 0, (byte) 0, (byte) 0);
                assertEquals(inputsAfterRace + 1, connection.inputs);
                assertEquals(ControllerPacket.X_FLAG, connection.lastButtons);
                assertEquals(1, slotsWithInput.get(0));
                assertTrue(com.limelight.nvstream.jni.NightjarInputJni.slotHasInput(handler.slotStateHandle, (short) 0));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void preRegistrationUsbBatteryReadingsAreRetainedAndDeliveredOnArrival() {
        short batteryCaps = (short)(MoonBridge.LI_CCAP_BATTERY_STATE | MoonBridge.LI_CCAP_RUMBLE);

        // 1) Battery reported BEFORE deviceAdded is retained (keeping latest) and flushed on arrival.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad(42, batteryCaps);
            try {
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 84);
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_CHARGING, (byte) 79);
                assertEquals("pre-registration battery must not send before deviceAdded/arrival",
                        0, connection.batteries);

                handler.deviceAdded(pad);
                assertEquals(0, connection.batteries);
                input(handler);
                assertEquals(Arrays.asList("arrival", "battery", "input"), connection.events);
                assertEquals(1, connection.batteries);
                assertEquals(0, connection.lastBatterySlot);
                assertEquals(MoonBridge.LI_BATTERY_STATE_CHARGING, connection.lastBatteryState);
                assertEquals((byte) 79, connection.lastBatteryPct);
                java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        org.robolectric.util.ReflectionHelpers.getField(handler, "usbDeviceContexts");
                assertTrue("flushed pre-registration battery marks reportedOwnBattery",
                        usb.get(42).reportedOwnBattery);
            } finally {
                handler.destroy();
            }
        }

        // 2) Pre-registration battery survives a failed initial arrival and flushes on retry success.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = false;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad = new Pad(42, batteryCaps);
            try {
                handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 63);
                handler.deviceAdded(pad);
                input(handler);
                assertEquals(1, connection.arrivals);
                assertEquals(0, connection.batteries);
                assertEquals(0, connection.inputs);

                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                input(handler);
                assertEquals(Arrays.asList("arrival", "arrival", "battery", "input"), connection.events);
                assertEquals(1, connection.batteries);
                assertEquals(MoonBridge.LI_BATTERY_STATE_DISCHARGING, connection.lastBatteryState);
                assertEquals((byte) 63, connection.lastBatteryPct);
            } finally {
                handler.destroy();
            }
        }

        // 3) Pre-attach deviceRemoved clears retained battery, map stays bounded, and stop() clears it.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection();
            connection.ready = true;
            PreferenceConfiguration preferences = new PreferenceConfiguration();
            preferences.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, preferences);
            Pad pad99 = new Pad(99, batteryCaps);
            try {
                handler.reportControllerBattery(99, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 55);
                handler.deviceRemoved(pad99);
                handler.deviceAdded(pad99);
                handler.reportControllerState(99, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertEquals("cleared pre-attach battery must not be delivered after pre-attach removal",
                        0, connection.batteries);

                for (int id = 100; id < 160; id++) {
                    handler.reportControllerBattery(id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 50);
                }
                java.util.Map<?, ?> pending = org.robolectric.util.ReflectionHelpers.getField(
                        handler.lifecycle, "pendingUsbBatteries");
                assertTrue("pre-attach battery retention map must remain bounded", pending.size() <= 32);

                handler.stop();
                assertTrue("stop() must clear pendingUsbBatteries", pending.isEmpty());
            } finally {
                handler.destroy();
            }
        }
    }
}
