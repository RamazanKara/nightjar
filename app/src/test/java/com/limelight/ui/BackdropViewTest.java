package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNotSame;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import android.animation.AnimatorSet;
import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
import android.preference.PreferenceManager;
import android.provider.Settings;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

import java.util.concurrent.TimeUnit;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 30, application = Application.class)
public class BackdropViewTest {
    private ActivityController<UiNavigationTest.Screen> controller;
    private BackdropView backdrop;

    @Before
    public void attach() {
        Settings.Global.putFloat(RuntimeEnvironment.getApplication().getContentResolver(),
                Settings.Global.ANIMATOR_DURATION_SCALE, 1f);
        org.robolectric.util.ReflectionHelpers.callStaticMethod(android.animation.ValueAnimator.class, "setDurationScale",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(float.class, 1f));
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
        BackdropView.clearHandoff();
        controller = Robolectric.buildActivity(UiNavigationTest.Screen.class).setup().visible();
        backdrop = new BackdropView(controller.get());
        backdrop.setWorker(Runnable::run);
        controller.get().addContentView(backdrop, new FrameLayout.LayoutParams(1920, 1080));
    }

    @After
    public void detach() {
        controller.close();
    }

    private static void pass(long ms) {
        ShadowLooper.idleMainLooper(ms, TimeUnit.MILLISECONDS);
    }

    private static Bitmap cover() {
        return cover(0xFF336699);
    }

    private static Bitmap cover(int color) {
        Bitmap bitmap = Bitmap.createBitmap(30, 45, Bitmap.Config.ARGB_8888);
        bitmap.eraseColor(color);
        return bitmap;
    }

    private ImageView back() {
        return (ImageView) backdrop.getChildAt(0);
    }

    private ImageView front() {
        return (ImageView) backdrop.getChildAt(1);
    }

    private void layOut() {
        backdrop.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        backdrop.layout(0, 0, 1920, 1080);
    }

    @Test
    public void theFadeIsBakedSoNoFullScreenGradientIsBlendedOnEachFrame() {
        layOut();
        backdrop.setFade(0xFF000000, new float[] {0f, 1f}, new float[] {0f, 1f});
        Bitmap[] toGlass = new Bitmap[1];
        backdrop.setAmbientListener((bitmap, animate) -> toGlass[0] = bitmap);
        backdrop.focus("a", cover(), false);
        pass(1000);

        assertFalse(backdrop.paintsFade());
        Bitmap showing = ((BitmapDrawable) back().getDrawable()).getBitmap();
        int w = showing.getWidth();
        int h = showing.getHeight();
        assertTrue("the foot of the bitmap has the canvas in it", brightness(showing.getPixel(w / 2, h - 1)) < brightness(showing.getPixel(w / 2, 0)) / 4);
        assertEquals("glass samples the ambient itself, as before", brightness(toGlass[0].getPixel(w / 2, 0)), brightness(toGlass[0].getPixel(w / 2, h - 1)), 4);
    }

    private static int brightness(int color) {
        return (color >> 16 & 0xFF) + (color >> 8 & 0xFF) + (color & 0xFF);
    }

    @Test
    public void aGameWithNoArtGivesTheAmbientItsTilesGradientNotThePlainCanvas() {
        layOut();
        backdrop.setCanvasColor(0xFF000000);
        Bitmap[] toGlass = new Bitmap[1];
        backdrop.setAmbientListener((bitmap, animate) -> toGlass[0] = bitmap);
        backdrop.focus("tile", null, true, "Lunar Base", false);
        pass(1000);
        int w = toGlass[0].getWidth();
        assertTrue("the gradient reached the ambient", brightness(toGlass[0].getPixel(w / 2, 0)) > 60);

        // A PC or an All tile asks with no title: the canvas, as before.
        toGlass[0] = null;
        backdrop.focus("host", null, true, false);
        pass(1000);
        assertEquals(0, brightness(toGlass[0].getPixel(w / 2, 0)));
    }

    @Test
    public void aWindowThatTurnsBakesTheShownGameAgainForItsShape() {
        layOut();
        Bitmap[] toGlass = new Bitmap[1];
        backdrop.setAmbientListener((bitmap, animate) -> toGlass[0] = bitmap);
        backdrop.setBake(false, true);
        backdrop.focus("a", cover(), false);
        pass(1000);
        assertTrue("tall for a portrait window", toGlass[0].getHeight() > toGlass[0].getWidth());
        backdrop.setBake(false, false);
        pass(1000);
        assertTrue("wide once the window turned", toGlass[0].getWidth() > toGlass[0].getHeight());
    }

    @Test
    public void aDimStaysOverTheArtAloneSoTheFadeIsPaintedThen() {
        layOut();
        backdrop.setFade(0xFF000000, new float[] {0f, 1f}, new float[] {0f, 1f});
        backdrop.setDim(0.85f);
        backdrop.focus("a", cover(), false);
        pass(1000);
        assertTrue(backdrop.paintsFade());
    }

    @Test
    public void aSizeUnknownAtTheBakeIsPaintedAndBakedOnceKnown() {
        BackdropView unsized = new BackdropView(controller.get());
        unsized.setWorker(Runnable::run);
        unsized.setFade(0xFF000000, new float[] {0f, 1f}, new float[] {0f, 1f});
        unsized.focus("a", cover(), false);
        pass(1000);
        assertTrue("no size yet: painted, so it is never missing", unsized.paintsFade());
        unsized.layout(0, 0, 1920, 1080);
        assertFalse(unsized.paintsFade());
    }

    @Test
    public void aResizeDuringTheBakeRebakesTheFadeForTheNewSize() {
        // Unattached, so no window layout pass re-sizes it back (see aSizeUnknownAtTheBake...).
        BackdropView resized = new BackdropView(controller.get());
        resized.setFade(0xFF000000, new float[] {0f, 1f}, new float[] {0f, 1f});
        // Hold the bake on the worker, as a slow blur would, and resize under it.
        java.util.List<Runnable> bakes = new java.util.ArrayList<>();
        resized.setWorker(bakes::add);
        resized.layout(0, 0, 1920, 1080);
        resized.focus("a", cover(), false);
        pass(1000);
        assertEquals(1, bakes.size());
        resized.layout(0, 0, 1920, 540);
        for (Runnable bake : bakes) bake.run();
        pass(1000);

        assertFalse(resized.paintsFade());
        Object shown = org.robolectric.util.ReflectionHelpers.getField(resized, "shown");
        assertNotNull(shown);
        assertEquals(1920, (int) org.robolectric.util.ReflectionHelpers.getField(shown, "forWidth"));
        assertEquals(540, (int) org.robolectric.util.ReflectionHelpers.getField(shown, "forHeight"));
    }

    @Test
    public void aResizeDuringAnInterruptedFadeDoesNotCacheThePreviousGameUnderTheNewGamesKey() {
        layOut();
        Bitmap coverA = cover();
        Bitmap coverB = cover(0xFFFF0000);
        Bitmap coverC = cover(0xFF00FF00);
        Bitmap[] ambient = new Bitmap[1];
        backdrop.setAmbientListener((bitmap, animate) -> ambient[0] = bitmap);
        backdrop.focus("a", coverA, false);
        pass(1000);
        assertNotNull(ambient[0]);

        backdrop.focus("b", coverB, false);
        pass(1000);
        Bitmap bRaw = ambient[0];
        assertNotNull(bRaw);
        int newHeight = backdrop.getHeight() + 70;
        // Robolectric's idle runs a started fade to its end inside the pass that
        // starts it, so put B back in flight as display() left it: its cached
        // bake as incoming under a live transition. The window then changes
        // size under it: onSizeChanged skips a live transition, so B's bake
        // stays sized for the old window.
        android.util.LruCache<String, Object> cache =
                org.robolectric.util.ReflectionHelpers.getField(backdrop, "cache");
        Object bBaked = cache.snapshot().get("b@" + System.identityHashCode(coverB));
        assertNotNull(bBaked);
        org.robolectric.util.ReflectionHelpers.setField(backdrop, "incoming", bBaked);
        org.robolectric.util.ReflectionHelpers.setField(backdrop, "transition", new AnimatorSet());
        controller.get().getWindow().setLayout(1920, newHeight);
        pass(20);
        assertEquals(newHeight, backdrop.getHeight());

        // Asking for C interrupts B's fade: committing B at the new size must
        // not cache B's picture under C's key.
        backdrop.focus("c", coverC, false);
        pass(1000);
        Bitmap cRaw = ambient[0];
        assertNotNull(cRaw);
        assertNotSame(bRaw, cRaw);

        backdrop.focus("a", coverA, false);
        pass(1000);
        backdrop.focus("c", coverC, false);
        pass(1000);
        assertSame("C shown again is C's bake, not the interrupted B committed under its key",
                cRaw, ambient[0]);
    }

    @Test
    public void theNextScreenAdoptsTheAmbientWithoutThisScreensFade() {
        layOut();
        backdrop.setFade(0xFF000000, new float[] {0f, 1f}, new float[] {0f, 1f});
        Bitmap[] raw = new Bitmap[1];
        backdrop.setAmbientListener((bitmap, animate) -> raw[0] = bitmap);
        backdrop.focus("a", cover(), false);
        pass(1000);

        BackdropView next = new BackdropView(controller.get());
        assertTrue(next.adopt("a"));
        assertSame(raw[0], ((BitmapDrawable) ((ImageView) next.getChildAt(0)).getDrawable()).getBitmap());
    }

    @Test
    public void aHeldKeyChangesTheBackdropForItsFirstPressAndOnceMoreAtTheEnd() {
        Bitmap[] covers = {cover(), cover(), cover()};
        // The first press is not a fast one: it settles on its own game, as a single tap would.
        backdrop.focus("game0", covers[0], false);
        // Android starts repeating a held key after about 400 ms.
        pass(400);
        assertEquals(1, backdrop.changeCount());
        for (int key = 1; key < 30; key++) {
            // The repeat comes about every 30 ms and asks for the game the selection is on now.
            backdrop.focus("game" + key, covers[key % covers.length], true);
            pass(30);
            assertEquals("nothing changes while the keys keep coming", 1, backdrop.changeCount());
        }
        pass(BackdropView.FAST_SETTLE_MS + 100);
        pass(BackdropView.FIRST_FADE_MS + 50);
        assertEquals("at most two changes for the whole press: its start and its end", 2, backdrop.changeCount());
    }

    @Test
    public void aCoverStillLoadingKeepsTheBackdropAndOnlyAGameWithoutArtGetsTheCanvas() {
        backdrop.focus("a", cover(), false);
        pass(1000);
        Bitmap shown = ((BitmapDrawable) back().getDrawable()).getBitmap();
        assertEquals(1, backdrop.changeCount());

        backdrop.focus("b", null, false, false);
        pass(1000);
        assertEquals("not loaded yet: nothing changes", 1, backdrop.changeCount());
        assertSame(shown, ((BitmapDrawable) back().getDrawable()).getBitmap());

        backdrop.focus("b", cover(), false, false);
        pass(1000);
        assertEquals("the cover arrived", 2, backdrop.changeCount());

        backdrop.focus("c", null, true, false);
        pass(1000);
        assertEquals("a game with no art gets the canvas", 3, backdrop.changeCount());
    }

    @Test
    public void aBakeForAnEarlierGameDoesNotLandOnceTheShownGameIsSelectedAgain() {
        Bitmap coverA = cover();
        backdrop.focus("a", coverA, false);
        pass(1000);
        Bitmap shown = ((BitmapDrawable) back().getDrawable()).getBitmap();
        assertEquals(1, backdrop.changeCount());

        java.util.List<Runnable> bakes = new java.util.ArrayList<>();
        backdrop.setWorker(bakes::add);
        backdrop.focus("b", cover(), false);
        pass(1000);
        assertEquals("b is being baked", 1, bakes.size());
        backdrop.focus("a", coverA, false);
        pass(1000);

        for (Runnable bake : bakes) bake.run();
        pass(1000);
        assertEquals("b's bake landed late", 1, backdrop.changeCount());
        assertSame(shown, ((BitmapDrawable) back().getDrawable()).getBitmap());
    }

    @Test
    public void aSinglePressChangesItAfterTheShortSettle() {
        backdrop.focus("a", cover(), false);
        pass(BackdropView.SETTLE_MS - 10);
        assertEquals(0, backdrop.changeCount());
        pass(20);
        assertEquals(1, backdrop.changeCount());
    }

    @Test
    public void theSameGameAskedForAgainDoesNotChangeIt() {
        Bitmap cover = cover();
        backdrop.focus("a", cover, false);
        pass(1000);
        backdrop.focus("a", cover, false);
        pass(1000);
        assertEquals(1, backdrop.changeCount());
    }

    // Robolectric's paused looper does not tick view animators, so the fade itself is checked on a
    // device (frame sequences in the design shots); here the hand-over of the two layers is.
    @Test
    public void aChangeEndsWithTheNewBackdropAtRestOnTheBackLayer() {
        assertNotNull("attached to a window", backdrop.getWindowToken());
        assertEquals(false, Motion.reduced(controller.get()));
        backdrop.focus("a", cover(), false);
        pass(1000);
        assertEquals("the first one is at rest on the back layer", View.GONE, front().getVisibility());
        assertNotNull(back().getDrawable());
        Bitmap first = ((BitmapDrawable) back().getDrawable()).getBitmap();

        backdrop.focus("b", cover(), false);
        pass(BackdropView.SETTLE_MS + BackdropView.FADE_MS + 100);
        assertEquals("the fade is over: the front layer is free", View.GONE, front().getVisibility());
        assertNull(front().getDrawable());
        assertEquals(1f, front().getScaleX(), 0f);
        assertTrue(back().getDrawable() instanceof BitmapDrawable);
        assertTrue("the new one rests in place of the old", ((BitmapDrawable) back().getDrawable()).getBitmap() != first);
        assertEquals(2, backdrop.changeCount());
    }

    @Test
    public void aChangeCutShortStillEndsOnTheLastGame() {
        backdrop.focus("a", cover(), false);
        pass(1000);
        backdrop.focus("b", cover(), false);
        pass(BackdropView.SETTLE_MS + 60);
        backdrop.focus("c", cover(), false);
        pass(BackdropView.SETTLE_MS + 5);
        pass(1000);
        assertEquals(3, backdrop.changeCount());
        assertEquals(View.GONE, front().getVisibility());
        assertNull(front().getDrawable());
        assertNotNull(back().getDrawable());
    }

    @Test
    public void withReducedMotionTheNewBackdropIsThereAtOnce() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        backdrop.focus("a", cover(), false);
        pass(BackdropView.SETTLE_MS + 5);
        assertEquals(1, backdrop.changeCount());
        assertNotNull(back().getDrawable());
        assertEquals("no front layer, no fade", View.GONE, front().getVisibility());
        backdrop.focus("b", cover(), false);
        pass(BackdropView.SETTLE_MS + 5);
        assertEquals(2, backdrop.changeCount());
        assertEquals(View.GONE, front().getVisibility());
        assertEquals(1f, front().getScaleX(), 0f);
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-xhdpi")
    public void theBackdropFillsTheWindowWhateverPaddingItsParentsAdd() {
        FrameLayout content = controller.get().findViewById(android.R.id.content);
        content.setPadding(120, 80, 120, 80);
        View decor = controller.get().getWindow().getDecorView();
        int width = decor.getResources().getDisplayMetrics().widthPixels;
        int height = decor.getResources().getDisplayMetrics().heightPixels;
        for (int pass = 0; pass < 2; pass++) {
            decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, width, height);
        }
        int[] at = new int[2];
        backdrop.getLocationInWindow(at);
        assertEquals(0, at[0]);
        assertEquals(0, at[1]);
        assertEquals(width, backdrop.getWidth());
        assertEquals(height, backdrop.getHeight());
    }

    @Test
    public void theWindowCanLetGoOfItsBackgroundOnceTheBackdropCoversIt() {
        int[] covered = {0};
        backdrop.setOnCovered(() -> covered[0]++);
        backdrop.focus("a", cover(), false);
        pass(SETTLE_AND_FADE);
        backdrop.focus("b", cover(), false);
        pass(SETTLE_AND_FADE);
        assertEquals("told once", 1, covered[0]);
    }

    /** A second screen's backdrop in the same window, as a game's page over Home has. */
    private BackdropView nextScreen() {
        BackdropView next = new BackdropView(controller.get());
        next.setWorker(Runnable::run);
        controller.get().addContentView(next, new FrameLayout.LayoutParams(1920, 1080));
        return next;
    }

    @Test
    public void theGamesPageOpensOnTheBackdropHomeShowedForItWithNoChange() {
        Bitmap cover = cover();
        backdrop.focus("game:pc:2", cover, false);
        pass(SETTLE_AND_FADE);
        Bitmap homes = ((BitmapDrawable) back().getDrawable()).getBitmap();

        BackdropView page = nextScreen();
        int[] covered = {0};
        page.setOnCovered(() -> covered[0]++);
        assertTrue(page.adopt("game:pc:2"));
        ImageView pageBack = (ImageView) page.getChildAt(0);
        assertSame("the same picture, at once", homes, ((BitmapDrawable) pageBack.getDrawable()).getBitmap());
        assertEquals("it covers the window from the start", 1, covered[0]);
        // The page then asks for its game's backdrop with the cover it loaded, which is Home's: nothing changes.
        page.focus("game:pc:2", cover, false);
        pass(SETTLE_AND_FADE);
        assertEquals(0, page.changeCount());
        assertSame(homes, ((BitmapDrawable) pageBack.getDrawable()).getBitmap());
    }

    @Test
    public void anotherGamesBackdropIsNotAdopted() {
        backdrop.focus("game:pc:12", cover(), false);
        pass(SETTLE_AND_FADE);
        BackdropView page = nextScreen();
        assertEquals("game 1 is not game 12", false, page.adopt("game:pc:1"));
        assertNull(((ImageView) page.getChildAt(0)).getDrawable());
        // It fades in its own game's backdrop instead.
        page.focus("game:pc:1", cover(), false);
        pass(SETTLE_AND_FADE);
        assertEquals(1, page.changeCount());
    }

    private static final long SETTLE_AND_FADE = BackdropView.SETTLE_MS + BackdropView.FADE_MS + 100;
}
