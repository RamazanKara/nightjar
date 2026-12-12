package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Intent;
import android.content.ServiceConnection;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Shader;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.TextView;

import androidx.recyclerview.widget.RecyclerView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.grid.assets.ScaledBitmap;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.BackdropView;
import com.limelight.ui.HeroStageView;
import com.limelight.ui.ScreenShots;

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
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.concurrent.Executor;

/**
 * Home's hero art on each form: on a phone the hero's words stand under the art at the foot of the window's top third, on a
 * handheld the art lies behind the whole hero, on a TV it is the focused card's; the art moves with the list and goes with
 * the hero, and is in the stage's light on all three. With {@code NIGHTJAR_PREVIEW_OUTPUT} set, each form is also drawn to
 * a file.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class HomeHeroStageTest {
    private static final String[] TITLES = {"Hollow Knight", "Outer Wilds", "Celeste", "Hades", "Disco Elysium", "Tunic",
            "Return of the Obra Dinn", "Stardew Valley", "Slay the Spire", "Dead Cells", "Inside", "Journey"};
    /** A host's cover as the loaders keep it in memory. */
    private static final int COVER_W = 300;
    private static final int COVER_H = 450;

    /** Home without the computer manager service. */
    public static class Home extends ConsoleHomeActivity {
        /** The real check would ask GitHub. */
        @Override protected void checkForUpdates() { }

        @Override protected void play(NvApp app, ComputerDetails computer, String source) { }

        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            return false;
        }
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private ConsoleRig rig;
    private CoverLoaders covers;

    @Before
    public void setUp() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
        rig = new ConsoleRig(temporary.newFolder());
    }

    @After
    public void tearDown() {
        if (covers != null) covers.release();
        HeroArtLoader.clearMemoryCache();
        GameInfo.keyPrefs(RuntimeEnvironment.getApplication()).edit().clear().commit();
        // The covers in memory are every screen's: the next test starts without this one's.
        new MemoryAssetLoader().clearCache();
        rig.close();
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private static void layOut(Home home) {
        View root = home.getWindow().getDecorView();
        int w = home.getResources().getDisplayMetrics().widthPixels;
        int h = home.getResources().getDisplayMetrics().heightPixels;
        root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, w, h);
        root.getViewTreeObserver().dispatchOnGlobalLayout();
    }

    /** Lays the screen out until what one pass asks of the next has been done. */
    private static void settle(Home home) {
        for (int i = 0; i < 3; i++) {
            layOut(home);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300));
        }
        layOut(home);
    }

    /** One PC with these games in its library, nothing running. */
    private RecyclerView show(Home home) throws Exception {
        return show(home, false);
    }

    private RecyclerView show(Home home, boolean wideArt) throws Exception {
        // The art is baked in the test's thread, so what a step asks for is there when the step is over.
        stage(home).setWorker(Runnable::run);
        ComputerDetails tower = nativeHost("tower", "Tower", true);
        tower.caps = HostCapabilities.UNKNOWN;
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ReflectionHelpers.setField(feed, "binder", new ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public String getUniqueId() { return null; }
            @Override public void waitForPollingStopped() { }
        });
        feed.update(tower);
        String[] listed = new String[TITLES.length];
        for (int i = 0; i < listed.length; i++) listed[i] = game("tower-g" + i, i + 1, TITLES[i], null, false);
        // A neighbour has a banner. The first card (Celeste) still only has its portrait cover.
        if (wideArt) listed[3] = listed[3].replace("\"artwork\":{", "\"artwork\":{\"hero\":\"/hero/4\",");
        rig.transport.reply("tower", "library", ok(library("r", listed)));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        ConsoleSnapshot snapshot = rig.repository.refresh(Collections.singletonList(nativeHost("tower", "Tower", true)));
        ReflectionHelpers.setField(home, "shownSnapshot", snapshot);
        HomeModel model = HomeModel.of(snapshot, new HashSet<>(Collections.singletonList("tower")));
        // Every game's cover is in memory, as after a load: the hero's cover, the shelves' covers, the backdrop and the art on
        // the stage are then what the screen itself makes of them, and one game's are one picture.
        MemoryAssetLoader memory = new MemoryAssetLoader();
        for (java.util.List<HomeModel.GameCard> cards : Arrays.asList(model.allGames, model.library, model.continuePlaying, model.favourites)) {
            for (HomeModel.GameCard card : cards) {
                memory.populateCache(new CachedAppAssetLoader.LoaderTuple(tower, CoverLoaders.appOf(card.title, card.appId, card.source)),
                        new ScaledBitmap(COVER_W, COVER_H, cover(card.title)));
            }
        }
        covers = new CoverLoaders(home, "unique", 120);
        ReflectionHelpers.setField(home, "covers", covers);
        // The backdrop's blur runs in the test's thread too.
        View backdrop = home.findViewById(R.id.home_backdrop);
        ReflectionHelpers.setField(backdrop, "executor", (Executor) Runnable::run);
        ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
        shelves.setCovers(covers);
        shelves.submit(model);
        home.findViewById(R.id.console_loading).setVisibility(View.GONE);
        settle(home);
        return home.findViewById(R.id.console_list);
    }

    private static HeroStageView stage(Home home) {
        BackdropView backdrop = home.findViewById(R.id.home_backdrop);
        View last = backdrop.getChildAt(backdrop.getChildCount() - 1);
        assertTrue("the art lies over the backdrop's own layers", last instanceof HeroStageView);
        return (HeroStageView) last;
    }

    /** Where the tab bar starts in the window: nothing of the page may be needed under it. */
    private static int dockTop(Home home, RecyclerView list) {
        View bar = home.findViewById(R.id.shell_bar);
        if (bar != null && bar.isShown() && bar.getHeight() > 0) return topOf(bar);
        return topOf(list) + list.getHeight() - list.getPaddingBottom();
    }

    /** Portrait Phone hero (unobstructed top hero art + 3-across Recently Played row) and next shelf fit above the dock. */
    private static void assertTheHeroAndHalfAShelfFit(Home home, RecyclerView list, boolean halfACover) {
        View item = list.getLayoutManager().findViewByPosition(0);
        View spacer = item.findViewById(R.id.hero_art_spacer);
        View head = item.findViewById(R.id.shelf_head);
        View cards = item.findViewById(R.id.shelf_cards);
        int dock = dockTop(home, list);
        assertNotNull(spacer);
        assertEquals("a cover-only row needs no empty banner", View.GONE, spacer.getVisibility());
        assertEquals("the first heading starts just below the top controls", topOf(item), topOf(head));
        assertTrue("Recently Played covers stand above the tab bar: " + (topOf(cards) + cards.getHeight()) + " of " + dock,
                topOf(cards) + cards.getHeight() <= dock);
        View shelf = list.getLayoutManager().findViewByPosition(1);
        assertNotNull("the first shelf is on screen", shelf);
        View heading = shelf.findViewById(R.id.shelf_title);
        View covers = shelf.findViewById(R.id.shelf_cards);
        assertNotNull(heading);
        assertNotNull(covers);
        assertTrue("its heading is above the tab bar: " + (topOf(heading) + heading.getHeight()) + " of " + dock,
                topOf(heading) + heading.getHeight() <= dock);
        if (!halfACover) return;
        View art = ((android.view.ViewGroup) covers).getChildAt(0).findViewById(R.id.console_cover_frame);
        assertNotNull("the shelf shows covers", art);
        int half = topOf(art) + art.getHeight() / 2;
        assertTrue("and so is the upper half of its covers: " + half + " of " + dock + " (art " + topOf(art) + "+" + art.getHeight() + ")",
                half <= dock);
    }

    private static int topOf(View view) {
        int[] at = new int[2];
        view.getLocationInWindow(at);
        return at[1];
    }

    /**
     * A game's cover, the size a host's cover is kept in memory: a picture in its upper part, so a preview shows what the
     * crop and the mask keep of it, in hues of the game's own.
     */
    private static Bitmap cover(String title) {
        // Celeste, which the previews' hero is about, keeps the hues the picture was drawn in.
        int game = Math.max(0, Arrays.asList(TITLES).indexOf(title));
        float turn = (game + TITLES.length - 2) % TITLES.length * (360f / TITLES.length);
        Bitmap cover = Bitmap.createBitmap(COVER_W, COVER_H, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(cover);
        canvas.scale(COVER_W / 400f, COVER_H / 600f);
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setShader(new LinearGradient(0, 0, 400, 600,
                new int[] {turned(0xFFF2A65A, turn), turned(0xFFB5446E, turn), turned(0xFF2B2D6E, turn)}, null, Shader.TileMode.CLAMP));
        canvas.drawRect(0, 0, 400, 600, paint);
        paint.setShader(null);
        paint.setColor(turned(0xFFFFF3D6, turn));
        canvas.drawCircle(250 - game % 3 * 50, 190, 70, paint);
        paint.setColor(turned(0xFF1B1B3A, turn));
        for (int i = 0; i < 6; i++) canvas.drawRect(i * 80 - 20, 330 - i * 14, i * 80 + 40, 600, paint);
        return cover;
    }

    private static int turned(int color, float degrees) {
        float[] hsv = new float[3];
        Color.colorToHSV(color, hsv);
        hsv[0] = (hsv[0] + degrees) % 360f;
        return Color.HSVToColor(hsv);
    }

    /** The game the hero of a phone or a handheld is about. */
    private static HomeModel.GameCard heroGame(RecyclerView list) {
        return (HomeModel.GameCard) list.getLayoutManager().findViewByPosition(0).getTag(HomeHeroStage.GAME);
    }

    /**
     * The fixture's covers are portraits (300x450), too narrow for the sharp stage: by the
     * screen's own path the stage stays empty and the backdrop's wash carries the game.
     */
    private static void assertNoSharpStageForPortraitCover(Home home, String title) {
        assertFalse("a portrait cover takes no sharp stage for " + title, stage(home).hasArt());
    }

    private static void capture(Home home, String name) throws Exception {
        File directory = ScreenShots.directory("hero");
        if (directory == null) return;
        ScreenShots.capture(home, home.getResources().getDisplayMetrics().widthPixels,
                home.getResources().getDisplayMetrics().heightPixels, new File(directory, name + ".png"));
    }

    @Test
    public void thePhonesRoomEndsTheWordsAtTheWindowsThirdWhileTheHeroStillFits() {
        // WORDS_FOOT is 0.41f: 41% of 900 is 369; from restTop 100 over words 80 -> 189 (clamped by listRoom - words - rest = 210).
        assertEquals("41% of 900 is 369: from 100, over words of 80", 189, HomeHeroStage.room(900, 100, 80, 470, 760));
        assertEquals("no more than leaves the row and peek in the list", 30, HomeHeroStage.room(1000, 100, 80, 340, 450));
        assertEquals("none in a window that is already full", 0, HomeHeroStage.room(640, 100, 80, 400, 450));
        assertEquals("none where the words already reach the foot", 0, HomeHeroStage.room(600, 300, 80, 100, 500));
    }

    @Test
    public void aBannerOnAnotherCardReservesSpaceAndScrollsWithTheRow() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home, true);
            View item = list.getLayoutManager().findViewByPosition(0);
            View spacer = item.findViewById(R.id.hero_art_spacer);
            assertEquals(View.VISIBLE, spacer.getVisibility());
            assertTrue(spacer.getHeight() > 0);
            int foot = topOf(spacer) + spacer.getHeight();
            assertTrue(foot <= Math.round(home.getWindow().getDecorView().getHeight() * 0.50f));
            assertEquals(foot, topOf(item.findViewById(R.id.shelf_head)));
            list.scrollBy(0, 120);
            assertEquals(-120f, stage(home).getTranslationY(), 0f);
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void aPhoneWithOnlyPortraitCoversStartsWithTheGames() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            View item = list.getLayoutManager().findViewByPosition(0);
            assertNotNull("the hero is the list's first item", item);
            Object game = item.getTag(HomeHeroStage.GAME);
            assertTrue("it says whose art the stage shows", game instanceof HomeModel.GameCard);
            assertTheHeroAndHalfAShelfFit(home, list, true);

            // Active Recently Played card reveals inline bold title + circular Rubylight Ruby quick-play button inside the card.
            RecyclerView cards = item.findViewById(R.id.shelf_cards);
            View firstCard = cards.getChildAt(0);
            assertNotNull("3-across Recently Played covers render directly under hero art", firstCard);
            assertEquals("active card shows inline bottom title scrim", View.VISIBLE,
                    firstCard.findViewById(R.id.hero_card_scrim).getVisibility());
            assertEquals(((HomeModel.GameCard) game).title,
                    ((TextView) firstCard.findViewById(R.id.hero_card_title)).getText().toString());
            assertEquals("active card shows circular Ruby quick-play button", View.VISIBLE,
                    firstCard.findViewById(R.id.hero_card_play).getVisibility());

            HeroStageView stage = stage(home);
            assertEquals(View.VISIBLE, stage.getVisibility());
            assertEquals("the backdrop lies in the window's corner", 0, topOf(home.findViewById(R.id.home_backdrop)));
            assertFalse("under the night's light words the art is the night's", stage.isDay());

            ImageView background = (ImageView) ((BackdropView) home.findViewById(R.id.home_backdrop)).getChildAt(0);
            assertNotNull("the first cover supplies the backdrop without a focus change", background.getDrawable());
            // Search hides the list: the art goes with it, and is back with it.
            list.setVisibility(View.INVISIBLE);
            settle(home);
            assertEquals(View.INVISIBLE, stage.getVisibility());
            list.setVisibility(View.VISIBLE);
            list.scrollToPosition(0);
            settle(home);
            assertEquals(View.VISIBLE, stage.getVisibility());
            assertEquals(0f, stage.getTranslationY(), 0f);

            assertNoSharpStageForPortraitCover(home, ((HomeModel.GameCard) game).title);
            capture(home, "home-phone-night");
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-xhdpi")
    public void aPhoneByDay() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            HeroStageView stage = stage(home);
            assertEquals(View.VISIBLE, stage.getVisibility());
            assertTrue("under the day's dark words the art is lifted, not held down", stage.isDay());
            assertNoSharpStageForPortraitCover(home, heroGame(list).title);
            capture(home, "home-phone-day");
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h800dp-port-night-xhdpi")
    public void onAUsualPhoneTheHeroAndTheFirstShelfsUpperHalfStandAboveTheTabBar() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            assertTheHeroAndHalfAShelfFit(home, list, true);
            View item = list.getLayoutManager().findViewByPosition(0);
            ViewGroup cards = item.findViewById(R.id.shelf_cards);
            assertTrue("3-across cover strip shows at least 3 visible covers", cards.getChildCount() >= 3);
            assertNoSharpStageForPortraitCover(home, heroGame(list).title);
            capture(home, "home-phone-360x800-night");
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h640dp-port-night-xhdpi")
    public void aSmallPhoneKeepsItsHeroInTheList() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            View item = list.getLayoutManager().findViewByPosition(0);
            View spacer = item.findViewById(R.id.hero_art_spacer);
            int room = list.getHeight() - list.getPaddingTop() - list.getPaddingBottom();
            assertTrue("hero fits cleanly within the list", spacer.getHeight() >= 0 && item.getHeight() <= room);
            assertTheHeroAndHalfAShelfFit(home, list, false);
            assertNoSharpStageForPortraitCover(home, heroGame(list).title);
            capture(home, "home-small-phone-night");
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w891dp-h411dp-land-night-xxhdpi")
    public void onAHandheldTheArtLiesBehindTheWholeHero() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            View item = list.getLayoutManager().findViewByPosition(0);
            assertNotNull(item);
            assertTrue(item.getTag(HomeHeroStage.GAME) instanceof HomeModel.GameCard);
            assertNotNull("the handheld's hero has the line too", item.findViewById(R.id.hero_line));
            HeroStageView stage = stage(home);
            assertEquals(View.VISIBLE, stage.getVisibility());
            View play = item.findViewById(R.id.hero_play);
            assertTrue("the art's view lies behind the whole hero, down to its buttons", stage.getHeight() >= topOf(play) + play.getHeight());
            assertFalse(stage.isDay());
            // The hero's own cover is the game's art as the shelves' covers are theirs, not an empty frame beside them.
            ImageView art = item.findViewById(R.id.hero_cover_image);
            assertEquals(View.VISIBLE, art.getVisibility());
            assertNotNull("the hero's cover shows the game's art", art.getDrawable());
            assertEquals("and no tile of a game without art", View.GONE, item.findViewById(R.id.hero_cover_text).getVisibility());
            ViewGroup shelf = list.getLayoutManager().findViewByPosition(1).findViewById(R.id.shelf_cards);
            ImageView shelfArt = shelf.getChildAt(0).findViewById(R.id.console_cover);
            assertNotNull("a shelf's cover shows its game's art too", shelfArt.getDrawable());
            assertNoSharpStageForPortraitCover(home, heroGame(list).title);
            capture(home, "home-handheld-night");
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvHomeUsesTheGamesSteamGridHeroAndIgnoresLateArtAfterFocusMoves() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        GameInfo previous = ReflectionHelpers.getStaticField(GameInfo.class, "instance");
        try {
            Home home = controller.get();
            show(home);
            ConsoleSnapshot snapshot = ReflectionHelpers.getField(home, "shownSnapshot");
            HomeModel model = HomeModel.of(snapshot, Collections.singleton("tower"));
            HomeModel.GameCard first = model.library.get(0);
            HomeModel.GameCard other = model.library.get(1);
            // Give the first game a separate SteamGridDB hero, as if its game page had just opened.
            GameInfo.Game game = GameInfo.Game.of(CoverLoaders.appOf(first.title, first.appId, first.source));
            String key = GameInfoModel.clean(game.name, game.gameId, game.storeSource, game.storeId).key;
            String url = "https://example.invalid/hero.png";
            File dir = temporary.newFolder();
            GameInfo info = new GameInfo(dir, request -> {
                throw new AssertionError("a cached hero needs no network");
            }, () -> GameInfo.keys(home), true);
            ReflectionHelpers.setStaticField(GameInfo.class, "instance", info);
            File image = new File(new File(dir, "img"), GameInfoModel.files(key + "-hero", url)[1]);
            Files.createDirectories(image.getParentFile().toPath());
            try (FileOutputStream stream = new FileOutputStream(image)) {
                assertTrue(Bitmap.createBitmap(640, 300, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, stream));
            }
            Files.write(new File(dir, GameInfoModel.files(key, null)[0]).toPath(),
                    new org.json.JSONObject().put("hero", url).toString().getBytes(StandardCharsets.UTF_8));
            GameInfo.keyPrefs(home).edit().putString(GameInfo.KEY_STEAMGRIDDB, "test").commit();
            assertEquals(image, GameInfo.get(home).cachedHero(game));
            ArrayList<Runnable> queued = new ArrayList<>();
            covers.heroArt().setTestHooks(queued::add, null);
            HomeAmbience ambience = ReflectionHelpers.getField(home, "ambience");
            ShelfAdapter.Item item = new ShelfAdapter.Item(first.key, first, null);
            ambience.refresh(item);
            assertTrue("focus must settle before fetching", queued.isEmpty());
            settle(home);
            assertEquals("Home requests wide art even with a portrait cover", 1, queued.size());
            assertEquals(first.key, ambience.current());
            ambience.refresh(new ShelfAdapter.Item(other.key, other, null));
            queued.remove(0).run();
            HostFeed feed = ReflectionHelpers.getField(home, "feed");
            assertNotNull("wide hero decoded", covers.heroArt().peek(feed.host(first.hostUuid),
                    CoverLoaders.appOf(first.title, first.appId, first.source), first.source));
            assertFalse("a late arrival cannot paint the next game", stage(home).hasArt());
            ambience.refresh(item);
            settle(home);
            assertTrue("returning to the same cover picks up the cached wide hero", stage(home).hasArt());
            ambience.clear();
            assertFalse("empty shelves clear the hero", stage(home).hasArt());
        } finally {
            ReflectionHelpers.setStaticField(GameInfo.class, "instance", previous);
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void onATvTheArtIsTheFocusedCardsAndTheNightsWhateverTheTheme() throws Exception {
        ActivityController<Home> controller = Robolectric.buildActivity(Home.class).setup().visible();
        try {
            Home home = controller.get();
            RecyclerView list = show(home);
            HeroStageView stage = stage(home);
            assertEquals("a TV's art is the focused card's, wherever the list is", View.VISIBLE, stage.getVisibility());

            // A key was used: the first card takes focus, and the hero says its name.
            Object root = ReflectionHelpers.callInstanceMethod(home.getWindow().getDecorView(), "getViewRootImpl");
            ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode", ReflectionHelpers.ClassParameter.from(boolean.class, false));
            ViewGroup row = (ViewGroup) list.getChildAt(0);
            RecyclerView cards = row.findViewById(R.id.shelf_cards);
            assertNotNull("a shelf of cards", cards);
            assertTrue(cards.getChildAt(0).requestFocus());
            settle(home);
            TextView title = home.findViewById(R.id.home_hero_title);
            assertTrue("the hero names the card", title.getText().length() > 0);
            assertFalse("the TV's hero is written in the light label colours: its art is the night's", stage.isDay());

            // The row's first cover lifts symmetrically about its middle (#267) so its focus ring clears both its
            // neighbor and the screen's overscan edge.
            View first = cards.getChildAt(0);
            View second = cards.getChildAt(1);
            assertEquals("card lifts from middle (#267)", first.getWidth() / 2f, first.getPivotX(), 0.5f);
            if (first.getScaleX() > 1f && second != null) {
                View frame0 = first.findViewById(R.id.console_cover_frame);
                View frame1 = second.findViewById(R.id.console_cover_frame);
                float outset = home.getResources().getDimension(R.dimen.glass_ring_gap)
                        + home.getResources().getDimension(R.dimen.glass_ring_width);
                float ringRight = first.getLeft() + first.getPivotX()
                        + (frame0.getRight() + outset - first.getPivotX()) * first.getScaleX();
                assertTrue("focused cover ring (" + ringRight + ") clears card 1 (" + (second.getLeft() + frame1.getLeft()) + ")",
                        ringRight < second.getLeft() + frame1.getLeft());
            }

            assertNoSharpStageForPortraitCover(home, title.getText().toString());
            capture(home, "home-tv-night");
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
