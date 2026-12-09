package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import com.limelight.PcView;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.HomeSettings;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.StreamSettings;
import com.limelight.ui.ShellBar.Destination;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.io.File;
import java.util.ArrayList;
import java.util.List;

/** Home, PCs and Settings: the bar, which one is current, and where each destination and Back lead. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ShellNavigationTest {
    private Context context;

    @Before
    public void setUp() {
        NightjarActivity.clearTriggerLatchForTest();
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        context.getSharedPreferences("FirstRun", 0).edit().putBoolean("pairing_guide_shown", true).commit();
    }

    /** What a host's refresh leaves behind once it has shown its games. */
    private void cacheALibrary() throws Exception {
        File directory = new File(context.getFilesDir(), "console-library");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        java.nio.file.Files.write(new File(directory, "tower.json").toPath(),
                "{\"fetched_ms\":1,\"library\":{\"revision\":\"r1\",\"games\":[{\"install_id\":\"i1\",\"app_id\":1,\"title\":\"Portal\"}]}}"
                        .getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    /** What the app list poller leaves behind for a paired PC, with the capabilities it last reported. */
    private void cacheAnAppList(String uuid, com.limelight.nvstream.http.HostCapabilities caps) throws Exception {
        com.limelight.computers.HostCapabilityCache.save(context, uuid, caps);
        File directory = new File(context.getCacheDir(), "applist");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        java.nio.file.Files.write(new File(directory, uuid).toPath(),
                "<root status_code=\"200\"><App><AppTitle>Steam</AppTitle><ID>1</ID></App></root>".getBytes());
    }

    private void turnHomeOff() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(HomeSettings.PREF_KEY, false).commit();
    }

    private ActivityController<PcViewLifecycleTest.Library> pcs() {
        // Not the launcher intent, so a start with a library stays on this screen instead of forwarding to Home.
        return Robolectric.buildActivity(PcViewLifecycleTest.Library.class, HomeSettings.pcList(context)).setup().visible();
    }

    private ActivityController<StreamSettings> settingsFromTheBar() {
        return Robolectric.buildActivity(StreamSettings.class, ShellBar.intentFor(context, Destination.SETTINGS))
                .setup().visible();
    }

    private static List<Integer> visibleButtons(Context screen, ViewGroup bar) {
        List<Integer> ids = new ArrayList<>();
        LinearLayout items = bar.findViewById(R.id.shell_bar_items);
        for (int i = 0; i < items.getChildCount(); i++) {
            if (items.getChildAt(i).getVisibility() == View.VISIBLE) ids.add(items.getChildAt(i).getId());
        }
        return ids;
    }

    private static List<Integer> selectedButtons(ViewGroup bar) {
        List<Integer> ids = new ArrayList<>();
        LinearLayout items = bar.findViewById(R.id.shell_bar_items);
        for (int i = 0; i < items.getChildCount(); i++) {
            if (items.getChildAt(i).isSelected()) ids.add(items.getChildAt(i).getId());
        }
        return ids;
    }

    private static Intent nextStarted(android.app.Activity activity) {
        return shadowOf(activity).getNextStartedActivity();
    }

    private static void assertRootFlags(Intent intent) {
        assertEquals(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP,
                intent.getFlags() & (Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
    }

    @Test
    public void theRootIsHomeOnlyWhenTheAppOpensOnIt() throws Exception {
        assertEquals("no library yet", Destination.PCS, ShellBar.root(context));
        assertFalse(ShellBar.homeAvailable(context));
        cacheALibrary();
        assertEquals(Destination.HOME, ShellBar.root(context));
        assertTrue(ShellBar.homeAvailable(context));
        turnHomeOff();
        assertEquals("the setting turns Home off as the launch screen", Destination.PCS, ShellBar.root(context));
        assertTrue("but its games are still one tap away", ShellBar.homeAvailable(context));
    }

    @Test
    public void aPairedPcWithoutTheNativeApiShowsHomeOnceItsAppListIsSavedButKeepsThePcsRoot() throws Exception {
        assertFalse("no PC, no app list", ShellBar.homeAvailable(context));
        cacheAnAppList("vibepollo", com.limelight.nvstream.http.TestHosts.fixture("vibepollo-serverinfo.xml"));
        assertTrue(ShellBar.homeAvailable(context));
        assertEquals("the app still opens on the list of PCs", Destination.PCS, ShellBar.root(context));
        assertEquals(Destination.HOME, ShellBar.next(Destination.PCS, false, ShellBar.homeAvailable(context)));
    }

    @Test
    public void aNativeApiPcStillNeedsItsLibraryForHome() throws Exception {
        com.limelight.nvstream.http.HostCapabilities rubylight = com.limelight.nvstream.http.TestHosts.fixture("rubylight-native-serverinfo.xml");
        assertTrue(rubylight.has(com.limelight.nvstream.http.HostCapabilities.Feature.NATIVE_API));
        cacheAnAppList("tower", rubylight);
        assertFalse("its classic list does not count", ShellBar.homeAvailable(context));
        cacheALibrary();
        assertTrue(ShellBar.homeAvailable(context));
    }

    @Test
    public void anEmptyAppListFileDoesNotShowHome() throws Exception {
        File directory = new File(context.getCacheDir(), "applist");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        assertTrue(new File(directory, "vibepollo").createNewFile());
        assertFalse(ShellBar.homeAvailable(context));
    }

    @Test
    public void thePcsScreenShowsHomeForAPcWithoutTheNativeApi() throws Exception {
        cacheAnAppList("vibepollo", com.limelight.nvstream.http.TestHosts.fixture("vibepollo-serverinfo.xml"));
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            ViewGroup bar = controller.get().findViewById(R.id.shell_bar);
            assertEquals(java.util.Arrays.asList(R.id.shell_home, R.id.shell_pcs, R.id.shell_settings),
                    visibleButtons(controller.get(), bar));
            assertEquals(java.util.Collections.singletonList(R.id.shell_pcs), selectedButtons(bar));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void thePcsScreenListsThePcsDestinationAsCurrentAndHidesHomeWithoutALibrary() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            ViewGroup bar = controller.get().findViewById(R.id.shell_bar);
            assertNotNull(bar);
            assertEquals(java.util.Arrays.asList(R.id.shell_pcs, R.id.shell_settings), visibleButtons(controller.get(), bar));
            assertEquals(java.util.Collections.singletonList(R.id.shell_pcs), selectedButtons(bar));
            assertEquals("the selected tab names the page, no heading over it", View.GONE,
                    controller.get().findViewById(R.id.home_toolbar).getVisibility());
            assertEquals("a screen reader still hears the page's name", controller.get().getString(R.string.library_computers),
                    controller.get().getTitle().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void theBarOrdersHomeThenPcsThenSettingsOnceThereIsALibrary() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            ViewGroup bar = controller.get().findViewById(R.id.shell_bar);
            assertEquals(java.util.Arrays.asList(R.id.shell_home, R.id.shell_pcs, R.id.shell_settings),
                    visibleButtons(controller.get(), bar));
            assertEquals(controller.get().getString(R.string.console_title),
                    ((android.widget.TextView) bar.findViewById(R.id.shell_home)).getText().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void homeAppearsWhenALibraryArrivesWhileTheScreenIsAway() throws Exception {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            View home = controller.get().findViewById(R.id.shell_home);
            assertEquals(View.GONE, home.getVisibility());
            controller.pause();
            cacheALibrary();
            controller.resume();
            assertEquals(View.VISIBLE, home.getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void thePcsRootKeepsItselfUnderSettingsAndSettingsGoesBackToIt() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.findViewById(R.id.shell_settings).performClick();
            Intent settings = nextStarted(screen);
            assertEquals(StreamSettings.class.getName(), settings.getComponent().getClassName());
            assertNull("no extras opens the root", settings.getStringExtra(StreamSettings.EXTRA_SECTION));
            assertFalse("the root stays under what it opens", screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aScreenThatIsNotTheRootMakesWayForItsSibling() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.findViewById(R.id.shell_settings).performClick();
            assertEquals(StreamSettings.class.getName(), nextStarted(screen).getComponent().getClassName());
            assertTrue("PCs is not the root now, so Settings replaces it", screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void homeIsBroughtBackInsteadOfStacked() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.findViewById(R.id.shell_home).performClick();
            Intent home = nextStarted(screen);
            assertEquals(ConsoleHomeActivity.class.getName(), home.getComponent().getClassName());
            assertRootFlags(home);
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void pcsIsTheRootWhenHomeIsOffAndSettingsAndHomeStackOnIt() throws Exception {
        cacheALibrary();
        turnHomeOff();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.findViewById(R.id.shell_home).performClick();
            Intent home = nextStarted(screen);
            assertEquals(ConsoleHomeActivity.class.getName(), home.getComponent().getClassName());
            assertEquals("Home is not the root, so it does not clear the task", 0,
                    home.getFlags() & Intent.FLAG_ACTIVITY_CLEAR_TOP);
            assertFalse(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void backFromPcsGoesToHomeWhenHomeIsTheRoot() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.getOnBackPressedDispatcher().onBackPressed();
            Intent home = nextStarted(screen);
            assertEquals(ConsoleHomeActivity.class.getName(), home.getComponent().getClassName());
            assertRootFlags(home);
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void backOnTheRootLeavesWithoutStartingAnything() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.getOnBackPressedDispatcher().onBackPressed();
            assertNull(nextStarted(screen));
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void settingsShowsTheBarOnTheListOnlyAndBackLeavesToThePcsRoot() {
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            View bar = screen.findViewById(R.id.shell_bar);
            assertEquals(View.VISIBLE, bar.getVisibility());
            assertEquals(java.util.Collections.singletonList(R.id.shell_settings), selectedButtons((ViewGroup) bar));

            org.robolectric.util.ReflectionHelpers.callInstanceMethod(screen, "showSection",
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(String.class, "audio"));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertEquals("a section keeps the tabs, under its chips", View.VISIBLE, bar.getVisibility());
            screen.onBackPressed();
            assertNull("Back in a section returns to the list", nextStarted(screen));
            assertFalse(screen.isFinishing());
            assertEquals(View.VISIBLE, bar.getVisibility());

            screen.onBackPressed();
            Intent root = nextStarted(screen);
            assertEquals(PcView.class.getName(), root.getComponent().getClassName());
            assertRootFlags(root);
            assertTrue(root.getBooleanExtra(HomeSettings.EXTRA_STAY, false));
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void backFromSettingsGoesToHomeWhenHomeIsTheRoot() throws Exception {
        cacheALibrary();
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            controller.get().onBackPressed();
            Intent root = nextStarted(controller.get());
            assertEquals(ConsoleHomeActivity.class.getName(), root.getComponent().getClassName());
            assertRootFlags(root);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void settingsOffersPcsAndHomeFromItsBar() throws Exception {
        cacheALibrary();
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            screen.findViewById(R.id.shell_pcs).performClick();
            Intent pcs = nextStarted(screen);
            assertEquals(PcView.class.getName(), pcs.getComponent().getClassName());
            assertTrue("it must not forward back to Home", pcs.getBooleanExtra(HomeSettings.EXTRA_STAY, false));
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static void assertOverscan(Context context, ViewGroup column, int horizontalDp, int verticalDp) {
        float density = context.getResources().getDisplayMetrics().density;
        assertEquals(horizontalDp * density, context.getResources().getDimension(R.dimen.shell_overscan_horizontal), 0.5f);
        assertEquals(verticalDp * density, context.getResources().getDimension(R.dimen.shell_overscan_vertical), 0.5f);
        assertEquals(Math.round(horizontalDp * density), column.getPaddingLeft());
        assertEquals(Math.round(horizontalDp * density), column.getPaddingRight());
        assertEquals(Math.round(verticalDp * density), column.getPaddingTop());
        assertEquals(Math.round(verticalDp * density), column.getPaddingBottom());
    }

    @Test
    public void shellScreensAddNoOverscanMarginOffTelevision() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            assertOverscan(context, (ViewGroup) controller.get().findViewById(R.id.home_toolbar).getParent(), 0, 0);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    // The TV canvas: a bare television qualifier is a 320x470 dp screen, which ViewportScaler draws at half size.
    @Config(qualifiers = "w960dp-h540dp-land-television")
    public void shellScreensKeepOverscanMarginsOnTelevision() {
        ActivityController<PcViewLifecycleTest.Library> pcs = pcs();
        ActivityController<StreamSettings> settings = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        try {
            assertOverscan(context, (ViewGroup) pcs.get().findViewById(R.id.home_toolbar).getParent(), 48, 27);
            // Settings' panes are compact on a TV; its glass chrome keeps the app's size and the same overscan.
            assertOverscan(context, settings.get().findViewById(R.id.settings_chrome), 48, 27);
        } finally {
            pcs.pause().stop().destroy();
            settings.pause().stop().destroy();
        }
    }

    @Test
    public void settingsOpenedFromTheBarCarriesTheMarkerAndOthersDoNot() {
        assertTrue(ShellBar.intentFor(context, Destination.SETTINGS).getBooleanExtra(ShellBar.EXTRA_FROM_SHELL, false));
        assertFalse(ShellBar.intentFor(context, Destination.PCS).hasExtra(ShellBar.EXTRA_FROM_SHELL));
        assertFalse(ShellBar.intentFor(context, Destination.HOME).hasExtra(ShellBar.EXTRA_FROM_SHELL));
    }

    @Test
    public void ctrlCommaOpensSettingsWithoutTheMarkerAndBackJustFinishesIt() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> from = pcs();
        try {
            // PCs is not the root here (Home is), so a shell Back would replace it; Back must only close Settings.
            assertTrue(UiNavigation.handleKey(from.get(), new android.view.KeyEvent(0, 0, android.view.KeyEvent.ACTION_UP,
                    android.view.KeyEvent.KEYCODE_COMMA, 0, android.view.KeyEvent.META_CTRL_ON)));
            Intent open = nextStarted(from.get());
            assertEquals(StreamSettings.class.getName(), open.getComponent().getClassName());
            assertFalse(open.getBooleanExtra(ShellBar.EXTRA_FROM_SHELL, false));

            ActivityController<StreamSettings> settings = Robolectric.buildActivity(StreamSettings.class, open).setup().visible();
            try {
                settings.get().onBackPressed();
                assertNull("no screen is started; the one underneath is shown again", nextStarted(settings.get()));
                assertTrue(settings.get().isFinishing());
            } finally {
                settings.pause().stop().destroy();
            }
        } finally {
            from.pause().stop().destroy();
        }
    }

    @Test
    public void homeJoinsTheBarAndBecomesTheRootWhenTheFirstLibraryIsSeeded() throws Exception {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            View home = screen.findViewById(R.id.shell_home);
            assertEquals(View.GONE, home.getVisibility());
            assertEquals(Destination.PCS, ShellBar.root(context));

            cacheALibrary();
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(screen, "onLibrarySeeded");
            assertEquals("Home shows without waiting for a resume", View.VISIBLE, home.getVisibility());
            assertEquals(Destination.HOME, ShellBar.root(context));

            screen.getOnBackPressedDispatcher().onBackPressed();
            Intent root = nextStarted(screen);
            assertEquals("Back now goes to Home", ConsoleHomeActivity.class.getName(), root.getComponent().getClassName());
            assertRootFlags(root);
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void theBackCallbackIsEnabledAgainAfterHandingTheRootPressToTheActivity() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            screen.getOnBackPressedDispatcher().onBackPressed();
            assertTrue(screen.isFinishing());
            assertTrue("the shell takes Back over again for the next press",
                    screen.getOnBackPressedDispatcher().hasEnabledCallbacks());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void settingsRestartsTheTaskOnANewRootWhenItChangedWhileInSettings() throws Exception {
        for (boolean fromBar : new boolean[] {true, false}) {
            File library = new File(context.getFilesDir(), "console-library");
            if (library.exists()) new File(library, "tower.json").delete();
            Intent intent = fromBar ? ShellBar.intentFor(context, Destination.SETTINGS) : new Intent(context, StreamSettings.class);
            ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
            try {
                assertEquals(Destination.PCS, ShellBar.root(context));
                cacheALibrary();
                assertEquals(Destination.HOME, ShellBar.root(context));
                controller.get().onBackPressed();
                Intent root = nextStarted(controller.get());
                assertEquals(ConsoleHomeActivity.class.getName(), root.getComponent().getClassName());
                assertEquals(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK,
                        root.getFlags() & (Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK));
                assertTrue(controller.get().isFinishing());
            } finally {
                controller.pause().stop().destroy();
            }
        }
    }

    @Test
    public void upFromTheSettingsListLeavesTheSearchLinkOnlyWhileSearchIsShown() {
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            android.widget.ListView list = screen.findViewById(android.R.id.list);
            assertNotNull(list);
            assertEquals("hidden search is not a focus target", View.NO_ID, list.getNextFocusUpId());
            screen.openSearch();
            assertEquals(R.id.settings_search, list.getNextFocusUpId());
            screen.onBackPressed();
            assertEquals(View.GONE, screen.findViewById(R.id.settings_search).getVisibility());
            assertEquals(View.NO_ID, list.getNextFocusUpId());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void dpadCenterOnTheHelpRowOfTheAppSectionOpensHelp() {
        Intent intent = new Intent(context, StreamSettings.class).putExtra(StreamSettings.EXTRA_SECTION, "app");
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            StreamSettings screen = controller.get();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            android.widget.ListView list = screen.findViewById(android.R.id.list);
            int help = -1;
            for (int i = 0; i < list.getAdapter().getCount(); i++) {
                Object item = list.getAdapter().getItem(i);
                if (item instanceof android.preference.Preference && "help".equals(((android.preference.Preference) item).getKey())) help = i;
            }
            assertTrue("the App section lists Help", help >= 0);
            list.requestFocus();
            list.setSelection(help);
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertTrue(list.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_DPAD_CENTER)));
            assertTrue(list.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_DPAD_CENTER)));
            assertEquals(com.limelight.HelpTopicsActivity.class.getName(), nextStarted(screen).getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "television")
    public void theFirstPcTakesFocusFromTheShellBarOnTelevision() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            android.widget.GridView grid = screen.findViewById(R.id.fragmentView);
            assertNotNull(grid);
            // The empty state held focus; whatever took it over, the shell bar must not keep it.
            screen.findViewById(R.id.shell_settings).requestFocus();
            assertTrue(screen.findViewById(R.id.shell_settings).hasFocus());

            com.limelight.nvstream.http.ComputerDetails computer = new com.limelight.nvstream.http.ComputerDetails();
            computer.uuid = "host-uuid";
            computer.name = "PC";
            computer.state = com.limelight.nvstream.http.ComputerDetails.State.ONLINE;
            computer.pairState = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
            computer.activeAddress = new com.limelight.nvstream.http.ComputerDetails.AddressTuple("127.0.0.1", 47989);
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(screen, "updateComputer",
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(com.limelight.nvstream.http.ComputerDetails.class, computer));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertTrue("the list has focus, not the shell bar", grid.hasFocus());
            assertFalse(screen.findViewById(R.id.shell_settings).hasFocus());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Calls PcView's "pairing succeeded" hook the way HostActions does after a PIN was accepted. */
    private static void paired(PcView screen, com.limelight.nvstream.http.ComputerDetails computer) {
        com.limelight.computers.HostActions actions = org.robolectric.util.ReflectionHelpers.callInstanceMethod(screen, "hostActions");
        com.limelight.computers.HostActions.Callbacks callbacks = org.robolectric.util.ReflectionHelpers.getField(actions, "callbacks");
        callbacks.onPaired(computer);
    }

    @Test
    public void aNewlyPairedNativeHostLandsOnHome() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            paired(screen, com.limelight.nativeapi.NativeApiFixtures.nativeHost("fresh", "Fresh", true));
            Intent home = nextStarted(screen);
            assertEquals(ConsoleHomeActivity.class.getName(), home.getComponent().getClassName());
            assertNull("not the classic game list", nextStarted(screen));
            assertFalse("PCs is the first screen until Home has a library, so Back returns to it", screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aNewlyPairedNativeHostBringsBackHomeWhenItIsTheFirstScreen() throws Exception {
        cacheALibrary();
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            paired(screen, com.limelight.nativeapi.NativeApiFixtures.nativeHost("fresh", "Fresh", true));
            Intent home = nextStarted(screen);
            assertEquals(ConsoleHomeActivity.class.getName(), home.getComponent().getClassName());
            assertRootFlags(home);
            assertTrue(screen.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aNewlyPairedClassicHostOrAnyHostWithHomeOffOpensItsGameList() {
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            org.robolectric.util.ReflectionHelpers.setField(screen, "managerBinder",
                    new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder());
            paired(screen, com.limelight.nativeapi.NativeApiFixtures.classicHost("old", "Old"));
            assertEquals(com.limelight.AppView.class.getName(), nextStarted(screen).getComponent().getClassName());
            turnHomeOff();
            paired(screen, com.limelight.nativeapi.NativeApiFixtures.nativeHost("fresh", "Fresh", true));
            assertEquals(com.limelight.AppView.class.getName(), nextStarted(screen).getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void settingsFromTheBarIsATopLevelPageWithoutABackArrowUntilSearchOpens() {
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            com.google.android.material.appbar.MaterialToolbar toolbar = screen.findViewById(R.id.settings_toolbar);
            assertNull("PCs and Home have no back arrow; Settings from the bar is their sibling", toolbar.getNavigationIcon());
            screen.openSearch();
            assertNotNull("the open search field closes with the arrow", toolbar.getNavigationIcon());
        } finally {
            controller.pause().stop().destroy();
        }
        ActivityController<StreamSettings> elsewhere = Robolectric.buildActivity(StreamSettings.class,
                new Intent(context, StreamSettings.class)).setup().visible();
        try {
            com.google.android.material.appbar.MaterialToolbar toolbar = elsewhere.get().findViewById(R.id.settings_toolbar);
            assertNotNull("opened from a menu or a shortcut, Settings returns where it came from", toolbar.getNavigationIcon());
        } finally {
            elsewhere.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television")
    public void televisionSettingsFromTheBarHasNoBackArrowEitherWithItsSearchRowAndOpenSection() {
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            com.google.android.material.appbar.MaterialToolbar toolbar = screen.findViewById(R.id.settings_toolbar);
            assertNotNull("the TV shows the sections beside the open section", screen.findViewById(R.id.settings_sections));
            assertNull("PCs and Home have no back arrow on a TV either", toolbar.getNavigationIcon());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Where a view's content starts, in {@code root}'s coordinates. */
    private static int contentLeft(ViewGroup root, View view) {
        android.graphics.Rect rect = new android.graphics.Rect(0, 0, view.getWidth(), view.getHeight());
        root.offsetDescendantRectToMyCoords(view, rect);
        return rect.left + view.getPaddingStart();
    }

    /** The left edge of the innermost shape of the rail's focus drawable, as laid out in its current bounds. */
    private static int ringLeft(android.graphics.drawable.Drawable drawable) {
        android.graphics.drawable.Drawable inner = drawable;
        while (true) {
            if (inner instanceof android.graphics.drawable.InsetDrawable) {
                inner = ((android.graphics.drawable.InsetDrawable) inner).getDrawable();
            } else if (inner instanceof android.graphics.drawable.LayerDrawable) {
                inner = ((android.graphics.drawable.LayerDrawable) inner).getDrawable(0);
            } else {
                return inner.getBounds().left;
            }
        }
    }

    private static void layOut(View root) {
        android.util.DisplayMetrics metrics = root.getResources().getDisplayMetrics();
        root.measure(View.MeasureSpec.makeMeasureSpec(metrics.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(metrics.heightPixels, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, metrics.widthPixels, metrics.heightPixels);
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATelevisionTheBarThePageAndTheRailShareOneEdge() {
        ActivityController<StreamSettings> controller = settingsFromTheBar();
        try {
            StreamSettings screen = controller.get();
            ViewGroup root = screen.findViewById(android.R.id.content);
            layOut(root);
            com.google.android.material.appbar.MaterialToolbar toolbar = screen.findViewById(R.id.settings_toolbar);
            assertNull("the selected tab names the page, no heading over it", toolbar.getTitle());
            assertEquals(screen.getString(R.string.settings), screen.getTitle().toString());
            int tab = contentLeft(root, screen.findViewById(R.id.shell_bar));
            // The rail's focus ring is drawn on the row's pill, which starts on the tabs' edge.
            android.widget.ListView rail = screen.getFragmentManager().findFragmentById(R.id.settings_sections).getView()
                    .findViewById(android.R.id.list);
            android.graphics.Rect padding = new android.graphics.Rect();
            rail.getSelector().getPadding(padding);
            View row = rail.getChildAt(0);
            android.graphics.Rect ring = new android.graphics.Rect(0, 0, row.getWidth(), row.getHeight());
            root.offsetDescendantRectToMyCoords(row, ring);
            // AbsListView widens the selector by its padding around the row; the drawable insets the shape back.
            android.graphics.drawable.Drawable selector = rail.getSelector().getCurrent();
            selector.setBounds(ring.left - padding.left, ring.top - padding.top, ring.right + padding.right,
                    ring.bottom + padding.bottom);
            // At the compact density each inset truncates on its own: up to 2px off, not 4dp.
            assertEquals("the ring sits on the tabs' edge", tab, ringLeft(selector), 2);
            // Search sits at the end of the tab row, and Right from the last tab reaches it.
            View search = screen.findViewById(R.id.settings_search_button);
            assertNotNull(search);
            assertEquals(R.id.settings_search_button, screen.findViewById(R.id.shell_settings).getNextFocusRightId());
            android.graphics.Rect tabs = new android.graphics.Rect(0, 0, 1, screen.findViewById(R.id.shell_settings).getHeight());
            root.offsetDescendantRectToMyCoords(screen.findViewById(R.id.shell_settings), tabs);
            android.graphics.Rect action = new android.graphics.Rect(0, 0, search.getWidth(), search.getHeight());
            root.offsetDescendantRectToMyCoords(search, action);
            assertEquals("the action centres on the tabs", tabs.centerY(), action.centerY(), 1);
            assertTrue("at the end of the row", action.left > tabs.right);
        } finally {
            controller.pause().stop().destroy();
        }
        // All games and the TV game page start their headings and covers on the same keyline edge.
        try (var other = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            android.app.Activity activity = other.get();
            android.widget.FrameLayout allHost = new android.widget.FrameLayout(activity);
            ViewGroup allGames = (ViewGroup) android.view.LayoutInflater.from(activity).inflate(R.layout.activity_all_games, allHost, false);
            allHost.addView(allGames);
            layOut(allHost);
            int keyline = contentLeft(allHost, allGames.findViewById(R.id.shell_bar));
            assertEquals("activity_all_games", keyline, contentLeft(allHost, allGames.findViewById(R.id.all_games_title)));

            android.widget.FrameLayout detailHost = new android.widget.FrameLayout(activity);
            ViewGroup detailTv = (ViewGroup) android.view.LayoutInflater.from(activity).inflate(R.layout.activity_game_detail_tv, detailHost, false);
            detailHost.addView(detailTv);
            layOut(detailHost);
            assertNull("TV game detail is a full page with no nav bar", detailTv.findViewById(R.id.shell_bar));
            View poster = detailTv.findViewById(R.id.detail_poster);
            assertEquals("activity_game_detail_tv", keyline, contentLeft(detailHost, poster) - poster.getPaddingStart());
        }
    }

    private static android.view.MotionEvent triggerMotion(int axis, float value) {
        android.view.MotionEvent.PointerProperties props = new android.view.MotionEvent.PointerProperties();
        props.id = 0;
        android.view.MotionEvent.PointerCoords coords = new android.view.MotionEvent.PointerCoords();
        coords.setAxisValue(axis, value);
        return android.view.MotionEvent.obtain(0L, 0L, android.view.MotionEvent.ACTION_MOVE, 1,
                new android.view.MotionEvent.PointerProperties[] {props},
                new android.view.MotionEvent.PointerCoords[] {coords},
                0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_JOYSTICK, 0);
    }

    /** Nightjar #330: digital LT/RT and analog triggers switch main menu tabs while LB/RB still work identically. */
    @Test
    public void triggersAndBumpersBothSwitchMainMenuTabs() throws Exception {
        cacheALibrary();
        // Digital R2 steps forward (PCs -> Settings).
        ActivityController<PcViewLifecycleTest.Library> controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            assertTrue(screen.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_BUTTON_R2)));
            Intent opened = nextStarted(screen);
            assertNotNull("R2 opens Settings from PCs", opened);
            assertEquals(StreamSettings.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }

        // Digital L2 steps backward (PCs -> Home).
        controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            assertTrue(screen.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_BUTTON_L2)));
            Intent opened = nextStarted(screen);
            assertNotNull("L2 opens Home from PCs", opened);
            assertEquals(com.limelight.console.ConsoleHomeActivity.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }

        // Analog AXIS_RTRIGGER: first pull on a fresh screen steps immediately (Bug #4), while holding across a tab
        // transition latches so the next activity does not double-step until released (<= 0.25f) and pulled again.
        NightjarActivity.clearTriggerLatchForTest();
        controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            android.view.MotionEvent firstPull = triggerMotion(android.view.MotionEvent.AXIS_RTRIGGER, 0.8f);
            screen.dispatchGenericMotionEvent(firstPull);
            firstPull.recycle();
            Intent opened = nextStarted(screen);
            assertNotNull("first analog RT pull immediately opens Settings without prior zero sample", opened);
            assertEquals(StreamSettings.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }

        // Next screen opened while RT is still held: continued 0.9f does not double-step until released and re-pulled.
        controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            android.view.MotionEvent stillHeld = triggerMotion(android.view.MotionEvent.AXIS_RTRIGGER, 0.9f);
            screen.dispatchGenericMotionEvent(stillHeld);
            stillHeld.recycle();
            assertNull("trigger held across tab transition must not double-step", nextStarted(screen));

            android.view.MotionEvent release = triggerMotion(android.view.MotionEvent.AXIS_RTRIGGER, 0.1f);
            screen.dispatchGenericMotionEvent(release);
            release.recycle();
            assertNull("releasing does not step", nextStarted(screen));

            android.view.MotionEvent pullAgain = triggerMotion(android.view.MotionEvent.AXIS_RTRIGGER, 0.8f);
            screen.dispatchGenericMotionEvent(pullAgain);
            pullAgain.recycle();
            Intent opened = nextStarted(screen);
            assertNotNull("re-pulling after release opens Settings", opened);
            assertEquals(StreamSettings.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }

        // Analog AXIS_LTRIGGER / AXIS_BRAKE steps backward immediately on first pull without needing a prior rest sample.
        NightjarActivity.clearTriggerLatchForTest();
        controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            android.view.MotionEvent pull = triggerMotion(android.view.MotionEvent.AXIS_BRAKE, 0.7f);
            screen.dispatchGenericMotionEvent(pull);
            pull.recycle();
            Intent opened = nextStarted(screen);
            assertNotNull("first analog LT/BRAKE pull opens Home immediately", opened);
            assertEquals(com.limelight.console.ConsoleHomeActivity.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }

        // LB/RB still work identically.
        NightjarActivity.clearTriggerLatchForTest();
        controller = pcs();
        try {
            PcViewLifecycleTest.Library screen = controller.get();
            assertTrue(screen.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_BUTTON_R1)));
            Intent opened = nextStarted(screen);
            assertNotNull("R1 still opens Settings from PCs", opened);
            assertEquals(StreamSettings.class.getName(), opened.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
