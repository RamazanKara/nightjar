/** A menu or confirmation belongs to the game it named, even when the next poll arrives first. */
package com.limelight;

import static com.limelight.AppViewLifecycleTest.LIBRARY;
import static com.limelight.AppViewLifecycleTest.idle;
import static com.limelight.AppViewLifecycleTest.openGameSheet;
import static com.limelight.AppViewLifecycleTest.position;
import static com.limelight.AppViewLifecycleTest.sheetRow;
import static com.limelight.AppViewRecoveryTest.library;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.app.Dialog;
import android.content.Intent;

import androidx.appcompat.app.AlertDialog;

import com.limelight.AppViewRecoveryTest.Feed;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.utils.ServerHelper;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowToast;

import java.util.concurrent.CountDownLatch;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = {PcViewLifecycleTest.NoNativeMoonBridge.class, GameActionRefreshTest.Quits.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.utils"})
public class GameActionRefreshTest {
    @Before public void reset() {
        Quits.app = null;
    }

    /** Record the request at dispatch. Never send a quit command. */
    @Implements(value = ServerHelper.class, isInAndroidSdk = false)
    public static class Quits {
        static NvApp app;

        @Implementation
        protected static void doQuit(Activity parent, ComputerDetails pc, NvApp game,
                                     ComputerManagerService.ComputerManagerBinder binder, Runnable done) {
            app = game;
            if (done != null) done.run();
        }
    }

    private static void confirm() {
        AlertDialog prompt = (AlertDialog) ShadowDialog.getLatestDialog();
        assertTrue(prompt.isShowing());
        assertTrue(prompt.getButton(AlertDialog.BUTTON_POSITIVE).performClick());
        idle();
    }

    private static Feed running(AppViewRecoveryTest.Library screen) {
        Feed feed = new Feed(screen);
        feed.pc.runningGameId = 2;
        feed.answer(LIBRARY);
        return feed;
    }

    private static void replace(Feed feed) {
        int puzzle = position(feed.grid, "Puzzle Night");
        feed.grid.performItemClick(null, puzzle, puzzle);
        idle();
    }

    @Test public void replaceCannotCloseTheNextGameOrLaunchAReusedNumber() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            replace(feed);
            feed.pc.runningGameId = 1;
            feed.answer(LIBRARY);
            confirm();
            assertNull(shadowOf(feed.screen).getNextStartedActivity());
            assertEquals(feed.screen.getString(R.string.library_replace_changed), ShadowToast.getTextOfLatestToast());

            replace(feed);
            feed.answer(LIBRARY.replace("Puzzle Night", "Different Game"));
            confirm();
            assertNull(shadowOf(feed.screen).getNextStartedActivity());
        }
    }

    @Test public void changingFocusDoesNotRetargetAnUnchangedConfirmation() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            replace(feed);
            feed.grid.setSelection(position(feed.grid, "Desktop"));
            feed.answer(LIBRARY.replace("Desktop", "My desktop"));
            confirm();
            Intent started = shadowOf(feed.screen).getNextStartedActivity();
            assertEquals(3, started.getIntExtra(Game.EXTRA_APP_ID, 0));
            assertEquals("Puzzle Night", started.getStringExtra(Game.EXTRA_APP_NAME));
        }
    }

    @Test public void resumeInAnOpenSheetCannotRestartTheGameAfterItEnded() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            Dialog sheet = openGameSheet(feed.grid, "Racing Game");
            android.view.View resume = sheetRow(sheet, feed.screen.getString(R.string.applist_menu_resume));
            feed.pc.runningGameId = 0;
            feed.answer(LIBRARY);
            assertFalse(sheet.isShowing());
            resume.performClick();
            idle();
            assertNull(shadowOf(feed.screen).getNextStartedActivity());
        }
    }

    @Test public void losingTheManagerOrLaunchPermissionCancelsTheOutstandingChoice() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            replace(feed);
            feed.pc.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_VIEW;
            feed.answer(LIBRARY);
            confirm();
            assertNull(shadowOf(feed.screen).getNextStartedActivity());
            closePermissionNote(feed.screen);

            Dialog sheet = openGameSheet(feed.grid, "Racing Game");
            assertNull(sheetRow(sheet, feed.screen.getString(R.string.applist_menu_quit)));
            sheetRow(sheet, feed.screen.getString(R.string.applist_menu_resume)).performClick();
            idle();
            assertEquals(2, shadowOf(feed.screen).getNextStartedActivity().getIntExtra(Game.EXTRA_APP_ID, 0));

            feed.pc.permission = -1;
            feed.answer(LIBRARY);
            replace(feed);
            feed.screen.managerBinder = null;
            confirm();
            assertNull(shadowOf(feed.screen).getNextStartedActivity());
            assertEquals(feed.screen.getString(R.string.error_manager_not_running), ShadowToast.getTextOfLatestToast());
        }
    }

    @Test public void pcOptionsResumeCannotFollowTheNextGameWhileTheSheetIsOpen() {
        PcViewTestSupport support = new PcViewTestSupport();
        try (var controller = support.emptyScreen(new CountDownLatch(0))) {
            var screen = controller.get();
            ComputerDetails pc = PcViewTestSupport.pc("den", "Den", ComputerDetails.State.ONLINE,
                    PairingManager.PairState.PAIRED);
            pc.runningGameId = 7;
            support.report(pc);
            Dialog sheet = PcViewTestSupport.openOptionsWith(screen, 0, PcViewTestSupport.Input.TOUCH_MORE);
            ComputerDetails next = new ComputerDetails(pc);
            next.runningGameId = 8;
            support.report(next);
            sheetRow(sheet, screen.getString(R.string.applist_menu_resume)).performClick();
            idle();
            assertNull(shadowOf(screen).getNextStartedActivity());
            assertEquals(screen.getString(R.string.library_replace_changed), ShadowToast.getTextOfLatestToast());
        }
    }

    @Test public void aGameThatOnlyAnotherDeviceMayQuitResumesWithoutQuit() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            com.limelight.nvstream.http.HostCapabilities older = feed.pc.caps;
            for (String target : new String[] {"none", "2.b4ee41d4-887d-4c70-8b78-ff9b54b7af35.0", null}) {
                feed.pc.caps = target == null ? older : com.limelight.nvstream.http.TestHosts.quitTarget(target);
                feed.answer(LIBRARY);
                Dialog sheet = openGameSheet(feed.grid, "Racing Game");
                assertNotNull(target, sheetRow(sheet, feed.screen.getString(R.string.applist_menu_resume)));
                assertEquals(target, "none".equals(target), sheetRow(sheet, feed.screen.getString(R.string.applist_menu_quit)) == null);
                sheet.dismiss();
                idle();
            }
        }
    }

    @Test public void aDesktopLeftRunningOffersToEndItsSession() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            feed.pc.caps = com.limelight.nvstream.http.TestHosts.desktopTarget("2.b4ee41d4-887d-4c70-8b78-ff9b54b7af35.0");
            feed.answer(LIBRARY);
            Dialog sheet = openGameSheet(feed.grid, "Racing Game");
            assertNull(sheetRow(sheet, feed.screen.getString(R.string.applist_menu_quit)));
            assertNotNull(sheetRow(sheet, feed.screen.getString(R.string.pc_menu_end_session)));
        }
    }

    @Test public void unchangedQuitReachesTheNamedGame() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            Dialog sheet = openGameSheet(feed.grid, "Racing Game");
            sheetRow(sheet, feed.screen.getString(R.string.applist_menu_quit)).performClick();
            idle();
            confirm();
            assertEquals("Racing Game", Quits.app.getAppName());
        }
    }

    @Test public void offlineDuringQuitDoesNotSendTheRequest() {
        try (var controller = library()) {
            Feed feed = running(controller.get());
            Dialog sheet = openGameSheet(feed.grid, "Racing Game");
            sheetRow(sheet, feed.screen.getString(R.string.applist_menu_quit)).performClick();
            idle();
            feed.offline(false);
            confirm();
            assertNull(Quits.app);
            assertEquals(R.string.library_offline, feed.screen.libraryStatus);
        }
    }

    /** What to turn on, and where, is too long for a toast: it stays until the player closes it. */
    private static void closePermissionNote(Activity screen) {
        AlertDialog note = (AlertDialog) ShadowDialog.getLatestDialog();
        assertTrue(note.isShowing());
        assertEquals(screen.getString(R.string.host_launch_permission_denied),
                String.valueOf(note.<android.widget.TextView>findViewById(android.R.id.message).getText()));
        note.dismiss();
        idle();
    }

    /** The PC names its running game to its owner only: a friend with an invite learns from the PC whether it can join. */
    @Test public void aDeviceThatMayOnlyJoinAsksThePcAndIsToldHereOnlyWhereNobodyCanJoin() {
        for (String features : new String[]{"", "\"session.guest-invites\"", "\"session.guests\""}) {
            try (var controller = library()) {
                Feed feed = new Feed(controller.get());
                feed.pc.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_VIEW;
                org.robolectric.util.ReflectionHelpers.callStaticMethod(com.limelight.nativeapi.KnownCapabilities.class, "record",
                        org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, feed.pc.uuid),
                        org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class,
                                "{\"api_version\":1,\"host\":{\"name\":\"Studio PC\",\"version\":\"8.0.2\",\"unique_id\":\"studio\"},"
                                + "\"features\":[" + features + "],"
                                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":false,\"host_control\":false}}"));
                feed.answer(LIBRARY);
                replace(feed);
                Intent started = shadowOf(feed.screen).getNextStartedActivity();
                if (features.isEmpty()) {
                    assertNull(started);
                    closePermissionNote(feed.screen);
                } else {
                    assertEquals(features, 3, started.getIntExtra(Game.EXTRA_APP_ID, 0));
                }
            } finally {
                com.limelight.nativeapi.KnownCapabilities.clear();
            }
        }
    }

    @Test public void pcOptionsQuitRemembersTheUuidFromBeforeThePrompt() {
        PcViewTestSupport support = new PcViewTestSupport();
        try (var controller = support.emptyScreen(new CountDownLatch(0))) {
            var screen = controller.get();
            ComputerDetails pc = PcViewTestSupport.pc("den", "Den", ComputerDetails.State.ONLINE,
                    PairingManager.PairState.PAIRED);
            pc.runningGameId = 7;
            pc.runningGameUuid = "first";
            support.report(pc);
            Dialog sheet = PcViewTestSupport.openOptionsWith(screen, 0, PcViewTestSupport.Input.MENU_KEY);
            sheetRow(sheet, screen.getString(R.string.applist_menu_quit)).performClick();
            idle();
            ComputerDetails next = new ComputerDetails(pc);
            next.runningGameUuid = "next";
            support.report(next);
            confirm();
            assertNull(Quits.app);
            assertEquals(screen.getString(R.string.library_replace_changed), ShadowToast.getTextOfLatestToast());
        }
    }
}
