/** Verifies Android launcher eligibility and the game identity sent to the launcher. */
package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.content.IntentSender;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.widget.ListView;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.outside.GamesOutside;
import com.limelight.utils.ShortcutHelper;

import java.util.Collections;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowShortcutManager;
import org.robolectric.shadows.ShadowToast;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, shadows = GameShortcutTest.Launcher.class)
public class GameShortcutTest {
    @Implements(ShortcutManager.class)
    public static class Launcher extends ShadowShortcutManager {
        static boolean takes, refuses;
        static ShortcutInfo asked;
        /** How often a launcher was asked, for the tests that count it. */
        static int requests;

        @Implementation
        protected boolean isRequestPinShortcutSupported() {
            return takes;
        }

        @Implementation
        protected boolean requestPinShortcut(ShortcutInfo shortcut, IntentSender result) {
            if (refuses) throw new IllegalStateException("not in front");
            asked = shortcut;
            requests++;
            return true;
        }
    }

    private Activity activity;
    private final ComputerDetails pc = new ComputerDetails();

    /** Both card menus can stay open while a poll replaces the PC. */
    static void checkOpenMenu(Activity screen, HostFeed feed, ComputerDetails pc, Runnable open,
                              String title, int appId) {
        Launcher.takes = true;
        Launcher.refuses = false;
        Launcher.asked = null;
        Runnable click = shortcutAction(screen, open);
        assertNotNull(click);
        ComputerDetails denied = new ComputerDetails(pc);
        denied.permission = ComputerDetails.PERMISSION_VIEW;
        feed.update(denied);
        click.run();
        assertNull(Launcher.asked);
        assertEquals(screen.getString(R.string.unable_to_pin_shortcut), ShadowToast.getTextOfLatestToast());

        // A failed poll can replace the denied PC with either a retry or the saved offline copy.
        ComputerDetails retry = new ComputerDetails(pc);
        retry.permission = -1;
        ComputerDetails saved = new ComputerDetails(retry);
        saved.state = ComputerDetails.State.OFFLINE;
        saved.pairState = null;
        try {
            for (ComputerDetails cached : new ComputerDetails[] {retry, saved}) {
                feed.update(pc);
                click = shortcutAction(screen, open);
                assertNotNull(click);
                GamesOutside.hostAnswered(denied);
                feed.update(denied);
                feed.update(cached);
                assertNotNull(feed.host(pc.uuid));
                click.run();
                assertNull(Launcher.asked);
                assertNull("Reopening the menu should hide Create shortcut", shortcutAction(screen, open));
                // The next genuine legacy reply lifts the denial.
                GamesOutside.hostAnswered(pc);
            }
        } finally {
            GamesOutside.forgetHost(pc.uuid);
        }

        feed.update(pc);
        click = shortcutAction(screen, open);
        assertNotNull(click);
        ComputerDetails offline = new ComputerDetails(pc);
        offline.state = ComputerDetails.State.OFFLINE;
        offline.permission = -1;
        offline.name = "Renamed";
        feed.update(offline);
        click.run();
        assertNotNull(Launcher.asked);
        Intent launch = Launcher.asked.getIntent();
        assertEquals("Renamed", launch.getStringExtra(AppView.NAME_EXTRA));
        assertEquals(pc.uuid, launch.getStringExtra(AppView.UUID_EXTRA));
        assertEquals(title, Launcher.asked.getShortLabel().toString());
        assertEquals(Integer.toString(appId), launch.getStringExtra(Game.EXTRA_APP_ID));
    }

    private static Runnable shortcutAction(Activity screen, Runnable open) {
        open.run();
        ListView items = ((androidx.appcompat.app.AlertDialog) ShadowDialog.getLatestDialog()).getListView();
        for (int i = 0; i < items.getCount(); i++) {
            if (screen.getString(R.string.applist_menu_scut).equals(items.getItemAtPosition(i).toString())) {
                int row = i;
                return () -> assertTrue(items.performItemClick(null, row, row));
            }
        }
        ShadowDialog.getLatestDialog().dismiss();
        return null;
    }

    @Before
    public void open() {
        activity = Robolectric.buildActivity(Activity.class).setup().get();
        Launcher.takes = true;
        Launcher.refuses = false;
        Launcher.asked = null;
        pc.uuid = "5ede0e16-0000-4000-8000-000000000001";
        pc.name = "Desk";
        pc.state = ComputerDetails.State.OFFLINE;
        pc.rawAppList = "<root status_code=\"200\"><App><AppTitle>Palworld</AppTitle><ID>42</ID><UUID>"
                + game().getAppUuid() + "</UUID></App></root>";
    }

    private static NvApp game() {
        NvApp app = new NvApp("Palworld", 42, false);
        app.setAppUuid("7b1c0e16-0000-4000-8000-000000000002");
        return app;
    }

    @Test
    public void theLauncherGetsTheGameUnderItsNameAndStartsIt() {
        assertTrue(GameShortcut.offered(activity, pc, game(), null));
        GameShortcut.create(activity, pc, new NvApp("Palworld", 42, false), null);
        assertNotNull(Launcher.asked);
        assertEquals("Palworld", String.valueOf(Launcher.asked.getShortLabel()));
        Intent intent = Launcher.asked.getIntent();
        assertEquals(ShortcutTrampoline.class.getName(), intent.getComponent().getClassName());
        assertEquals(pc.uuid, intent.getStringExtra(AppView.UUID_EXTRA));
        // By the lasting id, so that a renumbered list still finds the game.
        assertEquals("7b1c0e16-0000-4000-8000-000000000002", intent.getStringExtra(Game.EXTRA_APP_UUID));
        assertEquals("42", intent.getStringExtra(Game.EXTRA_APP_ID));
    }

    @Test
    public void classicGridChecksPermissionAgainWhenPinning() {
        ShortcutHelper helper = new ShortcutHelper(activity);
        assertTrue(helper.canPinGame(pc));
        pc.permission = ComputerDetails.PERMISSION_LIST | ComputerDetails.PERMISSION_VIEW;
        assertFalse(helper.canPinGame(pc));
        assertFalse(helper.createPinnedGameShortcut(pc, game(), null));
        pc.permission = -1;
        pc.pairState = PairingManager.PairState.NOT_PAIRED;
        assertFalse(helper.canPinGame(pc));
        assertFalse(helper.createPinnedGameShortcut(pc, game(), null));
        assertNull(Launcher.asked);
    }

    @Test
    public void cachedGamesAndClassicPinsRespectTheLastAnswerForTheirOwnPc() {
        ShortcutHelper helper = new ShortcutHelper(activity);
        ComputerDetails live = new ComputerDetails(pc);
        live.state = ComputerDetails.State.ONLINE;
        live.pairState = PairingManager.PairState.PAIRED;
        live.permission = ComputerDetails.PERMISSION_VIEW;
        ComputerDetails other = new ComputerDetails(pc);
        other.uuid = "other";
        pc.permission = ComputerDetails.PERMISSION_LAUNCH;
        assertTrue(GameShortcut.offered(activity, pc, game(), null));
        assertTrue(helper.canPinGame(pc));
        try {
            GamesOutside.hostAnswered(live);
            assertRejected(game());
            assertFalse(helper.canPinGame(pc));
            assertFalse(helper.createPinnedGameShortcut(pc, game(), null));
            assertNull(Launcher.asked);
            assertTrue(GameShortcut.offered(activity, other, game(), null));
            assertTrue(helper.canPinGame(other));

            live.permission = -1;
            GamesOutside.hostAnswered(live);
            assertTrue(GameShortcut.offered(activity, pc, game(), null));
            assertTrue(helper.createPinnedGameShortcut(pc, game(), null));
            assertEquals(pc.uuid, Launcher.asked.getIntent().getStringExtra(AppView.UUID_EXTRA));
        } finally {
            GamesOutside.forgetHost(pc.uuid);
        }
    }

    @Test
    public void staleOrDeniedTargetsAreRejectedAgainAtPinTime() {
        NvApp recent = new NvApp("Palworld", 42, false);
        assertTrue(GameShortcut.offered(activity, pc, recent, null));
        pc.permission = ComputerDetails.PERMISSION_VIEW;
        assertRejected(recent);
        pc.permission = -1;
        pc.pairState = PairingManager.PairState.NOT_PAIRED;
        assertRejected(recent);
        pc.pairState = PairingManager.PairState.PAIRED;
        pc.rawAppList = pc.rawAppList.replace("Palworld", "Other").replace(game().getAppUuid(), "other-id");
        assertRejected(recent);
        assertRejected(game());
        pc.rawAppList = null;
        assertRejected(recent);
    }

    private void assertRejected(NvApp app) {
        assertFalse(GameShortcut.offered(activity, pc, app, null));
        GameShortcut.create(activity, pc, app, null);
        assertNull(Launcher.asked);
    }

    @Test
    public void aLauncherCannotPinAGameThatTheHostCannotStart() {
        for (String field : new String[] {"added", "installed_raw", "launchable"}) {
            String json = "{\"titles\":[{\"copies\":[{\"host_uid\":\"" + pc.uuid
                    + "\",\"app_id\":42,\"" + field + "\":false}]}]}";
            ConsoleSnapshot snapshot = ConsoleSnapshot.fromRustJson(json, Collections.singletonList(pc),
                    Collections.emptyMap());
            assertFalse(field, GameShortcut.offered(activity, pc, game(), snapshot.titles.get(0).sources.get(0)));
        }
    }

    @Test
    public void aLauncherWithoutShortcutsIsNotAskedAndARefusalIsTold() {
        assertFalse(GameShortcut.offered(activity, pc, new NvApp("Missing", 0, false), null));
        Launcher.refuses = true;
        GameShortcut.create(activity, pc, game(), null);
        assertEquals(activity.getString(R.string.unable_to_pin_shortcut), ShadowToast.getTextOfLatestToast());
        Launcher.takes = false;
        assertFalse(GameShortcut.offered(activity, pc, game(), null));
        assertFalse(GameShortcut.offered(activity, null, game(), null));
    }
}
