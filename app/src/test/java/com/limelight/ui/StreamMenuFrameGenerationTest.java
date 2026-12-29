package com.limelight.ui;

import static com.limelight.ui.ControlCenterTest.open;
import static com.limelight.ui.StreamMenu.Item.FRAME_GENERATION;
import static com.limelight.ui.StreamMenu.Item.GAME_FRAME_RATE;
import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.view.View;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativeFrameGeneration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.function.IntConsumer;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Generated frames on the Picture page: the switch, the game's own frame rate, and what the stream says about them. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamMenuFrameGenerationTest {
    private static final String BASES = "[0,30,60,90]";
    private static final String OFF = status(false, true, "off", 0, "[]", "");
    private static final String ON = status(true, true, "on", 60, BASES, "");
    private static final String STARTING = status(true, true, "starting", 60, BASES, "");
    private static final String NEXT_START = status(true, true, "next_start", 0, BASES, "");
    private static final String FAILED = status(false, true, "failed", 60, "[]", ",\"why\":\"closed\"");

    /** As {@code nightjar_protocol::native_api::frame_generation} answers. */
    private static String status(boolean on, boolean may, String note, int base, String bases, String more) {
        return NativeApiFixtures.ok("{\"shown\":true,\"on\":" + on + ",\"can_change\":" + may + ",\"note\":\"" + note
                + "\",\"target_fps\":120,\"half\":\"60\",\"base_fps\":" + base + ",\"bases\":" + bases + more + "}");
    }

    private final Context context = RuntimeEnvironment.getApplication();
    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();

    /** Runs what is due at once on the test's thread, keeps what waits, and what the stream would show. */
    private final class FakeHost implements StreamMenuFrameGeneration.Host {
        boolean offered = true;
        // The PC takes its time with everything.
        boolean slow;
        final List<String> said = new ArrayList<>();
        final ArrayDeque<Runnable> later = new ArrayDeque<>();
        CharSequence[] names;
        int current;
        IntConsumer picked;
        int refreshed;

        @Override public boolean offered() { return offered; }

        @Override public NativeApiClient client() {
            ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
            return new NativeApiClient(transport, HostEndpoint.of(host, "unique", NativeApiFixtures.crypto()));
        }

        @Override public boolean background(Runnable task, long delayMs) {
            if (delayMs == 0 && !slow) task.run();
            else later.add(task);
            return true;
        }

        @Override public void ui(Runnable task) { task.run(); }

        @Override public void say(CharSequence text) { said.add(text.toString()); }

        @Override public void refreshMenu() { refreshed++; }

        @Override public void pick(CharSequence title, CharSequence[] names, int current, IntConsumer picked) {
            this.names = names;
            this.current = current;
            this.picked = picked;
        }
    }

    private final FakeHost host = new FakeHost();
    private final StreamMenuFrameGeneration section = new StreamMenuFrameGeneration(context, host);

    @Before
    public void setUp() {
        ControlCenterTest.quietDevice();
        KnownCapabilities.clear();
    }

    @After
    public void tearDown() {
        KnownCapabilities.clear();
        ControlCenterTest.forgetDevice();
    }

    /** Generated frames that run, with a base rate to pick, for the tests of the whole menu. */
    static StreamMenuFrameGeneration running() {
        StreamMenuFrameGenerationTest pc = new StreamMenuFrameGenerationTest();
        pc.read(ON);
        return pc.section;
    }

    private void read(String answer) {
        transport.reply("pc", "session.frame_generation", answer);
        section.refresh();
    }

    private Boolean switchState(NvApp.Role role) {
        StreamMenu.Options options = StreamMenuTestSupport.options(StreamMenuTestSupport.nativeApiHost(), role);
        options.deviceFrameGeneration = false;
        options.frameGeneration = section;
        List<StreamMenu.Entry> entries = new ArrayList<>();
        StreamMenuFrameGeneration.addTo(entries, options);
        return entries.isEmpty() ? null : section.on();
    }

    @Test
    public void theSwitchShowsWhatThePcSaysAndSendsOnlyTheSwitchAndTheRate() {
        assertNull("nothing before the PC answers", switchState(NvApp.Role.STREAM));
        read(status(false, true, "off", 0, "[]", "").replace("\"shown\":true", "\"shown\":false"));
        assertNull("no game to generate frames for", switchState(NvApp.Role.STREAM));

        read(OFF);
        assertEquals(false, switchState(NvApp.Role.STREAM));
        assertNull("only the device playing its own game", switchState(NvApp.Role.REMOTE_MONITOR));

        transport.reply("pc", "session.frame_generation.set", ON);
        section.toggle();
        assertEquals(true, switchState(NvApp.Role.STREAM));

        section.chooseBase();
        assertArrayEquals(new String[] {"Half of the stream (60 fps)", "30 fps", "60 fps", "90 fps"},
                Arrays.stream(host.names).map(CharSequence::toString).toArray());
        assertEquals(2, host.current);
        int asked = transport.arguments.size();
        host.picked.accept(2);
        assertEquals("the rate it has already", asked, transport.arguments.size());
        host.picked.accept(3);
        host.picked.accept(0);
        transport.reply("pc", "session.frame_generation.set", OFF);
        section.toggle();
        assertEquals(false, switchState(NvApp.Role.STREAM));

        List<String> sent = new ArrayList<>(transport.arguments);
        sent.removeIf(String::isEmpty);
        assertEquals(Arrays.asList("{\"enabled\":true}", "{\"enabled\":true,\"base_fps\":90}", "{\"enabled\":true}",
                "{\"enabled\":false,\"base_fps\":60}"), sent);
        assertTrue(host.said.isEmpty());
    }

    private StreamMenu openSlider(Activity activity) throws Exception {
        activity.setTheme(R.style.StreamTheme);
        StreamMenu.Options state = ControlCenterTest.everything(NvApp.Role.STREAM);
        state.rateChange = state.rateChangeBitrate = true;
        state.bitrateModeChange = mode -> { };
        state.frameGeneration = section;
        StreamMenu menu = new StreamMenu(activity, () -> state, item -> { });
        menu.show();
        ControlCenterTest.layOut(activity, menu);
        menu.row(StreamMenu.Item.RATE_CHANGE).performClick();
        ControlCenterTest.layOut(activity, menu);
        return menu;
    }

    /** Beside the first page's slider the switch asks the PC at once, and Undo asks for what it was as the slider opened. */
    @Test @Config(sdk = 34, qualifiers = ControlCenterLineTest.PHONE) @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void theFirstPagesSliderHasTheSwitchAndUndoBringsItBack() throws Exception {
        read(OFF);
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = openSlider(controller.get());

            MaterialButton frames = menu.row(FRAME_GENERATION);
            List<MaterialButton> row = new ArrayList<>(menu.sheet().line().startTiles());
            row.addAll(menu.sheet().line().endTiles());
            assertEquals("Auto, the generated frames, Undo and Done", 4, row.size());
            assertEquals(frames, row.get(1));
            for (MaterialButton tile : row) assertEquals("in one row under the slider", row.get(0).getTop(), tile.getTop());
            MaterialButton undo = row.get(2);
            assertFalse(frames.isChecked());
            assertFalse("nothing to bring back yet", undo.isEnabled());

            transport.reply("pc", "session.frame_generation.set", ON);
            frames.performClick();
            assertTrue(frames.isChecked());
            assertTrue(undo.isEnabled());
            transport.reply("pc", "session.frame_generation.set", OFF);
            undo.performClick();
            assertFalse(frames.isChecked());
            assertFalse(undo.isEnabled());
            List<String> sent = new ArrayList<>(transport.arguments);
            sent.removeIf(String::isEmpty);
            assertEquals("each asked once", 2, sent.size());
            assertTrue(sent.toString(), sent.get(0).contains("\"enabled\":true") && sent.get(1).contains("\"enabled\":false"));

            // Undo before the PC has answered: the switch goes back at once and stays there.
            host.slow = true;
            frames.performClick();
            assertTrue(frames.isChecked());
            undo.performClick();
            assertFalse(frames.isChecked());
            assertFalse(undo.isEnabled());
            transport.reply("pc", "session.frame_generation.set", ON);
            host.later.remove().run();
            menu.refresh();
            assertFalse("the change lands after Undo", frames.isChecked());
            assertFalse(undo.isEnabled());
            transport.reply("pc", "session.frame_generation.set", OFF);
            host.later.remove().run();
            menu.refresh();
            assertFalse(frames.isChecked());
            host.slow = false;

            // A PC that does not let this device change it keeps the switch on its page, with why.
            menu.back();
            read(status(true, false, "on", 60, BASES, ""));
            menu.row(StreamMenu.Item.RATE_CHANGE).performClick();
            assertNull(menu.row(FRAME_GENERATION));
            menu.sheet().dismiss();
        }
    }

    /** The PC's answer to the switch, and the menu after it. */
    private void answer(StreamMenu menu, String status) {
        transport.reply("pc", "session.frame_generation.set", status);
        host.later.remove().run();
        menu.refresh();
    }

    /** The switch beside the slider is pressed while the PC still has to answer: each press counts, and the last one stays. */
    @Test @Config(sdk = 34, qualifiers = ControlCenterLineTest.PHONE) @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void theSwitchIsPressedAgainWhileUndoIsOnItsWay() throws Exception {
        read(OFF);
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            StreamMenu menu = openSlider(controller.get());
            MaterialButton frames = menu.row(FRAME_GENERATION), undo = menu.sheet().line().endTiles().get(0);
            host.slow = true;

            // On, Undo, on again: the first question asked for just that.
            frames.performClick();
            undo.performClick();
            assertFalse(frames.isChecked());
            frames.performClick();
            assertTrue("shown at once", frames.isChecked());
            assertTrue(undo.isEnabled());
            answer(menu, ON);
            assertTrue(frames.isChecked());
            assertEquals(1, sent().size());
            assertTrue("nothing more waits", host.later.isEmpty());

            // Undo itself is on its way: the switch goes out after it.
            undo.performClick();
            assertFalse(frames.isChecked());
            frames.performClick();
            assertTrue(frames.isChecked());
            assertTrue(undo.isEnabled());
            assertEquals("one at a time", 1, host.later.size());
            answer(menu, OFF);
            assertTrue("Undo lands, and what came after it is still shown", frames.isChecked());
            answer(menu, ON);
            assertTrue(frames.isChecked());
            assertTrue(host.later.isEmpty());

            // Pressed twice, it is what Undo asked for.
            undo.performClick();
            frames.performClick();
            frames.performClick();
            assertFalse(frames.isChecked());
            assertFalse(undo.isEnabled());
            answer(menu, OFF);
            assertFalse(frames.isChecked());
            assertTrue(host.later.isEmpty());

            // Without Undo between, too.
            frames.performClick();
            frames.performClick();
            assertFalse(frames.isChecked());
            answer(menu, ON);
            answer(menu, OFF);
            assertFalse(frames.isChecked());
            assertTrue(host.later.isEmpty());
            List<Boolean> asked = new ArrayList<>();
            for (String question : sent()) asked.add(question.contains("\"enabled\":true"));
            assertEquals(Arrays.asList(true, false, true, false, true, false), asked);
            assertTrue(host.said.isEmpty());
            menu.sheet().dismiss();
        }
    }

    private List<String> sent() {
        List<String> sent = new ArrayList<>(transport.arguments);
        sent.removeIf(String::isEmpty);
        return sent;
    }

    @Test
    public void undoCountsOverAChangeThePcHasNotAnsweredYet() {
        read(OFF);
        host.slow = true;
        section.toggle();
        assertTrue(section.on());
        section.setEnabled(false);
        assertFalse("shown at once", section.on());
        assertEquals("one at a time", 1, host.later.size());
        int refreshed = host.refreshed;
        transport.reply("pc", "session.frame_generation.set", ON);
        host.later.remove().run();
        assertFalse("the change lands after Undo", section.on());
        assertTrue(host.refreshed > refreshed);
        transport.reply("pc", "session.frame_generation.set", OFF);
        host.later.remove().run();
        assertFalse(section.on());
        assertEquals(2, sent().size());
        assertTrue(sent().toString(), sent().get(0).contains("\"enabled\":true") && sent().get(1).contains("\"enabled\":false"));
        assertTrue("nothing more waits", host.later.isEmpty());
        section.toggle();
        assertTrue("and the switch works on", section.on());
    }

    @Test
    public void anUndoTakenBackBeforeTheAnswerAsksForNothing() {
        read(OFF);
        host.slow = true;
        section.toggle();
        section.setEnabled(false);
        section.setEnabled(true);
        assertTrue(section.on());
        transport.reply("pc", "session.frame_generation.set", ON);
        host.later.remove().run();
        assertTrue(section.on());
        assertEquals(1, sent().size());
        assertTrue(host.later.isEmpty());
    }

    @Test
    public void undoGoesOutAlsoAfterAChangeWithoutAnAnswerAndEndsWithItsStream() {
        read(OFF);
        host.slow = true;
        section.toggle();
        section.setEnabled(false);
        // Nobody knows whether the PC did it.
        transport.reply("pc", "session.frame_generation.set", NativeApiFixtures.error("network", "timeout"));
        host.later.remove().run();
        transport.reply("pc", "session.frame_generation.set", OFF);
        host.later.remove().run();
        assertFalse(section.on());
        assertEquals(2, sent().size());

        section.toggle();
        section.setEnabled(false);
        section.reset();
        transport.reply("pc", "session.frame_generation.set", ON);
        host.later.remove().run();
        assertFalse("another stream's answer", section.shown());
        assertTrue("asks nothing of this one", host.later.isEmpty());
    }

    @Test
    public void aStartIsFollowedAndOneThatFailedIsSaidOnceAndStandsAtOff() {
        read(FAILED);
        assertTrue("failed long ago: the menu shows it, nothing pops up", host.said.isEmpty());

        transport.reply("pc", "session.frame_generation.set", STARTING);
        section.toggle();
        assertEquals(true, switchState(NvApp.Role.STREAM));
        transport.reply("pc", "session.frame_generation", STARTING);
        host.later.remove().run();
        assertEquals("asked again while it starts", 1, host.later.size());
        transport.reply("pc", "session.frame_generation", FAILED);
        host.later.remove().run();
        assertEquals(false, switchState(NvApp.Role.STREAM));
        assertEquals(Collections.singletonList(context.getString(R.string.frame_generation_failed)), host.said);
        assertTrue("and not after it ended", host.later.isEmpty());
        assertTrue(section.rowsKey(), section.rowsKey().contains(context.getString(R.string.frame_generation_closed)));

        // The stream ends while the PC is asked: what comes then is another stream's business.
        transport.reply("pc", "session.frame_generation.set", STARTING);
        section.toggle();
        section.reset();
        transport.reply("pc", "session.frame_generation", ON);
        host.later.remove().run();
        assertNull(switchState(NvApp.Role.STREAM));
    }

    @Test
    public void replacingTheGamesOwnFramesIsSaidBeforeItHappens() {
        String replaces = context.getString(R.string.frame_generation_replaces);
        read(OFF);
        assertFalse(section.rowsKey(), section.rowsKey().contains(replaces));
        read(status(false, true, "off", 0, "[]", ",\"replaces\":true"));
        assertEquals("said while the switch is off", replaces + "|", section.rowsKey());
        transport.reply("pc", "session.frame_generation.set", ON);
        section.toggle();
        assertFalse(section.rowsKey(), section.rowsKey().contains(replaces));
        read(status(false, true, "failed", 60, "[]", ",\"why\":\"closed\",\"replaces\":true"));
        String closed = context.getString(R.string.frame_generation_closed);
        assertTrue(section.rowsKey(), section.rowsKey().contains(closed + "\n" + replaces));
        for (String why : new String[] {"never_opened", "no_hotkey", "not_in_front"}) {
            read(FAILED.replace("closed", why));
            int id = context.getResources().getIdentifier("frame_generation_" + why, "string", context.getPackageName());
            assertTrue(why, section.rowsKey().contains(context.getString(id)));
        }
    }

    @Test
    public void withoutPermissionItSaysWhatToAllowAndSendsNothing() {
        read(status(true, false, "on", 60, BASES, ""));
        section.toggle();
        section.chooseBase();
        host.picked.accept(0);
        String allow = context.getString(R.string.frame_generation_not_allowed);
        assertEquals(Arrays.asList(allow, allow), host.said);
        assertEquals(Collections.singletonList("pc|session.frame_generation"), transport.calls);
        assertTrue(section.rowsKey(), section.rowsKey().contains(allow));

        // A refusal of the PC's is said too, and the switch stays as it was.
        read(OFF);
        transport.reply("pc", "session.frame_generation.set", NativeApiFixtures.error("network", "connection refused"));
        section.toggle();
        assertTrue(host.said.get(2), host.said.get(2).contains("connection refused"));
        assertEquals(false, switchState(NvApp.Role.STREAM));
    }

    @Test
    public void onlyAPcWithLosslessScalingIsAsked() throws Exception {
        host.offered = false;
        section.refresh();
        assertTrue(transport.calls.isEmpty());

        ComputerDetails pc = NativeApiFixtures.nativeHost("pc", "PC", true);
        assertFalse(NativeFrameGeneration.hostOffers(NativeApiFixtures.classicHost("sunshine", "Sunshine")));
        assertFalse(NativeFrameGeneration.hostOffers(pc));
        transport.reply("pc", "capabilities", NativeApiFixtures.ok("{\"api_version\":1,\"host\":{\"version\":\"8.1.0\","
                + "\"name\":\"PC\",\"unique_id\":\"U\"},\"features\":[\"session.frame_generation\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":true}}"));
        new NativeApiClient(transport, HostEndpoint.of(pc, "unique", NativeApiFixtures.crypto())).capabilities();
        assertTrue(NativeFrameGeneration.hostOffers(pc));
    }

    @Test
    public void picturePageHasTheUnifiedRowTheRateAndHowItStands() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = StreamMenuTestSupport.options(StreamMenuTestSupport.nativeApiHost(), NvApp.Role.STREAM);
            state.deviceFrameGeneration = false;
            state.frameGeneration = section;
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, state, chosen, null);
            assertNull(menu.reveal(FRAME_GENERATION));

            read(NEXT_START);
            menu.refresh();
            assertNotNull(menu.reveal(FRAME_GENERATION));
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            assertNotNull(menu.reveal(GAME_FRAME_RATE));
            menu.reveal(GAME_FRAME_RATE).performClick();
            menu.reveal(FRAME_GENERATION).performClick();
            assertEquals(Arrays.asList(GAME_FRAME_RATE, FRAME_GENERATION), chosen);

            read(OFF);
            menu.refresh();
            assertNotNull(menu.reveal(FRAME_GENERATION));
            assertNull("no rate to choose while it is off", menu.reveal(GAME_FRAME_RATE));

            // When This device is active, the device method sub-row shows and Game frame rate stays hidden.
            state.deviceFrameGeneration = true;
            state.deviceFrameGenerationChoice = com.limelight.preferences.FrameGenerationChoice.OWN;
            menu.refresh();
            assertNotNull(menu.reveal(FRAME_GENERATION));
            assertNotNull(menu.reveal(StreamMenu.Item.DEVICE_FRAME_GENERATION));
            assertNull("Game frame rate shows only when The PC is active", menu.reveal(GAME_FRAME_RATE));
            menu.sheet().dismiss();
        }
    }

    /** Half names the stream it is half of, under the row's name, whole on a narrow panel. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void halfOfTheStreamFitsAPhonesRow() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu.Options state = StreamMenuTestSupport.options(StreamMenuTestSupport.nativeApiHost(), NvApp.Role.STREAM);
            state.frameGeneration = section;
            read(status(true, true, "on", 0, BASES, ""));
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            assertNotNull(menu.reveal(FRAME_GENERATION));
            MenuRow row = (MenuRow) menu.reveal(GAME_FRAME_RATE);
            int width = Math.round(300 * activity.getResources().getDisplayMetrics().density);
            row.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.UNSPECIFIED);
            row.layout(0, 0, width, row.getMeasuredHeight());
            assertEquals(context.getString(R.string.frame_generation_base) + "\n" + context.getString(R.string.frame_generation_half, "60"),
                    row.getText().toString());
            for (int line = 0; line < row.getLayout().getLineCount(); line++) assertEquals(0, row.getLayout().getEllipsisCount(line));
            assertEquals(2, row.getLayout().getLineCount());
            menu.sheet().dismiss();
        }
    }

    /** The desktop and the TV say the same: their words come from the policy itself. */
    @Test
    public void androidSaysWhatThePolicySays() throws Exception {
        File policy = new File("../protocol/policy/src/frame_generation.rs");
        String source = new String(Files.readAllBytes(policy.toPath()), StandardCharsets.UTF_8);
        Matcher words = Pattern.compile("= w\\(\\s*\"(\\w+)\",\\s*\"([^\"]+)\",?\\s*\\)").matcher(source);
        int seen = 0;
        while (words.find()) {
            seen++;
            // Off stands on the switch itself.
            if (words.group(1).equals("off")) continue;
            int id = context.getResources().getIdentifier("frame_generation_" + words.group(1), "string", context.getPackageName());
            assertTrue("no string for " + words.group(1), id != 0);
            assertEquals(words.group(2), context.getResources().getText(id).toString().replaceAll("%1\\$[sd]", "{}"));
        }
        assertEquals(19, seen);
    }
}
