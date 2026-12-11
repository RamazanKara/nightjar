package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Bitmap;

import androidx.core.graphics.ColorUtils;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

/** The backdrop is only allowed if the screen's text stays readable over the brightest cover there is. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 30, application = Application.class)
public class BackdropBlurTest {
    private static final int CANVAS = 0xFF050608;
    /** The design's label and secondary label. */
    private static final int[] TEXT = {0xFFF5F7FA, 0xFFC7CDD9};
    /** Day's label and secondary label. */
    private static final int[] DAY_TEXT = {0xFF111318, 0xFF3A404D};

    private static Bitmap solid(int color) {
        Bitmap bitmap = Bitmap.createBitmap(300, 450, Bitmap.Config.ARGB_8888);
        bitmap.eraseColor(color);
        return bitmap;
    }

    @Test
    public void textKeepsFourAndAHalfToOneOverAWhiteCoverEverywhere() {
        Bitmap made = BackdropBlur.make(solid(0xFFFFFFFF), CANVAS);
        for (int y = 0; y < BackdropBlur.HEIGHT; y += 3) {
            for (int x = 0; x < BackdropBlur.WIDTH; x += 5) {
                for (int text : TEXT) {
                    double ratio = ColorUtils.calculateContrast(text, made.getPixel(x, y));
                    assertTrue(String.format("%08X at %d,%d: %.2f:1", text, x, y, ratio), ratio >= 4.5);
                }
            }
        }
    }

    @Test
    public void whiteIsHeldToASafeGreyAndDarkArtKeepsItsColour() {
        int white = BackdropBlur.bakeNight(0xFFFFFFFF, new float[3]);
        assertEquals(80, (white >> 8) & 0xFF, 2);
        int dark = BackdropBlur.bakeNight(0xFF102040, new float[3]);
        assertTrue("dark art is not held down", (dark & 0xFF) >= 0x40);
    }

    @Test
    public void yellowTurnsTowardOrangeAndOtherHuesStay() {
        assertEquals(22f, BackdropBlur.yellowToOrange(60f), 0.01f);
        assertEquals(200f, BackdropBlur.yellowToOrange(200f), 0.01f);
        assertEquals(10f, BackdropBlur.yellowToOrange(10f), 0.01f);
        // No jump at the band's edge.
        assertEquals(26f, BackdropBlur.yellowToOrange(26f), 0.5f);
    }

    @Test
    public void dayLiftsBlackToASoftGreyAndDarkTextStaysReadable() {
        Bitmap made = BackdropBlur.make(solid(0xFF000000), 0xFFF5F7FA, true, true);
        assertEquals(BackdropBlur.HEIGHT, made.getWidth());
        assertEquals(BackdropBlur.WIDTH, made.getHeight());
        int pixel = made.getPixel(20, 40);
        assertEquals(198, (pixel >> 8) & 0xFF, 2);
        for (int text : DAY_TEXT) assertTrue(ColorUtils.calculateContrast(text, pixel) >= 4.5);
    }

    @Test
    public void dissolveMeltsSharpHighContrastStripesIntoSmoothGradient() {
        int w = 96, h = 144;
        int[] pixels = new int[w * h];
        for (int y = 0; y < h; y++) {
            for (int x = 0; x < w; x++) {
                // Simulated giant white cover letters and 8x8 JPEG macroblock edges on black.
                boolean bright = y >= 24 && y < 64 && ((x / 8) % 2 == 0);
                pixels[y * w + x] = bright ? 0xFFFFFFFF : 0xFF050608;
            }
        }
        BackdropBlur.dissolve(pixels, w, h, 12, 3);
        int maxStep = 0;
        for (int y = 24; y < 64; y++) {
            for (int x = 1; x < w; x++) {
                int a = (pixels[y * w + x - 1] >> 8) & 0xFF;
                int b = (pixels[y * w + x] >> 8) & 0xFF;
                maxStep = Math.max(maxStep, Math.abs(a - b));
            }
        }
        assertTrue("8x8 high-contrast letter edges dissolved (max neighbour step " + maxStep + ")", maxStep <= 8);
    }

    @Test
    public void theThumbnailIsSmallOpaqueAndTheSameForTheSameCover() {
        Bitmap cover = solid(0xFF3366CC);
        Bitmap made = BackdropBlur.make(cover, CANVAS);
        assertEquals(BackdropBlur.WIDTH, made.getWidth());
        assertEquals(BackdropBlur.HEIGHT, made.getHeight());
        assertFalse(made.hasAlpha());
        assertTrue(made.sameAs(BackdropBlur.make(cover, CANVAS)));
    }

    @Test
    public void theCoverIsCentreCroppedNotSquashedIntoTheThumb() {
        Bitmap cover = Bitmap.createBitmap(300, 450, Bitmap.Config.ARGB_8888);
        cover.eraseColor(0xFF000000);
        // A white strip across the top: centre-cropping to 16:9 drops it (the band starts at
        // y=141 of 450); squashing the whole cover would put it at the thumb's top rows, and
        // stretching a portrait cover to landscape is what reads as an enlarged picture.
        android.graphics.Canvas canvas = new android.graphics.Canvas(cover);
        android.graphics.Paint white = new android.graphics.Paint();
        white.setColor(0xFFFFFFFF);
        canvas.drawRect(0, 0, 300, 100, white);
        Bitmap made = BackdropBlur.make(cover, CANVAS);
        int top = made.getPixel(48, 2);
        assertTrue("top strip must be cropped away, got " + Integer.toHexString(top), (top & 0xFF) < 40);
    }

    @Test
    public void largeChecksMeltInsteadOfShowingAsAnEnlargedPicture() {
        Bitmap cover = Bitmap.createBitmap(400, 400, Bitmap.Config.ARGB_8888);
        cover.eraseColor(0xFF000000);
        android.graphics.Canvas canvas = new android.graphics.Canvas(cover);
        android.graphics.Paint white = new android.graphics.Paint();
        white.setColor(0xFFFFFFFF);
        for (int y = 0; y < 400; y += 80) {
            for (int x = ((y / 80) % 2) * 40; x < 400; x += 80) {
                canvas.drawRect(x, y, x + 40, y + 40, white);
            }
        }
        Bitmap made = BackdropBlur.make(cover, CANVAS);
        int maxStep = 0;
        for (int x = 1; x < made.getWidth(); x++) {
            int a = (made.getPixel(x - 1, 27) >> 8) & 0xFF;
            int b = (made.getPixel(x, 27) >> 8) & 0xFF;
            maxStep = Math.max(maxStep, Math.abs(a - b));
        }
        assertTrue("40px checks melt into a wash (max neighbour step " + maxStep + ")", maxStep <= 12);
    }

    @Test
    public void centreCropOfAThinCoverIsAtLeastOnePixel() {
        // A 1px-wide cover centre-cropped to a landscape thumb: the cropped height rounds to
        // zero without the clamp, and a zero-size source rect draws nothing.
        android.graphics.Rect cropped = BackdropBlur.centerCrop(1, 1000, BackdropBlur.WIDTH, BackdropBlur.HEIGHT);
        assertEquals(1, cropped.width());
        assertEquals(1, cropped.height());
        assertTrue(cropped.left >= 0 && cropped.right <= 1 && cropped.top >= 0 && cropped.bottom <= 1000);
        // And the other branch: a 1px-tall cover into a portrait thumb.
        android.graphics.Rect wide = BackdropBlur.centerCrop(1000, 1, BackdropBlur.HEIGHT, BackdropBlur.WIDTH);
        assertEquals(1, wide.width());
        assertEquals(1, wide.height());
    }

    @Test
    public void aGameWithNoArtIsThePlainCanvas() {
        Bitmap made = BackdropBlur.make(null, CANVAS);
        for (int y = 0; y < BackdropBlur.HEIGHT; y += 9) assertEquals(CANVAS, made.getPixel(40, y));
    }

    @Test
    public void aBakedFadeMatchesTheGradientItReplaces() {
        Bitmap ambient = Bitmap.createBitmap(96, 54, Bitmap.Config.ARGB_8888);
        ambient.eraseColor(0xFF804020);
        int[] colors = {0x00102030, 0xB3102030, 0xEB102030};
        float[] stops = {0.34f, 0.72f, 1f};
        Bitmap faded = BackdropBlur.faded(ambient, colors, stops, 1920, 1080);
        assertEquals(96, faded.getWidth());
        assertEquals("above the first stop nothing changes", 0xFF804020, faded.getPixel(40, 0));
        // Row 38 lies at (38.5 / 54) = 0.713 of the height, so nearly 0.7 of the canvas.
        int r = faded.getPixel(40, 38) >> 16 & 0xFF;
        float alpha = (BackdropBlur.fadeAt(colors, stops, 38.5f / 54f) >>> 24) / 255f;
        assertEquals(0x80 * (1f - alpha) + 0x10 * alpha, r, 1f);
    }

    @Test
    public void aFadeInACroppedBitmapFollowsTheViewNotTheBitmap() {
        Bitmap ambient = Bitmap.createBitmap(54, 96, Bitmap.Config.ARGB_8888);
        ambient.eraseColor(0xFFFFFFFF);
        // The view is as wide as twice the bitmap's shape allows: a quarter of the bitmap is cropped off at each end.
        Bitmap faded = BackdropBlur.faded(ambient, new int[] {0x00000000, 0xFF000000}, new float[] {0.25f, 0.75f}, 108, 96);
        assertEquals("cropped off above the view", 0xFFFFFFFF, faded.getPixel(20, 2));
        assertEquals("cropped off below it", 0xFF000000, faded.getPixel(20, 93));
    }
}
