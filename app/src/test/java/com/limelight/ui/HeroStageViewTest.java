package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.time.Duration;
import java.util.ArrayList;
import java.util.List;

/**
 * Sharp full-bleed hero art stage: crisp high-resolution artwork placement, upper-third focal crop,
 * >= 7:1 text-zone contrast via directional obsidian/day scrims, vivid showcase clarity, cross-fade, and High Contrast.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, qualifiers = "w960dp-h540dp-land-night-mdpi")
public class HeroStageViewTest {
    private static final int NIGHT_CANVAS = 0xFF090A0D;
    private static final int NIGHT_INK = 0xFFF5F7FA;
    private static final int NIGHT_FAINT = 0xFFC7CDD9;
    private static final int DAY_CANVAS = 0xFFF5F7FA;
    private static final int DAY_INK = 0xFF111318;
    private static final int DAY_FAINT = 0xFF3A404D;

    @After
    public void tearDown() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private static Bitmap plain(int color) {
        Bitmap cover = Bitmap.createBitmap(400, 225, Bitmap.Config.ARGB_8888);
        cover.eraseColor(color);
        return cover;
    }

    private static HeroStageView stage(Activity activity, int w, int h, float heroShare) {
        HeroStageView stage = new HeroStageView(activity);
        stage.setWorker(Runnable::run);
        stage.setInk(NIGHT_INK);
        activity.setContentView(stage);
        stage.setHeroShare(heroShare);
        stage.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        stage.layout(0, 0, w, h);
        return stage;
    }

    private static Bitmap drawn(HeroStageView stage, int under) {
        Bitmap out = Bitmap.createBitmap(stage.getWidth(), stage.getHeight(), Bitmap.Config.ARGB_8888);
        out.eraseColor(under);
        stage.draw(new Canvas(out));
        return out;
    }

    private static double least(Bitmap picture, Rect in, int ink) {
        double least = 21;
        for (int y = in.top; y < in.bottom; y += 3) {
            for (int x = in.left; x < in.right; x += 3) {
                least = Math.min(least, HeroStageView.contrast(ink, picture.getPixel(x, y) | 0xFF000000));
            }
        }
        return least;
    }

    @Test
    public void contrastIsWcags() {
        assertEquals(21.0, HeroStageView.contrast(0xFFFFFFFF, 0xFF000000), 0.001);
        assertEquals(1.0, HeroStageView.contrast(0xFF336699, 0xFF336699), 0.001);
        assertEquals(4.48, HeroStageView.contrast(0xFF777777, 0xFFFFFFFF), 0.01);
        assertEquals(4.54, HeroStageView.contrast(0xFF767676, 0xFFFFFFFF), 0.01);
        assertEquals(HeroStageView.contrast(0xFF767676, 0xFFFFFFFF),
                HeroStageView.contrast(0xFFFFFFFF, 0xFF767676), 0);
    }

    @Test
    public void preparedArtStaysCrispAndBoundsLargeInputs() {
        Bitmap art = Bitmap.createBitmap(1600, 900, Bitmap.Config.ARGB_8888);
        art.eraseColor(0xFF102030);
        Paint p = new Paint();
        p.setColor(0xFFFFFFFF);
        new Canvas(art).drawRect(800, 0, 1600, 900, p);

        Bitmap prepared = HeroStageView.prepared(art, NIGHT_CANVAS);
        assertEquals(HeroStageView.SHARP_MAX_SIDE, prepared.getWidth());
        assertEquals(Math.round(900f * HeroStageView.SHARP_MAX_SIDE / 1600f), prepared.getHeight());
        assertFalse("opaque", prepared.hasAlpha());
        int midX = prepared.getWidth() / 2;
        int darkSide = prepared.getPixel(midX - 4, prepared.getHeight() / 2);
        int lightSide = prepared.getPixel(midX + 4, prepared.getHeight() / 2);
        assertTrue("crisp edge stays sharp (no blur smudge)",
                HeroStageView.luminance(lightSide) - HeroStageView.luminance(darkSide) > 0.85);

        Bitmap clear = Bitmap.createBitmap(20, 30, Bitmap.Config.ARGB_8888);
        Bitmap onStage = HeroStageView.prepared(clear, NIGHT_CANVAS);
        assertEquals(NIGHT_CANVAS, onStage.getPixel(5, 5));
        assertNull(HeroStageView.prepared(null, NIGHT_CANVAS));
        Bitmap recycled = plain(0xFFFFFFFF);
        recycled.recycle();
        assertNull(HeroStageView.prepared(recycled, NIGHT_CANVAS));
    }

    @Test
    public void artRectIsFullBleedAndFocalCropBiasesUpperThird() {
        Rect rect = new Rect();
        HeroStageView.artRect(1920, 1080, 0.56f, false, rect);
        assertEquals(new Rect(0, 0, 1920, 605), rect);
        HeroStageView.artRect(1080, 2400, 0.46f, false, rect);
        assertEquals(new Rect(0, 0, 1080, 1104), rect);

        float[] at = HeroStageView.place(600, 900, new Rect(0, 0, 1920, 605));
        assertEquals(1920f, 600 * at[0], 0.5f);
        assertEquals(0f, at[1], 0.5f);
        float height = 900 * at[0];
        assertTrue("starts above rect", at[2] < 0f);
        assertTrue("more cropped below than above (upper-third focal bias)", -at[2] < at[2] + height - 605f);
    }

    @Test
    public void portraitArtNeverTakesTheSharpStage() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 960, 540, 0.58f);
            stage.setCanvasColor(NIGHT_CANVAS);
            assertTrue(HeroStageView.sharpEnough(plain(0xFFFFFFFF)));
            Bitmap portrait = Bitmap.createBitmap(225, 400, Bitmap.Config.ARGB_8888);
            portrait.eraseColor(0xFFFFFFFF);
            assertFalse(HeroStageView.sharpEnough(portrait));
            assertFalse("just below the threshold", HeroStageView.sharpEnough(
                    Bitmap.createBitmap(599, 500, Bitmap.Config.ARGB_8888)));
            assertTrue("at the threshold", HeroStageView.sharpEnough(
                    Bitmap.createBitmap(600, 500, Bitmap.Config.ARGB_8888)));
            stage.show(portrait, false);
            assertFalse("a portrait cover is not the stage's art", stage.hasArt());
            assertNull(stage.art());
            assertEquals(NIGHT_CANVAS, drawn(stage, NIGHT_CANVAS).getPixel(820, 110));
            // Wide art still takes the stage after a portrait was refused.
            stage.show(plain(0xFFFF0000), false);
            assertTrue(stage.hasArt());
            stage.show(portrait, false);
            assertFalse("narrow art clears the wide art before it", stage.hasArt());
        }
    }

    @Test
    public void landscapeScrimGuaranteesEnhancedContrastInTextZoneAndVividArtInShowcase() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 960, 540, 0.58f);
            stage.setCanvasColor(NIGHT_CANVAS);
            stage.show(plain(0xFFFFFFFF), false);
            assertFalse(stage.isDay());
            Bitmap picture = drawn(stage, NIGHT_CANVAS);

            // Showcase zone on right stays bright and vivid (not crushed to 0.08 luma!).
            assertTrue("vivid showcase art on right", HeroStageView.luminance(picture.getPixel(820, 110)) > 0.75);
            // Left text zone guarantees >= 7:1 contrast for primary title and >= 4.5:1 for secondary metadata.
            Rect textZone = new Rect(24, 90, 320, 270);
            assertTrue("title >= 7:1: " + least(picture, textZone, NIGHT_INK),
                    least(picture, textZone, NIGHT_INK) >= HeroStageView.ENHANCED_CONTRAST);
            assertTrue("metadata >= 4.5:1: " + least(picture, textZone, NIGHT_FAINT),
                    least(picture, textZone, NIGHT_FAINT) >= HeroStageView.TEXT_CONTRAST);
            // Bottom edge dissolves cleanly into canvas.
            assertEquals(NIGHT_CANVAS, picture.getPixel(500, 325));
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-mdpi")
    public void portraitScrimKeepsTopShowcaseVividAndLowerTextBandHighContrast() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 412, 915, 0.46f);
            stage.setCanvasColor(NIGHT_CANVAS);
            stage.show(plain(0xFFFFFFFF), false);
            Bitmap picture = drawn(stage, NIGHT_CANVAS);

            assertTrue("vivid upper portrait hero showcase", HeroStageView.luminance(picture.getPixel(206, 110)) > 0.70);
            // Lower text transition band (~78%..100% of hero height) keeps >= 7:1 over pure white key art.
            int heroH = Math.round(915 * 0.46f);
            Rect textBand = new Rect(16, Math.round(heroH * 0.78f), 396, heroH);
            assertTrue("portrait text band >= 7:1: " + least(picture, textBand, NIGHT_INK),
                    least(picture, textBand, NIGHT_INK) >= HeroStageView.ENHANCED_CONTRAST);
            assertEquals("melts seamlessly into canvas below hero", NIGHT_CANVAS, picture.getPixel(206, heroH + 10));
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    public void dayModeScrimProtectsDarkWordsOverBlackArt() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 960, 540, 0.58f);
            stage.setCanvasColor(DAY_CANVAS);
            stage.setInk(DAY_INK);
            assertTrue(stage.isDay());
            stage.show(plain(0xFF000000), false);
            Bitmap picture = drawn(stage, DAY_CANVAS);

            Rect textZone = new Rect(24, 90, 320, 270);
            assertTrue("day title >= 7:1: " + least(picture, textZone, DAY_INK),
                    least(picture, textZone, DAY_INK) >= HeroStageView.ENHANCED_CONTRAST);
            assertTrue("day metadata >= 4.5:1: " + least(picture, textZone, DAY_FAINT),
                    least(picture, textZone, DAY_FAINT) >= HeroStageView.TEXT_CONTRAST);
            assertTrue("showcase stays sharp dark key art", HeroStageView.luminance(picture.getPixel(820, 110)) < 0.15);

            stage.setInk(NIGHT_INK);
            assertFalse(stage.isDay());
        }
    }

    @Test
    public void aChangeOfGameCrossFadesAndACutIsThereAtOnce() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 960, 540, 0.56f);
            stage.setCanvasColor(NIGHT_CANVAS);
            Bitmap first = plain(0xFFFF0000);
            Bitmap second = plain(0xFF0000FF);
            stage.show(first, false);
            assertFalse(stage.isChanging());
            stage.show(second, true);
            assertTrue(stage.isChanging());
            int start = drawn(stage, NIGHT_CANVAS).getPixel(820, 110);
            assertTrue("old art holds at fade start", ((start >> 16) & 0xFF) > 180);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertFalse(stage.isChanging());
            int end = drawn(stage, NIGHT_CANVAS).getPixel(820, 110);
            assertTrue("new art takes over", (end & 0xFF) > 200 && ((end >> 16) & 0xFF) < 30);
            stage.show(second, true);
            assertFalse("same art does not re-animate", stage.isChanging());
            stage.show(null, true);
            assertTrue("clearing cross-fades cleanly", stage.isChanging());
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertFalse(stage.hasArt());
            assertEquals(NIGHT_CANVAS, drawn(stage, NIGHT_CANVAS).getPixel(820, 110));
        }
    }

    @Test
    public void highContrastShowsNoArt() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication())
                .edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            HeroStageView stage = stage(controller.get(), 960, 540, 0.56f);
            stage.show(plain(0xFFFF0000), true);
            assertFalse(stage.isChanging());
            assertNull(stage.art());
            Bitmap picture = drawn(stage, 0xFF000000);
            assertEquals(0xFF000000, picture.getPixel(820, 110));
            assertEquals(0xFF000000, picture.getPixel(100, 100));
        }
    }

    @Test
    public void theBackdropTellsEachCoverAsItsAmbientStarts() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup()) {
            BackdropView backdrop = new BackdropView(controller.get());
            controller.get().setContentView(backdrop);
            backdrop.setWorker(Runnable::run);
            List<String> keys = new ArrayList<>();
            List<Bitmap> covers = new ArrayList<>();
            backdrop.setCoverListener((key, cover, animate) -> {
                keys.add(key);
                covers.add(cover);
            });
            Bitmap cover = plain(0xFF8040C0);
            backdrop.focus("game:a", cover, false);
            assertTrue(keys.isEmpty());
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertEquals(List.of("game:a"), keys);
            assertSame(cover, covers.get(0));
            backdrop.focus("host:tower", null, true, false);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertEquals(List.of("game:a", "host:tower"), keys);
            assertNull(covers.get(1));
            backdrop.focus("game:b", null, false, false);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertEquals(List.of("game:a", "host:tower", "game:b"), keys);
            assertNull(covers.get(2));
            backdrop.setCoverListener(null);
            backdrop.focus("game:a", cover, false);
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1));
            assertEquals(3, keys.size());
        }
    }
}
