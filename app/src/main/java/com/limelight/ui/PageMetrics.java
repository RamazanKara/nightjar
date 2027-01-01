package com.limelight.ui;

import android.content.Context;
import android.content.res.Configuration;

/**
 * The numbers of a page in each form (client/design/README.md, "The frame" and "The stage in numbers"), in dp unless a name says
 * pixels. A landscape window at least 600 high, a tablet's, has the desktop's; chosen in code for {@link GlassForm}'s reason.
 */
public final class PageMetrics {
    public final GlassForm form;
    /** A tablet in landscape: the desktop's sizes. */
    public final boolean large;
    /** The content's side margin. */
    public final int margin;
    /** How high the art, the words and the actions stand, the top bar included, without the window's own top inset. */
    public final int stage;
    /** The free space under the stage's actions. */
    public final int underActions;
    /** A cover on a shelf. */
    public final int cover;
    /** From the stage's title down to its facts, and on to its actions. */
    public final int titleTop, factsTop, actionsTop;
    private final float density;
    /** The least a finger needs. */
    public static final int TOUCH = 48;

    /** A page wider than this stands in the middle of its window. */
    private static final int MAX_PAGE = 1760;
    private static final int PHONE_STAGE_MIN = 300, PHONE_STAGE_MAX = 460;

    public static PageMetrics of(Context context) {
        Configuration config = context.getResources().getConfiguration();
        return new PageMetrics(GlassForm.of(context), config.screenWidthDp, config.screenHeightDp,
                context.getResources().getDisplayMetrics().density);
    }

    PageMetrics(GlassForm form, int width, int height, float density) {
        this.form = form;
        this.density = density;
        large = form == GlassForm.HANDHELD && height >= 600;
        boolean phone = form == GlassForm.PHONE;
        margin = form == GlassForm.TELEVISION ? 48 : large ? 40 : phone && width < 600 ? 16 : 24;
        stage = phone ? Math.max(PHONE_STAGE_MIN, Math.min(PHONE_STAGE_MAX, Math.round(height * .45f)))
                : form == GlassForm.TELEVISION ? 276
                : large ? Math.max(400, Math.min(760, Math.round(height * .56f))) : 272;
        underActions = phone ? 0 : large ? 24 : 12;
        cover = form == GlassForm.TELEVISION ? 110 : phone ? 128 : large ? 152 : 106;
        titleTop = large ? 6 : 2;
        factsTop = large ? 8 : 4;
        actionsTop = large ? 24 : 16;
    }

    /** Between the actions of a page, in pixels: the focus ring around one stays clear of the next. */
    public static int actionGap(Context context) {
        return Math.round(new FocusRing(context).outset() + 4 * context.getResources().getDisplayMetrics().density);
    }

    /** How far a focus ring reaches past what it stands around, in pixels. */
    public static int ringReach(Context context) {
        return (int) Math.ceil(new FocusRing(context).outset());
    }

    public boolean phone() {
        return form == GlassForm.PHONE;
    }

    public int px(float dp) {
        return Math.round(dp * density);
    }

    public int marginPx() {
        return px(margin);
    }

    /** What a page of {@code room} pixels keeps free on each side besides its margin: a very wide window centres it. */
    public int centring(int room) {
        return Math.max(0, (room - px(MAX_PAGE)) / 2);
    }
}
