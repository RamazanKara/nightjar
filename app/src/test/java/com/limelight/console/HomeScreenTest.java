package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.preference.PreferenceManager;

import com.limelight.PcView;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;
import java.util.Arrays;
import java.util.Collections;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class HomeScreenTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    /** Puts a library in the app's own cache, as the first refresh of a native host does. */
    private void cacheALibrary() throws Exception {
        ConsoleRig rig = new ConsoleRig(new File(context.getFilesDir(), "console-library"));
        try {
            rig.transport.reply("tower", "library", ok(library("t1", game("t-portal", 11, "Portal", "steam:400", false))));
            rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
            rig.repository.refresh(Collections.singletonList(nativeHost("tower", "Tower", true)));
        } finally {
            rig.close();
        }
    }

    @Test
    public void homeOpensOnlyWhenTheSettingIsOnAndAHostHasShownItsGames() throws Exception {
        assertTrue(HomeSettings.enabled(context));
        assertFalse("classic hosts only: the list of PCs stays the launch screen", HomeSettings.opensOnHome(context));
        cacheALibrary();
        assertTrue(HomeSettings.opensOnHome(context));
        com.limelight.computers.HiddenDevices.set(context, "tower", true);
        assertFalse(HomeSettings.opensOnHome(context));
        com.limelight.computers.HiddenDevices.set(context, "tower", false);
        assertTrue(HomeSettings.opensOnHome(context));
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(HomeSettings.PREF_KEY, false).commit();
        assertFalse(HomeSettings.enabled(context));
        assertFalse(HomeSettings.opensOnHome(context));
    }

    @Test
    public void theWayBackToTheListOfPcsStaysOnTheList() {
        Intent intent = HomeSettings.pcList(context);
        assertEquals(PcView.class.getName(), intent.getComponent().getClassName());
        assertTrue(intent.getBooleanExtra(HomeSettings.EXTRA_STAY, false));
    }

    @Test
    public void headingsLinesAndTheStageTakeTheRowAndACoverOneColumn() {
        for (int columns : new int[]{2, 3, 4, 5, 6, 8}) {
            for (int whole : new int[]{ConsoleHomeListAdapter.HEADER, ConsoleHomeListAdapter.STAGE, ConsoleHomeListAdapter.LIST_GAME}) {
                assertEquals(columns, HomeFocusManager.spanOf(whole, columns));
            }
            assertEquals(1, HomeFocusManager.spanOf(ConsoleHomeListAdapter.COVER_GAME, columns));
            int pc = HomeFocusManager.spanOf(ConsoleHomeListAdapter.HOST, columns);
            assertTrue("a PC fits the row", pc <= columns);
            assertTrue("at most two PCs across", columns / pc <= 2);
        }
    }

    @Test
    public void anEmptyHomeHasNoSectionToShow() {
        ConsoleHomeListAdapter adapter = new ConsoleHomeListAdapter(context, null, uuid -> null, null);
        assertEquals(-1, adapter.firstCard());
        assertEquals(-1, adapter.sectionStart(-1));
        ConsoleHomeListAdapter.Reveal reveal = adapter.reveal(-1, 0, 60, 60, 1000, true);
        assertEquals(-1, reveal.position);
        assertEquals(0, reveal.offset);
    }

    @Test
    public void theGridHasTheColumnsThatComeClosestToAShelfsCovers() {
        assertEquals("never fewer than two", 2, HomeFocusManager.columnsFor(150, 144));
        assertEquals("a phone has three", 3, HomeFocusManager.columnsFor(377, 144));
        assertEquals("six fit a TV", 6, HomeFocusManager.columnsFor(864, 144));
        assertEquals("not measured yet", 2, HomeFocusManager.columnsFor(0, 144));
        for (int width = 300; width < 1800; width += 7) {
            int columns = HomeFocusManager.columnsFor(width, 144);
            assertTrue(width + " px", Math.abs(width - columns * 144) <= 72);
        }
    }

    @Test
    public void theHostSignatureChangesWithWhatHomeShows() {
        ComputerDetails host = nativeHost("tower", "Tower", true);
        String online = LibraryActivity.signature(Collections.singletonList(host));
        assertEquals(online, LibraryActivity.signature(Collections.singletonList(new ComputerDetails(host))));
        assertNotEquals(online, LibraryActivity.signature(Collections.singletonList(nativeHost("tower", "Tower", false))));
        ComputerDetails playing = new ComputerDetails(host);
        playing.runningGameId = 7;
        assertNotEquals(online, LibraryActivity.signature(Collections.singletonList(playing)));
        assertNotEquals(online, LibraryActivity.signature(Arrays.asList(host, nativeHost("laptop", "Laptop", true))));
        ComputerDetails renamed = new ComputerDetails(host);
        renamed.alias = "Living room";
        assertNotEquals(online, LibraryActivity.signature(Collections.singletonList(renamed)));
    }
}
