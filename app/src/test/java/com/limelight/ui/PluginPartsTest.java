/** The small rules every look shares: names end at a word, tall covers stand whole and a half-open screen has two halves. */
package com.limelight.ui;

import static org.junit.Assert.*;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.text.TextPaint;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;

import androidx.window.layout.FoldingFeature;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.Collections;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class PluginPartsTest {
    private static TextPaint paint() {
        TextPaint paint = new TextPaint();
        paint.setTextSize(30);
        return paint;
    }

    @Test
    public void aLongNameEndsAfterAWord() {
        String name = "The Lord of the Rings: The Battle for Middle-earth II";
        for (int lines = 1; lines <= 2; lines++) for (int width = 160; width < 500; width += 20) {
            String shown = NameFit.of(name, paint(), width, lines).toString();
            if (shown.equals(name)) continue;
            assertTrue(shown, shown.endsWith("\u2026"));
            String said = shown.substring(0, shown.length() - 1);
            assertTrue(shown + " is a start of the name", name.startsWith(said));
            assertFalse(shown + " ends in a word", Character.isLetterOrDigit(name.charAt(said.length())));
            assertTrue(shown + " ends with one", Character.isLetterOrDigit(said.charAt(said.length() - 1)));
        }
    }

    @Test
    public void aLineThatMissesByAHairStandsWholeInNarrowerLetters() {
        android.widget.TextView line = new android.widget.TextView(org.robolectric.RuntimeEnvironment.getApplication());
        line.setText("Not installed");
        float needs = line.getPaint().measureText("Not installed");
        NameFit.squeeze(line, (int) Math.ceil(needs));
        assertEquals("it fits", 1, line.getTextScaleX(), 0);
        int room = Math.round(needs * 0.95f);
        NameFit.squeeze(line, room);
        assertTrue(line.getTextScaleX() >= 0.9f && line.getPaint().measureText("Not installed") <= room);
        // Letters that narrow would look like another font: then it ends in dots as before.
        NameFit.squeeze(line, Math.round(needs * 0.7f));
        assertEquals(1, line.getTextScaleX(), 0);
    }

    @Test
    public void aNameThatFitsOrIsOneWordStaysAsItIs() {
        assertEquals("Hades", NameFit.of("Hades", paint(), 400, 1).toString());
        assertEquals("Donaudampfschifffahrtsgesellschaft", NameFit.of("Donaudampfschifffahrtsgesellschaft", paint(), 120, 1).toString());
    }

    /** Red at the top and blue at the foot, where games print their names. */
    private static Bitmap poster() {
        Bitmap art = Bitmap.createBitmap(200, 300, Bitmap.Config.ARGB_8888);
        art.eraseColor(Color.GREEN);
        Canvas canvas = new Canvas(art);
        android.graphics.Paint paint = new android.graphics.Paint();
        paint.setColor(Color.RED);
        canvas.drawRect(0, 0, 200, 30, paint);
        paint.setColor(Color.BLUE);
        canvas.drawRect(0, 270, 200, 300, paint);
        return art;
    }

    private static Bitmap drawn(PosterImageView image, int width, int height) {
        image.setArt(poster());
        image.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        image.layout(0, 0, width, height);
        Bitmap shown = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        image.draw(new Canvas(shown));
        return shown;
    }

    @Test
    public void aTallCoverStandsWholeInASquareAndAWideFrame() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            for (int[] frame : new int[][] {{300, 300}, {320, 180}}) {
                PosterImageView image = new PosterImageView(controller.get());
                image.showWhole();
                Bitmap shown = drawn(image, frame[0], frame[1]);
                assertEquals("its top", Color.RED, shown.getPixel(frame[0] / 2, 4));
                assertEquals("its foot", Color.BLUE, shown.getPixel(frame[0] / 2, frame[1] - 5));
            }
            // In a frame of its own shape nothing changes.
            PosterImageView image = new PosterImageView(controller.get());
            image.showWhole();
            Bitmap shown = drawn(image, 200, 300);
            assertEquals(Color.RED, shown.getPixel(2, 2));
            assertEquals(Color.BLUE, shown.getPixel(197, 297));
        }
    }

    /** A game stands under Continue and in its own shelf: both of its covers get their soft sides, though they are made once. */
    @Test
    public void everyViewOfACoverIsDrawnAgainOnceItsSidesAreThere() throws Exception {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            Bitmap art = Bitmap.createBitmap(200, 300, Bitmap.Config.ARGB_8888);
            art.eraseColor(Color.RED);
            PosterImageView[] both = {new PosterImageView(controller.get()), new PosterImageView(controller.get())};
            for (PosterImageView image : both) {
                image.showWhole();
                image.setScaleType(android.widget.ImageView.ScaleType.CENTER_CROP);
                image.setImageBitmap(art);
                ((android.view.ViewGroup) controller.get().findViewById(android.R.id.content)).addView(image);
                image.layout(0, 0, 320, 180);
                image.draw(new android.graphics.Canvas(Bitmap.createBitmap(320, 180, Bitmap.Config.ARGB_8888)));
                org.robolectric.shadow.api.Shadow.<org.robolectric.shadows.ShadowView>extract(image).clearWasInvalidated();
            }
            for (int i = 0; i < 200 && !invalidated(both[0]); i++) {
                Thread.sleep(10);
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
            }
            assertTrue("the first", invalidated(both[0]));
            assertTrue("and the second", invalidated(both[1]));
        }
    }

    private static boolean invalidated(android.view.View view) {
        return org.robolectric.shadow.api.Shadow.<org.robolectric.shadows.ShadowView>extract(view).wasInvalidated();
    }

    @Test
    public void whatOpensStandsInTheHalfNearerToTheHands() {
        // On a table the lower half, in a book the page after the fold, which is the left one in Arabic.
        assertEquals(new Rect(0, 520, 800, 1000), FoldHalf.of(new Rect(0, 500, 800, 520), 800, 1000, false));
        assertEquals(new Rect(410, 0, 800, 1000), FoldHalf.of(new Rect(390, 0, 410, 1000), 800, 1000, false));
        assertEquals(new Rect(0, 0, 390, 1000), FoldHalf.of(new Rect(390, 0, 410, 1000), 800, 1000, true));
    }

    /** Material's 80 dp of air over and under a dialog left no room for a menu's entries on the lower half of a table. */
    @Test
    @Config(qualifiers = "w832dp-h750dp-land-420dpi")
    public void aMenuHasRoomForItsEntriesInOneHalf() {
        try (var controller = Robolectric.buildActivity(MotionTest.Screen.class).setup().visible()) {
            MotionTest.Screen page = controller.get();
            float dp = page.getResources().getDisplayMetrics().density;
            int width = Math.round(832 * dp), height = Math.round(750 * dp);
            View content = page.findViewById(android.R.id.content);
            AdaptiveLayout.attach(page, content);
            content.layout(0, 0, width, height);
            String[] entries = {"Quit game", "Add to favourites", "Open when Nightjar starts", "Choose picture", "Create shortcut", "Hide game"};
            androidx.appcompat.app.AlertDialog menu = new NavigationDialogBuilder(page).setTitle("Racing Game").setItems(entries, null)
                    .setNegativeButton(android.R.string.cancel, null).show();
            View decor = menu.getWindow().getDecorView();
            assertEquals(80 * dp, decor.getPaddingTop(), 1);
            fold(content, new Rect(0, height / 2 - 10, width, height / 2 + 10));
            assertEquals(10 * dp, decor.getPaddingTop(), 1);
            assertEquals(10 * dp, decor.getPaddingBottom(), 1);
            int high = menu.getWindow().getAttributes().height, room = height - (height / 2 + 10);
            assertTrue(high + " in " + room, high == ViewGroup.LayoutParams.WRAP_CONTENT || high <= room);
            decor.measure(View.MeasureSpec.makeMeasureSpec(menu.getWindow().getAttributes().width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(room, View.MeasureSpec.AT_MOST));
            decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
            android.widget.ListView list = menu.getListView();
            assertTrue("three entries at once: " + list.getHeight(), list.getHeight() >= 3 * list.getChildAt(0).getHeight());
            // A tap on the panel's upper edge stays in the menu, one beside the panel closes it.
            tap(decor, decor.getWidth() / 2f, 20 * dp);
            assertTrue("a tap on the panel", menu.isShowing());
            fold(content, null);
            assertEquals(80 * dp, decor.getPaddingTop(), 1);
            decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
            tap(decor, decor.getWidth() / 2f, 20 * dp);
            assertFalse("a tap over the panel", menu.isShowing());
        }
    }

    private static void tap(View decor, float x, float y) {
        for (int action : new int[] {MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            MotionEvent event = MotionEvent.obtain(0, 0, action, x, y, 0);
            decor.dispatchTouchEvent(event);
            event.recycle();
        }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
    }

    private static void fold(View content, Rect hinge) {
        // What the window itself says of its screen comes first.
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        androidx.core.util.Consumer<androidx.window.layout.WindowLayoutInfo> listener =
                org.robolectric.util.ReflectionHelpers.getField(content.getTag(com.limelight.R.id.adaptive_layout), "listener");
        listener.accept(new androidx.window.layout.WindowLayoutInfo(hinge == null ? Collections.emptyList() : Collections.singletonList(new FoldingFeature() {
            @Override public Rect getBounds() { return new Rect(hinge); }
            @Override public boolean isSeparating() { return true; }
            @Override public State getState() { return State.HALF_OPENED; }
            @Override public Orientation getOrientation() { return Orientation.HORIZONTAL; }
            @Override public OcclusionType getOcclusionType() { return OcclusionType.NONE; }
        })));
    }
}
