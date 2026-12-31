package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.TextView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.SimpleProfile;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;

/**
 * Home's set-up card: after the first pairing it says that everything is ready, has nothing to press but its close
 * button, and never returns once closed or once a game ran.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class HomeSetupCardTest {
    @org.junit.Rule public org.junit.rules.TemporaryFolder temporary = new org.junit.rules.TemporaryFolder();

    private Context context;

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        context.getSharedPreferences("home_setup_card", Context.MODE_PRIVATE).edit().clear().commit();
        // The app's first start: it stores its defaults before anybody can change a setting.
        PreferenceConfiguration.readPreferences(context);
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        File directory = new File(context.getFilesDir(), "console-library");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        java.nio.file.Files.write(new File(directory, "tower.json").toPath(),
                "{\"fetched_ms\":1,\"library\":{\"revision\":\"r1\",\"games\":[{\"install_id\":\"i1\",\"app_id\":1,\"title\":\"Portal\"}]}}"
                        .getBytes(java.nio.charset.StandardCharsets.UTF_8));
        ReflectionHelpers.setStaticField(SimpleProfile.class, "cachedCapabilities", null);
        ReflectionHelpers.setStaticField(SimpleProfile.class, "cachedCodecs", null);
        assertTrue(SimpleProfile.applyRecommended(context));
    }

    @After
    public void tearDown() {
        NightjarJni.forceUnavailableForTest(null);
        ReflectionHelpers.setStaticField(SimpleProfile.class, "cachedCapabilities", null);
        ReflectionHelpers.setStaticField(SimpleProfile.class, "cachedCodecs", null);
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        context.getSharedPreferences("home_setup_card", Context.MODE_PRIVATE).edit().clear().commit();
    }

    private ActivityController<HomeShellTest.Home> home() {
        return Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
    }

    /** Home once the feed has reported the paired PC. */
    private static View cardAfter(HomeShellTest.Home home, ComputerDetails... hosts) {
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        for (ComputerDetails host : hosts) feed.update(host);
        home.onHostsChanged();
        return home.findViewById(R.id.home_setup_card);
    }

    private static String text(View card, int id) {
        return ((TextView) card.findViewById(id)).getText().toString();
    }

    @Test
    public void onlyTheFirstPairingOffersTheCard() {
        SetupCard.offer(context, "tower", 0);
        assertEquals("tower", SetupCard.host(context));
        SetupCard.offer(context, "laptop", 0);
        assertEquals("a later pairing does not take the card over", "tower", SetupCard.host(context));
        SetupCard.dismiss(context);
        assertNull(SetupCard.host(context));
        SetupCard.offer(context, "laptop", 0);
        assertNull("closed once, it never returns", SetupCard.host(context));
    }

    @Test
    public void aPairingWithAnotherPcAlreadyPairedIsNotTheFirst() {
        SetupCard.offer(context, "laptop", 1);
        assertNull(SetupCard.host(context));
        SetupCard.offer(context, "tower", 0);
        assertNull("and no later pairing is the first either", SetupCard.host(context));
    }

    /** It listed "1830 × 824, 60 fps, 5 Mbps · SDR · codec chosen when the stream starts" to somebody who had just paired. */
    @Test
    public void itSaysToChooseAGameInWordsAnybodyKnows() {
        SetupCard.Text text = SetupCard.text(context, nativeHost("tower", "Tower", true));
        assertEquals("Everything is ready", text.title);
        assertTrue(text.line, text.line.startsWith("Choose a game") && text.line.contains("Tower"));
        assertFalse(text.line, text.line.matches(".*(\\d|fps|Mbps|SDR|HDR|codec).*"));
    }

    @Test
    public void homeShowsTheCardForThePcOnceItIsAmongTheHostsAndClosingItIsForGood() {
        SetupCard.offer(context, "tower", 0);
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = home.findViewById(R.id.home_setup_card);
            assertEquals("its PC has not been reported yet", View.GONE, card.getVisibility());
            cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals(View.VISIBLE, card.getVisibility());
            assertEquals(context.getString(R.string.home_setup_title), text(card, R.id.home_setup_title));
            String line = text(card, R.id.home_setup_line);
            assertEquals(context.getString(R.string.home_setup_line, "Tower"), line);
            // Nothing to press but the close button: the text is no button, and a screen reader hears it as one stop.
            assertFalse(card.isClickable());
            assertFalse(card.findViewById(R.id.home_setup_text).isClickable());
            assertEquals(text(card, R.id.home_setup_title) + ". " + line,
                    card.findViewById(R.id.home_setup_text).getContentDescription().toString());
            View close = card.findViewById(R.id.home_setup_dismiss);
            assertTrue(close.isFocusable());
            assertEquals(context.getString(R.string.home_setup_dismiss), close.getContentDescription().toString());

            close.performClick();
            assertEquals(View.GONE, card.getVisibility());
            assertNull(SetupCard.host(context));
        } finally {
            controller.pause().stop().destroy();
        }
        ActivityController<HomeShellTest.Home> again = home();
        try {
            assertEquals(View.GONE, cardAfter(again.get(), nativeHost("tower", "Tower", true)).getVisibility());
        } finally {
            again.pause().stop().destroy();
        }
    }

    @Test
    public void theCardSpeaksForAutoOnlyAndComesBackWhenTheSettingsAreAutoAgain() {
        SetupCard.offer(context, "tower", 0);
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString("frame_pacing", "cap-fps").commit();
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals("Custom settings are the player's own: the card would claim them for Auto", View.GONE, card.getVisibility());
            int baseBitrate = PreferenceConfiguration.getDefaultBitrate(
                    PreferenceConfiguration.nativeResolution(context),
                    PreferenceManager.getDefaultSharedPreferences(context).getString("list_fps", "60"));
            PreferenceManager.getDefaultSharedPreferences(context).edit()
                    .putString("frame_pacing", "latency")
                    .putString("simple_picture", "best")
                    .putBoolean("bitrate_user_set", true)
                    .putInt("seekbar_bitrate_kbps", baseBitrate * 1500 / 1000)
                    .commit();
            controller.pause().resume();
            assertEquals("a choice other than Auto is the player's as well", View.GONE, card.getVisibility());
            assertEquals("hidden, not closed", "tower", SetupCard.host(context));
            assertTrue(SimpleProfile.applyRecommended(context));
            controller.pause().resume();
            assertEquals(View.VISIBLE, card.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void noCardWithoutAFirstPairingAndNoneForAPcThatIsNotPaired() {
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            assertEquals(View.GONE, cardAfter(controller.get(), nativeHost("tower", "Tower", true)).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
        SetupCard.offer(context, "gone", 0);
        ActivityController<HomeShellTest.Home> other = home();
        try {
            assertEquals(View.GONE, cardAfter(other.get(), nativeHost("tower", "Tower", true)).getVisibility());
        } finally {
            other.pause().stop().destroy();
        }
    }

    /** The card is part of the page: the first row stands beneath it while it shows, and where it did once it is closed. */
    @Test
    public void theFirstRowMakesRoomForTheCardAndTakesItsPlaceBackWhenItIsClosed() {
        SetupCard.offer(context, "tower", 0);
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View list = home.findViewById(R.id.console_list);
            HomeChrome chrome = ReflectionHelpers.getField(home, "chrome");
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            int top = list.getPaddingTop();
            assertEquals(0, chrome.setupCardRoom());
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertTrue("the card is laid out", card.getHeight() > 0);
            assertTrue("it stands under the page's top row: " + card.getY(),
                    card.getY() >= home.findViewById(R.id.home_top_row).getBottom());
            assertTrue("the first row leaves the card's height and a gap: " + chrome.setupCardRoom(),
                    chrome.setupCardRoom() > card.getHeight());
            assertEquals("the list's own top stays", top, list.getPaddingTop());
            card.findViewById(R.id.home_setup_dismiss).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(0, chrome.setupCardRoom());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** On a TV the card stands under the bar over the art, past the stage's words, and the remote reaches its close button. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvTheCardShowsAndItsCloseButtonTakesFocus() {
        SetupCard.offer(context, "tower", 0);
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals(View.VISIBLE, card.getVisibility());
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            // The words have at most half of the stage.
            int half = home.findViewById(R.id.home_stage).getWidth() / 2;
            assertTrue("the card keeps to the end half: " + card.getLeft() + " of " + half, card.getWidth() > 0 && card.getLeft() >= half);
            View close = card.findViewById(R.id.home_setup_dismiss);
            assertTrue(close.isFocusable());
            close.performClick();
            assertEquals(View.GONE, card.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A device that comes from a version before the card has its PC paired already: pairing it again offers nothing. */
    @Test
    public void aDeviceThatAlreadyHasAPairedPcNeverGetsTheCard() throws Exception {
        ComputerDetails paired = new ComputerDetails();
        paired.uuid = "tower";
        paired.name = "Tower";
        paired.serverCert = com.limelight.nativeapi.NativeApiFixtures.certificate();
        com.limelight.computers.ComputerDatabaseManager database = new com.limelight.computers.ComputerDatabaseManager(context);
        try {
            database.updateComputer(paired);
        } finally {
            database.close();
        }
        try {
            SetupCard.atStart(context);
            SetupCard.offer(context, "tower", 0);
            assertNull("its only PC paired again is no first pairing", SetupCard.host(context));
        } finally {
            context.deleteDatabase("computers4.db");
            for (String name : context.databaseList()) context.deleteDatabase(name);
        }
    }

    /** A fresh install starts with nothing paired: the start marks nothing, and the first pairing offers the card. */
    @Test
    public void aFreshInstallStillGetsTheCardWithItsFirstPairing() {
        SetupCard.atStart(context);
        SetupCard.offer(context, "tower", 0);
        assertEquals("tower", SetupCard.host(context));
    }

    /** The card's PC is unpaired or removed while Home shows: the card goes with it, and is back if the PC is. */
    @Test
    public void theCardGoesWhenItsPcIsNoLongerPaired() {
        SetupCard.offer(context, "tower", 0);
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals(View.VISIBLE, card.getVisibility());
            ComputerDetails unpaired = nativeHost("tower", "Tower", true);
            unpaired.pairState = com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED;
            unpaired.serverCert = null;
            cardAfter(home, unpaired);
            assertEquals("its PC is not paired any more", View.GONE, card.getVisibility());
            assertEquals("hidden, not closed", "tower", SetupCard.host(context));
            cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals(View.VISIBLE, card.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** With Custom settings the card stays away, and a poll does not ask the settings' model again: a resume does. */
    @Test
    public void aPollDoesNotReadTheSettingsAgainWhileTheCardIsHidden() {
        SetupCard.offer(context, "tower", 0);
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString("frame_pacing", "cap-fps").commit();
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            assertEquals(View.GONE, card.getVisibility());
            NightjarJni.forceUnavailableForTest(new AssertionError("poll asked SimpleProfileModel"));
            try {
                for (int i = 0; i < 5; i++) home.onHostsChanged();
            } finally {
                NightjarJni.forceUnavailableForTest(null);
            }
            assertTrue(SimpleProfile.applyRecommended(context));
            controller.pause().resume();
            assertEquals("a resume reads them: they may have changed on other screens", View.VISIBLE, card.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** As the window does it: the page has the key first, and what it leaves goes to the focus search. */
    private static View press(HomeShellTest.Home home, int key) {
        View root = home.getWindow().getDecorView();
        if (!home.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key))) {
            int direction = key == android.view.KeyEvent.KEYCODE_DPAD_UP ? View.FOCUS_UP : View.FOCUS_DOWN;
            View next = root.findFocus().focusSearch(direction);
            if (next != null) next.requestFocus(direction);
        }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(600));
        return root.findFocus();
    }

    /** Where the focus stands, by what is on the page from top to bottom. */
    private static String place(HomeShellTest.Home home, View at) {
        if (inside(home.findViewById(R.id.shell_bar), at)) return at.isSelected() ? "tab" : "another tab";
        if (at.getId() == R.id.home_setup_dismiss || inside(home.findViewById(R.id.stream_tip_card), at)) return "close";
        if (at.getId() == R.id.home_search || at.getId() == R.id.home_pc) return "top row";
        if (inside(home.findViewById(R.id.home_stage), at)) return "stage";
        return inside(home.findViewById(R.id.console_list), at) ? "games" : at.toString();
    }

    /**
     * From the first game up to the top and down again, the keys stop at each part of the page once and in the order they stand in,
     * the card's close button too. Without the card's own rule Up went from Play to the button under it and back, and never to the tabs.
     */
    private void theKeysPassEachPartInItsOrder(String... fromTheTop) throws Exception {
        theKeysPassEachPart(false, fromTheTop);
        theKeysPassEachPart(true, fromTheTop);
    }

    /** {@code tip}: a stream tip stands in the set-up card's place. */
    private void theKeysPassEachPart(boolean tip, String... fromTheTop) throws Exception {
        if (tip) SetupCard.dismiss(context);
        else SetupCard.offer(context, "tower", 0);
        ActivityController<HomeShellTest.Home> controller = home();
        try {
            HomeShellTest.Home home = controller.get();
            View card = cardAfter(home, nativeHost("tower", "Tower", true));
            showGames(home);
            if (tip) {
                assertEquals(View.GONE, card.getVisibility());
                card = home.findViewById(R.id.stream_tip_card);
                com.limelight.tips.TipCardTestSupport.say((com.limelight.tips.TipCard) card, "Tower");
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(600));
            }
            assertEquals(View.VISIBLE, card.getVisibility());
            android.view.ViewGroup list = home.findViewById(R.id.console_list);
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(home);
            View game = firstGame(list);
            if (game == null) {
                // A low window shows the stage and the card alone.
                androidx.recyclerview.widget.RecyclerView rows = (androidx.recyclerview.widget.RecyclerView) list;
                rows.scrollToPosition(rows.getAdapter().getItemCount() - 1);
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(600));
                game = firstGame(list);
            }
            assertTrue("a game to start from, among " + list.getFocusables(View.FOCUS_DOWN), game != null && game.requestFocus());
            java.util.ArrayList<String> up = new java.util.ArrayList<>(), down = new java.util.ArrayList<>();
            up.add("games");
            for (int i = 0; i < 8; i++) {
                String place = place(home, press(home, android.view.KeyEvent.KEYCODE_DPAD_UP));
                if (!place.equals(up.get(up.size() - 1))) up.add(place);
            }
            java.util.Collections.reverse(up);
            assertEquals("on the way up, from the top", java.util.Arrays.asList(fromTheTop), up);
            down.add(place(home, home.getWindow().getDecorView().findFocus()));
            for (int i = 0; i < 8; i++) {
                View at = press(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
                String place = place(home, at);
                if (!place.equals(down.get(down.size() - 1))) down.add(place);
                if (place.equals("close")) {
                    int[] where = onScreen(at);
                    assertTrue("the button is on screen, at " + where[1],
                            where[1] >= 0 && where[1] + at.getHeight() <= home.getWindow().getDecorView().getHeight());
                }
            }
            java.util.ArrayList<String> passed = new java.util.ArrayList<>(java.util.Arrays.asList(fromTheTop));
            // A phone's tabs stand at the foot: after the last game Down reaches the current one.
            if (!fromTheTop[0].equals("tab")) passed.add("tab");
            assertEquals("on the way down", passed, down);

            // Up to the card again, by keys: scrolled away, its buttons take no focus. The game Up left is gone by then, and
            // Down from the last button finds a game or Play all the same.
            String next = place(home, home.getWindow().getDecorView().findFocus());
            for (int i = 0; i < 24 && !next.equals("close"); i++) next = place(home, press(home, android.view.KeyEvent.KEYCODE_DPAD_UP));
            assertEquals("the keys reach the card again", "close", next);
            for (int i = 0; i < 3 && next.equals("close"); i++) {
                ReflectionHelpers.setField(home, "setupCardCameFrom", new java.lang.ref.WeakReference<>(new View(context)));
                next = place(home, press(home, android.view.KeyEvent.KEYCODE_DPAD_DOWN));
            }
            assertTrue(next, next.equals("games") || next.equals("stage"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A game to go on with on the stage and a library under it, as the PC would list them. */
    private void showGames(HomeShellTest.Home home) throws Exception {
        // Without a PC service Home shows its error instead of the games.
        ReflectionHelpers.setField(ReflectionHelpers.getField(home, "feed"), "binder",
                HomeShellCase.binder(new java.util.ArrayList<>(), new java.util.ArrayList<>()));
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1));
        ConsoleRig rig = new ConsoleRig(temporary.newFolder());
        try {
            rig.seedTower();
            rig.recents.add(new com.limelight.nativeapi.RecentsStore.Recent("tower", "Tower", 11, "Portal", 20));
            HomeModel model = rig.towerModel();
            ReflectionHelpers.setField(home, "model", model);
            ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
            shelves.submit(model);
        } finally {
            rig.close();
        }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1));
    }

    /** The first game of the rows. The stage is a row of the list too, and its cover takes the focus: that is not one of them. */
    private static View firstGame(android.view.ViewGroup list) {
        View stage = list.findViewById(R.id.home_stage);
        for (View stop : list.getFocusables(View.FOCUS_DOWN)) {
            if (stop.findViewById(R.id.console_cover_frame) != null && (stage == null || !inside(stage, stop))) return stop;
        }
        return null;
    }

    private static int[] onScreen(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at;
    }

    private static boolean inside(View parent, View child) {
        for (View at = child; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }

    @Test
    public void onAPhoneTheKeysPassPlayThenTheCloseButton() throws Exception {
        theKeysPassEachPartInItsOrder("top row", "stage", "close", "games");
    }

    @Test
    @Config(qualifiers = "w800dp-h400dp-land-xhdpi")
    public void onAHandheldTheKeysPassPlayThenTheCloseButton() throws Exception {
        theKeysPassEachPartInItsOrder("tab", "stage", "close", "games");
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvTheKeysPassTheCloseButtonThenPlay() throws Exception {
        theKeysPassEachPartInItsOrder("tab", "close", "stage", "games");
    }

    /** AAU-29: NightjarApplication startup checks paired PCs asynchronously off the UI thread while offer waits cleanly. */
    @Test
    public void applicationStartupRunsSetupCardCheckOffMainThread() throws Exception {
        ComputerDetails paired = new ComputerDetails();
        paired.uuid = "tower";
        paired.name = "Tower";
        paired.serverCert = com.limelight.nativeapi.NativeApiFixtures.certificate();
        com.limelight.computers.ComputerDatabaseManager database = new com.limelight.computers.ComputerDatabaseManager(context);
        try {
            database.updateComputer(paired);
        } finally {
            database.close();
        }
        try {
            android.os.StrictMode.ThreadPolicy oldPolicy = android.os.StrictMode.getThreadPolicy();
            android.os.StrictMode.setThreadPolicy(new android.os.StrictMode.ThreadPolicy.Builder()
                    .detectDiskReads().detectDiskWrites().penaltyDeath().build());
            try {
                com.limelight.console.SetupCard.atStartAsync(context);
            } finally {
                android.os.StrictMode.setThreadPolicy(oldPolicy);
            }
            SetupCard.awaitStartForTest();
            SetupCard.offer(context, "tower", 0);
            assertNull("already-paired PC never triggers first-pairing card", SetupCard.host(context));
        } finally {
            context.deleteDatabase("computers4.db");
            for (String name : context.databaseList()) context.deleteDatabase(name);
        }
    }
}
