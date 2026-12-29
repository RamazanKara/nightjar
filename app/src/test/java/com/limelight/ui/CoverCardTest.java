package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Bitmap;
import android.graphics.drawable.ColorDrawable;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;

import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

/** What keeps a focus move cheap: no offscreen layer per cover, and only the two covers it concerns touched. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 30, application = Application.class)
public class CoverCardTest {
    private ActivityController<UiNavigationTest.Screen> controller;
    private CoverCard a;
    private CoverCard b;
    private CoverCard c;
    private View elsewhere;

    @Before
    public void attach() {
        controller = Robolectric.buildActivity(UiNavigationTest.Screen.class).setup().visible();
        FrameLayout root = new FrameLayout(controller.get());
        controller.get().setContentView(root);
        elsewhere = new View(controller.get());
        elsewhere.setFocusableInTouchMode(true);
        root.addView(elsewhere);
        a = card(root);
        b = card(root);
        c = card(root);
    }

    @After
    public void detach() {
        controller.close();
    }

    private CoverCard card(FrameLayout root) {
        CoverCard card = (CoverCard) LayoutInflater.from(root.getContext()).inflate(R.layout.console_card_cover, root, false);
        card.setFocusableInTouchMode(true);
        root.addView(card);
        return card;
    }

    @Test
    public void aCoverNeedsNoOffscreenLayer() {
        View frame = a.findViewById(R.id.console_cover_frame);
        assertTrue(frame instanceof CoverFrame);
        assertFalse("each cover would otherwise cost a render pass on each frame", frame.hasOverlappingRendering());
        assertFalse(a.hasOverlappingRendering());
    }

    @Test
    public void focusRingsTheCoverAndLeavesEveryOtherOneAlone() {
        assertTrue(a.requestFocus());
        ShadowLooper.idleMainLooper();
        assertTrue(a.showsFocus());
        for (CoverCard card : new CoverCard[] {a, b, c}) {
            assertEquals("nothing zooms", 1f, card.getScaleX(), 0f);
            assertEquals("nothing dims", 1f, card.findViewById(R.id.console_cover_frame).getAlpha(), 0f);
        }
        assertTrue(b.requestFocus());
        ShadowLooper.idleMainLooper();
        assertFalse(a.showsFocus());
        assertTrue(b.showsFocus());
        assertFalse(c.showsFocus());
    }

    /** A pointer lifts a cover as it lifts a button: its art one step, for as long as it is there. */
    @Test
    public void aPointerLiftsTheArtAndLeavesItAsItWas() {
        a.measure(View.MeasureSpec.makeMeasureSpec(200, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        a.layout(0, 0, 200, a.getMeasuredHeight());
        int rest = middle(a);
        a.setHovered(true);
        assertTrue("pointed at, the art is lifted", rest != middle(a));
        a.setHovered(false);
        assertEquals(rest, middle(a));
    }

    private static int middle(CoverCard card) {
        View art = card.findViewById(R.id.console_cover_frame);
        Bitmap drawn = Bitmap.createBitmap(card.getWidth(), card.getHeight(), Bitmap.Config.ARGB_8888);
        card.draw(new android.graphics.Canvas(drawn));
        return drawn.getPixel(art.getWidth() / 2, art.getTop() + art.getHeight() / 2);
    }

    @Test
    public void thePlaceholderIsPaintedOnlyWhereNoOpaqueArtHidesIt() {
        PosterImageView art = a.findViewById(R.id.console_cover);
        assertTrue("no art yet", art.needsPlaceholder());

        Bitmap opaque = Bitmap.createBitmap(30, 45, Bitmap.Config.ARGB_8888);
        opaque.eraseColor(0xFF336699);
        opaque.setHasAlpha(false);
        art.setImageBitmap(opaque);
        assertFalse("an opaque cover fills the frame", art.needsPlaceholder());

        art.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        assertTrue("an icon in the middle does not", art.needsPlaceholder());

        art.setScaleType(ImageView.ScaleType.CENTER_CROP);
        Bitmap seeThrough = Bitmap.createBitmap(30, 45, Bitmap.Config.ARGB_8888);
        art.setImageBitmap(seeThrough);
        assertTrue("art with transparency sits on it", art.needsPlaceholder());

        art.setImageDrawable(new ColorDrawable(0x80FF0000));
        assertTrue(art.needsPlaceholder());
    }
}
