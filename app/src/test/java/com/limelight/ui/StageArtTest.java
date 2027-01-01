package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNotSame;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.HardwareRenderer;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RenderNode;
import android.media.Image;
import android.media.ImageReader;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;
import android.widget.TextView;

import androidx.core.graphics.ColorUtils;

import com.limelight.R;
import com.limelight.console.GameStage;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.time.Duration;

/**
 * The stage's art under its words: whatever picture a game brings, its title reads at 7:1 and the lines around it at 4.5:1, the
 * picture itself stays bright where no words stand, and a change of game cross-fades.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class)
public class StageArtTest {
    private static int pictures;

    @Test public void theSameCoverHasDifferentSideFillsInSquareAndWideFrames() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            PosterImageView poster = new PosterImageView(controller.get());
            Bitmap cover = Bitmap.createBitmap(100, 150, Bitmap.Config.ARGB_8888);
            poster.setScaleType(android.widget.ImageView.ScaleType.CENTER_CROP);
            poster.setImageBitmap(cover);
            poster.showWhole();
            Canvas output = new Canvas(Bitmap.createBitmap(180, 100, Bitmap.Config.ARGB_8888));
            for (int width : new int[]{100, 180, 100}) {
                poster.layout(0, 0, width, 100);
                poster.draw(output);
            }
            java.util.Map<Bitmap, ?> cache = org.robolectric.util.ReflectionHelpers.getStaticField(PosterImageView.class, "BEHIND");
            assertEquals(2, ((java.util.Map<?, ?>) cache.get(cover)).size());
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h430dp-port-night-xhdpi")
    public void showcaseKeepsTheWholePhoneBarLegibleOnWhite() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            StageArt art = new StageArt(controller.get());
            art.fillPage();
            art.setTopInset(72);
            art.layout(0, 0, 824, 860);
            android.graphics.Paint top = org.robolectric.util.ReflectionHelpers.getField(art, "topScrim");
            Bitmap ground = plain(Color.WHITE);
            new Canvas(ground).drawRect(0, 0, 640, 360, top);
            for (int y = 72; y < 168; y++) {
                int background = ground.getPixel(320, y);
                assertTrue("quiet text at " + y, ColorUtils.calculateContrast(0xffc7c7cf, background) >= 4.5);
                assertTrue("icons at " + y, ColorUtils.calculateContrast(Color.WHITE, background) >= 3);
            }
        }
    }

    @org.junit.Before
    public void setUp() {
        // Another test may have left the system's animations off.
        android.provider.Settings.Global.putFloat(RuntimeEnvironment.getApplication().getContentResolver(),
                android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f);
        org.robolectric.util.ReflectionHelpers.callStaticMethod(android.animation.ValueAnimator.class, "setDurationScale",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(float.class, 1f));
    }

    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private static Bitmap plain(int color) {
        Bitmap art = Bitmap.createBitmap(640, 360, Bitmap.Config.ARGB_8888);
        art.eraseColor(color);
        return art;
    }

    private static GameStage stage(Activity activity) {
        GameStage stage = new GameStage(activity);
        activity.setContentView(stage);
        stage.setTitle("The Legend of Heroes: Trails through Daybreak");
        stage.setStatus("Running on Living-room PC", R.attr.glassOk);
        stage.setFacts("Steam · Role-playing · 2024", 0);
        float density = activity.getResources().getDisplayMetrics().density;
        stage.place(0, Math.round(24 * density), 0, Math.round(80 * density), 0);
        layOut(stage);
        return stage;
    }

    private static void layOut(GameStage stage) {
        stage.measure(View.MeasureSpec.makeMeasureSpec(stage.getResources().getDisplayMetrics().widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        stage.layout(0, 0, stage.getMeasuredWidth(), stage.getMeasuredHeight());
    }

    /** Shows {@code art} as wide art and waits for its blur, which is baked on a thread of its own. */
    private static void show(GameStage stage, Bitmap art, boolean animate) throws Exception {
        Bitmap before = drawn(stage);
        Object last = layer(stage);
        stage.art().show("test:" + ++pictures, art, null, "Game", animate);
        for (int i = 0; i < 400 && (layer(stage) == last || animate && before.sameAs(drawn(stage))); i++) {
            Thread.sleep(5);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(animate ? 16 : 1));
        }
        assertTrue("in time", layer(stage) != last && stage.art().hasPicture());
    }

    private static Object layer(GameStage stage) {
        return org.robolectric.util.ReflectionHelpers.getField(stage.art(), "now");
    }

    /** The stage without its words: what they stand on. */
    private static Bitmap drawn(GameStage stage) {
        for (int id : new int[] {R.id.hero_title, R.id.stage_status, R.id.hero_line}) stage.findViewById(id).setAlpha(0f);
        Bitmap out = Bitmap.createBitmap(stage.getWidth(), stage.getHeight(), Bitmap.Config.ARGB_8888);
        out.eraseColor(com.google.android.material.color.MaterialColors.getColor(stage, R.attr.glassCanvas) | 0xFF000000);
        stage.draw(new Canvas(out));
        return out;
    }

    private static void assertReads(String look, GameStage stage, Bitmap ground, int id, double least) {
        TextView words = stage.findViewById(id);
        assertTrue(words.isShown() && words.getWidth() > 0);
        Rect at = new Rect(0, 0, words.getWidth(), words.getHeight());
        stage.offsetDescendantRectToMyCoords(words, at);
        double worst = 21;
        for (int y = at.top; y < at.bottom; y += 3) {
            for (int x = at.left; x < at.right; x += 3) {
                worst = Math.min(worst, ColorUtils.calculateContrast(words.getCurrentTextColor(), ground.getPixel(x, y) | 0xFF000000));
            }
        }
        assertTrue(look + ": " + words.getText() + " reads at " + worst + ":1", worst >= least);
    }

    /** The brightest and the darkest picture there can be. */
    private void assertWordsRead(String name, AppTheme.Look look) throws Exception {
        for (int color : new int[] {Color.WHITE, Color.BLACK}) {
            try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
                assertEquals(name, look, AppTheme.look(controller.get()));
                GameStage stage = stage(controller.get());
                show(stage, plain(color), false);
                Bitmap ground = drawn(stage);
                String over = name + (color == Color.WHITE ? ", white art" : ", black art");
                assertReads(over, stage, ground, R.id.hero_title, 7);
                assertReads(over, stage, ground, R.id.stage_status, 4.5);
                assertReads(over, stage, ground, R.id.hero_line, 4.5);
            }
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void aPhonesWordsReadOverAnyPicture() throws Exception {
        assertWordsRead("phone, night", AppTheme.Look.NIGHT);
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-notnight-xhdpi")
    public void aPhonesWordsReadOverAnyPictureByDay() throws Exception {
        assertWordsRead("phone, day", AppTheme.Look.DAY);
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aTelevisionsWordsReadOverAnyPicture() throws Exception {
        assertWordsRead("television, night", AppTheme.Look.NIGHT);
    }

    @Test
    @Config(qualifiers = "w1280dp-h800dp-land-notnight-mdpi")
    public void aTabletsWordsReadOverAnyPictureByDay() throws Exception {
        assertWordsRead("tablet, day", AppTheme.Look.DAY);
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-night-xhdpi")
    public void highContrastCoversAnyPictureBehindTheWords() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        assertWordsRead("high contrast", AppTheme.Look.HIGH_CONTRAST);
    }

    /** The scrims protect the words and leave the picture alone beside them. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-night-mdpi")
    public void thePictureStaysBrightWhereNoWordsStand() throws Exception {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            GameStage stage = stage(controller.get());
            show(stage, plain(Color.WHITE), false);
            Bitmap ground = drawn(stage);
            assertTrue(ColorUtils.calculateLuminance(ground.getPixel(ground.getWidth() * 9 / 10, 170)) > .75);
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-night-mdpi")
    public void aChangeOfGameCrossFadesAndTheSameGameDoesNothing() throws Exception {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            GameStage stage = stage(controller.get());
            int x = stage.getWidth() * 9 / 10, y = 170;
            show(stage, plain(Color.RED), false);
            assertTrue(Color.red(drawn(stage).getPixel(x, y)) > 180);
            // Frames come with the clock, not all at once: the fade is seen on its way.
            org.robolectric.shadows.ShadowChoreographer.setFrameDelay(Duration.ofMillis(16));
            org.robolectric.shadows.ShadowChoreographer.setPaused(true);
            show(stage, plain(Color.BLUE), true);
            assertTrue("the old picture is still there as the fade starts", Color.red(drawn(stage).getPixel(x, y)) > 60);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2));
            Bitmap after = drawn(stage);
            assertTrue("the new one took over", Color.blue(after.getPixel(x, y)) > 180 && Color.red(after.getPixel(x, y)) < 30);

            stage.art().show("test:" + pictures, plain(Color.GREEN), null, "Game", true);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertTrue("the same key is the same picture", after.sameAs(drawn(stage)));

            stage.art().clear(false);
            assertFalse(stage.art().hasPicture());
            int canvas = com.google.android.material.color.MaterialColors.getColor(stage, R.attr.glassCanvas) | 0xFF000000;
            assertEquals("without a game the plain canvas", canvas, drawn(stage).getPixel(x, y));
        }
    }

    /** The stage as the GPU draws it, over the page's canvas. */
    private static Bitmap drawnByTheGpu(GameStage stage) {
        for (int id : new int[] {R.id.hero_title, R.id.stage_status, R.id.hero_line}) stage.findViewById(id).setAlpha(0f);
        int w = stage.getWidth(), h = stage.getHeight();
        RenderNode page = new RenderNode("page");
        page.setPosition(0, 0, w, h);
        Canvas canvas = page.beginRecording(w, h);
        canvas.drawColor(com.google.android.material.color.MaterialColors.getColor(stage, R.attr.glassCanvas) | 0xFF000000);
        stage.draw(canvas);
        page.endRecording();
        HardwareRenderer renderer = new HardwareRenderer();
        try (ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 1)) {
            renderer.setSurface(reader.getSurface());
            renderer.setContentRoot(page);
            renderer.start();
            renderer.createRenderRequest().setWaitForPresent(true).syncAndDraw();
            try (Image image = reader.acquireLatestImage()) {
                Image.Plane plane = image.getPlanes()[0];
                Bitmap out = Bitmap.createBitmap(plane.getRowStride() / plane.getPixelStride(), h, Bitmap.Config.ARGB_8888);
                out.copyPixelsFromBuffer(plane.getBuffer());
                return out;
            }
        } finally {
            renderer.destroy();
        }
    }

    /** What a TV's GPU keeps is the same picture that was painted in every frame before. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-mdpi")
    public void theKeptStageLooksLikeThePaintedOne() throws Exception {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            GameStage stage = stage(controller.get());
            show(stage, plain(Color.rgb(200, 120, 40)), false);
            Bitmap painted = drawn(stage);
            assertLooksAlike(painted, drawnByTheGpu(stage));
            // The platform empties the kept drawing when the window stops or the stage is hidden: a stream, a game's page, the search.
            RenderNode node = org.robolectric.util.ReflectionHelpers.getField(keptAfterAFrame(stage), "node");
            node.discardDisplayList();
            stage.art().invalidate();
            assertFalse(node.hasDisplayList());
            assertLooksAlike(painted, drawnByTheGpu(stage));
        }
    }

    private static void assertLooksAlike(Bitmap painted, Bitmap kept) {
        for (int y = 2; y < painted.getHeight() - 2; y += 7) {
            for (int x = 2; x < painted.getWidth() - 2; x += 11) {
                int a = painted.getPixel(x, y), b = kept.getPixel(x, y);
                int apart = Math.max(Math.abs(Color.red(a) - Color.red(b)),
                        Math.max(Math.abs(Color.green(a) - Color.green(b)), Math.abs(Color.blue(a) - Color.blue(b))));
                assertTrue("at " + x + "," + y + ": " + Integer.toHexString(a) + " and " + Integer.toHexString(b), apart <= 4);
            }
        }
    }

    /** Five layers over most of the screen in every frame made Home stutter on a TV: they are painted again only when they change. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-mdpi")
    public void theStageIsPaintedOnceForAGameAndAgainWhenItsScrimsMove() throws Exception {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            GameStage stage = stage(controller.get());
            show(stage, plain(Color.RED), false);
            Object first = keptAfterAFrame(stage);
            assertNotNull(first);
            assertSame(first, keptAfterAFrame(stage));
            stage.art().setTopInset(40);
            Object moved = keptAfterAFrame(stage);
            assertNotSame(first, moved);
            show(stage, plain(Color.BLUE), false);
            assertNotSame(moved, keptAfterAFrame(stage));
        }
    }

    private static Object keptAfterAFrame(GameStage stage) {
        RenderNode page = new RenderNode("page");
        page.setPosition(0, 0, stage.getWidth(), stage.getHeight());
        stage.draw(page.beginRecording());
        page.endRecording();
        return org.robolectric.util.ReflectionHelpers.getField(layer(stage), "kept");
    }
}
