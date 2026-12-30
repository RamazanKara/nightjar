package com.limelight.ui;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import android.content.Context;
import android.graphics.Bitmap;
import android.view.View;

import androidx.appcompat.view.ContextThemeWrapper;
import androidx.core.content.ContextCompat;
import org.robolectric.RuntimeEnvironment;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

/** Android, the desktop client and the console give a title the same look: the values are those of nightjar_policy::tile. */
@RunWith(RobolectricTestRunner.class)
@org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = android.app.Application.class)
public class NoArtTileTest {
    /** {@code meet}, {@code start} and {@code end} are the steps of the title's hash that place the facets. */
    private static void pinned(String title, int hash, int pair, int meet, int start, int end) {
        assertEquals(title, hash, NoArtTile.hash(title));
        assertEquals(title, pair, NoArtTile.pairOf(title));
        float[] at = MEET[meet];
        float left = .62f + .04f * start, right = .66f + .04f * end;
        float[][] expected = {{at[0], at[1], 0, 0, 1, 0}, {at[0], at[1], 0, 0, 0, left}, {at[0], at[1], 1, 0, 1, right},
                {at[0], at[1], 0, left, 1, right}};
        float[][] facets = NoArtTile.facets(title);
        assertEquals(4, facets.length);
        for (int i = 0; i < 4; i++) assertArrayEquals(title + " facet " + i, expected[i], facets[i], 1e-6f);
    }

    private static final float[][] MEET = {{.64f, .30f}, {.34f, .36f}, {.72f, .42f}, {.44f, .24f}};

    @Test
    public void theHashPicksWhatTheConsoleAndTheDesktopClientPick() {
        pinned("", 0x811c9dc5, 3, 1, 3, 1);
        pinned("a", 0xe40c292c, 5, 1, 2, 2);
        pinned("Ashen Crown", 0x261a7d3b, 2, 1, 3, 3);
        pinned("Starfall Vanguard", 0x3d59f562, 1, 1, 1, 3);
        pinned("Skybound", 0x9069341e, 6, 0, 1, 3);
        pinned("Tidebreaker", 0x47bc4ea3, 6, 2, 3, 0);
        pinned("Frost Peak", 0x983f55c8, 6, 1, 1, 1);
        pinned("Wayfarer", 0x1b53be86, 2, 2, 3, 3);
        pinned("Desktop", 0xdd8087b3, 6, 3, 1, 0);
        pinned("Lunar Base", 0x72263bf0, 7, 3, 2, 3);
        pinned("Big Picture", 0x988584b3, 6, 0, 1, 0);
        pinned("Photo Frame", 0x5eca700a, 2, 0, 0, 3);
        pinned("Karaoke Night", 0xdb5e012f, 6, 1, 0, 0);
        pinned("Game Launcher", 0x6ef16931, 0, 1, 2, 2);
        pinned("Media Center", 0xf6243618, 0, 2, 1, 3);
        pinned("Studio PC", 0x92b89bf8, 7, 3, 2, 1);
        pinned("Game-room PC", 0x44a970ca, 4, 0, 0, 3);
        pinned("日本語", 0x805f5ce7, 0, 0, 3, 1);
    }

    @Test
    public void capitalsDoNotChangeTheLook() {
        assertEquals(NoArtTile.hash("Lunar Base"), NoArtTile.hash("LUNAR BASE"));
    }

    @Test
    public void theDesktopAndLaunchersShowAGlyph() {
        assertEquals(R.drawable.ic_glass_pcs, NoArtTile.glyphOf(" Desktop"));
        assertEquals(R.drawable.ic_gamepad, NoArtTile.glyphOf("Big Picture"));
        assertEquals(R.drawable.ic_gamepad, NoArtTile.glyphOf("Steam Big Picture"));
        assertEquals(R.drawable.ic_library, NoArtTile.glyphOf("Playnite (Fullscreen)"));
        assertEquals(R.drawable.ic_library, NoArtTile.glyphOf(" playnite fullscreen "));
        assertEquals(0, NoArtTile.glyphOf("Desktop Tower"));
    }

    /** On the stage the title stands beside the tile: "Desktop" is not read twice there, and a tile without a symbol is not left bare. */
    @Test
    public void besideItsNameATileWithASymbolShowsTheSymbolAlone() {
        NoArtTile tile = laidOut("Desktop", 300);
        assertTrue(tile.writes("Desktop"));
        tile.setBesideName(true);
        assertFalse(tile.writes("Desktop"));
        assertFalse(tile.writes("Steam Big Picture"));
        assertTrue(tile.writes("Lunar Base"));
    }

    private static Context themed() {
        return new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.AppTheme);
    }

    private static NoArtTile laidOut(String title, int width) {
        NoArtTile tile = new NoArtTile(themed());
        tile.setText(title);
        tile.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(width * 3 / 2, View.MeasureSpec.EXACTLY));
        tile.layout(0, 0, width, width * 3 / 2);
        return tile;
    }

    @Test
    public void theTitleTakesItsSizeAndInsetFromTheWidth() {
        NoArtTile tile = laidOut("Lunar Base", 300);
        assertEquals(30, tile.getPaddingLeft());
        assertEquals(30, tile.getPaddingTop());
        assertEquals(300 * .16f, tile.titleSize(), .5f);
        assertEquals(3, tile.getMaxLines());
    }

    @Test
    public void aWordTooLongToFitDropsOnceToTheSmallerSize() {
        NoArtTile tile = laidOut("Supercalifragilisticexpialidocious", 300);
        assertEquals(300 * .125f, tile.titleSize(), .5f);
    }

    @Test
    public void theLongestWordIsTheOneThatMustFit() {
        assertEquals("Extraordinary", NoArtTile.longestWord("  An Extraordinary Day "));
    }

    @Test
    public void theAmbientIsTheTilesOwnGradientOnePerPair() {
        Context context = themed();
        Bitmap ambient = NoArtTile.ambientSource(context, "Lunar Base");
        assertSame(ambient, NoArtTile.ambientSource(context, "Studio PC"));
        assertNotEquals(ambient, NoArtTile.ambientSource(context, "Big Picture"));
        // From the top-left corner: close to the pair's token, and not the page's colour.
        int topLeft = ambient.getPixel(0, 0);
        int token = ContextCompat.getColor(context, R.color.nj_tile_pair7_top);
        assertTrue(Math.abs(android.graphics.Color.red(topLeft) - android.graphics.Color.red(token)) < 40);
    }
}
