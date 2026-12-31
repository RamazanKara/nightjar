package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import android.app.Application;
import android.content.Intent;
import android.graphics.Rect;

import com.limelight.preferences.PreferenceConfiguration;

import com.limelight.nvstream.http.ComputerDetails;

import com.limelight.nvstream.http.NvApp;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class SplitScreenTest {
    private static Intent side(int side, String layout, int share, int kbps) {
        return new Intent().putExtra(SplitScreen.EXTRA_SIDE, side).putExtra(SplitScreen.EXTRA_LAYOUT, layout)
                .putExtra(SplitScreen.EXTRA_SHARE, share).putExtra(SplitScreen.EXTRA_BITRATE, kbps)
                .putExtra(SplitScreen.EXTRA_FULL_SIZE, new int[] {1920, 1080});
    }

    @Test
    public void theHalvesAreTheSharedRulesOnes() {
        // The same rectangles desktop Nightjar draws in (nightjar_policy::split_screen::side_rects).
        Rect[] across = SplitScreen.sideRects(SplitScreen.Layout.SIDE_BY_SIDE, 2400, 1080);
        assertEquals(new Rect(0, 0, 1198, 1080), across[0]);
        assertEquals(new Rect(1202, 0, 2400, 1080), across[1]);
        Rect[] stacked = SplitScreen.sideRects(SplitScreen.Layout.TOP_BOTTOM, 1920, 1080);
        assertEquals(538, stacked[0].height());
        assertEquals(1080 - 538, stacked[1].top);
    }

    @Test
    public void aSideStreamsItsHalfAndItsShareAtItsOwnFrameRate() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.fps = 60;
        config.resolutionFollowsScreen = true;
        config.usbDriver = true;
        config.onscreenController = true;
        config.dualScreen = true;
        config.frameGeneration = com.limelight.preferences.FrameGenerationChoice.AUTOMATIC;
        config.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        assertTrue(config.generatesFrames(false));
        config.hostDisplay = com.limelight.preferences.HostDisplayChoice.PHYSICAL;
        Intent intent = side(1, "top_bottom", 60, 40000)
                .putExtra(SplitScreen.EXTRA_AUDIO_OUTPUT, "usb").putExtra(SplitScreen.EXTRA_MICROPHONE, "wired");
        SplitScreen.configureSide(config, intent);
        assertEquals(1920, config.width);
        assertEquals(538, config.height);
        // The second side's 40% of the 40 Mbps chosen for the whole screen.
        assertEquals(16000, config.bitrate);
        assertEquals("usb", config.audioOutputDevice);
        assertEquals("wired", config.micInputDevice);
        assertFalse("the size is split screen's, not the side's display's", config.resolutionFollowsScreen);
        assertTrue("the PC renders the side at its size", config.virtualDisplay);
        // A stream in a process of its own: no USB drivers, no second screen, no on-screen controller.
        assertFalse(config.usbDriver);
        assertFalse(config.dualScreen);
        assertFalse(config.onscreenController);
        // Two streams share the graphics chip: neither is set up for predicted pictures, though the setting stays on.
        assertFalse(config.generatesFrames(false) || config.generatesFrames(true));
        assertTrue(config.frameGeneration.on());
        assertEquals(com.limelight.preferences.HostDisplayChoice.HOST_DEFAULT, config.hostDisplay);
    }

    /** One screen, and each side's stream on it side by side and one above the other. */
    private static void sides(String screen, String sideBySide, String topBottom, boolean foldable) {
        String[] px = screen.split("x");
        int width = Integer.parseInt(px[0]), height = Integer.parseInt(px[1]);
        org.robolectric.RuntimeEnvironment.setQualifiers(
                "w" + width + "dp-h" + height + "dp-" + (height > width ? "port" : "land") + "-mdpi");
        org.robolectric.Shadows.shadowOf(org.robolectric.RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_SENSOR_HINGE_ANGLE, foldable);
        android.app.Activity activity = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).get();
        int[] full = SplitScreen.turned(new int[] {width, height}, SplitScreen.upright(activity,
                android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED));
        for (String layout : new String[] {"side_by_side", "top_bottom"}) {
            for (int which = 0; which < 2; which++) {
                PreferenceConfiguration config = new PreferenceConfiguration();
                config.fps = 60;
                SplitScreen.configureSide(config, side(which, layout, 50, 0).putExtra(SplitScreen.EXTRA_FULL_SIZE, full));
                assertEquals(screen + (foldable ? " foldable " : " ") + layout, layout.equals("top_bottom") ? topBottom : sideBySide,
                        config.width + "x" + config.height);
            }
        }
    }

    /** An upright screen is cut as it stands (nightjar#545); one that lies on its side, and every foldable, as before. */
    @Test
    public void eachSideHasTheShapeOfItsHalfOfTheScreen() {
        // Upright: a small tablet, a large one, a phone.
        sides("1600x2560", "796x2560", "1600x1276", false);
        sides("1840x2944", "916x2944", "1840x1468", false);
        sides("1080x2400", "538x2400", "1080x1198", false);
        // The same screens on their side, and a TV.
        sides("2560x1600", "1276x1600", "2560x796", false);
        sides("2944x1840", "1468x1840", "2944x916", false);
        sides("2400x1080", "1198x1080", "2400x538", false);
        sides("3840x2160", "1916x2160", "3840x1076", false);
        // A foldable's inner screen both ways, half open or flat, and its cover screen both ways.
        for (String inner : new String[] {"1968x2184", "2184x1968"}) sides(inner, "1088x1968", "2184x980", true);
        for (String cover : new String[] {"1080x2520", "2520x1080"}) sides(cover, "1258x1080", "2520x538", true);
    }

    /** A side left alone gets the orientation it asks for, so its stream has that shape however the screen stands now. */
    @Test
    @Config(qualifiers = "w1080dp-h2400dp-port-mdpi")
    public void aSideAloneTakesTheShapeItAsksTheScreenFor() {
        android.app.Activity phone = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).get();
        assertFalse(SplitScreen.upright(phone, android.content.pm.ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE));
        assertTrue(SplitScreen.upright(phone, android.content.pm.ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT));
        assertTrue(SplitScreen.upright(phone, android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_USER));
        org.junit.Assert.assertArrayEquals("a size picked in the setup turns too", new int[] {2160, 3840},
                SplitScreen.turned(new int[] {3840, 2160}, true));
    }

    @Test
    public void theSideLeftAloneTakesTheWholeScreenAndBitrate() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.fps = 60;
        SplitScreen.configureSide(config, side(0, "side_by_side", 70, 40000).putExtra(SplitScreen.EXTRA_ALONE, true));
        assertEquals(1920, config.width);
        assertEquals(1080, config.height);
        assertEquals(40000, config.bitrate);
    }

    @Test
    public void automaticBitrateIsWhatTheWholeScreenWouldStartAt() {
        PreferenceConfiguration first = new PreferenceConfiguration();
        first.fps = 60;
        SplitScreen.configureSide(first, side(0, "side_by_side", 50, 0));
        PreferenceConfiguration second = new PreferenceConfiguration();
        second.fps = 60;
        SplitScreen.configureSide(second, side(1, "side_by_side", 50, 0));
        assertTrue(first.bitrate > 0);
        assertEquals(first.bitrate, second.bitrate);
        assertEquals(958, first.width);
    }

    @Test
    public void onlyASplitSidesIntentIsASide() {
        assertTrue(SplitScreen.isSide(side(0, "side_by_side", 50, 0)));
        assertFalse(SplitScreen.isSide(new Intent()));
        assertFalse(SplitScreen.isSide(null));
        assertEquals(1, SplitScreen.side(side(1, "top_bottom", 50, 0)));
        assertEquals(SplitScreen.Layout.TOP_BOTTOM, SplitScreen.layout(side(1, "top_bottom", 50, 0)));
        assertEquals(SplitScreen.Layout.SIDE_BY_SIDE, SplitScreen.layout(new Intent()));
    }

    @Test
    public void aSplitSideNeverWritesTheSettings() {
        // Its process read them at its start: a write from it would undo a change made since.
        assertFalse(DualScreen.saveSettings(
                android.preference.PreferenceManager.getDefaultSharedPreferences(
                        org.robolectric.RuntimeEnvironment.getApplication()),
                side(0, "side_by_side", 50, 0), editor -> editor.putString("split", "x")));
    }

    /** Each side has a process of its own, and both live in one task the split rule cuts in two. */
    @Test
    public void bothSidesRunInProcessesOfTheirOwnInOneTask() throws IOException {
        Path manifest = Paths.get("src/main/AndroidManifest.xml");
        String text = new String(Files.readAllBytes(manifest), StandardCharsets.UTF_8);
        int first = text.indexOf("android:name=\".GameSplitFirst\"");
        int second = text.indexOf("android:name=\".GameSplitSecond\"");
        assertTrue(first > 0 && second > 0);
        assertTrue(text.substring(first, text.indexOf("/>", first)).contains("android:process=\":split1\""));
        assertTrue(text.substring(second, text.indexOf("/>", second)).contains("android:process=\":split2\""));
        for (int side : new int[] {first, second}) {
            assertTrue("no other app starts a side", text.substring(side, text.indexOf("/>", side)).contains("android:exported=\"false\""));
        }
        assertTrue(text.contains("android.window.PROPERTY_ACTIVITY_EMBEDDING_SPLITS_ENABLED"));
        assertNotNull(SplitScreenService.class);
    }

    @Test
    public void theSideThatOpenedTheControlCenterDrivesItUntilItCloses() {
        int driver = SplitScreen.panelDriver(SplitScreenService.NO_SIDE, 0);
        assertEquals(0, driver);
        assertEquals("shown on the other side, it keeps its driver", 0, SplitScreen.panelDriver(driver, 1));
        assertEquals(SplitScreenService.NO_SIDE, SplitScreen.panelDriver(driver, SplitScreenService.NO_SIDE));
    }

    /** A stream whose dialogs stand on another window, as a split screen side's do. */
    public static class OverBoth extends android.app.Activity implements com.limelight.ui.StreamWindow {
        android.view.Window over;

        @Override public boolean usesFullDisplayForVideo() { return true; }
        @Override public boolean isWindowedStream() { return false; }
        @Override public android.view.Window dialogWindow() { return over; }
    }

    @Test
    public void aSidesDialogsStandOnTheScreenOverBothSides() {
        OverBoth side = org.robolectric.Robolectric.buildActivity(OverBoth.class).setup().get();
        android.app.Dialog dialog = new android.app.Dialog(side);
        com.limelight.ui.StreamWindow.stand(dialog.getWindow(), side);
        assertNull("without one, in its own half", dialog.getWindow().getAttributes().token);
        side.over = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).setup().get().getWindow();
        side.over.getAttributes().token = new android.os.Binder();
        com.limelight.ui.StreamWindow.stand(dialog.getWindow(), side);
        assertSame(side.over.getAttributes().token, dialog.getWindow().getAttributes().token);
    }

    private static ComputerDetails pc(String uuid) {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = uuid;
        return pc;
    }

    @Test
    public void pickingTheOtherSidesPcTradesTheTwo() {
        SplitScreenSetup.Side[] sides = {new SplitScreenSetup.Side(), new SplitScreenSetup.Side()};
        NvApp racing = new NvApp("Racing"), shooter = new NvApp("Shooter");
        sides[0].pc = pc("a");
        sides[0].app = racing;
        sides[1].pc = pc("b");
        sides[1].app = shooter;
        sides[1].fromCache = true;
        sides[1].profile = "couch";
        SplitScreenSetup.pick(sides, 0, pc("b"), true);
        assertEquals("b", sides[0].pc.uuid);
        assertSame(shooter, sides[0].app);
        assertTrue(sides[0].fromCache);
        assertFalse(sides[1].fromCache);
        assertEquals("couch", sides[0].profile);
        assertEquals("a", sides[1].pc.uuid);
        assertSame(racing, sides[1].app);
        // Beside a stream, whose side is given, nothing trades; and another PC has its game still to pick.
        SplitScreenSetup.pick(sides, 1, pc("b"), false);
        assertNull(sides[1].app);
        assertEquals("b", sides[0].pc.uuid);
        SplitScreenSetup.pick(sides, 0, pc("b"), true);
        assertSame("the same again changes nothing", shooter, sides[0].app);
    }

    private static ComputerDetails saved(String uuid, com.limelight.nvstream.http.PairingManager.PairState pairing) throws Exception {
        ComputerDetails pc = pc(uuid);
        pc.name = uuid;
        pc.pairState = pairing;
        pc.serverCert = com.limelight.nativeapi.NativeApiFixtures.certificate();
        return pc;
    }

    /** Android TV does not offer activity embedding. The ordinary two-PC check still applies. */
    @Test
    @Config(sdk = 28, qualifiers = "television")
    public void aTvOffersSplitScreenOnceTwoPcsArePaired() throws Exception {
        try (var controller = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).setup()) {
            android.app.Activity tv = controller.get();
            ComputerDetails here = saved("here", com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
            ComputerDetails other = saved("other", null);
            ComputerDetails refused = saved("refused", com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED);
            assertTrue(GameSplitTvSecond.television(tv));
            assertTrue(GameSplitSide.available(tv));
            assertFalse(SplitScreenSetup.offered(tv, java.util.Arrays.asList(here, refused)));
            assertTrue(SplitScreenSetup.offered(tv, java.util.Arrays.asList(here, other)));
            android.content.pm.ActivityInfo upper = tv.getPackageManager().getActivityInfo(
                    new android.content.ComponentName(tv, GameSplitTvSecond.class), 0);
            assertFalse(upper.exported);
            assertTrue(upper.processName, upper.processName.endsWith(":split2"));
            android.content.res.Resources.Theme theme = tv.getResources().newTheme();
            theme.applyStyle(upper.getThemeResource(), true);
            android.util.TypedValue value = new android.util.TypedValue();
            assertTrue(theme.resolveAttribute(android.R.attr.windowIsTranslucent, value, true));
            assertTrue("the first game stays visible", value.data != 0);
        }
    }

    /** The TV's compositor gets two bounded windows, even when the stream size differs from the display. */
    @Test
    @Config(qualifiers = "television")
    public void aTvFitsEachGameAndItsConnectingScreenIntoItsOwnHalf() {
        try (var controller = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).setup()) {
            android.app.Activity tv = controller.get();
            for (int[] display : new int[][] {{1280, 720}, {1920, 1080}, {3840, 2160}}) {
                for (SplitScreen.Layout layout : SplitScreen.Layout.values()) {
                    Rect[] halves = SplitScreen.sideRects(layout, display[0], display[1]);
                    for (int side = 0; side < 2; side++) {
                        Intent stream = side(side, layout.key, 50, 0);
                        android.view.Window start = new android.app.Dialog(tv).getWindow();
                        for (android.view.Window window : new android.view.Window[] {tv.getWindow(), start}) {
                            GameSplitTvSecond.place(window, stream, display[0], display[1], false);
                            android.view.WindowManager.LayoutParams p = window.getAttributes();
                            assertEquals(halves[side], new Rect(p.x, p.y, p.x + p.width, p.y + p.height));
                            assertEquals(0, p.flags & android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND);
                        }
                        GameSplitTvSecond.place(start, stream, display[0], display[1], true);
                        assertEquals(halves[side].centerX(), display[0] / 2 + start.getAttributes().x);
                        assertEquals(halves[side].centerY(), display[1] / 2 + start.getAttributes().y);
                    }
                }
            }
        }
    }

    /** A stream a shortcut started: no saved PC has answered the app yet, and none has a pair state. */
    @Test
    public void aPairedPcCountsBeforeItHasAnswered() throws Exception {
        ComputerDetails unheard = saved("unheard", null);
        ComputerDetails paired = saved("paired", com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
        ComputerDetails refused = saved("refused", com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED);
        assertEquals(java.util.Arrays.asList(unheard, paired),
                SplitScreenSetup.paired(java.util.Arrays.asList(unheard, pc("never-paired"), paired, refused)));
    }

    /** The first side's PC plays: whatever the last check of the saved PCs said, split screen starts from it. */
    @Test
    public void thePcBeingStreamedFromIsNeverOffline() throws Exception {
        ComputerDetails unheard = saved("this-pc", null);
        unheard.state = ComputerDetails.State.OFFLINE;
        ComputerDetails pc = SplitScreenSetup.streaming(unheard, "192.0.2.7", 47989, 47984);
        assertEquals(ComputerDetails.State.ONLINE, pc.state);
        assertEquals(new ComputerDetails.AddressTuple("192.0.2.7", 47989), pc.activeAddress);
        assertEquals(47984, pc.httpsPort);
        assertSame(unheard.serverCert, pc.serverCert);
        // An address the app found itself is newer than the one the stream was started with.
        unheard.activeAddress = new ComputerDetails.AddressTuple("192.0.2.8", 47989);
        assertEquals("192.0.2.8", SplitScreenSetup.streaming(unheard, "192.0.2.7", 47989, 47984).activeAddress.address);
    }

    private static java.util.List<com.limelight.ui.MenuRow> rows(android.view.View view) {
        java.util.List<com.limelight.ui.MenuRow> rows = new java.util.ArrayList<>();
        if (view instanceof com.limelight.ui.MenuRow) rows.add((com.limelight.ui.MenuRow) view);
        if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) rows.addAll(rows(group.getChildAt(i)));
        }
        return rows;
    }

    private static com.limelight.ui.MenuRow row(String label, int at) {
        android.view.View sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog().getWindow().getDecorView();
        return rows(sheet).stream().filter(row -> label.contentEquals(row.getText())).skip(at).findFirst()
                .orElseThrow(() -> new AssertionError("no row " + label));
    }

    /**
     * Waits for the threads the setup asks a PC on, and runs what they answered, which may ask again. A fixed wait is
     * too short on a busy machine: every answer comes from a new thread, and a games list from a new client key.
     */
    private static void settle() throws Exception {
        org.robolectric.shadows.ShadowLooper looper = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper());
        long deadline = System.nanoTime() + java.util.concurrent.TimeUnit.SECONDS.toNanos(60);
        while (true) {
            Thread asking = asking();
            // In this order: with no such thread left, nothing can still add an answer to an empty queue.
            if (asking == null && looper.isIdle()) return;
            if (asking != null) {
                asking.join(Math.max(1, java.util.concurrent.TimeUnit.NANOSECONDS.toMillis(deadline - System.nanoTime())));
            }
            assertTrue("the PC never stopped answering, or never answered", System.nanoTime() < deadline);
            looper.idle();
        }
    }

    private static Thread asking() {
        return Thread.getAllStackTraces().keySet().stream()
                .filter(thread -> thread.getName().equals("Split screen PC") || thread.getName().equals("Split screen games"))
                .findAny().orElse(null);
    }

    /** Beside a stream every other PC is asked again: one that went to sleep says so, and Start stays off with it. */
    @Test
    public void aPcThatSleepsSaysSoInTheSetupAndIsNotStarted() throws Exception {
        try (var controller = org.robolectric.Robolectric.buildActivity(com.limelight.ui.ToolbarIconTintTest.Screen.class).setup().visible()) {
            android.app.Activity screen = controller.get();
            java.util.concurrent.BlockingQueue<ComputerDetails.State> answers = new java.util.concurrent.LinkedBlockingQueue<>();
            java.util.List<String> asked = java.util.Collections.synchronizedList(new java.util.ArrayList<>());
            com.limelight.nvstream.http.PairingManager.PairState paired = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
            com.limelight.computers.ComputerManagerService service = new com.limelight.computers.ComputerManagerService();
            com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager = service.new ComputerManagerBinder() {
                @Override public void invalidateStateForComputer(String uuid) { asked.add("forget " + uuid); }
                @Override public ComputerDetails pollComputerNow(String uuid) {
                    asked.add(uuid);
                    try {
                        ComputerDetails answer = saved(uuid, null);
                        answer.state = answers.poll(10, java.util.concurrent.TimeUnit.SECONDS);
                        return answer;
                    } catch (Exception e) {
                        throw new IllegalStateException(e);
                    }
                }
            };
            // Online when the stream began: that is what is still known of both.
            ComputerDetails here = saved("this-pc", paired), other = saved("asleep", paired);
            other.state = ComputerDetails.State.ONLINE;
            // As the PCs page last saw it: looked for over the internet.
            other.awayAdvice = org.robolectric.util.ReflectionHelpers.getStaticField(com.limelight.computers.Away.class, "LOOKING");
            SplitScreenSetup.beside(screen, java.util.Arrays.asList(here, other), "client", manager,
                    SplitScreenSetup.streaming(here, "192.0.2.7", 47989, 47984), new NvApp("Racing"), () -> {});
            String pc = screen.getString(R.string.host_details_host), offline = screen.getString(R.string.pc_offline);
            android.view.View start = primary(org.robolectric.shadows.ShadowDialog.getLatestDialog().getWindow().getDecorView(),
                    screen.getString(R.string.split_screen_start));
            assertTrue(start.isEnabled());
            row(pc, 1).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertNull("the PC that streams is there", row("this-pc", 0).value());
            assertEquals(screen.getString(R.string.pc_looking), String.valueOf(row("asleep", 0).value()));

            // The manager calls a PC offline only after a few checks without an answer.
            java.util.Collections.addAll(answers, ComputerDetails.State.UNKNOWN, ComputerDetails.State.UNKNOWN, ComputerDetails.State.OFFLINE);
            settle();
            assertEquals("in the list already open", offline, String.valueOf(row("asleep", 0).value()));
            assertEquals(java.util.Arrays.asList("forget asleep", "asleep", "asleep", "asleep"), asked);

            row("asleep", 0).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals(screen.getString(R.string.pair_pc_offline), org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
            assertEquals(screen.getString(R.string.settings_joined, "asleep", offline), String.valueOf(row(pc, 1).value()));
            assertFalse("Start would end the stream for nothing", start.isEnabled());
        }
    }

    private static <T extends android.view.View> T first(android.view.View in, Class<T> kind) {
        if (kind.isInstance(in)) return kind.cast(in);
        if (!(in instanceof android.view.ViewGroup)) return null;
        for (int i = 0; i < ((android.view.ViewGroup) in).getChildCount(); i++) {
            T found = first(((android.view.ViewGroup) in).getChildAt(i), kind);
            if (found != null) return found;
        }
        return null;
    }

    /** The list of the other PC's games, open beside a stream. */
    private static android.view.View gamesOf(android.app.Activity screen, String... titles) throws Exception {
        com.limelight.nvstream.http.PairingManager.PairState paired = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
        com.limelight.computers.ComputerManagerService service = new com.limelight.computers.ComputerManagerService();
        com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager = service.new ComputerManagerBinder() {
            @Override public void invalidateStateForComputer(String uuid) {}
            @Override public ComputerDetails pollComputerNow(String uuid) {
                try {
                    ComputerDetails answer = saved(uuid, null);
                    answer.state = ComputerDetails.State.ONLINE;
                    return answer;
                } catch (Exception e) {
                    throw new IllegalStateException(e);
                }
            }
        };
        ComputerDetails here = saved("this-pc", paired), other = saved("many-games", paired);
        StringBuilder raw = new StringBuilder("<?xml version=\"1.0\"?><root status_code=\"200\">");
        for (int i = 0; i < titles.length; i++) {
            raw.append("<App><AppTitle>").append(titles[i]).append("</AppTitle><ID>").append(i + 1).append("</ID></App>");
        }
        SplitScreenSetup.keepGames(screen, other, raw.append("</root>").toString());
        SplitScreenSetup.beside(screen, java.util.Arrays.asList(here, other), "client", manager,
                SplitScreenSetup.streaming(here, "192.0.2.7", 47989, 47984), new NvApp("Racing"), () -> {});
        // The other side's PC first, then its games.
        row(screen.getString(R.string.host_details_host), 1).performClick();
        row("many-games", 0).performClick();
        row(screen.getString(R.string.audio_haptics_scene_game), 1).performClick();
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        return org.robolectric.shadows.ShadowDialog.getLatestDialog().getWindow().getDecorView();
    }

    private static java.util.List<String> shownGames(android.view.View sheet) {
        return rows(sheet).stream().filter(row -> row.getVisibility() == android.view.View.VISIBLE)
                .map(row -> String.valueOf(row.getText())).collect(java.util.stream.Collectors.toList());
    }

    @Test
    public void aSearchOverTheGamesLeavesTheOnesItFinds() throws Exception {
        try (var controller = org.robolectric.Robolectric.buildActivity(com.limelight.ui.ToolbarIconTintTest.Screen.class).setup().visible()) {
            android.app.Activity screen = controller.get();
            String[] titles = {"Golf", "Caf\u00e9 Showdown", "Showdown Racing"};
            android.view.View sheet = gamesOf(screen, titles);
            assertEquals(java.util.Arrays.asList(titles), shownGames(sheet));
            android.widget.EditText search = first(sheet, android.widget.EditText.class);
            assertNotNull("more than one game has a search", search);
            assertFalse("no keyboard opens by itself", search.hasFocus());

            search.setText("show");
            assertEquals(java.util.Arrays.asList("Caf\u00e9 Showdown", "Showdown Racing"), shownGames(sheet));
            search.setText("zzz");
            assertTrue(shownGames(sheet).isEmpty());
            android.widget.TextView none = text(sheet, screen.getString(R.string.library_no_matches));
            assertEquals(android.view.View.VISIBLE, none.getVisibility());
            search.setText("");
            assertEquals(titles.length, shownGames(sheet).size());
            assertEquals(android.view.View.GONE, none.getVisibility());

            search.setText("cafe");
            search.onEditorAction(android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH);
            row("Caf\u00e9 Showdown", 0).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals("Caf\u00e9 Showdown", String.valueOf(row(screen.getString(R.string.audio_haptics_scene_game), 1).value()));
            // Opened again, the list is whole.
            row(screen.getString(R.string.audio_haptics_scene_game), 1).performClick();
            assertEquals(titles.length, shownGames(sheet).size());
        }
    }

    @Test
    public void oneGameAloneHasNoSearch() throws Exception {
        try (var controller = org.robolectric.Robolectric.buildActivity(com.limelight.ui.ToolbarIconTintTest.Screen.class).setup().visible()) {
            android.view.View sheet = gamesOf(controller.get(), "Golf");
            assertEquals(java.util.Arrays.asList("Golf"), shownGames(sheet));
            assertNull(first(sheet, android.widget.EditText.class));
        }
    }

    private static android.widget.TextView text(android.view.View in, String words) {
        if (in instanceof android.widget.TextView && words.contentEquals(((android.widget.TextView) in).getText())) {
            return (android.widget.TextView) in;
        }
        if (in instanceof android.view.ViewGroup) {
            for (int i = 0; i < ((android.view.ViewGroup) in).getChildCount(); i++) {
                android.widget.TextView found = text(((android.view.ViewGroup) in).getChildAt(i), words);
                if (found != null) return found;
            }
        }
        return null;
    }

    /** The setup beside a stream with one other PC, which answers as {@link #there} says and can be woken. */
    private static final class Sleeper implements AutoCloseable {
        final org.robolectric.android.controller.ActivityController<com.limelight.ui.ToolbarIconTintTest.Screen> controller =
                org.robolectric.Robolectric.buildActivity(com.limelight.ui.ToolbarIconTintTest.Screen.class).setup().visible();
        final android.app.Activity screen = controller.get();
        volatile ComputerDetails.State there;
        volatile com.limelight.nvstream.http.PairingManager.PairState pairing;
        final java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
        int closed;
        Runnable beforeStart = () -> {};
        final android.view.View sheet;

        Sleeper(boolean wakeable) throws Exception {
            this(wakeable, ComputerDetails.State.OFFLINE);
        }

        /** {@code first}: what the PC answers until {@link #there} changes. The setup asks it as soon as it opens. */
        Sleeper(boolean wakeable, ComputerDetails.State first) throws Exception {
            there = first;
            if (wakeable) {
                new com.limelight.nvstream.wol.WakeTargets(screen).store("asleep",
                        com.limelight.nativeapi.NativeApiFixtures.wake("02:e0:4c:68:00:01"));
            }
            com.limelight.computers.ComputerManagerService service = new com.limelight.computers.ComputerManagerService();
            com.limelight.computers.ComputerManagerService.ComputerManagerBinder manager = service.new ComputerManagerBinder() {
                @Override public void invalidateStateForComputer(String uuid) {}
                @Override public ComputerDetails pollComputerNow(String uuid) {
                    try {
                        ComputerDetails answer = saved(uuid, null);
                        answer.state = there;
                        answer.pairState = pairing;
                        answer.activeAddress = new ComputerDetails.AddressTuple("192.0.2.8", 47989);
                        answer.httpsPort = 47984;
                        asked.incrementAndGet();
                        return answer;
                    } catch (Exception e) {
                        throw new IllegalStateException(e);
                    }
                }
            };
            com.limelight.nvstream.http.PairingManager.PairState paired = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
            ComputerDetails here = saved("this-pc", paired);
            SplitScreenSetup.beside(screen, java.util.Arrays.asList(here, saved("asleep", paired)), "client", manager,
                    SplitScreenSetup.streaming(here, "192.0.2.7", 47989, 47984), new NvApp("Racing"), () -> beforeStart.run(),
                    packet -> {}, () -> closed++);
            sheet = org.robolectric.shadows.ShadowDialog.getLatestDialog().getWindow().getDecorView();
        }

        String text(int id) {
            return screen.getString(id);
        }

        /** The second side's PC, or one in the open list of PCs. */
        com.limelight.ui.MenuRow find(String label, int at) {
            return rows(sheet).stream().filter(row -> label.contentEquals(row.getText())).skip(at).findFirst()
                    .orElseThrow(() -> new AssertionError("no row " + label));
        }

        /** Runs the screen for {@code seconds}, with every answer the PC gives in them. */
        void pass(int seconds) throws Exception {
            for (int i = 0; i < seconds; i++) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1));
                settle();
            }
        }

        /** Picks the PC that sleeps for the second side; the dialog on top then. */
        android.app.Dialog pickIt() throws Exception {
            pass(2);
            find(text(R.string.host_details_host), 1).performClick();
            find("asleep", 0).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            return org.robolectric.shadows.ShadowDialog.getLatestDialog();
        }

        @Override public void close() {
            controller.close();
        }
    }

    @Test
    public void pickingASleepingPcWakesItAndShowsItOnceItAnswers() throws Exception {
        try (Sleeper setup = new Sleeper(true)) {
            setup.pass(2);
            setup.find(setup.text(R.string.host_details_host), 1).performClick();
            assertEquals(setup.screen.getString(R.string.settings_joined, setup.text(R.string.pc_offline),
                    setup.text(R.string.pc_action_wake)), String.valueOf(setup.find("asleep", 0).value()));
            setup.find("asleep", 0).performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            android.app.Dialog waking = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue("the wait shows", waking.isShowing() && waking.getWindow().getDecorView() != setup.sheet);
            assertTrue("Start wakes it", primary(setup.sheet, setup.text(R.string.split_screen_start)).isEnabled());

            setup.there = ComputerDetails.State.ONLINE;
            setup.pass(3);
            assertFalse("it answered", waking.isShowing());
            assertEquals("asleep", String.valueOf(setup.find(setup.text(R.string.host_details_host), 1).value()));
        }
    }

    /** A stream that ends takes its screen away without dismissing its sheets. */
    @Test
    public void theWaitForASleepingPcEndsWithTheScreen() throws Exception {
        try (Sleeper setup = new Sleeper(true)) {
            android.app.Dialog waking = setup.pickIt();
            assertTrue(waking.isShowing());
            setup.controller.pause().stop().destroy();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertFalse(waking.isShowing());
            assertEquals(1, setup.closed);
            int asked = setup.asked.get();
            setup.pass(12);
            assertEquals("nothing asks it any more", asked, setup.asked.get());
        }
    }

    @Test
    public void anOfflinePcIsAskedAgainWhileTheSetupIsOpen() throws Exception {
        try (Sleeper setup = new Sleeper(false)) {
            setup.pickIt();
            assertFalse(primary(setup.sheet, setup.text(R.string.split_screen_start)).isEnabled());
            setup.there = ComputerDetails.State.ONLINE;
            setup.pass(7);
            assertEquals("asleep", String.valueOf(setup.find(setup.text(R.string.host_details_host), 1).value()));
            assertTrue(primary(setup.sheet, setup.text(R.string.split_screen_start)).isEnabled());
        }
    }

    @Test
    public void nothingIsAskedOrWaitedForWhileTheAppIsLeft() throws Exception {
        try (Sleeper setup = new Sleeper(true)) {
            android.app.Dialog waking = setup.pickIt();
            assertTrue(waking.isShowing());
            setup.controller.pause().stop();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertFalse("the wait ends", waking.isShowing());
            setup.pass(2);
            int asked = setup.asked.get();
            setup.pass(12);
            assertEquals("nothing asks it", asked, setup.asked.get());

            setup.controller.restart().start().resume();
            setup.pass(2);
            assertTrue("asked again on the way back", setup.asked.get() > asked);
        }
    }

    /** The PC replaced the game, keeping its name. Only the new ID is valid. */
    @org.robolectric.annotation.Implements(value = com.limelight.nvstream.http.NvHTTP.class, isInAndroidSdk = false)
    public static class FreshGames {
        @org.robolectric.annotation.Implementation
        public String getAppListRaw() {
            return "<?xml version=\"1.0\"?><root status_code=\"200\">"
                    + "<App><AppTitle>Shooter</AppTitle><ID>17</ID></App></root>";
        }
    }

    /** The stream's microphone was muted: the sides that start in its place are muted too. */
    @Test
    @Config(shadows = FreshGames.class)
    public void bothSidesStartMutedAfterAMutedStream() throws Exception {
        try (Sleeper setup = new Sleeper(false, ComputerDetails.State.ONLINE)) {
            // As leaving the stream for split screen notes it.
            setup.beforeStart = () -> setup.screen.getIntent().putExtra(Game.EXTRA_MICROPHONE_MUTED, true);
            SplitScreenSetup.keepGames(setup.screen, pc("asleep"), "<?xml version=\"1.0\"?><root status_code=\"200\">"
                    + "<App><AppTitle>Shooter</AppTitle><ID>7</ID></App></root>");
            setup.pickIt();
            assertEquals("it answered before its games are opened", "asleep",
                    String.valueOf(setup.find(setup.text(R.string.host_details_host), 1).value()));
            setup.find(setup.text(R.string.audio_haptics_scene_game), 1).performClick();
            // A PC that is there is asked for its games on a worker: the saved copy, with an older launch ID, is not offered.
            assertFalse(shownGames(setup.sheet).contains("Shooter"));
            settle();
            setup.find("Shooter", 0).performClick();
            android.view.View start = primary(setup.sheet, setup.text(R.string.split_screen_start));
            assertTrue("a game from the PC's own list needs no second check", start.isEnabled());
            start.performClick();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            android.content.Intent first = org.robolectric.Shadows.shadowOf(setup.screen).getNextStartedActivity();
            assertNotNull(first);
            assertTrue(first.getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
            android.content.Intent second = first.getParcelableExtra(GameSplitSide.EXTRA_SECOND);
            assertTrue(second.getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
            assertEquals("the refreshed launch ID must replace cached ID 7", 17, second.getIntExtra(Game.EXTRA_APP_ID, 0));
        }
    }

    @Test
    @Config(shadows = FreshGames.class)
    public void aWakingPcMustConfirmTheSelectedGameBeforeTheCurrentStreamEnds() throws Exception {
        checkAfterWake(7, false);
        checkAfterWake(17, true);
    }

    @Test
    @Config(shadows = FreshGames.class)
    public void aWakingPcThatLostPairingClearsTheCachedGameAndExplainsWhy() throws Exception {
        try (Sleeper setup = new Sleeper(false)) {
            setup.beforeStart = () -> fail("the original stream must stay open");
            SplitScreenSetup.keepGames(setup.screen, pc("asleep"), "<?xml version=\"1.0\"?><root status_code=\"200\">"
                    + "<App><AppTitle>Shooter</AppTitle><ID>17</ID></App></root>");
            setup.pickIt();
            String game = setup.text(R.string.audio_haptics_scene_game);
            setup.find(game, 1).performClick();
            setup.find("Shooter", 0).performClick();
            assertEquals("Shooter", setup.find(game, 1).value().toString());
            android.view.View start = primary(setup.sheet, setup.text(R.string.split_screen_start));
            assertFalse(start.isEnabled());
            setup.pairing = com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED;
            setup.there = ComputerDetails.State.ONLINE;
            for (int i = 0; i < 50 && !start.isEnabled(); i++) setup.pass(1);
            assertEquals(setup.text(R.string.scut_not_paired), org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
            assertEquals(setup.text(R.string.split_screen_pick_game), setup.find(game, 1).value().toString());
            assertTrue("the cached selection no longer blocks setup", start.isEnabled());
            start.performClick();
            assertNull(org.robolectric.Shadows.shadowOf(setup.screen).getNextStartedActivity());
        }
    }

    private void checkAfterWake(int savedId, boolean unchanged) throws Exception {
        try (Sleeper setup = new Sleeper(false)) {
            java.util.concurrent.atomic.AtomicBoolean left = new java.util.concurrent.atomic.AtomicBoolean();
            setup.beforeStart = () -> left.set(true);
            SplitScreenSetup.keepGames(setup.screen, pc("asleep"), "<?xml version=\"1.0\"?><root status_code=\"200\">"
                    + "<App><AppTitle>Shooter</AppTitle><ID>" + savedId + "</ID></App></root>");
            setup.pickIt();
            String game = setup.text(R.string.audio_haptics_scene_game);
            setup.find(game, 1).performClick();
            setup.find("Shooter", 0).performClick();
            assertEquals("Shooter", setup.find(game, 1).value().toString());
            setup.there = ComputerDetails.State.ONLINE;
            android.view.View start = primary(setup.sheet, setup.text(R.string.split_screen_start));
            for (int i = 0; i < 50 && !start.isEnabled(); i++) setup.pass(1);
            assertTrue("the paired PC has answered", start.isEnabled());
            assertEquals("a different game with the same name must be picked again",
                    unchanged ? "Shooter" : setup.text(R.string.split_screen_pick_game), setup.find(game, 1).value().toString());
            assertFalse("a reply alone cannot leave the original stream", left.get());
            start.performClick();
            assertEquals("only a reconfirmed game can leave the original stream", unchanged, left.get());
            assertEquals(unchanged, org.robolectric.Shadows.shadowOf(setup.screen).getNextStartedActivity() != null);
        }
    }

    private static android.view.View primary(android.view.View view, String label) {
        if (view instanceof com.google.android.material.button.MaterialButton
                && label.contentEquals(((com.google.android.material.button.MaterialButton) view).getText())) return view;
        if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                android.view.View found = primary(group.getChildAt(i), label);
                if (found != null) return found;
            }
        }
        return null;
    }

    /** A PC whose page was never opened on this device: the setup reads its games itself, and keeps them. */
    @Test
    public void theGamesTheSetupReadAreThereForEveryPage() throws Exception {
        android.app.Application app = org.robolectric.RuntimeEnvironment.getApplication();
        ComputerDetails pc = pc("never-opened");
        assertNull(com.limelight.utils.ServerHelper.cachedAppList(app, pc));
        String raw = "<?xml version=\"1.0\"?><root status_code=\"200\">"
                + "<App><AppTitle>Racing</AppTitle><ID>7</ID></App></root>";
        assertEquals("Racing", SplitScreenSetup.keepGames(app, pc, raw).get(0).getAppName());
        assertEquals("Racing", SplitScreenSetup.gamesWhileWaking(app, pc).get(0).getAppName());
        pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.7", 47989);
        pc.state = ComputerDetails.State.OFFLINE;
        assertNotNull("an offline PC can retain an address", SplitScreenSetup.gamesWhileWaking(app, pc));
        pc.state = ComputerDetails.State.ONLINE;
        assertNull("an online PC must refresh stale launch IDs", SplitScreenSetup.gamesWhileWaking(app, pc));
        assertEquals(7, com.limelight.utils.ServerHelper.cachedAppList(app, pc("never-opened")).get(0).getAppId());
    }

    @Test
    public void aStickOrHatSteersTheOpenMenuOneDirectionAtATime() {
        assertEquals(0, SplitDialogInput.direction(0.3f, -0.4f));
        assertEquals(android.view.KeyEvent.KEYCODE_DPAD_UP, SplitDialogInput.direction(0.3f, -1f));
        assertEquals(android.view.KeyEvent.KEYCODE_DPAD_RIGHT, SplitDialogInput.direction(0.9f, 0.6f));
    }

    /** What a side's PC asks before its game starts comes before the selector, and both sides hear who asks. */
    @Test
    public void aSideThatAsksIsHeardByBothUntilItIsAnswered() throws Exception {
        android.os.IBinder binder = org.robolectric.Robolectric.buildService(SplitScreenService.class).create().get().onBind(null);
        android.os.Messenger service = new android.os.Messenger(binder);
        int[] heard = {-2, -2};
        for (int side = 0; side < 2; side++) {
            int at = side;
            android.os.Message hello = android.os.Message.obtain(null, SplitScreenService.MSG_HELLO, side, 0);
            hello.setData(new android.os.Bundle());
            hello.replyTo = new android.os.Messenger(new android.os.Handler(android.os.Looper.getMainLooper(), state -> {
                heard[at] = state.getData().getInt(SplitScreenService.KEY_ASKS, -2);
                return true;
            }));
            service.send(hello);
        }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        org.junit.Assert.assertArrayEquals(new int[] {SplitScreenService.NO_SIDE, SplitScreenService.NO_SIDE}, heard);
        int[][] steps = {{1, 1, 1}, {0, 1, 0}, {0, 0, 1}, {1, 0, SplitScreenService.NO_SIDE}};
        for (int[] step : steps) {
            service.send(android.os.Message.obtain(null, SplitScreenService.MSG_ASKS, step[0], step[1]));
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            org.junit.Assert.assertArrayEquals(new int[] {step[2], step[2]}, heard);
        }
    }

    /** Asked to show the Control Center, a side reconnects instead: the next one it opens is its own to drive. */
    @Test
    public void aSideMadeAgainDrivesTheNextControlCenterItOpens() throws Exception {
        android.os.Messenger service = new android.os.Messenger(
                org.robolectric.Robolectric.buildService(SplitScreenService.class).create().get().onBind(null));
        int[] heard = new int[2];
        android.os.Messenger sides = new android.os.Messenger(new android.os.Handler(android.os.Looper.getMainLooper(), state -> {
            if (state.what == SplitScreenService.MSG_STATE) {
                heard[0] = state.getData().getInt(SplitScreenService.KEY_PANEL);
                heard[1] = state.getData().getInt(SplitScreenService.KEY_DRIVER);
            }
            return true;
        }));
        int[][] steps = {{SplitScreenService.MSG_HELLO, 0, 0}, {SplitScreenService.MSG_HELLO, 1, 0},
                {SplitScreenService.MSG_PANEL, 1, 1}, {SplitScreenService.MSG_PANEL_SHOW, 0, 0},
                {SplitScreenService.MSG_HELLO, 0, 0}, {SplitScreenService.MSG_PANEL, 0, 1}};
        for (int[] step : steps) {
            android.os.Message message = android.os.Message.obtain(null, step[0], step[1], step[2]);
            message.setData(new android.os.Bundle());
            message.replyTo = sides;
            service.send(message);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        }
        org.junit.Assert.assertArrayEquals("shown on the first side, driven by it", new int[] {0, 0}, heard);
    }

    /** The saved PCs are a file: the stream's own thread never waits for them, and the menu learns of them after. */
    @Test
    public void theOtherPcsAreReadBesideTheStream() throws Exception {
        android.app.Application app = org.robolectric.RuntimeEnvironment.getApplication();
        com.limelight.computers.ComputerDatabaseManager database = new com.limelight.computers.ComputerDatabaseManager(app);
        ComputerDetails other = new ComputerDetails();
        other.uuid = "other-pc";
        other.name = "Other PC";
        other.serverCert = com.limelight.nativeapi.NativeApiFixtures.certificate();
        database.updateComputer(other);
        database.close();
        Game game = org.robolectric.Robolectric.buildActivity(Game.class, new Intent().putExtra(Game.EXTRA_PC_UUID, "this-pc")).get();
        GameMenuActions menu = new GameMenuActions(game);
        Thread reader = menu.readOtherPcs();
        assertFalse("not on the caller's thread", menu.anotherPcOffered());
        reader.join(10_000);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        assertTrue(menu.anotherPcOffered());
        assertNull("read once a stream", menu.readOtherPcs());
    }
}
