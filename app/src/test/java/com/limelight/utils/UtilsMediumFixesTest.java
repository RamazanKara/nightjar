/**
 * Regression tests for AAU-38 ({@link com.limelight.computers.HostActions}, {@link CrashCapture},
 * {@link HostDetailsDialog}, {@link UiHelper}), AAU-43 ({@link ContinueHereGate}),
 * AAU-44 ({@link RedactedLog}), AAU-47 ({@link SpinnerDialog}), and AAU-48 ({@link ClipboardSync}).
 */
package com.limelight.utils;

import android.app.Activity;
import android.app.Application;
import android.content.ClipData;
import android.os.Looper;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcView;
import com.limelight.PcViewLifecycleTest;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.nativeapi.StreamMoveFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.AddComputerManually;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.util.ReflectionHelpers;

import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UtilsMediumFixesTest {
    private static final class CountingClipboard implements ClipboardSync.Clipboard {
        final AtomicInteger snapshotCalls = new AtomicInteger();
        final AtomicInteger separateClipReads = new AtomicInteger();
        String text = "hello";
        ClipData clip = ClipData.newPlainText("text", "hello");
        Runnable listener;

        @Override public void listen(Runnable changed) { listener = changed; }
        @Override public void stopListening() { listener = null; }
        @Override public String read() { return text; }
        @Override public ClipData readClip() {
            separateClipReads.incrementAndGet();
            return clip;
        }
        @Override public ClipboardSync.ClipSnapshot readSnapshot(boolean needClip) {
            snapshotCalls.incrementAndGet();
            return new ClipboardSync.ClipSnapshot(text, needClip ? clip : null);
        }
        @Override public boolean write(String value) { this.text = value; return true; }
    }

    @Test
    public void hostActionsDismissesPreviousErrorAndHostDetailsDialogDismissesOnDestroy() {
        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ToolbarIconTintTest.Screen activity = controller.get();
            HostActions actions = new HostActions(activity, new HostActions.Callbacks() {
                @Override public ComputerManagerService.ComputerManagerBinder binder() { return null; }
                @Override public boolean isForeground() { return true; }
                @Override public void onPaired(ComputerDetails computer) { }
                @Override public void onRemoved(ComputerDetails computer) { }
                @Override public void onRenamed(ComputerDetails computer) { }
                @Override public void onWakeSent(ComputerDetails computer) { }
                @Override public void pausePolling() { }
                @Override public void resumePolling() { }
            });

            actions.showError("Error 1", "First", null);
            AlertDialog first = ReflectionHelpers.getField(actions, "errorDialog");
            assertNotNull(first);
            assertTrue(first.isShowing());

            actions.showError("Error 2", "Second", null);
            AlertDialog second = ReflectionHelpers.getField(actions, "errorDialog");
            assertNotSame(first, second);
            assertFalse("First error dialog must be dismissed when replaced", first.isShowing());
            assertTrue(second.isShowing());

            ComputerDetails details = new ComputerDetails();
            details.name = "Rig";
            details.uuid = "u-1";
            details.state = ComputerDetails.State.ONLINE;
            details.pairState = PairingManager.PairState.PAIRED;
            HostDetailsDialog.show(activity, details);
            AlertDialog detailsDialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(detailsDialog);
            assertTrue(detailsDialog.isShowing());

            controller.pause().stop().destroy();
            assertFalse("details dialog must dismiss automatically on destroy", detailsDialog.isShowing());
            assertFalse("second error dialog must dismiss automatically on destroy", second.isShowing());
        }
    }

    @Test
    public void crashCaptureOnlyTargetsHostOverviewActivitiesAndUiHelperSkipsFinishing() {
        assertTrue(CrashCapture.isReportHostActivity(Robolectric.buildActivity(PcView.class).get()));
        assertTrue(CrashCapture.isReportHostActivity(Robolectric.buildActivity(ConsoleHomeActivity.class).get()));
        assertFalse(CrashCapture.isReportHostActivity(Robolectric.buildActivity(AddComputerManually.class).get()));

        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            AlertDialog early = new NavigationDialogBuilder(activity).setMessage("hi").create();
            activity.finish();
            UiHelper.showDialog(activity, early);
            assertFalse("UiHelper.showDialog must not show dialog on finishing Activity", early.isShowing());
        }
    }

    @Test
    public void continueHereGateReadWithinInterruptsWorkerAndFinishingActivityAbortsPrompt() throws Exception {
        CountDownLatch interrupted = new CountDownLatch(1);
        assertNull(ContinueHereGate.readWithin(() -> {
            try {
                Thread.sleep(5_000);
            } catch (InterruptedException e) {
                interrupted.countDown();
                throw e;
            }
            return null;
        }, 25));
        assertTrue("Timed-out read thread should be interrupted immediately",
                interrupted.await(2, TimeUnit.SECONDS));

        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            Activity activity = controller.get();
            controller.pause().stop().destroy();
            assertTrue(activity.isDestroyed());
            AtomicBoolean launched = new AtomicBoolean(false);
            ComputerDetails pc = new ComputerDetails();
            pc.uuid = "c-uuid";
            NvApp app = new NvApp("Halo", 5, false);
            ContinueHereGate.completeHandle(activity, app, pc, null,
                    StreamMoveFixtures.playing("Phone", 5), (ctx, too) -> launched.set(true));
            assertFalse("ask=true on destroyed/rotating Activity must NOT silently bypass prompt/PIN lock",
                    launched.get());

            // Calling completeHandle on a null-binder handles() returns false without launching either.
            assertFalse(ContinueHereGate.handles(activity, app, pc, null, true,
                    (ctx, too) -> launched.set(true)));
        }
    }

    @Test
    public void redactedLogReusesSnapshotPatternAndReflectsClearedSecrets() {
        Set<String> secrets = ReflectionHelpers.getStaticField(RedactedLog.class, "SECRETS");
        secrets.clear();
        try {
            RedactedLog.addSecret("SuperSecretRig");
            assertEquals("pc [PC] ok", RedactedLog.redact("pc SuperSecretRig ok"));
            Object snap1 = ReflectionHelpers.getStaticField(RedactedLog.class, "secretsSnapshot");
            assertEquals("second call to [PC]", RedactedLog.redact("second call to SuperSecretRig"));
            assertSame("Same SECRETS must reuse compiled Pattern snapshot",
                    snap1, ReflectionHelpers.getStaticField(RedactedLog.class, "secretsSnapshot"));

            secrets.clear();
            assertEquals("SuperSecretRig restored", RedactedLog.redact("SuperSecretRig restored"));
            assertNotSame(snap1, ReflectionHelpers.getStaticField(RedactedLog.class, "secretsSnapshot"));

            RedactedLog log = new RedactedLog(() -> 100L);
            RedactedLog.addSecret("MyHostBox");
            log.add("INFO", "Stream request for MyHostBox");
            String snap = log.snapshot();
            assertTrue("Expected redacted log snapshot, got: " + snap, snap.contains("Stream request for [PC]"));
        } finally {
            secrets.clear();
        }
    }

    @Test
    public void spinnerDialogDismissAndCloseDialogsAreSafeAfterActivityDestroyed() {
        try (ActivityController<ToolbarIconTintTest.Screen> controller =
                     Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            SpinnerDialog spinner = SpinnerDialog.displayDialog(activity, "Wait", "Working", false);
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            controller.pause().stop().destroy();
            assertTrue(activity.isDestroyed());
            spinner.dismiss();
            SpinnerDialog.closeDialogs(activity);
        }
    }

    @Test
    public void clipboardSyncReadsSnapshotOncePerSyncWithoutSecondClipIpc() {
        CountingClipboard clipboard = new CountingClipboard();
        ClipboardSync.Bridge bridge = new ClipboardSync.Bridge() {
            @Override public int start(String current) { return MoonBridge.CLIPBOARD_SYNC_ON; }
            @Override public int local(String text) { return MoonBridge.CLIPBOARD_COPY_SENT; }
            @Override public void recordHash(long hash) { }
            @Override public boolean isRecentHash(long hash) { return false; }
        };
        ClipboardSync.ImageTransport noOpTransport = new ClipboardSync.ImageTransport() {
            @Override public NvHTTP.ClipboardBlobRef uploadBlob(String mime, java.io.File file, com.limelight.nvstream.http.TransferCancel cancel) { return null; }
            @Override public String downloadBlob(String id, java.io.File dest, com.limelight.nvstream.http.TransferCancel cancel) { return null; }
        };

        ClipboardSync withImages = new ClipboardSync(
                RuntimeEnvironment.getApplication(), bridge, clipboard, s -> {}, true,
                noOpTransport, Runnable::run, Runnable::run);
        withImages.connectionStarted(true);
        assertEquals("start() should read combined snapshot once", 1, clipboard.snapshotCalls.get());
        clipboard.text = "updated";
        withImages.focusChanged(true);
        assertEquals("focus change should read combined snapshot once", 2, clipboard.snapshotCalls.get());
        assertEquals("ClipboardSync must not fall back to separate readClip() IPC", 0,
                clipboard.separateClipReads.get());

        // Also exercise AndroidClipboard.readSnapshot(boolean) directly against Robolectric's ClipboardManager.
        android.content.ClipboardManager cm = (android.content.ClipboardManager)
                RuntimeEnvironment.getApplication().getSystemService(android.content.Context.CLIPBOARD_SERVICE);
        cm.setPrimaryClip(ClipData.newPlainText("test", "copied-text"));
        ClipboardSync androidBacked = ClipboardSync.forStream(
                RuntimeEnvironment.getApplication(), s -> {}, true, noOpTransport);
        ClipboardSync.Clipboard realClipboard = ReflectionHelpers.getField(androidBacked, "clipboard");
        ClipboardSync.ClipSnapshot withoutClip = realClipboard.readSnapshot(false);
        assertEquals("copied-text", withoutClip.text);
        assertNull(withoutClip.clip);
        ClipboardSync.ClipSnapshot withClip = realClipboard.readSnapshot(true);
        assertEquals("copied-text", withClip.text);
        assertNotNull(withClip.clip);
        java.util.concurrent.ExecutorService owned = ReflectionHelpers.getField(androidBacked, "ownedWorker");
        if (owned != null) owned.shutdownNow();
    }
}
