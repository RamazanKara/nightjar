/**
 * How the stats over a stream look (GameOverlays, on the device and on an external screen): the room around their words, the face
 * their figures are in, and how much of the game shows through. It holds nothing and draws nothing by itself.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Color;
import android.graphics.Typeface;
import android.view.View;
import android.widget.TextView;

import com.limelight.R;

public final class StatsPanel {
    private StatsPanel() { }

    /** The panel's room around its words; the smallest line has less. */
    public static void pad(View panel, boolean tight, TextView... columns) {
        Resources res = panel.getResources();
        int side = res.getDimensionPixelSize(tight ? R.dimen.stream_hud_pad_tight : R.dimen.stream_hud_pad);
        int above = res.getDimensionPixelSize(tight ? R.dimen.stream_hud_pad_y_tight : R.dimen.stream_hud_pad_y);
        for (TextView column : columns) column.setPadding(side, column.getPaddingTop(), side, column.getPaddingBottom());
        panel.setPadding(panel.getPaddingLeft(), above, panel.getPaddingRight(), above);
    }

    /**
     * One line is strong; a longer layout is plain under its strong headings. {@code terminal} is Classic, in the typewriter's face.
     * The figures keep one width, so the words stand still while the values change. The stats' own Figtree has them so, and where the
     * system's face stands in for it, that is left to the system: with a font feature (tnum) Android keeps no shaped words and shapes
     * the whole text anew in every pass, once a second beside the video (nightjar#7).
     */
    public static void face(boolean line, boolean terminal, TextView... columns) {
        Context context = columns[0].getContext();
        Typeface face = terminal ? Typeface.MONOSPACE : AppTheme.hudFace(context, line);
        for (TextView column : columns) if (!face.equals(column.getTypeface())) column.setTypeface(face);
    }

    /** The panel's opacity ({@code panelOpacity}, 1 is solid), and the words, which fade less and keep a shadow, {@code strong} for a bright HDR game. */
    public static void opacity(View panel, float panelOpacity, float words, boolean strong, TextView... columns) {
        if (panel.getBackground() instanceof GlassPanelDrawable) ((GlassPanelDrawable) panel.getBackground()).setOpacity(panelOpacity);
        for (TextView column : columns) {
            column.setAlpha(words);
            column.setShadowLayer(strong ? 4f : 2f, 0f, 0f, Color.BLACK);
        }
    }
}
