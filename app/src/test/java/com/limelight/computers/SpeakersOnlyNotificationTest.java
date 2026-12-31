package com.limelight.computers;

import android.Manifest;
import android.app.Application;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Looper;

import com.limelight.mic.MicOnlyActivity;
import com.limelight.mic.MicOnlyService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowActivity;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/** Speakers only asks once for the notification that has its Stop button, and plays whatever the answer is. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 35, application = Application.class)
public class SpeakersOnlyNotificationTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private ActivityController<ToolbarIconTintTest.Screen> controller;
    private HostActions actions;
    private ComputerDetails pc;

    @Before
    public void setUp() {
        controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible();
        ComputerManagerService.ComputerManagerBinder binder = new ComputerManagerService().new ComputerManagerBinder() {
            @Override public String getUniqueId() { return "device"; }
        };
        actions = new HostActions(controller.get(), new HostActions.Callbacks() {
            @Override public ComputerManagerService.ComputerManagerBinder binder() { return binder; }
            @Override public boolean isForeground() { return true; }
            @Override public void onPaired(ComputerDetails computer) { }
            @Override public void onRemoved(ComputerDetails computer) { }
            @Override public void onRenamed(ComputerDetails computer) { }
            @Override public void onWakeSent(ComputerDetails computer) { }
            @Override public void pausePolling() { }
            @Override public void resumePolling() { }
        });
        pc = new ComputerDetails();
        pc.uuid = "pc";
        pc.name = "Office";
        pc.state = ComputerDetails.State.ONLINE;
        pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
    }

    @After
    public void tearDown() {
        actions.destroy();
        controller.pause().stop().destroy();
    }

    /** Starts it from the PC's menu and answers the question that must come; returns what was asked for. */
    private String[] startAndAnswer(boolean yes) {
        actions.speakersOnly(pc);
        assertNull("the question comes first", shadowOf(app).getNextStartedService());
        Intent question = shadowOf(controller.get()).getNextStartedActivity();
        assertNotNull("nothing asks for the notification", question);
        assertEquals(MicOnlyActivity.class.getName(), question.getComponent().getClassName());
        ActivityController<MicOnlyActivity> asking = Robolectric.buildActivity(MicOnlyActivity.class, question).setup();
        ShadowActivity.PermissionsRequest request = shadowOf(asking.get()).getLastRequestedPermission();
        assertNotNull(request);
        assertEquals("android.content.pm.action.REQUEST_PERMISSIONS",
                shadowOf(asking.get()).getNextStartedActivity().getAction());
        if (yes) shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS);
        asking.get().onRequestPermissionsResult(request.requestCode, request.requestedPermissions,
                new int[] {yes ? PackageManager.PERMISSION_GRANTED : PackageManager.PERMISSION_DENIED});
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue(asking.get().isFinishing());
        assertNull("no settings page opens", shadowOf(asking.get()).getNextStartedActivity());
        return request.requestedPermissions;
    }

    private void assertPlays() {
        Intent service = shadowOf(app).getNextStartedService();
        assertNotNull("the sound starts", service);
        assertEquals(MicOnlyService.class.getName(), service.getComponent().getClassName());
        assertTrue(service.getBooleanExtra("speakersOnly", false));
        assertEquals("Office", service.getStringExtra("pcName"));
    }

    private void assertPlaysWithoutAQuestion() {
        actions.speakersOnly(pc);
        assertNull(shadowOf(controller.get()).getNextStartedActivity());
        assertPlays();
    }

    @Test public void afterANoTheSoundPlaysAndItIsNotAskedAgain() {
        assertArrayEquals("never the microphone", new String[] {Manifest.permission.POST_NOTIFICATIONS}, startAndAnswer(false));
        assertPlays();
        assertPlaysWithoutAQuestion();
    }

    @Test public void afterAYesTheSoundPlaysWithItsNotification() {
        startAndAnswer(true);
        assertPlays();
        assertPlaysWithoutAQuestion();
    }

    @Test @Config(sdk = 32) public void olderAndroidIsNotAsked() {
        assertPlaysWithoutAQuestion();
    }

    @Test @Config(qualifiers = "television") public void anAndroidTvIsAskedTheSameWay() {
        startAndAnswer(false);
        assertPlays();
        assertPlaysWithoutAQuestion();
    }
}
