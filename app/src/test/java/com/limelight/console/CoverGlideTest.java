package com.limelight.console;

import static com.limelight.console.HomeLibraryRowsTest.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.RectF;
import android.os.Build;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleRepository;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.GlPreferences;
import com.limelight.ui.Motion;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowChoreographer;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

/** A pressed cover glides into its game's page and back to its card, and nothing depends on it getting there. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class CoverGlideTest {
    private static final int FRAME_MS = 15;

    /** Home with one card, 60 dp from the start and 500 dp down. */
    public static class Home extends Activity {
        View card;
        CoverLoaders covers;

        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(R.style.AppTheme);
            super.onCreate(state);
            FrameLayout root = new FrameLayout(this);
            card = getLayoutInflater().inflate(R.layout.console_card_cover, root, false);
            float density = getResources().getDisplayMetrics().density;
            FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(Math.round(128 * density), -2, Gravity.TOP | Gravity.LEFT);
            at.leftMargin = Math.round(60 * density);
            at.topMargin = Math.round(500 * density);
            root.addView(card, at);
            setContentView(root);
            covers = new CoverLoaders(this, "test-device", 200);
        }

        @Override protected void onResume() {
            super.onResume();
            CoverGlide.arriveHome(this);
        }
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;
    private ConsoleRig rig;
    private ActivityController<Home> home;
    private ActivityController<GameDetailShellTest.Detail> page;
    private HomeModel.GameCard portal;
    private final ComputerDetails tower = nativeHost("tower", "Tower", true);

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        ShadowChoreographer.setPaused(true);
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(FRAME_MS));
        rig = new ConsoleRig(temporary.newFolder());
        portal = portal(null);
        home = Robolectric.buildActivity(Home.class).setup();
        show(portal);
        frames(3);
    }

    @After
    public void tearDown() {
        CoverGlide.forgetForTest();
        if (page != null) page.close();
        home.close();
        rig.close();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    /** The game as Home lists it; {@code hero} is where the PC has wide art, or null. */
    private HomeModel.GameCard portal(String hero) throws Exception {
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        String listed = game(1, "Portal", "steam", true, null);
        if (hero != null) listed = listed.substring(0, listed.length() - 1) + ",\"artwork\":{\"hero\":\"" + hero + "\"}}";
        rig.transport.reply("tower", "library", ok(library("t" + hero, listed)));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        return HomeModel.of(rig.repository.refresh(Collections.singletonList(tower)),
                new HashSet<>(Collections.singletonList("tower"))).allGames.get(0);
    }

    private void show(HomeModel.GameCard game) {
        CoverGlide.mark(home.get().card, game);
        ((ImageView) home.get().card.findViewById(R.id.console_cover)).setImageBitmap(Bitmap.createBitmap(200, 300, Bitmap.Config.ARGB_8888));
    }

    private static void frames(int count) {
        for (int i = 0; i < count; i++) shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(FRAME_MS));
    }

    private Intent press(HomeModel.GameCard game) {
        Home on = home.get();
        CoverGlide.pressed(on.card);
        GameOpener.open(new GameOpener.Screen() {
            @Override public Activity activity() { return on; }
            @Override public ConsoleRepository repository() { return rig.repository; }
            @Override public ComputerDetails host(String uuid) { return tower; }
            @Override public CoverLoaders covers() { return on.covers; }
            @Override public Class<? extends GameDetailActivity> detailActivity() { return GameDetailShellTest.Detail.class; }
            @Override public void onAdded() { }
            @Override public Set<String> adding() { return new HashSet<>(); }
        }, Runnable::run, game);
        return shadowOf(on).getNextStartedActivity();
    }

    private GameDetailShellTest.Detail open(Intent intent) {
        home.pause();
        page = Robolectric.buildActivity(GameDetailShellTest.Detail.class, intent).setup();
        return page.get();
    }

    private static RectF on(View view) {
        int[] at = new int[2];
        view.getLocationOnScreen(at);
        return new RectF(at[0], at[1], at[0] + view.getWidth(), at[1] + view.getHeight());
    }

    private View frame() {
        return home.get().card.findViewById(R.id.console_cover_frame);
    }

    private static GameStage stage(Activity page) {
        return page.findViewById(R.id.detail_stage);
    }

    private static void assertNear(RectF expected, RectF now) {
        String said = expected + " and " + now;
        assertEquals(said, expected.left, now.left, 2f);
        assertEquals(said, expected.top, now.top, 2f);
        assertEquals(said, expected.right, now.right, 2f);
        assertEquals(said, expected.bottom, now.bottom, 2f);
    }

    private void backHome() {
        page.get().finish();
        page.pause();
        home.resume();
    }

    @Test
    public void theCoverLeavesItsCardAndBecomesThePagesCover() {
        Intent intent = press(portal);
        assertEquals(R.anim.cover_page_in, shadowOf(home.get()).getPendingTransitionEnterAnimationResourceId());
        GameDetailShellTest.Detail opened = open(intent);
        assertTrue(CoverGlide.gliding());
        assertNear(on(frame()), CoverGlide.now());
        // The picture and the name are there before the PC is asked, and Play has its place.
        assertTrue(stage(opened).coverShown());
        assertTrue(stage(opened).art().shown().endsWith(":cover"));
        assertEquals("Portal", stage(opened).titleView().getText().toString());
        assertEquals("the page's own cover waits for it", 0f, stage(opened).cover().getTransitionAlpha(), 0f);

        frames(5);
        RectF between = CoverGlide.now();
        RectF end = on(stage(opened).cover());
        assertTrue(between + " is on the way to " + end, between.top < on(frame()).top - 4 && between.top > end.top);
        assertEquals("whole all the way", 1f, CoverGlide.strength(), 0f);
        frames(20);
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, stage(opened).cover().getTransitionAlpha(), 0f);
    }

    /** With wide art there is no cover on the page: it dissolves into the art. */
    @Test
    public void theCoverDissolvesIntoWideArt() throws Exception {
        HomeModel.GameCard wide = portal("/hero/1");
        show(wide);
        GameDetailShellTest.Detail opened = open(press(wide));
        assertTrue(CoverGlide.gliding());
        assertFalse(stage(opened).coverShown());
        assertEquals(1f, CoverGlide.strength(), 0f);
        frames(13);
        assertTrue("fades on its way: " + CoverGlide.strength(), CoverGlide.strength() < .5f);
        frames(12);
        assertFalse(CoverGlide.gliding());
    }

    @Test
    public void backTakesTheCoverToItsCard() {
        GameDetailShellTest.Detail opened = open(press(portal));
        frames(25);
        RectF left = on(stage(opened).cover());
        backHome();
        assertEquals(R.anim.cover_page_out, shadowOf(opened).getPendingTransitionExitAnimationResourceId());
        frames(1);
        assertTrue(CoverGlide.gliding());
        assertTrue(CoverGlide.now() + " left " + left, Math.abs(CoverGlide.now().top - left.top) < 60);
        assertEquals("the card waits for its cover", 0f, frame().getTransitionAlpha(), 0f);
        frames(25);
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, frame().getTransitionAlpha(), 0f);
    }

    /** Back pressed while the cover is still on its way: it turns round where it is. */
    @Test
    public void backOnTheWayTurnsRoundInPlace() {
        open(press(portal));
        frames(6);
        RectF at = CoverGlide.now();
        backHome();
        frames(1);
        assertTrue(CoverGlide.now() + " turned at " + at, Math.abs(CoverGlide.now().top - at.top) < 60);
        frames(25);
        assertEquals(1f, frame().getTransitionAlpha(), 0f);
    }

    /** The list was filled again meanwhile, and the card shows another game: the cover does not land on that one. */
    @Test
    public void aCardThatShowsAnotherGameNowGetsNoCover() {
        open(press(portal));
        frames(25);
        backHome();
        frames(4);
        assertTrue(CoverGlide.gliding());
        home.get().card.setTag(R.id.console_cover, "game:tower:2");
        frames(1);
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, frame().getTransitionAlpha(), 0f);
    }

    @Test
    public void aCardOutOfSightGetsNoCover() {
        open(press(portal));
        frames(25);
        home.get().card.setVisibility(View.GONE);
        backHome();
        frames(3);
        assertFalse(CoverGlide.gliding());
    }

    /** A stream or another screen in front ends it: no cover stays behind over the page. */
    @Test
    public void leavingTheScreenEndsIt() {
        GameDetailShellTest.Detail opened = open(press(portal));
        frames(3);
        page.pause();
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, stage(opened).cover().getTransitionAlpha(), 0f);
    }

    @Test
    public void reducedMotionOpensThePageAsItIs() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        GameDetailShellTest.Detail opened = open(press(portal));
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, stage(opened).cover().getTransitionAlpha(), 0f);
        backHome();
        frames(2);
        assertFalse(CoverGlide.gliding());
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aTelevisionKeepsItsCovers() {
        open(press(portal));
        assertFalse(CoverGlide.gliding());
    }

    @Test
    public void aGameThatIsNotInstalledOrHasNoPictureOpensAsBefore() {
        ImageView image = home.get().card.findViewById(R.id.console_cover);
        image.setColorFilter(ShelfAdapter.NOT_INSTALLED);
        assertFalse(CoverGlide.open(home.get(), portal, tower, home.get().covers));
        image.clearColorFilter();
        image.setImageDrawable(null);
        CoverGlide.pressed(home.get().card);
        assertFalse(CoverGlide.open(home.get(), portal, tower, home.get().covers));
        assertNull(CoverGlide.take(HomeAmbience.gameKey("tower", 1, "Portal")));
    }

    /** A page opened from a link, or by itself, has no card to come from or go to. */
    @Test
    public void aPageOpenedWithoutACardHasNoCoverToGiveBack() {
        open(new Intent(context, GameDetailShellTest.Detail.class).putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 1).putExtra(GameDetailActivity.EXTRA_TITLE, "Portal"));
        assertFalse(CoverGlide.gliding());
        assertFalse(page.get().coverGoesBack());
    }

    /** An automatic start closes the page itself: the stream comes up, and no cover glides under it. */
    @Test
    public void anAutomaticStartSendsNoCoverBack() {
        GameDetailShellTest.Detail opened = open(press(portal));
        frames(25);
        assertTrue(opened.coverGoesBack());
        ReflectionHelpers.setField(opened, "auto", GameDetailActivity.Auto.GOING);
        assertFalse("not while it starts by itself", opened.coverGoesBack());
        // Away by now, so no stream is started here.
        ComputerDetails away = new ComputerDetails(tower);
        away.state = ComputerDetails.State.OFFLINE;
        opened.play(new NvApp("Portal", 1, false), away);
        assertTrue(opened.isFinishing());
        page.pause();
        home.resume();
        frames(1);
        assertFalse(CoverGlide.gliding());
        assertEquals(1f, frame().getTransitionAlpha(), 0f);
    }

    /** A page that starts its game by itself keeps its cover, also when it came from a card. */
    @Test
    public void aPageThatStartsByItselfSendsNoCoverBack() {
        open(press(portal).putExtra(GameDetailActivity.EXTRA_OPEN_PLAY, true));
        assertFalse(page.get().coverGoesBack());
        page.close();
        open(new Intent(context, GameDetailShellTest.Detail.class).putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 1).putExtra(GameDetailActivity.EXTRA_TITLE, "Portal")
                .putExtra(GameDetailActivity.EXTRA_OPEN_PLAY, true));
        assertFalse(CoverGlide.gliding());
        assertFalse(page.get().coverGoesBack());
    }

    /** The page never came up: the cover's pictures are let go by themselves. */
    @Test
    public void aCoverNobodyTakesIsLetGo() {
        press(portal);
        assertNotNull(ReflectionHelpers.getStaticField(CoverGlide.class, "carried"));
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2));
        assertNull(ReflectionHelpers.getStaticField(CoverGlide.class, "carried"));
    }

    /** The stream ended on Home, past the page the card had opened; a link opens the game's page later. */
    @Test
    public void aLaterPageFromALinkGivesNoCoverForTheEarlierOne() {
        open(press(portal));
        frames(25);
        assertTrue(page.get().coverGoesBack());
        page.close();
        open(new Intent(context, GameDetailShellTest.Detail.class).putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 1).putExtra(GameDetailActivity.EXTRA_TITLE, "Portal"));
        assertFalse(page.get().coverGoesBack());
    }
}
