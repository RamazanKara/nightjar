/** A rear contact cannot replace another source's held controls or reserve another player. */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = ControllerPreparationTestSupport.ControllerBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerCoverPadTest {
    private static class Reports extends ControllerPreparationTestSupport.Connection {
        int[] last;
        Reports() { super(73); }

        @Override public void sendControllerInput(short slot, short mask, int buttons, byte lt, byte rt,
                                                  short lx, short ly, short rx, short ry) {
            last = new int[] {slot, mask, buttons, lt & 255, rt & 255, lx};
        }
    }

    @Test public void usbSnapshotOvertakenBetweenFusionAndSendCannotRepressRearTrigger() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Reports reports = new Reports();
            CountDownLatch fused = new CountDownLatch(1), resume = new CountDownLatch(1);
            Thread[] usbThread = new Thread[1];
            ControllerHandler handler = new ControllerHandler(activity.get(), reports, null, new PreferenceConfiguration()) {
                @Override short getActiveControllerMask() {
                    short mask = super.getActiveControllerMask();
                    // The established-slot path reads the mask after releasing fuseLock.
                    if (Thread.currentThread() == usbThread[0] && !Thread.holdsLock(this)) {
                        fused.countDown();
                        await(resume);
                    }
                    return mask;
                }
            };
            try {
                handler.deviceAdded(new ControllerPreparationTestSupport.Pad((short) 0));
                handler.reportControllerState(42, 0, 0, 0, 0, 0, 0, 0);
                handler.reportCoverState(0, 255, 0);
                assertEquals(255, reports.last[3]);
                FutureTask<Void> usb = new FutureTask<>(() -> {
                    handler.reportControllerState(42, 0, 0, 0, 0, 0, 0, 0);
                    return null;
                });
                usbThread[0] = new Thread(usb);
                usbThread[0].start();
                await(fused);
                handler.reportCoverState(0, 0, 0);
                assertEquals(0, reports.last[3]);
                resume.countDown();
                usb.get(5, TimeUnit.SECONDS);
                assertArrayEquals(new int[]{0, 1, 0, 0, 0, 0}, reports.last);
            } finally {
                resume.countDown();
                handler.destroy();
            }
        }
    }

    @Test public void slowSendCannotBlockAReleaseOrLetItOvertakeThePress() throws Exception {
        CountDownLatch entered = new CountDownLatch(1), resume = new CountDownLatch(1);
        Reports reports = new Reports() {
            @Override public void sendControllerInput(short slot, short mask, int buttons, byte lt, byte rt,
                                                       short lx, short ly, short rx, short ry) {
                if (lt != 0) {
                    entered.countDown();
                    await(resume);
                }
                super.sendControllerInput(slot, mask, buttons, lt, rt, lx, ly, rx, ry);
            }
        };
        ControllerDispatch dispatch = new ControllerDispatch();
        FutureTask<Void> press = new FutureTask<>(() -> {
            dispatch.send(reports, 1, (short) 0, (short) 1, 0, (byte) 255, (byte) 0,
                    (short) 0, (short) 0, (short) 0, (short) 0);
            return null;
        });
        new Thread(press).start();
        try {
            await(entered);
            dispatch.send(reports, 2, (short) 0, (short) 1, 0, (byte) 0, (byte) 0,
                    (short) 0, (short) 0, (short) 0, (short) 0);
            assertNull(reports.last);
        } finally {
            resume.countDown();
        }
        press.get(5, TimeUnit.SECONDS);
        assertArrayEquals(new int[]{0, 1, 0, 0, 0, 0}, reports.last);
    }

    private static void await(CountDownLatch latch) {
        try {
            assertTrue(latch.await(5, TimeUnit.SECONDS));
        } catch (InterruptedException interrupted) {
            throw new AssertionError(interrupted);
        }
    }

    @Test public void coverSharesPlayerOneAndReleasesIndependently() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Reports reports = new Reports();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.onscreenController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), reports, null, prefs);
            try {
                handler.reportCoverState(0, 0, 0);
                assertNull(reports.last);
                handler.reportCoverState(ControllerPacket.RB_FLAG, 128, 255);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.RB_FLAG, 128, 255, 0}, reports.last);
                handler.reportOscState(ControllerPacket.A_FLAG, (short) 100, (short) 0,
                        (short) 0, (short) 0, (byte) 200, (byte) 0);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.A_FLAG | ControllerPacket.RB_FLAG,
                        200, 255, 100}, reports.last);
                handler.reportCoverState(0, 0, 0);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.A_FLAG, 200, 0, 100}, reports.last);
                handler.reportCoverState(ControllerPacket.LB_FLAG, 255, 0);
                handler.setInputEnabled(false);
                assertEquals(0, handler.coverState);
                handler.reportCoverState(ControllerPacket.RB_FLAG, 0, 255);
                assertEquals(0, handler.coverState);
            } finally {
                handler.destroy();
            }
        }
    }
}
