/**
 * Regression tests for AAU-35 verifying safe dialog dismissal on a destroyed {@link android.app.Activity}
 * and graceful handling when install-permission settings cannot be launched in {@link UpdateFlow}.
 */
package com.limelight.update;

import android.app.Activity;
import android.app.Application;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.os.Build;
import android.os.Looper;

import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = Build.VERSION_CODES.O, application = Application.class)
public class UpdateFlowSafetyTest {
    public static final class MissingSettingsScreen extends AppCompatActivity {
        @Override
        protected void onCreate(android.os.Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
        }

        @Override
        public void startActivity(Intent intent) {
            throw new ActivityNotFoundException("No settings activity available");
        }
    }

    @Test
    public void dismissProgressSafelySkipsDestroyedActivityWithoutCrashing() {
        try (ActivityController<MissingSettingsScreen> controller =
                     Robolectric.buildActivity(MissingSettingsScreen.class).setup()) {
            Activity activity = controller.get();
            UpdateFlow.DownloadDialog dialog = UpdateFlow.downloadDialog(activity, "7.0.2", () -> {});
            AlertDialog progress = dialog.dialog;
            progress.show();
            assertTrue(progress.isShowing());

            controller.pause().stop().destroy();
            assertTrue(activity.isDestroyed());

            ReflectionHelpers.callStaticMethod(UpdateFlow.class, "dismissProgressSafely",
                    ReflectionHelpers.ClassParameter.from(Activity.class, activity),
                    ReflectionHelpers.ClassParameter.from(AlertDialog.class, progress));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
        }
    }

    public static final class SettingsScreen extends AppCompatActivity {
        @Override
        protected void onCreate(android.os.Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
        }
    }

    private static final ReleaseInfo RELEASE = new ReleaseInfo(
            "v7.0.2", "notes", false, false, java.util.Collections.emptyList());

    private static AlertDialog latestDialog() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        return (AlertDialog) ShadowDialog.getLatestDialog();
    }

    /** "Turn it on, go back and tap Update again": the offer with its Update button waits behind the settings. */
    @Test
    public void theOfferWaitsBehindTheInstallPermissionSettings() {
        try (ActivityController<SettingsScreen> controller =
                     Robolectric.buildActivity(SettingsScreen.class).setup()) {
            SettingsScreen activity = controller.get();
            Shadows.shadowOf(activity.getPackageManager()).setCanRequestPackageInstalls(false);
            UpdateFlow.showOffer(activity, RELEASE);
            latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            AlertDialog permission = latestDialog();
            assertEquals(activity.getString(R.string.update_allow_open),
                    permission.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
            permission.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            AlertDialog offer = latestDialog();
            assertNotNull(Shadows.shadowOf(activity).getNextStartedActivity());
            assertTrue(offer.isShowing());
            assertEquals(activity.getString(R.string.update_action_update),
                    offer.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
        }
    }

    /** Android 11 and later can end the app when the install permission is given: the next start offers the update again. */
    @Test
    public void anUpdateComesBackWhenGivingTheInstallPermissionEndedTheApp() {
        try (ActivityController<SettingsScreen> controller =
                     Robolectric.buildActivity(SettingsScreen.class).setup()) {
            SettingsScreen activity = controller.get();
            Context app = activity.getApplicationContext();
            UpdatePrefs prefs = new UpdatePrefs(app);
            assertFalse("nothing was started", UpdateFlow.resumesUpdate(app, prefs));

            openInstallPermission(activity);
            Shadows.shadowOf(app.getPackageManager()).setCanRequestPackageInstalls(true);
            assertFalse("the offer still waits behind the settings", UpdateFlow.resumesUpdate(app, prefs));

            openInstallPermission(activity);
            ReflectionHelpers.setStaticField(UpdateFlow.class, "offerWaits", false);
            assertFalse("the permission was not given", UpdateFlow.resumesUpdate(app, prefs));

            openInstallPermission(activity);
            ReflectionHelpers.setStaticField(UpdateFlow.class, "offerWaits", false);
            Shadows.shadowOf(app.getPackageManager()).setCanRequestPackageInstalls(true);
            assertTrue(UpdateFlow.resumesUpdate(app, prefs));
            assertTrue("a check without a network leaves it for the next start", UpdateFlow.resumesUpdate(app, prefs));
            prefs.clearAwaitedPermission();
            assertFalse("offered once", UpdateFlow.resumesUpdate(app, prefs));
        }
    }

    private static void openInstallPermission(SettingsScreen activity) {
        Shadows.shadowOf(activity.getApplicationContext().getPackageManager()).setCanRequestPackageInstalls(false);
        UpdateFlow.showOffer(activity, RELEASE);
        latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    /** A new download can fix a broken one. A release that lacks this device's file or its checksum stays as it is. */
    @Test
    public void onlyABrokenDownloadIsWorthAnotherTry() {
        for (UpdateException.Reason reason : UpdateException.Reason.values()) {
            assertEquals(reason.name(), reason == UpdateException.Reason.DOWNLOAD_FAILED
                    || reason == UpdateException.Reason.CHECKSUM_MISMATCH, UpdateFlow.retryable(reason));
        }
    }

    /** A failure worth another try offers it in its message; the others only close. */
    @Test
    public void theMessageOfAFailedUpdateStartsItAgain() {
        try (ActivityController<SettingsScreen> controller =
                     Robolectric.buildActivity(SettingsScreen.class).setup()) {
            SettingsScreen activity = controller.get();
            Shadows.shadowOf(activity.getPackageManager()).setCanRequestPackageInstalls(false);
            UpdateFlow.showError(activity, R.string.update_error_no_apk, null);
            AlertDialog failed = latestDialog();
            assertEquals(activity.getString(android.R.string.ok),
                    failed.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
            assertFalse(failed.getButton(DialogInterface.BUTTON_NEGATIVE).isShown());

            UpdateFlow.showError(activity, R.string.update_error_download, RELEASE);
            failed = latestDialog();
            assertEquals(activity.getString(R.string.pair_try_again),
                    failed.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
            failed.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            assertNotSame("the update starts again", failed, latestDialog());
        }
    }

    @Test
    public void unknownSourcesPromptShowsErrorInsteadOfCrashingWhenSettingsUnavailable() {
        try (ActivityController<MissingSettingsScreen> controller =
                     Robolectric.buildActivity(MissingSettingsScreen.class).setup()) {
            MissingSettingsScreen activity = controller.get();
            ReleaseInfo release = new ReleaseInfo(
                    "v7.0.2", "notes", false, false, java.util.Collections.emptyList());
            // On SDK 26+ without canRequestPackageInstalls(), startUpdate opens the unknown-sources dialog.
            Shadows.shadowOf(activity.getPackageManager()).setCanRequestPackageInstalls(false);

            ReflectionHelpers.callStaticMethod(UpdateFlow.class, "startUpdate",
                    ReflectionHelpers.ClassParameter.from(Activity.class, activity),
                    ReflectionHelpers.ClassParameter.from(ReleaseInfo.class, release));
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            AlertDialog permissionDialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull("Expected unknown-sources permission dialog", permissionDialog);
            assertTrue(permissionDialog.isShowing());

            permissionDialog.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            AlertDialog fallbackError = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull("Expected fallback error dialog after ActivityNotFoundException", fallbackError);
            assertNotSame(permissionDialog, fallbackError);
            assertTrue(fallbackError.isShowing());
        }
    }

    @Test
    public void settingsOpenedAgainGetsTheAnswerOfTheCheckStillRunning() throws Exception {
        java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch asking = new java.util.concurrent.CountDownLatch(1);
        UpdateFlow.Source real = UpdateFlow.source;
        UpdateFlow.headsetAlphaOverride = Boolean.FALSE;
        UpdateFlow.source = beta -> {
            asking.countDown();
            answer.await();
            throw new java.io.IOException("offline");
        };
        try (ActivityController<SettingsScreen> first = Robolectric.buildActivity(SettingsScreen.class).setup()) {
            UpdateFlow.checkNow(first.get());
            assertTrue("The update check never started", asking.await(10, java.util.concurrent.TimeUnit.SECONDS));
            first.pause().stop().destroy();
            try (ActivityController<SettingsScreen> second =
                         Robolectric.buildActivity(SettingsScreen.class).setup()) {
                UpdateFlow.checkNow(second.get());
                answer.countDown();
                String failed = second.get().getString(R.string.update_check_failed);
                for (int i = 0; i < 500 && ShadowToast.getTextOfLatestToast() == null; i++) {
                    Thread.sleep(10);
                    Shadows.shadowOf(Looper.getMainLooper()).idle();
                }
                assertEquals(failed, ShadowToast.getTextOfLatestToast());
            }
        } finally {
            answer.countDown();
            UpdateFlow.source = real;
            UpdateFlow.headsetAlphaOverride = null;
        }
    }

    @Test
    public void aBetaSwitchTurnedOffWhileGitHubAnswersIsAskedAgainWithoutBetas() throws Exception {
        java.util.concurrent.CountDownLatch asking = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
        java.util.List<Boolean> asked = new java.util.concurrent.CopyOnWriteArrayList<>();
        UpdateFlow.Source real = UpdateFlow.source;
        UpdateFlow.headsetAlphaOverride = Boolean.FALSE;
        UpdateFlow.source = beta -> {
            asked.add(beta);
            asking.countDown();
            answer.await();
            return beta ? release("v99.0.0-rc.1", true) : release("v0.0.1", false);
        };
        android.content.SharedPreferences settings = android.preference.PreferenceManager
                .getDefaultSharedPreferences(org.robolectric.RuntimeEnvironment.getApplication());
        settings.edit().putBoolean(UpdatePrefs.BETA_PREF_STRING, true).commit();
        ShadowDialog.reset();
        ShadowToast.reset();
        try (ActivityController<SettingsScreen> screen = Robolectric.buildActivity(SettingsScreen.class).setup()) {
            UpdateFlow.checkNow(screen.get());
            assertTrue("The update check never started", asking.await(10, java.util.concurrent.TimeUnit.SECONDS));
            settings.edit().putBoolean(UpdatePrefs.BETA_PREF_STRING, false).commit();
            answer.countDown();
            for (int i = 0; i < 500 && ShadowToast.getTextOfLatestToast() == null
                    && ShadowDialog.getLatestDialog() == null; i++) {
                Thread.sleep(10);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
            }
            assertNull("the beta is not offered", ShadowDialog.getLatestDialog());
            assertEquals(screen.get().getString(R.string.update_up_to_date), ShadowToast.getTextOfLatestToast());
            assertEquals(java.util.Arrays.asList(true, false), asked);
        } finally {
            answer.countDown();
            settings.edit().clear().commit();
            UpdateFlow.source = real;
            UpdateFlow.headsetAlphaOverride = null;
        }
    }

    @Test
    public void headsetAlphaCheckNowRefusesOrdinaryOnlyRelease() throws Exception {
        UpdateFlow.HeadsetSource real = UpdateFlow.headsetSource;
        UpdateFlow.headsetAlphaOverride = Boolean.TRUE;
        UpdateFlow.headsetSource = () -> new ReleaseInfo(
                "v99.0.0", "", false, false,
                java.util.Collections.singletonList(new ReleaseInfo.Asset(
                        "nightjar-99.0.0.apk",
                        "https://github.com/RamazanKara/nightjar/releases/download/v99.0.0/nightjar-99.0.0.apk",
                        18_000_000)));
        ShadowDialog.reset();
        ShadowToast.reset();
        try (ActivityController<SettingsScreen> screen = Robolectric.buildActivity(SettingsScreen.class).setup()) {
            UpdateFlow.checkNow(screen.get());
            for (int i = 0; i < 500 && ShadowToast.getTextOfLatestToast() == null
                    && ShadowDialog.getLatestDialog() == null; i++) {
                Thread.sleep(10);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
            }
            assertNull("Headset alpha must NOT offer an ordinary-only release", ShadowDialog.getLatestDialog());
            assertEquals(screen.get().getString(R.string.update_up_to_date), ShadowToast.getTextOfLatestToast());
        } finally {
            UpdateFlow.headsetSource = real;
            UpdateFlow.headsetAlphaOverride = null;
        }
    }

    private static ReleaseInfo release(String tag, boolean prerelease) {
        return new ReleaseInfo(tag, "", false, prerelease, java.util.Collections.emptyList());
    }
}
