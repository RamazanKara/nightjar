package com.limelight;

import static com.limelight.PcViewTestSupport.pc;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.net.NetworkCapabilities;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.AbsListView;
import android.widget.TextView;

import androidx.test.platform.app.InstrumentationRegistry;

import com.limelight.PcViewLifecycleTest.Library;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.ui.AppTheme;
import com.limelight.ui.FocusRingReach;
import com.limelight.ui.GlassButton;
import com.limelight.ui.Motion;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ScanPulseView;
import com.limelight.ui.ScreenShots;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.time.Duration;
import java.util.concurrent.CountDownLatch;

/**
 * First run on the PCs page: the scan's bird stands over the words while PCs are looked for and rests the moment discovery stops
 * or a PC is found; the words are the three steps to a first PC, or why this device cannot find one, with the button for it. The
 * first PCs stand under the words until one is paired. The first action is ruby until a PC is found: then the action of each PC
 * that is up is.
 * With NIGHTJAR_PREVIEW_OUTPUT set, the pictures of both states go to {@code first-run/}.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PcViewFirstRunTest {
    private static final String PHONE = "w412dp-h915dp-port";
    private static final String HANDHELD = "w960dp-h540dp-land";
    private static final String TV = "w960dp-h540dp-land-television";

    private final PcViewTestSupport support = new PcViewTestSupport();

    @org.junit.Before
    public void defaultToOrdinaryBuildForLayoutTests() {
        // Existing phone/handheld/TV first-run geometry tests assert ordinary Nightjar layout;
        // headsetAlphaFirstRunCardShowsOnlyInHeadsetAlphaBuild() exercises both tracks explicitly.
        com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(Boolean.FALSE);
    }

    @org.junit.After
    public void clearHeadsetAlphaOverride() {
        com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(null);
    }

    private static void set(String key, Object value) {
        var edit = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit();
        if (value instanceof Boolean) edit.putBoolean(key, (Boolean) value);
        else edit.putString(key, (String) value);
        edit.commit();
    }

    private static void settle() {
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
    }

    private static ComputerDetails unpaired(String uuid, String name) {
        return pc(uuid, name, ComputerDetails.State.ONLINE, PairingManager.PairState.NOT_PAIRED);
    }

    private static ComputerDetails ready(String uuid, String name) {
        return pc(uuid, name, ComputerDetails.State.ONLINE, PairingManager.PairState.PAIRED);
    }

    private static ComputerDetails away(String uuid, String name) {
        return pc(uuid, name, ComputerDetails.State.OFFLINE, PairingManager.PairState.PAIRED);
    }

    private static View card(Library screen, int position) {
        AbsListView list = screen.findViewById(R.id.fragmentView);
        assertNotNull(list);
        return list.getChildAt(position);
    }

    private static int top(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at[1];
    }

    private static int left(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at[0];
    }

    private static String name(View card) {
        return ((TextView) card.findViewById(R.id.grid_text)).getText().toString();
    }

    private static GlassButton amber(View card) {
        return card.findViewById(R.id.grid_resume);
    }

    private static GlassButton quiet(View card) {
        return card.findViewById(R.id.grid_action);
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void thePulseStandsOverTheWordWhilePcsAreLookedForAndRestsOnceOneIsFound() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 824, 1830);
            ScanPulseView pulse = screen.findViewById(R.id.first_run_pulse);
            assertEquals(View.VISIBLE, pulse.getVisibility());
            assertTrue("PCs are looked for", pulse.isPulsing());
            assertEquals("behind the whole page", 824, pulse.getWidth());
            View word = screen.findViewById(R.id.discovery_message);
            assertTrue("the bird stands over the words", top(word) > pulse.birdFoot());
            assertEquals("in the middle", 412, pulse.birdMiddle(), 1);
            GlassButton add = screen.findViewById(R.id.discovery_add);
            assertTrue("the actions are on the first screen", top(add) + add.getHeight() < 1830);

            support.report(unpaired("a", "Alpha"));
            ScreenShots.fit(screen, 824, 1830);
            assertFalse("a PC was found", pulse.isPulsing());
            assertTrue("it stands under the words, which stay", word.isShown());
            View card = card(screen, 0);
            assertTrue(top(card) >= top(add) + add.getHeight());
            assertTrue("whole on the first screen", top(card) + card.getHeight() < 1830);

            // Once a PC is paired it is the user's list, with no lesson over it.
            support.report(ready("a", "Alpha"));
            ScreenShots.fit(screen, 824, 1830);
            assertEquals(View.GONE, screen.findViewById(R.id.no_pc_found_layout).getVisibility());
            assertEquals(View.GONE, pulse.getVisibility());
            assertTrue(screen.findViewById(R.id.manuallyAddPc).isShown());
            assertTrue(top(card(screen, 0)) < 1830 / 3);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void delayedDiscoveryOffersHelpAndRestartsWithoutStaleInstructions() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            TextView title = screen.findViewById(R.id.discovery_message);
            TextView hint = screen.findViewById(R.id.discovery_hint);
            View steps = screen.findViewById(R.id.first_run_steps);
            assertEquals(screen.getString(R.string.searching_pc), title.getText().toString());
            assertTrue("whoever has nothing on the PC yet does not wait for the search", steps.isShown());
            assertFalse(hint.isShown());
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            assertEquals(screen.getString(R.string.first_run_none), title.getText().toString());
            assertTrue(steps.isShown());
            assertTrue(screen.findViewById(R.id.discovery_help).performClick());
            settle();
            android.app.Dialog guide = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(guide.isShowing());
            TextView directions = guide.findViewById(android.R.id.message);
            for (int part : new int[] {R.string.first_run_step_app, R.string.guide_pair, R.string.guide_missing_text}) {
                assertTrue(directions.getText().toString().contains(screen.getString(part)));
            }
            guide.dismiss();
            controller.pause().resume();
            assertEquals(screen.getString(R.string.searching_pc), title.getText().toString());
            support.report(unpaired("p", "Laptop"));
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            assertEquals(screen.getString(R.string.first_run_choose), title.getText().toString());
            assertTrue("with a PC to pair with, the words say how", hint.isShown());
            assertFalse("and the steps to one are done", steps.isShown());
            screen.dropRemovedComputers();
            assertTrue(steps.isShown());
            assertFalse(hint.isShown());
            assertEquals(screen.getString(R.string.searching_pc), title.getText().toString());
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            assertEquals(screen.getString(R.string.first_run_none), title.getText().toString());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    private static boolean ruby(View button) {
        return org.robolectric.util.ReflectionHelpers.<Boolean>getField(button, "moon");
    }

    /** What this device knows itself needs no search: it says so at once, with the button for it, and takes both back once it is mended. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void aDeviceOnNoNetworkSaysSoAndOpensItsWifiSettings() {
        TestNetwork.only();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            TextView title = screen.findViewById(R.id.discovery_message), router = screen.findViewById(R.id.first_run_router);
            TextView settings = screen.findViewById(R.id.discovery_settings);
            assertEquals(screen.getString(R.string.first_run_none), title.getText().toString());
            assertEquals(screen.getString(R.string.first_run_offline), router.getText().toString());
            TestNetwork.only(NetworkCapabilities.TRANSPORT_VPN, NetworkCapabilities.TRANSPORT_BLUETOOTH);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            assertEquals("neither leads to the PC", screen.getString(R.string.first_run_offline), router.getText().toString());
            assertEquals(screen.getString(R.string.first_run_wifi_settings), settings.getText().toString());
            assertTrue(settings.isShown() && ruby(settings));
            assertFalse("one ruby action", ruby(screen.findViewById(R.id.discovery_add)));
            settings.performClick();
            assertEquals(android.provider.Settings.ACTION_WIFI_SETTINGS, Shadows.shadowOf(screen).getNextStartedActivity().getAction());

            TestNetwork.only(NetworkCapabilities.TRANSPORT_WIFI);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(screen.getString(R.string.first_run_step_router), router.getText().toString());
            assertFalse(settings.isShown());
            assertTrue(ruby(screen.findViewById(R.id.discovery_add)));
        } finally {
            controller.pause().stop().destroy();
            TestNetwork.reset();
        }
    }

    /** A VPN lets most devices see their own network, and many have one on to reach their PC: it takes no button's place. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void aVpnIsNamedOnceTheSearchFoundNothing() {
        TestNetwork.only(NetworkCapabilities.TRANSPORT_WIFI, NetworkCapabilities.TRANSPORT_VPN);
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            TextView router = screen.findViewById(R.id.first_run_router);
            View vpn = screen.findViewById(R.id.discovery_vpn), add = screen.findViewById(R.id.discovery_add);
            int ink = router.getCurrentTextColor();
            assertEquals(screen.getString(R.string.first_run_step_router), router.getText().toString());
            assertFalse(vpn.isShown());
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            assertEquals(screen.getString(R.string.first_run_vpn), router.getText().toString());
            assertEquals("a hint, no fault", ink, router.getCurrentTextColor());
            assertFalse(screen.findViewById(R.id.discovery_settings).isShown());
            assertTrue(ruby(add));
            ScreenShots.fit(screen, 824, 1830);
            assertTrue("last", vpn.isShown() && top(vpn) > top(add));
            vpn.performClick();
            assertEquals(android.provider.Settings.ACTION_VPN_SETTINGS, Shadows.shadowOf(screen).getNextStartedActivity().getAction());
        } finally {
            controller.pause().stop().destroy();
            TestNetwork.reset();
        }
    }

    @Test
    public void onlyWhatKeepsEveryPcAwayIsNamed() {
        assertEquals("mobile data beside a hotspot or Wi-Fi", R.string.first_run_step_router, FirstRunWords.step(true, true, false, true));
        assertEquals(R.string.first_run_mobile_data, FirstRunWords.step(false, true, false, false));
        assertEquals("a VPN over mobile data", R.string.first_run_mobile_data, FirstRunWords.step(false, true, true, true));
        assertEquals(R.string.first_run_offline, FirstRunWords.step(false, false, false, false));
        assertEquals("only the VPN is left", R.string.first_run_offline, FirstRunWords.step(false, false, true, true));
        assertEquals(R.string.first_run_step_router, FirstRunWords.step(true, false, true, false));
        assertEquals(R.string.first_run_vpn, FirstRunWords.step(true, false, true, true));
    }

    /** The PC shows a code that adds and pairs it at once: with a camera that is the shortest way, and Add PC stays beside it. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void withACameraTheCodeOnThePcComesFirst() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            View scan = screen.findViewById(R.id.discovery_scan), add = screen.findViewById(R.id.discovery_add);
            ScreenShots.fit(screen, 824, 1830);
            assertTrue(scan.isShown() && ruby(scan));
            assertTrue(add.isShown());
            assertFalse(ruby(add));
            assertEquals("in one row", top(scan), top(add));
            assertEquals(screen.getString(R.string.first_run_step_scan), ((TextView) screen.findViewById(R.id.first_run_appears)).getText().toString());
            scan.performClick();
            assertTrue(Shadows.shadowOf(screen).getNextStartedActivity()
                    .getBooleanExtra(com.limelight.preferences.AddComputerManually.EXTRA_SCAN, false));
            support.report(unpaired("a", "Alpha"));
            assertFalse("the PC that was found is one press away", scan.isShown());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A TV's webcam is not held up to the PC's screen: the code stays a choice of Add PC there. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void aTvWithAWebcamStartsOnAddPc() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 1920, 1080);
            assertFalse(screen.findViewById(R.id.discovery_scan).isShown());
            assertTrue(ruby(screen.findViewById(R.id.discovery_add)));
            assertEquals(screen.getString(R.string.first_run_step_appears), ((TextView) screen.findViewById(R.id.first_run_appears)).getText().toString());
            screen.findViewById(R.id.discovery_add).performClick();
            assertFalse("no choice before the address", Shadows.shadowOf(screen).getNextStartedActivity()
                    .getBooleanExtra(com.limelight.preferences.AddComputerManually.EXTRA_SCAN, false));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The remote starts on what helps, and reaches the rest from there. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void aTvOnNoNetworkStartsOnItsSettings() {
        TestNetwork.only();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            ScreenShots.fit(screen, 1920, 1080);
            View settings = screen.findViewById(R.id.discovery_settings), add = screen.findViewById(R.id.discovery_add);
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_UP);
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue("Down from the tabs", settings.isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_RIGHT);
            assertTrue(add.isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_LEFT);
            assertTrue(settings.isFocused());
            TestNetwork.only(NetworkCapabilities.TRANSPORT_ETHERNET);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue("the button left with its reason, not the focus", add.isFocused());
        } finally {
            controller.pause().stop().destroy();
            TestNetwork.reset();
        }
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void thePulseRestsWhileDiscoveryIsStopped() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            ScanPulseView pulse = controller.get().findViewById(R.id.first_run_pulse);
            ScreenShots.fit(controller.get(), 824, 1830);
            assertTrue(pulse.isPulsing());
            controller.pause();
            assertFalse("the page left the foreground and stopped looking", pulse.isPulsing());
            controller.resume();
            assertTrue(pulse.isPulsing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void withReducedMotionThePulseStandsStill() {
        set(Motion.REDUCE_MOTION, Motion.REDUCE);
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            ScreenShots.fit(controller.get(), 824, 1830);
            ScanPulseView pulse = controller.get().findViewById(R.id.first_run_pulse);
            assertTrue("the still rings are shown", pulse.isShown() && pulse.birdFoot() > 0);
            assertFalse(pulse.isPulsing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The bird gives way to larger words: their actions are on the screen without a scroll. */
    @Test
    @Config(qualifiers = "w393dp-h851dp-port-night-xhdpi")
    public void theLargestTextKeepsItsActionsInView() {
        RuntimeEnvironment.setFontScale(2f);
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 786, 1702);
            ScreenShots.fit(screen, 786, 1702);
            View window = screen.findViewById(R.id.no_pc_found_layout), scan = screen.findViewById(R.id.discovery_scan);
            assertTrue(scan.isShown());
            assertTrue(top(scan) + scan.getHeight() + " in " + (top(window) + window.getHeight()),
                    top(scan) + scan.getHeight() <= top(window) + window.getHeight());
        } finally {
            controller.pause().stop().destroy();
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    /** How to connect, on a TV: a remote reads all of it without scrolling, no last word alone in its row, in the longest languages too. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void theGuideFitsATv() {
        for (String language : new String[] {"en", "de", "fr", "ru"}) {
            RuntimeEnvironment.setQualifiers("+" + language);
            ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
            try {
                controller.get().findViewById(R.id.discovery_help).performClick();
                settle();
                android.app.Dialog guide = org.robolectric.shadows.ShadowDialog.getLatestDialog();
                View decor = guide.getWindow().getDecorView();
                decor.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.AT_MOST),
                        View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.AT_MOST));
                decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
                TextView words = guide.findViewById(android.R.id.message);
                assertFalse(language + " scrolls", ((View) words.getParent().getParent()).canScrollVertically(1));
                for (int row = 1; row < words.getLineCount(); row++) {
                    int start = words.getLayout().getLineStart(row);
                    String text = words.getText().subSequence(start, words.getLayout().getLineEnd(row)).toString().trim();
                    boolean goesOn = words.getText().charAt(start - 1) != '\n';
                    assertTrue(language + ": \"" + text + "\" stands alone", !goesOn || text.contains(" "));
                }
                guide.dismiss();
            } finally {
                controller.pause().stop().destroy();
            }
        }
    }

    /** A phone held sideways has little height: the words and their actions fit it, beside the bird. */
    @Test
    @Config(qualifiers = "w640dp-h360dp-land-night-xhdpi")
    public void aShortWindowKeepsItsActionsInView() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 1280, 720);
            View column = screen.findViewById(R.id.first_run);
            View window = screen.findViewById(R.id.no_pc_found_layout);
            assertTrue("nothing to scroll for", column.getHeight() <= window.getHeight());
            assertTrue(screen.findViewById(R.id.discovery_scan).isShown());
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(9));
            ScreenShots.fit(screen, 1280, 720);
            ScreenShots.fit(screen, 1280, 720);
            assertTrue("nor once no PC was found", column.getHeight() <= window.getHeight());
            View words = screen.findViewById(R.id.first_run_words);
            assertTrue("the words leave the bird its side", words.getRight() < ((ScanPulseView) screen.findViewById(R.id.first_run_pulse)).birdMiddle());
            // No room for a card under the words: the first PC gets the page.
            support.report(unpaired("a", "Alpha"));
            ScreenShots.fit(screen, 1280, 720);
            assertEquals(View.GONE, window.getVisibility());
            assertTrue(card(screen, 0).isShown());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The list has the whole page and the words lie over it: they leave with its rows, and what misses a button reaches a card. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void theWordsScrollAwayWithTheFirstPcs() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            for (String name : new String[] {"Alpha", "Beta", "Gamma"}) support.report(unpaired(name, name));
            ScreenShots.fit(screen, 824, 1830);
            AbsListView list = screen.findViewById(R.id.fragmentView);
            View words = screen.findViewById(R.id.first_run);
            assertEquals(0f, words.getTranslationY(), 0f);
            int before = top(card(screen, 0)) - top(words);
            list.scrollListBy(120);
            assertEquals(-120f, words.getTranslationY(), 0f);
            assertEquals("they move as one", before, top(card(screen, 0)) - top(words));
            assertEquals(-120f, screen.findViewById(R.id.first_run_pulse).getTranslationY(), 0f);
            // A fourth makes it a list.
            support.report(unpaired("Delta", "Delta"));
            assertEquals(View.GONE, screen.findViewById(R.id.no_pc_found_layout).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void hidingAndRevealingKeepsPhoneDiscovery() {
        checkDiscoveryVisibility(824, 1830, false);
    }

    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void hidingAndRevealingKeepsTvDiscovery() {
        checkDiscoveryVisibility(1920, 1080, true);
    }

    private void checkDiscoveryVisibility(int width, int height, boolean tv) {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            if (tv) com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            for (String name : new String[] {"Alpha", "Beta", "Gamma"}) support.report(unpaired(name, name));
            ScreenShots.fit(screen, width, height);
            AbsListView list = screen.findViewById(R.id.fragmentView);
            TextView reveal = screen.findViewById(R.id.discovery_reveal);
            assertTrue(screen.findViewById(R.id.first_run_found).isShown());
            assertFalse(reveal.isShown());
            screen.setDeviceHidden(screen.findComputer("Gamma"), true);
            for (int expected : new int[] {2, 3}) {
                ScreenShots.fit(screen, width, height);
                assertTrue(screen.findViewById(R.id.discovery_message).isShown());
                assertTrue(screen.findViewById(R.id.first_run_pulse).isShown());
                assertTrue(reveal.isShown());
                assertEquals(expected, list.getCount());
                assertEquals(screen.getString(expected == 3 ? R.string.show_fewer_devices : R.string.show_hidden_devices, 1),
                        reveal.getText().toString());
                reveal.performClick();
            }
            screen.setDeviceHidden(screen.findComputer("Alpha"), true);
            screen.setDeviceHidden(screen.findComputer("Beta"), true);
            ScreenShots.fit(screen, width, height);
            assertEquals(0, list.getCount());
            assertTrue(reveal.isShown());
            assertFalse(((ScanPulseView) screen.findViewById(R.id.first_run_pulse)).isPulsing());
            if (tv) {
                assertTrue(reveal.isFocused());
                com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_CENTER);
                Shadows.shadowOf(Looper.getMainLooper()).idle();
            } else {
                reveal.performClick();
            }
            assertEquals(3, list.getCount());
            for (String name : new String[] {"Alpha", "Beta", "Gamma"}) screen.setDeviceHidden(screen.findComputer(name), false);
            assertFalse(reveal.isShown());
            assertTrue(screen.findViewById(R.id.discovery_message).isShown());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Down from the words goes through the transfer button to the first PC and Up goes back to Add PC. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void theDpadGoesFromTheWordsToTheFirstPcAndBack() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            support.report(unpaired("a", "Alpha"));
            ScreenShots.fit(screen, 1920, 1080);
            AbsListView list = screen.findViewById(R.id.fragmentView);
            View add = screen.findViewById(R.id.discovery_add);
            View transfer = screen.findViewById(R.id.first_run_transfer_action);
            assertTrue("the first PC took the focus from Add PC", list.hasFocus());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_UP);
            assertTrue("transfer button is reachable by remote", transfer.isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_UP);
            assertTrue(add.isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(transfer.isFocused());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(list.hasFocus());
            assertEquals(0, list.getSelectedItemPosition());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** New device transfer card: opens BackupSyncActivity, keeps Scan QR code primary, reachable by remote, gone once paired. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void firstRunTransferOpensBackupAndDisappearsOncePaired() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 824, 1830);
            View card = screen.findViewById(R.id.first_run_transfer);
            TextView title = screen.findViewById(R.id.first_run_transfer_title);
            GlassButton action = screen.findViewById(R.id.first_run_transfer_action);
            View scan = screen.findViewById(R.id.discovery_scan);
            View words = screen.findViewById(R.id.first_run_words);
            assertTrue(card.isShown());
            assertEquals(screen.getString(R.string.first_run_transfer_title), title.getText().toString());
            assertEquals(screen.getString(R.string.first_run_transfer_action), action.getText().toString());
            assertTrue("Scan QR code stays the ruby main button", ruby(scan));
            assertFalse("Transfer button stays secondary", ruby(action));
            assertEquals("card edges line up with words", left(words), left(card));
            assertEquals("card width matches words", words.getWidth(), card.getWidth());
            assertEquals("button left edge aligns with heading", left(title), left(action));
            org.junit.Assert.assertNotEquals("button fill must stand out from card surface",
                    com.google.android.material.color.MaterialColors.getColor(card, R.attr.glassGroupFill, 0),
                    com.google.android.material.color.MaterialColors.getColor(action, R.attr.glassControlFill, 0));
            View window = screen.findViewById(R.id.no_pc_found_layout);
            assertTrue("transfer card fits completely above bottom bar without scrolling",
                    top(card) + card.getHeight() <= window.getHeight());
            assertTrue("action fits inside screen", top(action) + action.getHeight() <= 1830);

            action.performClick();
            android.content.Intent launched = Shadows.shadowOf(screen).getNextStartedActivity();
            assertNotNull(launched);
            assertEquals(com.limelight.backup.BackupSyncActivity.class.getName(),
                    launched.getComponent().getClassName());

            // Still shown while only an unpaired PC is found, then disappears once a PC is paired.
            support.report(unpaired("a", "Alpha"));
            ScreenShots.fit(screen, 824, 1830);
            assertTrue(card.isShown());

            support.report(ready("a", "Alpha"));
            ScreenShots.fit(screen, 824, 1830);
            assertEquals(View.GONE, screen.findViewById(R.id.no_pc_found_layout).getVisibility());
            assertFalse(card.isShown());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** On TV with 0 PCs, the remote reaches the transfer button and opens BackupSyncActivity. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void firstRunTransferIsReachableByTvRemoteAndFits() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(screen);
            ScreenShots.fit(screen, 1920, 1080);
            View card = screen.findViewById(R.id.first_run_transfer);
            View title = screen.findViewById(R.id.first_run_transfer_title);
            View action = screen.findViewById(R.id.first_run_transfer_action);
            View add = screen.findViewById(R.id.discovery_add);
            View words = screen.findViewById(R.id.first_run_words);
            assertTrue(card.isShown());
            assertEquals(left(words), left(card));
            assertEquals("TV button left edge aligns with heading", left(title), left(action));
            assertTrue("transfer card stays on screen on TV", top(card) + card.getHeight() <= 1080);
            assertTrue(add.requestFocus());
            com.limelight.ui.TvScreensPreviewTest.key(screen, android.view.KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue("DPAD_DOWN from Add PC lands on transfer action", action.isFocused());
            action.performClick();
            android.content.Intent launched = Shadows.shadowOf(screen).getNextStartedActivity();
            assertNotNull(launched);
            assertEquals(com.limelight.backup.BackupSyncActivity.class.getName(),
                    launched.getComponent().getClassName());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Opened foldable keeps transfer card aligned and unclipped. */
    @Test
    @Config(qualifiers = "w673dp-h841dp-port-night-xhdpi")
    public void firstRunTransferLinesUpOnOpenedFoldable() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 1346, 1682);
            View card = screen.findViewById(R.id.first_run_transfer);
            View title = screen.findViewById(R.id.first_run_transfer_title);
            View words = screen.findViewById(R.id.first_run_words);
            View action = screen.findViewById(R.id.first_run_transfer_action);
            assertTrue(card.isShown());
            assertEquals(left(words), left(card));
            assertEquals(words.getWidth(), card.getWidth());
            assertEquals("Foldable button left edge aligns with heading", left(title), left(action));
            assertTrue(left(card) + card.getWidth() <= 1346);
            assertTrue(top(action) + action.getHeight() <= 1682);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** Landscape tablet keeps transfer card and quiet grey button aligned with heading and unclipped. */
    @Test
    @Config(qualifiers = "w1280dp-h800dp-land-night-xhdpi")
    public void firstRunTransferLinesUpOnTablet() {
        TestCamera.plugIn();
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 2560, 1600);
            View card = screen.findViewById(R.id.first_run_transfer);
            View title = screen.findViewById(R.id.first_run_transfer_title);
            View words = screen.findViewById(R.id.first_run_words);
            View action = screen.findViewById(R.id.first_run_transfer_action);
            assertTrue(card.isShown());
            assertEquals(left(words), left(card));
            assertEquals(words.getWidth(), card.getWidth());
            assertEquals("Tablet button left edge aligns with heading", left(title), left(action));
            assertTrue(left(card) + card.getWidth() <= 2560);
            assertTrue(top(action) + action.getHeight() <= 1600);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void everyPcThatIsUpHasTheRubyActionAndAnAwayOneNever() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            support.report(unpaired("p", "Laptop"));
            ScreenShots.fit(screen, 824, 1830);
            View only = card(screen, 0);
            assertEquals(View.VISIBLE, amber(only).getVisibility());
            assertEquals(screen.getString(R.string.pcview_menu_pair_pc), amber(only).getText().toString());
            assertNull("the play mark is Resume's", amber(only).getIcon());
            assertEquals(View.GONE, quiet(only).getVisibility());
            assertFalse("Add PC steps down", ruby(screen.findViewById(R.id.discovery_add)));

            // A paired PC that is up sorts before one that is not paired; both are up, so both actions are ruby.
            support.report(ready("r", "Desk"));
            support.report(away("o", "Attic"));
            ScreenShots.fit(screen, 824, 1830);
            View first = card(screen, 0);
            assertEquals("Desk", name(first));
            assertEquals(View.VISIBLE, amber(first).getVisibility());
            assertEquals(screen.getString(R.string.console_hint_open), amber(first).getText().toString());
            View second = card(screen, 1);
            assertEquals("Laptop", name(second));
            assertEquals(View.VISIBLE, amber(second).getVisibility());
            assertEquals(View.GONE, quiet(second).getVisibility());
            assertEquals(screen.getString(R.string.pcview_menu_pair_pc), amber(second).getText().toString());
            assertEquals("an away PC is never amber", View.GONE, amber(card(screen, 2)).getVisibility());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The same card as everywhere; the keys act on the card, so its buttons take no focus of their own. */
    @Test
    @Config(qualifiers = TV + "-night-xhdpi")
    public void onATelevisionTheFirstPcStandsWholeUnderTheWords() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.first_run_pulse).isShown());
            assertTrue(screen.findViewById(R.id.first_run).getHeight() <= screen.findViewById(R.id.no_pc_found_layout).getHeight());
            support.report(unpaired("p", "Laptop"));
            ScreenShots.fit(screen, 1920, 1080);
            View only = card(screen, 0);
            assertTrue(screen.findViewById(R.id.discovery_message).isShown());
            assertTrue("over the keys' line", top(only) + only.getHeight() <= 1080 - 2 * 48);
            assertEquals(View.VISIBLE, amber(only).getVisibility());
            assertFalse(amber(only).isFocusable());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** The footer under the PCs is placed from where the cards lie: they are in their place the moment they are found. */
    @Test
    @Config(qualifiers = PHONE + "-night-xhdpi")
    public void aFoundPcStandsInItsPlaceAtOnce() {
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            Library screen = controller.get();
            ScreenShots.fit(screen, 824, 1830);
            View cards = screen.findViewById(R.id.pcFragmentContainer);
            support.report(unpaired("a", "Alpha"));
            assertEquals(1f, cards.getAlpha(), 0f);
            assertEquals(0f, cards.getTranslationY(), 0f);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** In German the way to help stands on a line of its own. Its box and its ring started outside the window. */
    @Test
    @Config(qualifiers = "de-w393dp-h851dp-port-night-xhdpi")
    public void theWrappedHelpAndItsRingStayInsideANarrowPhone() {
        for (float type : new float[] {1f, 2f}) {
            RuntimeEnvironment.setFontScale(type);
            touch(false);
            ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
            try {
                Library screen = controller.get();
                View add = screen.findViewById(R.id.discovery_add), words = screen.findViewById(R.id.discovery_message);
                GlassButton help = screen.findViewById(R.id.discovery_help);
                int ring = PageMetrics.ringReach(screen);
                for (int width : new int[] {786, 720, 640}) {
                    ScreenShots.fit(screen, width, 1702);
                    String where = " at " + type + " in " + width;
                    assertTrue("on a line of its own" + where, top(help) >= top(add) + add.getHeight());
                    assertEquals("its words stand under the others" + where, left(words), left(help) + help.getPaddingStart());
                    assertTrue("its ring starts in the window" + where + ": " + left(help), left(help) - ring >= 0);
                    assertTrue("and ends in it" + where, left(help) + help.getWidth() + ring <= width);
                    assertTrue(help.getHeight() >= 96 && help.getWidth() >= 96);
                    focus(help);
                    FocusRingReach.assertWhole(help);
                }
            } finally {
                controller.pause().stop().destroy();
                RuntimeEnvironment.setFontScale(1f);
                touch(true);
            }
        }
    }

    /** Fingers or keys: a window takes it over when it opens. */
    private static void touch(boolean fingers) {
        InstrumentationRegistry.getInstrumentation().setInTouchMode(fingers);
    }

    private static void focus(View view) {
        view.requestFocus();
        settle();
        assertTrue("a keyboard is on it", view.isFocused());
    }

    private void picture(String name, int w, int h, ComputerDetails... found) throws Exception {
        picture(name, w, h, View.NO_ID, found);
    }

    private void picture(String name, int w, int h, int focused, ComputerDetails... found) throws Exception {
        File directory = ScreenShots.directory("first-run");
        touch(focused == View.NO_ID);
        ActivityController<Library> controller = support.emptyScreen(new CountDownLatch(0));
        try {
            ScreenShots.fit(controller.get(), w, h);
            for (ComputerDetails computer : found) support.report(computer);
            settle();
            if (focused != View.NO_ID) focus(controller.get().findViewById(focused));
            ScreenShots.capture(controller.get(), w, h, new File(directory, name + ".png"));
        } finally {
            touch(true);
            controller.pause().stop().destroy();
        }
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void scanPhoneNight() throws Exception {
        picture("scan-phone-night", 824, 1830);
    }

    @Test @Config(qualifiers = PHONE + "-xhdpi")
    public void scanPhoneDay() throws Exception {
        picture("scan-phone-day", 824, 1830);
    }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-night-xhdpi")
    public void scanPhoneGermanLargeText() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        try {
            picture("scan-phone-de-large-text", 786, 1702);
            picture("scan-phone-de-large-text-keys", 786, 1702, R.id.discovery_help);
        } finally {
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void scanPhoneHighContrast() throws Exception {
        set(AppTheme.HIGH_CONTRAST, true);
        picture("scan-phone-high-contrast", 824, 1830);
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-night-xhdpi")
    public void scanPhoneSideways() throws Exception {
        picture("scan-phone-sideways", 1280, 720);
    }

    @Test @Config(qualifiers = HANDHELD + "-night-xhdpi")
    public void scanHandheld() throws Exception {
        picture("scan-handheld", 1920, 1080);
    }

    @Test @Config(qualifiers = TV + "-night-xhdpi")
    public void scanTv() throws Exception {
        picture("scan-tv", 1920, 1080);
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void foundPhoneNight() throws Exception {
        picture("found-phone-night", 824, 1830, unpaired("a", "Living room PC"));
    }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-night-xhdpi")
    public void foundTwoPhoneGerman() throws Exception {
        picture("found-two-phone-de", 786, 1702, unpaired("a", "Wohnzimmer-PC"), unpaired("b", "Arbeitszimmer"));
    }

    @Test @Config(qualifiers = TV + "-night-xhdpi")
    public void foundTv() throws Exception {
        picture("found-tv", 1920, 1080, unpaired("a", "Living room PC"), unpaired("b", "Office"));
    }

    @Test @Config(qualifiers = "w1280dp-h800dp-land-night-mdpi")
    public void scanTablet() throws Exception {
        picture("scan-tablet", 1280, 800);
    }

    @Test @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    public void foundTabletDay() throws Exception {
        picture("found-tablet-day", 1280, 800, unpaired("a", "Living room PC"), unpaired("b", "Office"));
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void pcsPhoneNight() throws Exception {
        picture("pcs-phone-night", 824, 1830, ready("r", "Desk"), unpaired("p", "Living room PC"), away("o", "Attic"));
    }

    @Test @Config(qualifiers = PHONE + "-xhdpi")
    public void pcsPhoneDay() throws Exception {
        picture("pcs-phone-day", 824, 1830, ready("r", "Desk"), unpaired("p", "Living room PC"), away("o", "Attic"));
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void pcsPhoneHighContrast() throws Exception {
        set(AppTheme.HIGH_CONTRAST, true);
        picture("pcs-phone-high-contrast", 824, 1830, ready("r", "Desk"), unpaired("p", "Living room PC"), away("o", "Attic"));
    }

    @Test @Config(qualifiers = HANDHELD + "-night-xhdpi")
    public void foundHandheld() throws Exception {
        picture("found-handheld", 1920, 1080, unpaired("a", "Living room PC"));
    }

    @Test @Config(qualifiers = HANDHELD + "-night-xhdpi")
    public void pcsHandheld() throws Exception {
        picture("pcs-handheld", 1920, 1080, ready("r", "Desk"), unpaired("p", "Living room PC"), away("o", "Attic"));
    }

    @Test @Config(qualifiers = TV + "-night-xhdpi")
    public void pcsTv() throws Exception {
        picture("pcs-tv", 1920, 1080, ready("r", "Desk"), unpaired("p", "Living room PC"), away("o", "Attic"));
    }

    @Test @Config(qualifiers = "w1280dp-h800dp-land-night-mdpi")
    public void headsetAlphaFirstRunCardShowsOnlyInHeadsetAlphaBuild() {
        com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(Boolean.FALSE);
        try {
            ActivityController<Library> ordinary = support.emptyScreen(new CountDownLatch(0));
            try {
                assertEquals(View.GONE, ordinary.get().findViewById(R.id.first_run_headset_alpha).getVisibility());
                assertEquals(View.GONE, ordinary.get().findViewById(R.id.pc_head_headset_alpha).getVisibility());
            } finally {
                ordinary.pause().stop().destroy();
            }

            com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(Boolean.TRUE);
            ActivityController<Library> headset = support.emptyScreen(new CountDownLatch(0));
            try {
                Library screen = headset.get();
                ScreenShots.fit(screen, 1280, 800);
                View card = screen.findViewById(R.id.first_run_headset_alpha);
                assertEquals(View.VISIBLE, card.getVisibility());
                TextView title = screen.findViewById(R.id.first_run_headset_alpha_title);
                TextView summary = screen.findViewById(R.id.first_run_headset_alpha_summary);
                TextView report = screen.findViewById(R.id.first_run_headset_alpha_report);
                assertEquals(screen.getString(R.string.headset_alpha_title), title.getText().toString());
                assertEquals(screen.getString(R.string.headset_alpha_summary), summary.getText().toString());
                assertTrue("Summary must honestly warn it was made with emulators",
                        summary.getText().toString().toLowerCase(java.util.Locale.ROOT).contains("emulator"));
                assertEquals(screen.getString(R.string.headset_alpha_report), report.getText().toString());
                assertFalse(summary.getText().toString().toLowerCase(java.util.Locale.ROOT).contains("experimental"));

                // Narrow width (< 400 dp) stacks the headset alpha card vertically; wide uses horizontal.
                android.widget.LinearLayout alphaLinear = (android.widget.LinearLayout) card;
                com.limelight.ui.FirstRunView.fitHeadsetAlphaCard(
                        alphaLinear,
                        screen.findViewById(R.id.first_run_headset_alpha_text),
                        report, 320, 400, 12);
                assertEquals(android.widget.LinearLayout.VERTICAL, alphaLinear.getOrientation());
                com.limelight.ui.FirstRunView.fitHeadsetAlphaCard(
                        alphaLinear,
                        screen.findViewById(R.id.first_run_headset_alpha_text),
                        report, 600, 400, 12);
                assertEquals(android.widget.LinearLayout.HORIZONTAL, alphaLinear.getOrientation());

                // Even once PCs appear and PcView switches to the list header, the Headset alpha card stays visible
                // and participates in D-pad nextFocusDown from manuallyAddPc.
                support.report(ready("a", "Desk"));
                ScreenShots.fit(screen, 1280, 800);
                View listCard = screen.findViewById(R.id.pc_head_headset_alpha);
                assertTrue(listCard.isShown());
                assertEquals(R.id.pc_head_headset_alpha_report,
                        screen.findViewById(R.id.manuallyAddPc).getNextFocusDownId());
                assertEquals(screen.getString(R.string.headset_alpha_title),
                        ((TextView) screen.findViewById(R.id.pc_head_headset_alpha_title)).getText().toString());
            } finally {
                headset.pause().stop().destroy();
            }
        } finally {
            com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(null);
        }
    }
}
