/** When Android's install confirmation opens after an update's download, and when it has to wait. */
package com.limelight.update;

import android.app.Application;
import android.content.Intent;
import android.content.IntentSender;
import android.content.pm.PackageInstaller;

import com.limelight.ui.NightjarActivity;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowApplication;
import org.robolectric.shadows.ShadowPackageInstaller;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.nio.file.Files;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class UpdateInstallReceiverTest {
    private static final String CONFIRM = "test.CONFIRM_INSTALL";
    private final Application app = RuntimeEnvironment.getApplication();
    private final ShadowApplication started = shadowOf(app);

    public static final class Screen extends NightjarActivity {
    }

    @Before @After
    public void nothingInFront() {
        ReflectionHelpers.setStaticField(UpdateInstallReceiver.class, "inFront", 0);
        ReflectionHelpers.setStaticField(UpdateInstallReceiver.class, "waiting", null);
        ReflectionHelpers.setStaticField(UpdateInstallReceiver.class, "looked", false);
    }

    private void answer(int status) {
        Intent result = new Intent(UpdateInstaller.ACTION_STATUS).putExtra(PackageInstaller.EXTRA_STATUS, status);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            result.putExtra(Intent.EXTRA_INTENT, new Intent(CONFIRM));
        }
        new UpdateInstallReceiver().onReceive(app, result);
    }

    @Test
    public void theConfirmationOpensAtOnceOverTheApp() {
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            answer(PackageInstaller.STATUS_PENDING_USER_ACTION);
            assertEquals(CONFIRM, started.getNextStartedActivity().getAction());
            screen.pause().resume();
            assertNull("asked once", started.getNextStartedActivity());
        }
    }

    /** Android starts no screen for an app in the background, so the download ended with nothing to see. */
    @Test
    public void aDownloadThatEndsInTheBackgroundAsksOnceThePlayerIsBack() {
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            screen.pause().stop();
            answer(PackageInstaller.STATUS_PENDING_USER_ACTION);
            assertNull(started.getNextStartedActivity());
            screen.restart().start().resume();
            assertEquals(CONFIRM, started.getNextStartedActivity().getAction());
            screen.pause().resume();
            assertNull("asked once", started.getNextStartedActivity());
        }
    }

    /** A session Android asks the player about: committing it brings no result by itself. */
    @Implements(PackageInstaller.Session.class)
    public static class AskingSession extends ShadowPackageInstaller.ShadowSession {
        static int commits;

        @Implementation
        @Override protected void commit(IntentSender status) {
            assertNotNull(status);
            commits++;
        }
    }

    private int install() throws Exception {
        AskingSession.commits = 0;
        File apk = File.createTempFile("nightjar", ".apk", app.getCacheDir());
        Files.write(apk.toPath(), new byte[] {1, 2, 3});
        UpdateInstaller.install(app, apk);
        assertEquals(1, AskingSession.commits);
        return new UpdatePrefs(app).unansweredInstall();
    }

    /** Android ended the app before the answer, and its confirmation with it; the download was not lost. */
    @Test
    @Config(shadows = AskingSession.class)
    public void aConfirmationLostWithTheAppComesBackOnceAtTheNextStart() throws Exception {
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            install();
            screen.pause().resume();
            assertEquals("the app still runs", 1, AskingSession.commits);
            screen.pause();
            answer(PackageInstaller.STATUS_PENDING_USER_ACTION);
        }
        nothingInFront();
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            assertEquals(2, AskingSession.commits);
            answer(PackageInstaller.STATUS_PENDING_USER_ACTION);
            assertEquals(CONFIRM, started.getNextStartedActivity().getAction());
            screen.pause().resume();
            assertEquals("asked once a start", 2, AskingSession.commits);
            answer(PackageInstaller.STATUS_FAILURE_ABORTED);
        }
        nothingInFront();
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            assertEquals("the player said no", 2, AskingSession.commits);
            assertNull(started.getNextStartedActivity());
        }
    }

    @Test
    @Config(shadows = AskingSession.class)
    public void anInstallAndroidGaveUpIsForgotten() throws Exception {
        app.getPackageManager().getPackageInstaller().abandonSession(install());
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            assertEquals(1, AskingSession.commits);
            assertEquals(-1, new UpdatePrefs(app).unansweredInstall());
        }
    }

    @Test
    public void anInstallThatEndedAsksNothing() {
        try (var screen = Robolectric.buildActivity(Screen.class).setup()) {
            screen.pause();
            answer(PackageInstaller.STATUS_PENDING_USER_ACTION);
            answer(PackageInstaller.STATUS_FAILURE_ABORTED);
            screen.resume();
            assertNull(started.getNextStartedActivity());
        }
    }
}
