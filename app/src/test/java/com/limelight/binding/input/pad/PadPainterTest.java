package com.limelight.binding.input.pad;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;

import com.limelight.binding.input.LayoutStick;
import com.limelight.nvstream.input.ControllerPacket;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

/** The look's moving parts: how a press eases back, which parts a press lights, the touchpad trail and the halo. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 30, application = Application.class, qualifiers = "xhdpi")
public class PadPainterTest {
    @Test public void aLetGoPartEasesBackToRestWithinTheReleaseTime() {
        assertEquals(1, PadPainter.easeBack(0), 0);
        assertEquals(1, PadPainter.easeBack(-5), 0);
        assertEquals(0, PadPainter.easeBack(PadPainter.RELEASE_MS), 0);
        assertEquals(0, PadPainter.easeBack(PadPainter.RELEASE_MS + 50), 0);
        float before = 1;
        for (long ms = 10; ms < PadPainter.RELEASE_MS; ms += 10) {
            float level = PadPainter.easeBack(ms);
            assertTrue(ms + " ms: " + level, level < before && level > 0);
            before = level;
        }
        assertTrue("Most of the way back by half the time", PadPainter.easeBack(PadPainter.RELEASE_MS / 2) < .5f);
    }

    @Test public void aSwappedClusterLightsAndDrawsEachButtonAtItsPlace() {
        PadPainter.State state = new PadPainter.State();
        // The Nintendo arrangement: B at the bottom (place 0), A on the right (1), Y on the left (2), X at the top (3).
        state.flags = ControllerPacket.B_FLAG;
        assertEquals("B lights the bottom", 1, PadPainter.heldParts(PadLayout.Control.FACE, state, true));
        assertEquals("standard, B lights the right", 2, PadPainter.heldParts(PadLayout.Control.FACE, state, false));
        state.flags = ControllerPacket.A_FLAG | ControllerPacket.X_FLAG;
        assertEquals("A right, X top", 2 | 8, PadPainter.heldParts(PadLayout.Control.FACE, state, true));
        PadPainter painter = new PadPainter(RuntimeEnvironment.getApplication());
        painter.setFacesSwapped(true);
        int[] drawn = new int[4];
        for (int place = 0; place < 4; place++) drawn[place] = painter.faceButtonAt(place);
        assertArrayEquals("B, A, Y, X glyphs from the bottom", new int[] {1, 0, 3, 2}, drawn);
        painter.setFacesSwapped(false);
        for (int place = 0; place < 4; place++) assertEquals(place, painter.faceButtonAt(place));
    }

    @Test public void aPressLightsTheControlsOwnParts() {
        PadPainter.State state = new PadPainter.State();
        state.flags = ControllerPacket.A_FLAG | ControllerPacket.Y_FLAG;
        assertEquals("A at the bottom and Y at the top", 1 | 8, PadPainter.heldParts(PadLayout.Control.FACE, state));
        state.flags = ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG;
        assertEquals("Up and right", 1 | 8, PadPainter.heldParts(PadLayout.Control.DPAD, state));
        state.flags = LayoutStick.UP | LayoutStick.LEFT;
        assertEquals("W and A", 1 | 4, PadPainter.heldParts(PadLayout.Control.WASD, state));
        state.flags = ControllerPacket.LS_CLK_FLAG;
        assertEquals("A stick's click", 1, PadPainter.heldParts(PadLayout.Control.LEFT_STICK, state));
        assertEquals("but not the other stick's", 0, PadPainter.heldParts(PadLayout.Control.RIGHT_STICK, state));
        state.flags = 0;
        state.pressed = true;
        assertEquals(1, PadPainter.heldParts(PadLayout.Control.START, state));
        assertEquals(1, PadPainter.heldParts(PadLayout.Control.B, state));
        state.pressed = false;
        assertEquals(0, PadPainter.heldParts(PadLayout.Control.START, state));
    }

    @Test public void theTrailKeepsTheFingersLastPlacesAndFades() {
        PadPainter.State state = new PadPainter.State();
        state.trail(1, 1, 1000);
        assertFalse("One place is no trail yet", state.trailShows(1000));
        for (int i = 2; i <= PadPainter.TRAIL + 3; i++) state.trail(i, i, 1000 + i);
        assertEquals(PadPainter.TRAIL, state.trailCount);
        assertEquals("The oldest places gave way", 4, state.trailX[state.trailStart], 0);
        long last = 1000 + PadPainter.TRAIL + 3;
        assertTrue(state.trailShows(last + PadPainter.TRAIL_MS - 1));
        assertFalse("Gone once faded", state.trailShows(last + PadPainter.TRAIL_MS));
        state.clear();
        assertEquals(0, state.trailCount);
    }

    /** The halo reaches past a held button's edge, where a thumb on the button leaves it in view; at rest or at 0 nothing. */
    @Test public void theHaloReachesPastAHeldButtonsEdge() {
        PadPainter painter = new PadPainter(RuntimeEnvironment.getApplication());
        float density = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics().density;
        int size = Math.round(56 * density), margin = Math.round(40 * density);
        PadPainter.State state = new PadPainter.State();
        state.pressed = true;
        state.press[0] = 1;
        int outside = margin + size + Math.round(6 * density), middle = margin + size / 2;
        Bitmap held = halo(painter, state, 1, size, margin);
        assertTrue("A halo 6 dp past the button's box", Color.alpha(held.getPixel(outside, middle)) > 0);
        assertEquals("but not far off", 0, Color.alpha(held.getPixel(margin + size + Math.round(30 * density), middle)));
        // Its view is the box grown by the reach, so nothing of it may lie farther out.
        int reach = painter.haloReach();
        assertEquals("nor past its view", 0, Color.alpha(held.getPixel(margin + size + reach + 1, middle)));
        assertEquals(0, Color.alpha(held.getPixel(middle, margin - reach - 2)));

        state.press[0] = 0;
        state.pressed = false;
        assertEquals("At rest, none", 0, Color.alpha(halo(painter, state, 1, size, margin).getPixel(outside, middle)));
        state.press[0] = 1;
        assertEquals("At opacity 0, none", 0, Color.alpha(halo(painter, state, 0, size, margin).getPixel(outside, middle)));
    }

    /**
     * Every family's face glyphs are drawn in the labels' one neutral colour: the skin has no coloured glyphs, and
     * PlayStation's shapes never take on green, red, blue or pink. Amber shows only where a button is pressed.
     */
    @Test public void everyFamilysGlyphsAreNeutralAndOnlyAPressIsAmber() {
        PadPainter painter = new PadPainter(RuntimeEnvironment.getApplication());
        PadPainter.State rest = new PadPainter.State(), held = new PadPainter.State();
        held.press[0] = 1;
        for (PadLayout.Glyph glyph : PadLayout.Glyph.values()) {
            painter.setGlyph(glyph);
            assertEquals(glyph + " at rest", 0, coloured(painter, rest));
            assertTrue(glyph + " pressed", coloured(painter, held) > 0);
        }
    }

    /** How many pixels of a face cluster are clearly coloured rather than grey. */
    private static int coloured(PadPainter painter, PadPainter.State state) {
        int size = 300;
        Bitmap bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        painter.draw(new Canvas(bitmap), PadLayout.Control.FACE, 0, 0, size, size, state);
        int[] pixels = new int[size * size];
        bitmap.getPixels(pixels, 0, size, 0, 0, size, size);
        int count = 0;
        for (int pixel : pixels) {
            if (Color.alpha(pixel) < 40) continue;
            int r = Color.red(pixel), g = Color.green(pixel), b = Color.blue(pixel);
            if (Math.max(r, Math.max(g, b)) - Math.min(r, Math.min(g, b)) > 24) count++;
        }
        return count;
    }

    private static Bitmap halo(PadPainter painter, PadPainter.State state, float alpha, int size, int margin) {
        Bitmap bitmap = Bitmap.createBitmap(size + 2 * margin, size + 2 * margin, Bitmap.Config.ARGB_8888);
        painter.setOpacity(alpha);
        painter.drawHalo(new Canvas(bitmap), PadLayout.Control.START, margin, margin, size, size, state);
        painter.setOpacity(1);
        return bitmap;
    }

    /** The text a canvas is asked for, with the box that its letters fill. */
    private static final class Labels extends Canvas {
        final java.util.List<String> texts = new java.util.ArrayList<>();
        final java.util.List<android.graphics.RectF> boxes = new java.util.ArrayList<>();

        Labels() {
            super(Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888));
        }

        @Override public void drawText(String text, float x, float y, android.graphics.Paint paint) {
            android.graphics.Rect ink = new android.graphics.Rect();
            paint.getTextBounds(text, 0, text.length(), ink);
            float left = x - paint.measureText(text) / 2;
            texts.add(text);
            boxes.add(new android.graphics.RectF(left + ink.left, y + ink.top, left + ink.right, y + ink.bottom));
        }
    }

    /** Every corner of every label lies within the round or pill-shaped part of {@code width} x {@code height}. */
    private static void assertLabelsInside(String what, Labels drawn, float width, float height, float edge, float radius) {
        assertFalse(what + ": no label", drawn.boxes.isEmpty());
        for (int i = 0; i < drawn.boxes.size(); i++) {
            android.graphics.RectF box = drawn.boxes.get(i);
            for (float x : new float[] {box.left, box.right}) {
                for (float y : new float[] {box.top, box.bottom}) {
                    float rx = Math.min(radius, width / 2) - edge, ry = Math.min(radius, height / 2) - edge;
                    float dx = Math.max(0, Math.abs(x - width / 2) - (width / 2 - edge - rx)) / rx;
                    float dy = Math.max(0, Math.abs(y - height / 2) - (height / 2 - edge - ry)) / ry;
                    assertTrue(what + ": " + drawn.texts.get(i) + " at " + box, dx * dx + dy * dy < 1);
                }
            }
        }
    }

    @Test public void aLabelStaysInsideItsButtonAtEverySize() {
        PadSkin70 skin = new PadSkin70(RuntimeEnvironment.getApplication());
        float d = skin.density, edge = PadPainter.EDGE_DP * d + skin.rimWidth;
        String[] labels = {"E", "SPACE", "Ctrl+Shift+Esc", "Lautstärke hoch", "WWWWWWWWWWWW"};
        for (PadCustomButton.Shape shape : PadCustomButton.Shape.values()) {
            for (String label : labels) {
                for (boolean icon : new boolean[] {false, true}) {
                    for (float w = PadCustomButton.MIN_TOUCH_DP * d; w < 300 * d; w *= 1.4f) {
                        for (float h = PadCustomButton.MIN_TOUCH_DP * d; h < 300 * d; h *= 1.4f) {
                            for (float press = 0; press <= 1; press++) {
                                PadCustomButton button = PadCustomButton.key("k", 'E', label, .5f, .5f);
                                button.shape = shape;
                                button.toggle = press == 0;
                                if (icon) button.icon = PadCustomButton.Icon.values()[1];
                                Labels drawn = new Labels();
                                PadCustomButtonView.drawButton(drawn, skin, button, 0, 0, w, h, press, false);
                                float least = Math.min(w, h);
                                float radius = shape == PadCustomButton.Shape.ROUND ? Math.max(w, h)
                                        : shape == PadCustomButton.Shape.PILL ? least / 2 : least * .22f;
                                assertLabelsInside(shape + " " + w / d + " x " + h / d + " icon " + icon,
                                        drawn, w, h, edge, radius);
                            }
                        }
                    }
                }
            }
        }
    }

    @Test public void aShoulderButtonsLabelStaysInsideItAtEverySize() {
        PadPainter painter = new PadPainter(RuntimeEnvironment.getApplication());
        float d = painter.density, edge = PadPainter.EDGE_DP * d;
        for (PadLayout.Glyph glyph : PadLayout.Glyph.values()) {
            painter.setGlyph(glyph);
            for (PadLayout.Control control : PadLayout.Control.values()) {
                if (control.shape != PadLayout.Shape.PILL || control == PadLayout.Control.TOUCHPAD) continue;
                for (float w = PadLayout.MIN_PILL_WIDTH_DP * d; w < 300 * d; w *= 1.4f) {
                    for (float h = PadLayout.MIN_TOUCH_DP * d; h < 300 * d; h *= 1.4f) {
                        Labels drawn = new Labels();
                        painter.draw(drawn, control, 0, 0, w, h, new PadPainter.State());
                        assertLabelsInside(glyph + " " + control + " " + w / d + " x " + h / d,
                                drawn, w, h, edge, Math.min(w, h) / 2);
                    }
                }
            }
        }
    }
}
