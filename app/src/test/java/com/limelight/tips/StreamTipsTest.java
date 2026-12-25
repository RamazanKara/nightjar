package com.limelight.tips;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.net.IpPrefix;
import android.net.RouteInfo;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.ContextThemeWrapper;
import android.view.View;
import android.widget.TextView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.console.HomeShellTest;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.TipSettings;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.net.InetAddress;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** Stream tips on this device: the file, the place's marks, the one setting a tip writes and takes back, and the card. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class StreamTipsTest {
    private static final String PC = "pc-1";
    private Context context;
    private long now;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        clear();
    }

    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        HostStreamProfile.reset(context, PC);
        TipBook.delete(context);
        StreamTips.failed(false);
    }

    /** The contract's four streams and the tip they lead to: 40 instead of 20 Mbps. */
    private TipCalls.Tip tipOnShow() throws Exception {
        JSONArray calls = TipCallsTest.contract().getJSONArray("calls");
        for (int i = 0; ; i++) {
            JSONObject request = calls.getJSONObject(i).getJSONObject("request");
            now = request.getLong("now");
            if ("show".equals(request.getString("do"))) {
                return TipBook.show(context, TipCallsTest.here(request.getJSONObject("here")), now);
            }
            assertTrue(TipBook.add(context, request.getJSONObject("record"),
                    new TipBook.LastPc(PC, Collections.singletonList("hevc"), false), now));
        }
    }

    /** Kept in the file: Undo and a missed promise find it days later. */
    private TipSettings.Undo undo() {
        return TipSettings.Undo.of(TipBook.replaced(context));
    }

    private void savePc() {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = PC;
        pc.name = "Tower";
        ComputerDatabaseManager saved = new ComputerDatabaseManager(context);
        try {
            assertTrue(saved.updateComputer(pc));
        } finally {
            saved.close();
        }
    }

    private Integer ownBitrate() {
        HostStreamProfile own = HostStreamProfile.load(context, PC);
        return own == null ? null : own.bitrate;
    }

    @Test
    public void undoPutsBackNoValueWhereThereWasNone() throws Exception {
        TipCalls.Tip tip = tipOnShow();
        assertEquals(StreamTips.Taken.DONE, StreamTips.take(context, tip, now));
        assertEquals(40_000, (int) ownBitrate());
        assertTrue(StreamTips.undo(context, undo(), now));
        assertNull("the PC follows the main settings again", HostStreamProfile.load(context, PC));
        assertNull(TipBook.replaced(context));
    }

    @Test
    public void undoPutsBackTheValueThatStoodThereAndLeavesTheOthers() throws Exception {
        HostStreamProfile own = new HostStreamProfile();
        own.bitrate = 20_500;
        own.hdr = true;
        own.save(context, PC);
        assertEquals(StreamTips.Taken.DONE, StreamTips.take(context, tipOnShow(), now));
        assertEquals(40_000, (int) ownBitrate());
        assertTrue(StreamTips.undo(context, undo(), now));
        assertEquals(20_500, (int) ownBitrate());
        assertEquals(true, HostStreamProfile.load(context, PC).hdr);
    }

    @Test
    public void aLaterChangeByHandOutlivesTheUndo() throws Exception {
        assertEquals(StreamTips.Taken.DONE, StreamTips.take(context, tipOnShow(), now));
        TipSettings.Undo undo = undo();
        HostStreamProfile own = HostStreamProfile.load(context, PC);
        own.bitrate = 33_000;
        own.save(context, PC);
        assertNull("nothing to undo any more", StreamTips.find(context, now));
        assertTrue(StreamTips.undo(context, undo, now));
        assertEquals(33_000, (int) ownBitrate());
    }

    @Test
    public void theChangeIsSaidUntilItIsClosedOrUndoneAlsoAfterAStreamOrARestart() throws Exception {
        savePc();
        TipCalls.Tip tip = tipOnShow();
        assertEquals(StreamTips.Taken.DONE, StreamTips.take(context, tip, now));
        JSONObject stream = TipCallsTest.contract().getJSONArray("calls").getJSONObject(3).getJSONObject("request").getJSONObject("record");
        stream.getJSONObject("setup").put("bitrate_kbps", 40_000);
        assertTrue(TipBook.add(context, stream.put("ended", now + 60), null, now + 60));
        StreamTips.Shown said = StreamTips.find(context, now + 60);
        assertEquals("40 Mbps is now set for Tower.", new TipText(context).made(said));
        assertNotNull(said.undo);
        TipBook.close(context);
        assertNull(StreamTips.find(context, now + 60));
        assertNotNull("the check goes on", TipBook.checking(context, now + 60));
        assertNotNull("and its way back is kept", undo());
    }

    @Test
    public void lookingForATipDoesNotCountAsShowingIt() throws Exception {
        JSONObject here = null;
        JSONArray calls = TipCallsTest.contract().getJSONArray("calls");
        for (int i = 0; here == null; i++) {
            JSONObject request = calls.getJSONObject(i).getJSONObject("request");
            now = request.getLong("now");
            if (request.has("record")) TipBook.add(context, request.getJSONObject("record"), null, now);
            here = request.optJSONObject("here");
        }
        TipCalls.Tip tip = TipBook.peek(context, TipCallsTest.here(here), now);
        assertFalse("not seen, not answered", TipBook.answer(context, tip.id, TipCalls.ACCEPT, now));
    }

    @Test
    public void everyKindOfChangeReachesItsOwnValue() {
        for (Object[] change : new Object[][] {{"codec", "av1", "v2;codec=FORCE_AV1"}, {"frame_rate", 90, "v2;refresh=9000"},
                {"pacing", "capped", "v2;pacing=cap-fps"}, {"hdr", false, "v2;hdr=false"}}) {
            TipSettings.Undo undo = TipSettings.apply(context, PC, new TipCalls.Change((String) change[0], null, change[1]));
            assertNotNull(undo);
            assertEquals(change[2], context.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).getString(PC, null));
            assertTrue(TipSettings.restore(context, undo));
        }
        assertNull("a newer version's change", TipSettings.apply(context, PC, new TipCalls.Change("sound", 1, 2)));
        assertNull("nothing to set", TipSettings.apply(context, PC, new TipCalls.Change("router", null, null)));
        assertNull(HostStreamProfile.load(context, PC));
    }

    @Test
    public void anAnswerThatNoLongerCountsWritesNothing() throws Exception {
        TipCalls.Tip tip = tipOnShow();
        assertTrue(TipBook.answer(context, tip.id, TipCalls.DISMISS, now));
        assertEquals(StreamTips.Taken.GONE, StreamTips.take(context, tip, now));
        assertNull(HostStreamProfile.load(context, PC));
    }

    @Test
    public void turningTheSettingOffDeletesTheFileAndKeepsItAway() throws Exception {
        TipCalls.Tip tip = tipOnShow();
        assertTrue(TipBook.file(context).exists());
        assertTrue("not where Android's backup looks", TipBook.file(context).getParentFile().equals(context.getNoBackupFilesDir()));
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(TipBook.SETTING, false).commit();
        assertFalse("a stream that ended after it", TipBook.add(context, new JSONObject(), null, now));
        assertFalse(TipBook.file(context).exists());
        assertNull(TipBook.lastPc(context));
        assertEquals(StreamTips.Taken.GONE, StreamTips.take(context, tip, now));
        assertFalse(TipBook.file(context).exists());
    }

    @Test
    public void onlyTheComparedSettingsChangeTheirMark() {
        String before = TipSettings.mark(PreferenceConfiguration.readPreferences(context));
        assertEquals(before, TipSettings.mark(PreferenceConfiguration.readPreferences(context)));
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_enable_mic", true).commit();
        assertEquals(before, TipSettings.mark(PreferenceConfiguration.readPreferences(context)));
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString("video_format", "forceav1").commit();
        assertNotEquals(before, TipSettings.mark(PreferenceConfiguration.readPreferences(context)));
    }

    /** The parts as 8.1.3 wrote them: with another list no tip measured before the update is about these settings. */
    @Test
    public void whatWasMeasuredBeforeFrameGenerationStillCounts() {
        PreferenceConfiguration c = PreferenceConfiguration.readPreferences(context);
        assertEquals(TipCalls.mark("settings", String.valueOf(c.videoFormat),
                c.resolutionFollowsScreen ? "screen" : c.width + "x" + c.height, c.fps + "/" + c.launchRefreshRateX100,
                c.automaticBitrate ? "auto" : String.valueOf(c.bitrate), String.valueOf(c.mobileBitrateLimit),
                TipSettings.pacing(c), String.valueOf(c.lowLatencyReleaseMode), String.valueOf(c.reduceRefreshRate),
                c.enableHdr + "/" + c.hdrFormat + "/" + c.enableSdr10Bit + "/" + c.enableYuv444,
                c.autoBitrate + "/" + c.keepBitrate, String.valueOf(c.adaptiveQualityMode),
                String.valueOf(c.thermalProtection), String.valueOf(c.vulkanRender), String.valueOf(c.frameWarp),
                String.valueOf(c.upscalingMode)), TipSettings.mark(c));
        String off = TipSettings.mark(c);
        c.frameGeneration = com.limelight.preferences.FrameGenerationChoice.AUTOMATIC;
        assertNotEquals(off, TipSettings.mark(c));
    }

    private static RouteInfo route(String prefix, int length, String gateway) throws Exception {
        IpPrefix destination = ReflectionHelpers.callConstructor(IpPrefix.class,
                ClassParameter.from(InetAddress.class, InetAddress.getByName(prefix)), ClassParameter.from(int.class, length));
        return ReflectionHelpers.callConstructor(RouteInfo.class, ClassParameter.from(IpPrefix.class, destination),
                ClassParameter.from(InetAddress.class, InetAddress.getByName(gateway == null ? "0.0.0.0" : gateway)),
                ClassParameter.from(String.class, "wlan0"));
    }

    private static TipPlace.Candidate wifi(boolean vpn, List<RouteInfo> routes) {
        return new TipPlace.Candidate(true, vpn, true, false, false, false, routes);
    }

    @Test
    public void theSameNetworkHasTheSameMarkAndNoAddressInIt() throws Exception {
        InetAddress pc = InetAddress.getByName("192.0.2.20");
        RouteInfo local = route("192.0.2.0", 24, null), router = route("0.0.0.0", 0, "192.0.2.1");
        TipPlace.Way home = TipPlace.way(Collections.singletonList(wifi(false, Arrays.asList(local, router))), pc);
        assertEquals("wifi", home.link);
        assertEquals("the order of the routes says nothing", home,
                TipPlace.way(Collections.singletonList(wifi(false, Arrays.asList(router, local))), pc));
        assertEquals("another PC there", home, TipPlace.way(Collections.singletonList(wifi(false,
                Arrays.asList(local, router))), InetAddress.getByName("192.0.2.30")));
        assertNotEquals("another router", home, TipPlace.way(Collections.singletonList(wifi(false,
                Arrays.asList(route("198.51.100.0", 24, null), route("0.0.0.0", 0, "198.51.100.1")))), pc));

        TipPlace.Candidate tunnel = new TipPlace.Candidate(true, true, true, false, false, false,
                Collections.singletonList(route("192.0.2.0", 24, null)));
        TipPlace.Candidate away = new TipPlace.Candidate(false, false, true, false, false, false,
                Arrays.asList(route("198.51.100.0", 24, null), route("0.0.0.0", 0, "198.51.100.1")));
        assertNotEquals("the same PC over a VPN", home, TipPlace.way(Arrays.asList(away, tunnel), pc));

        String place = TipPlace.json(PC, home, "external:Living room TV", "c2.vendor.hevc.decoder").toString();
        for (String secret : new String[] {"192.0.2", "Living", "vendor"}) assertFalse(place, place.contains(secret));
        assertNull("no way to it", TipPlace.way(Collections.emptyList(), pc));
    }

    @Test
    public void theWordsAreThePlayersWithTheRightValues() throws Exception {
        TipCalls.Tip tip = tipOnShow();
        TipText text = new TipText(context);
        assertEquals("Your Wi-Fi carries 60 Mbps without loss. You use 20 Mbps.", text.sentence(tip));
        assertEquals("Try 40 Mbps", text.change(tip));
        assertEquals("No thanks", text.leave(tip));
        String why = text.why(StreamTips.Shown.tip(tip, "Tower", null, ""));
        assertTrue(why, why.startsWith("20 Mbps · Streams: 4 · 120 min\nDecoded in 5 ms\nPictures lost in 0 % of the seconds"));
        assertTrue(why, why.contains("streams from Tower."));

        JSONArray calls = TipCallsTest.contract().getJSONArray("calls");
        TipCalls.Tip router = TipCalls.tip(calls.getJSONObject(calls.length() - 2).getJSONObject("response"));
        assertTrue(text.sentence(router).contains("every 5 seconds"));
        assertEquals("A fixed Wi-Fi channel in the router’s settings may stop this.", text.hint(router));
        assertEquals("Got it", text.change(router));
        assertNull("one button", text.leave(router));
        why = text.why(StreamTips.Shown.tip(router, "Tower", null, ""));
        assertTrue(why, why.startsWith("Seen in streams: 4 of 5\n"));
        assertFalse("nothing changes", why.contains("next stream"));
    }

    private static String text(View card, int id) {
        return ((TextView) card.findViewById(id)).getText().toString();
    }

    /** The stream tips' thread and what it posts are through. */
    private static void settle() throws Exception {
        for (int i = 0; i < 2; i++) {
            CountDownLatch through = new CountDownLatch(1);
            StreamTips.run(through::countDown);
            assertTrue(through.await(20, TimeUnit.SECONDS));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
        }
    }

    /** A change that Home can speak of, found before Home opens. */
    private void changed() throws Exception {
        savePc();
        assertEquals(StreamTips.Taken.DONE, StreamTips.take(context, tipOnShow(), now));
        StreamTips.prepare(context, null);
        settle();
    }

    @Test
    public void homeSaysWhatWasSetWhenItOpensAndUntilItIsClosed() throws Exception {
        changed();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        try {
            HomeShellTest.Home home = controller.get();
            TipCard card = home.findViewById(R.id.stream_tip_card);
            assertEquals("there from the first picture on", View.VISIBLE, card.getVisibility());
            assertEquals("40 Mbps is now set for Tower.", text(card, R.id.stream_tip_sentence));
            assertEquals("Undo", text(card, R.id.stream_tip_main));
            assertEquals(View.GONE, card.findViewById(R.id.stream_tip_why).getVisibility());

            StreamTips.failed(true);
            controller.pause().stop().start().resume();
            assertEquals("not after a stream that failed", View.GONE, card.getVisibility());
            StreamTips.failed(false);
            settle();
            controller.pause().stop().start().resume();
            assertEquals(View.VISIBLE, card.getVisibility());

            card.findViewById(R.id.stream_tip_leave).performClick();
            assertEquals(View.GONE, card.getVisibility());
            settle();
            controller.pause().stop().start().resume();
            assertEquals("closed", View.GONE, card.getVisibility());
            assertEquals(40_000, (int) ownBitrate());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void whatIsFoundWhileGamesAreThereWaitsForTheNextTime() throws Exception {
        changed();
        TipCard card = (TipCard) View.inflate(new ContextThemeWrapper(context, R.style.AppTheme), R.layout.view_stream_tip, null);
        boolean[] blank = {false};
        card.attach(new TipCard.Page() {
            @Override public boolean hasRoom() { return true; }
            @Override public boolean blank() { return blank[0]; }
            @Override public void changed() { }
            @Override public void takeFocus() { }
        });
        StreamTips.failed(true);
        card.resume();
        StreamTips.failed(false);
        settle();
        assertEquals("it would push the games down", View.GONE, card.getVisibility());
        card.pause();
        card.resume();
        assertEquals("the page was there all the time", View.GONE, card.getVisibility());
        blank[0] = true;
        settle();
        assertEquals("nothing there to push down", View.VISIBLE, card.getVisibility());
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvTheCardStandsOverTheArtAndMovesNothing() throws Exception {
        changed();
        ActivityController<HomeShellTest.Home> controller = Robolectric.buildActivity(HomeShellTest.Home.class).setup().visible();
        try {
            HomeShellTest.Home home = controller.get();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            View list = home.findViewById(R.id.console_list), card = home.findViewById(R.id.stream_tip_card);
            int half = home.getWindow().getDecorView().getWidth() / 2, top = list.getTop();
            // The stage's words have at most the other half.
            assertTrue(card.getLeft() + " of " + half, card.getHeight() > 0 && card.getLeft() >= half);
            assertTrue(card.findViewById(R.id.stream_tip_leave).isFocusable());
            card.findViewById(R.id.stream_tip_leave).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(View.GONE, card.getVisibility());
            assertEquals(top, list.getTop());
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
