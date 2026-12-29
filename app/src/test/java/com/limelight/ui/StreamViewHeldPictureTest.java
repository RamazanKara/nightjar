package com.limelight.ui;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Region;
import android.view.View;
import android.widget.FrameLayout;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import static org.junit.Assert.*;

/** Tests that {@link StreamView} draws the last picture of a dropped stream where its video was. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class StreamViewHeldPictureTest {
    private static final int WIDTH = 200, HEIGHT = 100;

    /** A window of 200 x 100 with a stream view in it, as in the stream's layout. */
    private static StreamView inWindow(int scalingMode, int videoWidth, int videoHeight) {
        FrameLayout window = new FrameLayout(RuntimeEnvironment.getApplication());
        StreamView view = new StreamView(window.getContext());
        view.initializeSurface();
        window.addView(view, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        view.setVideoScaling(scalingMode, VideoScaling.CENTER, videoWidth, videoHeight);
        layOut(view);
        return view;
    }

    private static void layOut(StreamView view) {
        View window = (View) view.getParent();
        window.measure(View.MeasureSpec.makeMeasureSpec(WIDTH, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(HEIGHT, View.MeasureSpec.EXACTLY));
        window.layout(0, 0, WIDTH, HEIGHT);
    }

    /** Left half red, right half blue; {@code padding} columns of green after them. */
    private static Bitmap picture(int width, int height, int padding) {
        Bitmap picture = Bitmap.createBitmap(width + padding, height, Bitmap.Config.ARGB_8888);
        for (int x = 0; x < width + padding; x++) {
            for (int y = 0; y < height; y++) {
                picture.setPixel(x, y, x >= width ? Color.GREEN : x < width / 2 ? Color.RED : Color.BLUE);
            }
        }
        return picture;
    }

    private static Bitmap drawn(StreamView view) {
        Bitmap window = Bitmap.createBitmap(WIDTH, HEIGHT, Bitmap.Config.ARGB_8888);
        ((View) view.getParent()).draw(new Canvas(window));
        return window;
    }

    @Test public void thePictureStandsWhereTheVideoWas() {
        // Square video in a wide window: bars at the sides, in the middle 100 x 100.
        StreamView fit = inWindow(VideoScaling.FIT, 100, 100);
        fit.holdPicture(fit.heldPicture(picture(50, 50, 0)));
        Bitmap shown = drawn(fit);
        assertEquals("the bar stays a bar", 0, shown.getPixel(20, 50));
        assertEquals(Color.RED, shown.getPixel(60, 50));
        assertEquals(Color.BLUE, shown.getPixel(140, 50));
        assertEquals(0, shown.getPixel(180, 50));

        // Fill: the video is as wide as the window and cut at the top and bottom.
        StreamView fill = inWindow(VideoScaling.FILL, 100, 100);
        int video = drawn(fill).getPixel(20, 50);
        fill.holdPicture(fill.heldPicture(picture(50, 50, 0)));
        shown = drawn(fill);
        assertEquals(Color.RED, shown.getPixel(20, 50));
        assertEquals(Color.BLUE, shown.getPixel(180, 50));

        fill.holdPicture(null);
        assertFalse(fill.holdsPicture());
        assertEquals("gone: the video's own look again", video, drawn(fill).getPixel(20, 50));
    }

    /** What Android is told of the window: where nothing is drawn, so that it leaves the window out there. */
    private static boolean seeThrough(StreamView view) {
        Region region = new Region();
        ((View) view.getParent()).gatherTransparentRegion(region);
        return region.contains(WIDTH / 2, HEIGHT / 2);
    }

    /** The next stream's screen stayed black: its picture was drawn, and Android did not show it. */
    @Test public void androidIsToldThatThePictureCoversTheVideo() {
        StreamView view = inWindow(VideoScaling.FIT, 200, 100);
        // A video surface that has a picture, which Robolectric's never gets.
        view.addView(new View(view.getContext()) {
            @Override public boolean gatherTransparentRegion(Region region) {
                region.op(0, 0, WIDTH, HEIGHT, Region.Op.UNION);
                return false;
            }
        });
        layOut(view);
        assertTrue("the video shows through the window", seeThrough(view));
        assertFalse(view.isLayoutRequested());

        view.holdPicture(view.heldPicture(picture(200, 100, 0)));
        assertTrue("Android asks again only at a layout", view.isLayoutRequested());
        layOut(view);
        assertFalse(seeThrough(view));

        view.holdPicture(null);
        assertTrue("and once more for the video", view.isLayoutRequested());
        layOut(view);
        assertTrue(seeThrough(view));
    }

    /** AV1 from AMD encoders: the copy holds the padding too, which the next stream's view knows nothing of yet. */
    @Test public void thePaddingAroundTheStreamIsNotShown() {
        StreamView dropped = inWindow(VideoScaling.FIT, 200, 100);
        dropped.setDecodedPadding(250, 100, 200, 100);
        layOut(dropped);
        StreamView next = inWindow(VideoScaling.FIT, 200, 100);
        next.holdPicture(dropped.heldPicture(picture(200, 100, 50)));
        Bitmap shown = drawn(next);
        assertEquals(Color.RED, shown.getPixel(95, 50));
        assertEquals("not squeezed", Color.BLUE, shown.getPixel(105, 50));
        assertEquals("no padding", Color.BLUE, shown.getPixel(195, 50));
    }
}
