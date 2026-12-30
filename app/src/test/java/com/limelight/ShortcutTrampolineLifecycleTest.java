package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.content.ServiceConnection;
import android.database.sqlite.SQLiteDatabase;
import android.net.Uri;
import android.os.Looper;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.console.HomeSettings;
import com.limelight.console.HostWaker;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.pin.PinLockActivity;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.FrontendEntry;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.ByteArrayInputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class ShortcutTrampolineLifecycleTest {
    public static class Trampoline extends ShortcutTrampoline {
        ServiceConnection connection;
        int unbinds;
        int databaseOpens;
        int launches;
        final List<ComputerDetails> wakes = new CopyOnWriteArrayList<>();
        volatile Runnable duringSend;

        @Override protected void sendWake(ComputerDetails host) {
            wakes.add(host);
            Runnable during = duringSend;
            if (during != null) {
                during.run();
            }
        }

        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            this.connection = connection;
            return true;
        }

        @Override public void unbindService(ServiceConnection connection) {
            assertEquals("A service binding must be released once", 0, unbinds++);
        }

        Intent[] started;

        @Override public void startActivities(Intent[] intents) {
            launches++;
            started = intents;
        }

        @Override public SQLiteDatabase openOrCreateDatabase(String name, int mode, SQLiteDatabase.CursorFactory factory) {
            databaseOpens++;
            return super.openOrCreateDatabase(name, mode, factory);
        }
    }

    private Intent intent() {
        return new Intent().putExtra(AppView.UUID_EXTRA, "5d16bcc0-992e-4b09-a76c-9a94243015f8")
                .putExtra(AppView.NAME_EXTRA, "PC");
    }

    @Test
    @Config(qualifiers = "notnight")
    public void shortcutProgressUsesReadableTextOnADarkPanelInDayMode() {
        android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putString(com.limelight.ui.AppTheme.THEME, com.limelight.ui.AppTheme.THEME_DARK).commit();
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, intent()).create();
        try {
            TextView message = ShadowDialog.getLatestDialog().findViewById(android.R.id.message);
            assertTrue(androidx.core.graphics.ColorUtils.calculateContrast(message.getCurrentTextColor(),
                    controller.get().getColor(R.color.night_surface)) >= 4.5);
        } finally {
            controller.get().finish();
            controller.destroy();
        }
    }

    @Test
    public void uuidShortcutDoesNotOpenAnUnusedDatabase() {
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, intent()).create();
        assertEquals(0, controller.get().databaseOpens);
        controller.get().finish();
        controller.destroy();
    }

    @Test
    public void beaconContentEntryPrefersStableAppUuidOverStaleNumericId() throws Exception {
        String host = intent().getStringExtra(AppView.UUID_EXTRA);
        try (OutputStream out = CacheHelper.openCacheFileForOutput(
                RuntimeEnvironment.getApplication().getCacheDir(), "applist", host)) {
            out.write(("<root status_code=\"200\"><App><AppTitle>Renamed game</AppTitle>" +
                    "<ID>99</ID><UUID>app-uuid</UUID></App></root>").getBytes(StandardCharsets.UTF_8));
        }
        Uri uri = Uri.parse("content://beacon/games/Game.art");
        String contents = FrontendEntry.serialize(host, "PC", "app-uuid", "Old game name", 42);
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getContentResolver()).registerInputStream(uri,
                new ByteArrayInputStream(contents.getBytes(StandardCharsets.UTF_8)));
        Intent launch = new Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, launch).create();
        try {
            NvApp app = ReflectionHelpers.getField(controller.get(), "app");
            assertEquals("app-uuid", app.getAppUuid());
            assertEquals(99, app.getAppId());
            assertEquals("Renamed game", app.getAppName());
            assertNotNull(controller.get().connection);
        } finally {
            controller.get().finish();
            controller.destroy();
        }
    }

    @Test
    public void libraryEntryDoesNotInheritGameExtrasFromTheCallingLauncher() {
        String host = intent().getStringExtra(AppView.UUID_EXTRA);
        Uri uri = Uri.parse("content://beacon/games/PC.art");
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getContentResolver()).registerInputStream(uri,
                new ByteArrayInputStream(FrontendEntry.serialize(host, "PC", null, null, 0)
                        .getBytes(StandardCharsets.UTF_8)));
        Intent launch = new Intent(Intent.ACTION_VIEW, uri).putExtra(Game.EXTRA_APP_ID, "42");
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, launch).create();
        try {
            assertNull(ReflectionHelpers.getField(controller.get(), "app"));
            assertFalse(controller.get().getIntent().hasExtra(Game.EXTRA_APP_ID));
        } finally {
            controller.get().finish();
            controller.destroy();
        }
    }

    @Test
    public void successfulShortcutLaunchReleasesItsBindingOnlyOnce() throws Exception {
        launch(intent(), new ComputerDetails());
    }

    /** The game's own stream values stay those kept under its number; the stream finds its remaps by the UUID itself. */
    @Test
    public void aShortcutToTheRunningGameKeepsTheStreamValuesOfItsNumber() throws Exception {
        for (String number : new String[] {null, "7"}) {
            ComputerDetails computer = new ComputerDetails();
            computer.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
            computer.runningGameId = 7;
            computer.runningGameUuid = "game-uuid";
            Intent intent = intent();
            if (number != null) intent.putExtra(Game.EXTRA_APP_ID, number);
            Intent[] started = launch(intent, computer);
            Intent game = started[started.length - 1];
            assertEquals(Game.class.getName(), game.getComponent().getClassName());
            assertEquals(7, game.getIntExtra(Game.EXTRA_APP_ID, 0));
            assertEquals(number != null, game.hasExtra(Game.EXTRA_SHORTCUT_TITLE));
            String uuid = game.getStringExtra(Game.EXTRA_APP_UUID);
            assertTrue(uuid, uuid == null || uuid.isEmpty());
        }
    }

    private Intent[] launch(Intent intent, ComputerDetails computer) throws Exception {
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, intent)
                .create().start().resume();
        Trampoline activity = controller.get();
        computer.uuid = intent().getStringExtra(AppView.UUID_EXTRA);
        computer.name = "PC";
        computer.state = ComputerDetails.State.ONLINE;
        computer.pairState = PairingManager.PairState.PAIRED;
        ComputerManagerService service = new ComputerManagerService();
        ComputerManagerService.ComputerManagerBinder binder = service.new ComputerManagerBinder() {
            @Override public boolean waitForReady() { return true; }
            @Override public ComputerDetails getComputer(String uuid) { return computer; }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public void startPolling(ComputerManagerListener listener) { listener.notifyComputerUpdated(computer); }
            @Override public void stopPolling() { }
        };
        activity.connection.onServiceConnected(null, binder);
        Thread waiter = ReflectionHelpers.getField(activity, "serviceWaitThread");
        waiter.join(2000);
        assertFalse(waiter.isAlive());
        ShadowLooper.idleMainLooper();
        assertEquals(1, activity.launches);
        controller.pause().stop().destroy();
        assertEquals(1, activity.unbinds);
        return activity.started;
    }

    // The wake plan's resend interval and wait (WakeLaunch).
    private static final long RESEND_MS = 8_000;
    private static final long TIMEOUT_MS = 90_000;

    /** A trampoline bound to a manager whose polls the test hands in. */
    private static final class Polled {
        final ActivityController<Trampoline> controller;
        final Trampoline activity;
        final ComputerDetails computer = new ComputerDetails();
        final List<String> invalidated = new CopyOnWriteArrayList<>();
        ComputerManagerListener listener;

        Polled() throws Exception { this(new Intent()); }

        Polled(Intent extras) throws Exception {
            controller = Robolectric.buildActivity(Trampoline.class, new Intent()
                    .putExtra(AppView.UUID_EXTRA, "5d16bcc0-992e-4b09-a76c-9a94243015f8").putExtra(AppView.NAME_EXTRA, "PC")
                    .putExtras(extras)).create().start().resume();
            activity = controller.get();
            computer.uuid = "5d16bcc0-992e-4b09-a76c-9a94243015f8";
            computer.name = "PC";
            computer.macAddress = "02:7c:16:b4:13:4f";
            computer.state = ComputerDetails.State.OFFLINE;
            computer.pairState = PairingManager.PairState.PAIRED;
            ComputerManagerService service = new ComputerManagerService();
            activity.connection.onServiceConnected(null, service.new ComputerManagerBinder() {
                @Override public boolean waitForReady() { return true; }
                @Override public ComputerDetails getComputer(String uuid) { return computer; }
                @Override public void invalidateStateForComputer(String uuid) { invalidated.add(uuid); }
                @Override public void startPolling(ComputerManagerListener l) { listener = l; }
                @Override public void stopPolling() { }
                @Override public String getUniqueId() { return "unique"; }
            });
            Thread waiter = ReflectionHelpers.getField(activity, "serviceWaitThread");
            waiter.join(2000);
            invalidated.clear();
        }

        void poll(ComputerDetails.State state) {
            computer.state = state;
            listener.notifyComputerUpdated(computer);
            ShadowLooper.idleMainLooper();
        }

        void pass(long ms) {
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(ms, TimeUnit.MILLISECONDS);
        }

        /** The wake packets go out on their own thread. */
        void awaitWakes(int count) throws InterruptedException {
            for (int i = 0; i < 200 && (activity.wakes.size() < count || invalidated.size() < count); i++) {
                Thread.sleep(10);
            }
            assertEquals(count, activity.wakes.size());
            assertEquals(count, invalidated.size());
        }
    }

    @Test
    public void wakingForAGameKeepsItsTitleForTheLiveCheckAndRejectsChangedPermissions() throws Exception {
        for (boolean denied : new boolean[] {true, false}) {
            Polled polled = new Polled(new Intent().putExtra(Game.EXTRA_APP_ID, "73").putExtra(Game.EXTRA_APP_NAME, "Saved"));
            polled.poll(ComputerDetails.State.OFFLINE);
            polled.awaitWakes(1);
            polled.computer.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
            if (denied) polled.computer.permission = ComputerDetails.PERMISSION_VIEW;
            polled.poll(ComputerDetails.State.ONLINE);
            assertEquals(denied ? 0 : 1, polled.activity.launches);
            if (!denied) {
                Intent[] started = polled.activity.started;
                assertEquals("Saved", started[started.length - 1].getStringExtra(Game.EXTRA_SHORTCUT_TITLE));
            }
            polled.controller.pause().stop().destroy();
        }
    }

    @Test
    public void anAsleepPcIsWokenAndTheShortcutLaunchesOnceItAnswers() throws Exception {
        Polled polled = new Polled();
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.awaitWakes(1);
        // Polls while it is away neither show an error nor send more than the wait's plan.
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.poll(ComputerDetails.State.OFFLINE);
        assertEquals(1, polled.activity.wakes.size());
        assertEquals(0, polled.activity.unbinds);
        assertFalse(polled.activity.isFinishing());
        polled.pass(RESEND_MS);
        polled.awaitWakes(2);

        polled.poll(ComputerDetails.State.ONLINE);
        assertEquals(1, polled.activity.launches);
        polled.pass(TIMEOUT_MS);
        assertEquals("The wait ended with the launch", 2, polled.activity.wakes.size());
        polled.controller.pause().stop().destroy();
        assertEquals(1, polled.activity.unbinds);
    }

    @Test
    public void aPcThatNeverAnswersEndsTheWaitWithAnError() throws Exception {
        Polled polled = new Polled();
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.awaitWakes(1);
        polled.pass(TIMEOUT_MS + 1_000);
        ShadowLooper.idleMainLooper();

        assertEquals(0, polled.activity.launches);
        assertEquals(1, polled.activity.unbinds);
        android.app.Dialog dialog = ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertTrue(((TextView) dialog.findViewById(android.R.id.message)).getText().toString()
                .contains("did not wake up in time"));
        int sent = polled.activity.wakes.size();
        assertTrue("It was woken again while the wait lasted", sent > 1);
        polled.pass(TIMEOUT_MS);
        assertEquals(sent, polled.activity.wakes.size());
        polled.controller.pause().stop().destroy();
    }

    @Test
    public void aPcWithoutAServerinfoMacWakesThroughTheMacsItsWakeListed() throws Exception {
        Polled polled = new Polled();
        polled.computer.macAddress = null;
        new WakeTargets(polled.activity).store(polled.computer.uuid, NativeApiFixtures.wake("02:e0:4c:68:00:01"));
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.awaitWakes(1);
        polled.controller.pause().stop().destroy();
    }

    @Test
    public void aResendOnItsWayWhenTheShortcutStopsNeitherWakesNorPolls() throws Exception {
        Polled polled = new Polled();
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.awaitWakes(1);
        HostWaker waker = ReflectionHelpers.getField(polled.activity, "waker");
        HostWaker.Sender sender = ReflectionHelpers.getField(waker, "sender");
        polled.controller.pause().stop();

        sender.send(polled.computer);
        assertEquals(1, polled.activity.wakes.size());
        assertEquals(1, polled.invalidated.size());
        polled.controller.destroy();
    }

    @Test
    public void aSendTheShortcutStopsDuringPollsNothing() throws Exception {
        Polled polled = new Polled();
        polled.poll(ComputerDetails.State.OFFLINE);
        polled.awaitWakes(1);
        HostWaker waker = ReflectionHelpers.getField(polled.activity, "waker");
        HostWaker.Sender sender = ReflectionHelpers.getField(waker, "sender");
        polled.activity.duringSend = () -> polled.controller.pause().stop();

        sender.send(polled.computer);
        assertEquals("the packets were on their way", 2, polled.activity.wakes.size());
        assertEquals("but the stopped shortcut has the PC polled no more", 1, polled.invalidated.size());
        polled.controller.destroy();
    }

    /** The widget's Library button; every other way to a PC goes on with the game that runs there. */
    @Test
    public void theLibraryAloneOpensOverARunningGame() throws Exception {
        for (boolean libraryOnly : new boolean[] {true, false}) {
            Polled polled = new Polled(libraryOnly
                    ? new Intent().putExtra(ShortcutTrampoline.EXTRA_LIBRARY_ONLY, true) : new Intent());
            polled.computer.activeAddress = new ComputerDetails.AddressTuple("192.168.1.5", 47989);
            polled.computer.runningGameId = 42;
            polled.poll(ComputerDetails.State.ONLINE);
            List<String> opened = new ArrayList<>();
            for (Intent intent : polled.activity.started) opened.add(intent.getComponent().getClassName());
            assertEquals(libraryOnly ? Arrays.asList(PcView.class.getName(), AppView.class.getName())
                    : Arrays.asList(PcView.class.getName(), AppView.class.getName(), Game.class.getName()), opened);
            polled.controller.pause().stop().destroy();
        }
    }

    @Test
    public void theLibraryAloneStaysSoBehindThePin() {
        Intent asks = PinLockActivity.forTrampoline(RuntimeEnvironment.getApplication(),
                intent().putExtra(ShortcutTrampoline.EXTRA_LIBRARY_ONLY, true),
                intent().getStringExtra(AppView.UUID_EXTRA), false);
        Intent next = asks.getParcelableExtra(PinLockActivity.EXTRA_NEXT);
        assertTrue(next.getBooleanExtra(ShortcutTrampoline.EXTRA_LIBRARY_ONLY, false));
    }

    private static void saved(String uuid, String name, String address, X509Certificate cert) {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = uuid;
        pc.name = name;
        pc.localAddress = new ComputerDetails.AddressTuple(address, 47989);
        pc.serverCert = cert;
        ComputerDatabaseManager db = new ComputerDatabaseManager(RuntimeEnvironment.getApplication());
        try {
            db.updateComputer(pc);
        } finally {
            db.close();
        }
    }

    /** Two PCs may call themselves the same: a shortcut that has only the name must not guess. */
    @Test
    public void aNameTwoPcsShareAsksWhichOneIsMeant() throws Exception {
        String study = "11111111-1111-1111-1111-111111111111", den = "22222222-2222-2222-2222-222222222222";
        saved(study, "Twin", "192.168.1.5", null);
        saved(den, "Twin", "192.168.1.6", null);
        Intent byName = new Intent().putExtra(AppView.NAME_EXTRA, "Twin").putExtra(Game.EXTRA_APP_ID, "42")
                .putExtra(Game.EXTRA_APP_NAME, "Game").addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, byName)
                .create().start().resume();
        Trampoline activity = controller.get();
        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertNull("nothing is connected to yet", activity.connection);
        List<String> rows = new ArrayList<>();
        for (int i = 0; i < dialog.getListView().getCount(); i++) {
            rows.add(String.valueOf(dialog.getListView().getItemAtPosition(i)));
        }
        assertEquals(2, rows.size());
        assertTrue(rows.contains("Twin · 192.168.1.5"));

        int row = rows.indexOf("Twin · 192.168.1.6");
        dialog.getListView().performItemClick(null, row, row);
        ShadowLooper.idleMainLooper();
        Intent again = Shadows.shadowOf(activity).getNextStartedActivity();
        assertEquals(ShortcutTrampoline.class.getName(), again.getComponent().getClassName());
        assertEquals(den, again.getStringExtra(AppView.UUID_EXTRA));
        assertEquals("42", again.getStringExtra(Game.EXTRA_APP_ID));
        assertEquals("its own start, whatever the launcher asked for", 0, again.getFlags());
        assertTrue(activity.isFinishing());
        controller.pause().stop().destroy();
    }

    @Test
    public void theOnePairedPcOfThatNameIsMeant() throws Exception {
        String old = "33333333-3333-3333-3333-333333333333", paired = "44444444-4444-4444-4444-444444444444";
        saved(old, "Reinstalled", "192.168.1.7", null);
        saved(paired, "Reinstalled", "192.168.1.8", NativeApiFixtures.certificate());
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class,
                new Intent().putExtra(AppView.NAME_EXTRA, "Reinstalled")).create();
        Trampoline activity = controller.get();
        assertNotNull(activity.connection);
        assertEquals(paired, activity.getIntent().getStringExtra(AppView.UUID_EXTRA));
        activity.finish();
        controller.destroy();
    }

    private static String message(AlertDialog dialog) {
        return ((TextView) dialog.findViewById(android.R.id.message)).getText().toString();
    }

    @Test
    public void aShortcutToAPcNoLongerSavedSaysSoAndOpensTheListOfPcs() throws Exception {
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, intent())
                .create().start().resume();
        Trampoline activity = controller.get();
        ComputerManagerService service = new ComputerManagerService();
        activity.connection.onServiceConnected(null, service.new ComputerManagerBinder() {
            @Override public boolean waitForReady() { return true; }
            @Override public ComputerDetails getComputer(String uuid) { return null; }
        });
        Thread waiter = ReflectionHelpers.getField(activity, "serviceWaitThread");
        waiter.join(2000);
        ShadowLooper.idleMainLooper();

        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertEquals("it names what is gone, not a connection error", activity.getString(R.string.scut_pc_gone),
                message(dialog));
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(1, activity.launches);
        assertEquals(PcView.class.getName(), activity.started[0].getComponent().getClassName());
        assertTrue("the list of PCs, not Home", activity.started[0].getBooleanExtra(HomeSettings.EXTRA_STAY, false));
        assertTrue(activity.isFinishing());
        controller.pause().stop().destroy();
        assertEquals(1, activity.unbinds);
    }

    @Test
    public void aGameThePcNoLongerListsSaysSoAndOpensThePcsLibrary() throws Exception {
        String host = intent().getStringExtra(AppView.UUID_EXTRA);
        try (OutputStream out = CacheHelper.openCacheFileForOutput(
                RuntimeEnvironment.getApplication().getCacheDir(), "applist", host)) {
            out.write(("<root status_code=\"200\"><App><AppTitle>Another game</AppTitle>" +
                    "<ID>7</ID></App></root>").getBytes(StandardCharsets.UTF_8));
        }
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class,
                intent().putExtra(Game.EXTRA_APP_NAME, "Removed game")).create();
        Trampoline activity = controller.get();
        try {
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(dialog);
            assertEquals(activity.getString(R.string.scut_game_gone), message(dialog));
            assertNull("nothing is connected to", activity.connection);
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            ShadowLooper.idleMainLooper();
            assertEquals(1, activity.launches);
            assertEquals(2, activity.started.length);
            assertEquals(AppView.class.getName(), activity.started[1].getComponent().getClassName());
            assertEquals(host, activity.started[1].getStringExtra(AppView.UUID_EXTRA));
            assertTrue(activity.isFinishing());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void repeatedOnlinePollsDoNotFinishOverQuitConfirmationDialog() throws Exception {
        Intent launch = intent().putExtra(Game.EXTRA_APP_NAME, "New game").putExtra(Game.EXTRA_APP_ID, "9");
        ActivityController<Trampoline> controller = Robolectric.buildActivity(Trampoline.class, launch)
                .create().start().resume();
        Trampoline activity = controller.get();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = intent().getStringExtra(AppView.UUID_EXTRA);
        computer.name = "PC";
        computer.state = ComputerDetails.State.ONLINE;
        computer.pairState = PairingManager.PairState.PAIRED;
        computer.activeAddress = new ComputerDetails.AddressTuple("192.168.1.5", 47989);
        computer.runningGameId = 42;
        ComputerManagerListener[] captured = new ComputerManagerListener[1];
        ComputerManagerService service = new ComputerManagerService();
        activity.connection.onServiceConnected(null, service.new ComputerManagerBinder() {
            @Override public boolean waitForReady() { return true; }
            @Override public ComputerDetails getComputer(String uuid) { return computer; }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public void startPolling(ComputerManagerListener l) { captured[0] = l; }
            @Override public void stopPolling() { }
            @Override public String getUniqueId() { return "unique"; }
        });
        Thread waiter = ReflectionHelpers.getField(activity, "serviceWaitThread");
        waiter.join(2000);
        try {
            // Two back-to-back ONLINE notifications queued before unbind completes.
            captured[0].notifyComputerUpdated(computer);
            captured[0].notifyComputerUpdated(computer);
            ShadowLooper.idleMainLooper();

            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull("quit confirmation dialog stays visible", dialog);
            assertTrue(dialog.isShowing());
            assertFalse("second poll must not finish() over the confirmation dialog", activity.isFinishing());
            assertEquals(1, activity.unbinds);
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
