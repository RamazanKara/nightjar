package com.limelight.console;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.Intent;
import android.preference.PreferenceManager;

import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.utils.LaunchSource;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

import static org.junit.Assert.*;

/**
 * The automatic start's facts and guard on Android, backed directly by {@link NightjarJni#openPlayCall}.
 * The contract test holds {@link OpenPlayModel} to protocol/android/src/open_play_contract.json end-to-end.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class OpenPlayTest {
    private Context context;

    @Before
    public void setUp() {
        ConsoleRepository.resetForTests();
        context = org.robolectric.RuntimeEnvironment.getApplication();
        ConsoleRepository.recordLaunch(context, "pc", "Desk", 7, "Dota 2", "", 1);
    }

    @org.junit.After
    public void tearDown() {
        ConsoleRepository.resetForTests();
    }

    private static Intent launcher() {
        return new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
    }

    @Test
    public void armingIsOnDiskBeforeItReturns() {
        java.util.List<String> edits = new java.util.ArrayList<>();
        SharedPreferences real = context.getSharedPreferences("open_play", Context.MODE_PRIVATE);
        SharedPreferences.Editor editor = real.edit();
        java.lang.reflect.InvocationHandler editing = (self, method, args) -> {
            edits.add(method.getName());
            Object answer = method.invoke(editor, args);
            return answer == editor ? self : answer;
        };
        SharedPreferences watched = (SharedPreferences) java.lang.reflect.Proxy.newProxyInstance(getClass().getClassLoader(),
                new Class<?>[] {SharedPreferences.class}, (self, method, args) -> method.getName().equals("edit")
                        ? java.lang.reflect.Proxy.newProxyInstance(getClass().getClassLoader(),
                                new Class<?>[] {SharedPreferences.Editor.class}, editing)
                        : method.invoke(real, args));
        OpenPlay.arm(new android.content.ContextWrapper(context) {
            @Override public Context getApplicationContext() { return this; }
            @Override public SharedPreferences getSharedPreferences(String name, int mode) { return watched; }
        });
        assertTrue(edits.toString(), edits.contains("commit"));
        assertFalse(edits.toString(), edits.contains("apply"));
        assertTrue(OpenPlay.armed(context));
    }

    @Test
    public void theFactsOfEachWayInReachTheModel() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(OpenPlay.SETTING, "last").commit();
        assertNotNull(OpenPlay.atEntry(context, launcher(), false, true));

        assertNotNull("a TV launcher counts",
                OpenPlay.atEntry(context, new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LEANBACK_LAUNCHER), false, true));

        assertNull("the list of PCs asked for by the app itself",
                OpenPlay.atEntry(context, new Intent(Intent.ACTION_MAIN), false, true));

        assertNull("a link", OpenPlay.atEntry(context, new Intent(Intent.ACTION_VIEW), false, true));

        assertNull("a recreated Activity", OpenPlay.atEntry(context, launcher(), true, true));

        assertNull("a later screen of a running app", OpenPlay.atEntry(context, launcher(), false, false));

        assertNull("Recents",
                OpenPlay.atEntry(context, launcher().addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY), false, true));
    }

    @Test
    public void aCountdownOpensTheGamesPageForTheGameTheModelNamed() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(OpenPlay.SETTING, "last").commit();
        Intent page = OpenPlay.atEntry(context, launcher(), false, true);
        assertEquals("pc", page.getStringExtra(GameDetailActivity.EXTRA_HOST_UUID));
        assertEquals(7, page.getIntExtra(GameDetailActivity.EXTRA_APP_ID, 0));
        assertEquals("Dota 2", page.getStringExtra(GameDetailActivity.EXTRA_TITLE));
        assertEquals("Desk", page.getStringExtra(GameDetailActivity.EXTRA_HOST_NAME));
        assertTrue(page.getBooleanExtra(GameDetailActivity.EXTRA_OPEN_PLAY, false));
    }

    @Test
    public void aSkipSaysSoOnceAndClearsTheGuard() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(OpenPlay.SETTING, "last").commit();
        OpenPlay.arm(context);
        assertNull(OpenPlay.atEntry(context, launcher(), false, true));
        assertFalse(OpenPlay.armed(context));
        assertTrue(ShadowToast.getTextOfLatestToast(), ShadowToast.getTextOfLatestToast().contains("Dota 2"));
    }

    @Test
    public void aModelThatCannotAnswerStartsNothing() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(OpenPlay.SETTING, "last").commit();
        OpenPlay.arm(context);
        NightjarJni.forceUnavailableForTest(new UnsatisfiedLinkError("no call"));
        try {
            assertNull(OpenPlay.atEntry(context, launcher(), false, true));
            assertTrue("and the guard stands", OpenPlay.armed(context));
        } finally {
            NightjarJni.forceUnavailableForTest(null);
        }
    }

    @Test
    public void aStreamEndClearsTheGuardOnlyWhenTheModelSays() {
        OpenPlay.arm(context);
        OpenPlay.streamEnded(context, 4000, false);
        assertTrue(OpenPlay.armed(context));
        OpenPlay.streamEnded(context, 4000, true);
        assertFalse(OpenPlay.armed(context));
    }

    @Test
    public void aStreamsSourceSaysItWasAutomaticAlsoAfterAReconnect() {
        Intent start = LaunchSource.put(new Intent(), LaunchSource.OPEN_PLAY);
        assertTrue(OpenPlay.isAutoStart(start));
        assertTrue(OpenPlay.isAutoStart(LaunchSource.put(new Intent(), LaunchSource.again(LaunchSource.RECONNECT, start))));
        assertFalse(OpenPlay.isAutoStart(LaunchSource.put(new Intent(), LaunchSource.SHORTCUT)));
        assertFalse(OpenPlay.isAutoStart(new Intent()));
    }

    @Test
    public void theMenuChoiceSetsTheSettingAndTakingItBackReturnsToThePcs() throws Exception {
        android.content.SharedPreferences settings = PreferenceManager.getDefaultSharedPreferences(context);
        String choose = OpenPlay.menuLabel(context, "pc", 9);
        OpenPlay.toggle(context, "pc", "Desk", 9, "t-hades", "Hades");
        assertEquals("chosen", settings.getString(OpenPlay.SETTING, null));
        assertNotEquals(choose, OpenPlay.menuLabel(context, "pc", 9));
        assertEquals("another game still offers it", choose, OpenPlay.menuLabel(context, "pc", 10));

        assertEquals(9, OpenPlay.atEntry(context, launcher(), false, true).getIntExtra(GameDetailActivity.EXTRA_APP_ID, 0));

        OpenPlay.toggle(context, "pc", "Desk", 9, "t-hades", "Hades");
        assertEquals("pcs", settings.getString(OpenPlay.SETTING, null));
        assertEquals(choose, OpenPlay.menuLabel(context, "pc", 9));
    }

    @Test
    public void theMenuCanReactivatePlayniteAfterSwitchingToHome() {
        android.content.SharedPreferences settings = PreferenceManager.getDefaultSharedPreferences(context);
        String choose = OpenPlay.menuLabel(context, "pc", 15, "menu");
        OpenPlay.toggle(context, "pc", "Desk", 15, "menu", "Playnite (Fullscreen)");
        settings.edit().putString(OpenPlay.SETTING, "pcs").commit();
        assertEquals(choose, OpenPlay.menuLabel(context, "pc", 15, "menu"));
        OpenPlay.toggle(context, "pc", "Desk", 15, "menu", "Playnite (Fullscreen)");
        assertEquals("chosen", settings.getString(OpenPlay.SETTING, null));
        assertEquals(15, OpenPlay.atEntry(context, launcher(), false, true).getIntExtra(GameDetailActivity.EXTRA_APP_ID, 0));
    }

    @Test
    public void aChosenGameCarriesItsStableIdAndAnOlderSaveOpensWithout() {
        OpenPlay.toggle(context, "pc", "Desk", 9, "t-hades", "Hades");
        assertEquals("t-hades", OpenPlay.atEntry(context, launcher(), false, true).getStringExtra(GameDetailActivity.EXTRA_STABLE_ID));
        context.getSharedPreferences("open_play", android.content.Context.MODE_PRIVATE).edit()
                .putString("game", "{\"host\":\"pc\",\"host_name\":\"Desk\",\"app\":9,\"title\":\"Hades\"}").commit();
        assertEquals("", OpenPlay.atEntry(context, launcher(), false, true).getStringExtra(GameDetailActivity.EXTRA_STABLE_ID));
    }

    @Test
    public void theLastGameCarriesItsStableIdAndAnOlderEntryOpensWithout() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(OpenPlay.SETTING, "last").commit();
        assertEquals("older entry", "", OpenPlay.atEntry(context, launcher(), false, true).getStringExtra(GameDetailActivity.EXTRA_STABLE_ID));
        ConsoleRepository.recordLaunch(context, "pc", 8, "Hades", "t-hades", 2);
        assertEquals("t-hades", OpenPlay.atEntry(context, launcher(), false, true).getStringExtra(GameDetailActivity.EXTRA_STABLE_ID));
    }

    @Test
    public void removingThePcForgetsItsChosenGameOnly() {
        OpenPlay.toggle(context, "pc", "Desk", 9, "t-hades", "Hades");
        OpenPlay.forgetHost(context, "other");
        assertNotEquals(OpenPlay.menuLabel(context, "other", 9), OpenPlay.menuLabel(context, "pc", 9));
        OpenPlay.forgetHost(context, "pc");
        assertEquals(OpenPlay.menuLabel(context, "other", 9), OpenPlay.menuLabel(context, "pc", 9));
    }

    private static JSONArray contract() throws Exception {
        for (String path : new String[] {"../protocol/android/src/open_play_contract.json", "protocol/android/src/open_play_contract.json"}) {
            File file = new File(path);
            if (file.isFile()) return new JSONArray(new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8));
        }
        throw new AssertionError("open_play_contract.json not found from " + new File(".").getAbsolutePath());
    }

    /** Each decide request the model sends is the shared contract's, and it reads the answer there as meant. */
    @Test
    public void theModelSpeaksTheSharedContract() throws Exception {
        JSONArray cases = contract();
        for (int i = 0; i < cases.length(); i++) {
            JSONObject c = cases.getJSONObject(i);
            JSONObject request = c.getJSONObject("request");
            JSONObject ok = c.getJSONObject("response").getJSONObject("ok");
            switch (request.getString("op")) {
                case "decide":
                    OpenPlayModel.Decision d = OpenPlayModel.decide(request.getBoolean("first_screen"), request.getBoolean("launcher"),
                            request.getBoolean("restored"), request.getBoolean("from_recents"), request.getString("opens"),
                            request.getBoolean("has_last"), request.getBoolean("has_chosen"), request.getBoolean("armed"));
                    assertEquals(ok.getString("action"), d.action);
                    assertEquals(ok.isNull("game") ? null : ok.getString("game"), d.game);
                    assertEquals(ok.getBoolean("disarm"), d.disarm);
                    break;
                case "stream_end":
                    assertEquals(ok.getBoolean("disarm"), OpenPlayModel.streamEndDisarms(request.getLong("connected_ms"), request.getBoolean("left_by_player")));
                    break;
                case "timing":
                    assertArrayEquals(new long[] {ok.getLong("countdown_ms"), ok.getLong("settled_ms"),
                            ok.getLong("network_settle_ms")}, OpenPlayModel.timing());
                    break;
                // Settings' "When Nightjar opens" reads and writes the pair in Java, held here to the shared mapping.
                case "start_screen":
                    assertEquals(c.getString("name"), ok.getString("screen"), com.limelight.preferences.StartScreenChoice.fromSaved(
                            request.getString("open"), request.getBoolean("console_home")));
                    break;
                case "save_start_screen":
                    assertEquals(c.getString("name"), ok.getString("open"),
                            com.limelight.preferences.StartScreenChoice.openFor(request.getString("screen")));
                    assertEquals(c.getString("name"), ok.getBoolean("console_home"), com.limelight.preferences.StartScreenChoice
                            .consoleHomeFor(request.getString("screen"), request.getBoolean("console_home")));
                    break;
            default:
                fail("unknown op " + request);
            }
        }
    }

    /** The list of games is not even opened: an earlier version's list stays where it is until a screen needs it. */
    @Test
    public void aStartThatOpensNoGameDoesNotReadTheGamesPlayedLast() {
        ConsoleRepository.resetForTests();
        SharedPreferences earlier = context.getSharedPreferences("console_recents", Context.MODE_PRIVATE);
        earlier.edit().putString("recents", "[]").commit();
        assertNull(OpenPlay.atEntry(context, launcher(), false, true));
        assertTrue(earlier.contains("recents"));
    }
}
