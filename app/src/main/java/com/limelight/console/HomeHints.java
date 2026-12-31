package com.limelight.console;

import android.content.Context;
import android.graphics.LinearGradient;
import android.graphics.Shader;
import android.graphics.drawable.ShapeDrawable;
import android.graphics.drawable.shapes.RectShape;
import android.view.View;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.InputSource;
import com.limelight.ui.KeyCaps;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginSession;

/**
 * The button hints of Home on a phone and a handheld: a key cap and a word for Go and More on what has focus, for the device
 * in the hand. They change on the next input with no animation, and are gone for touch and a mouse.
 */
public final class HomeHints {
    private static final int FADE_DP = 16, LINE_DP = 26, BOTTOM_DP = 18;
    /** A TV may cut off as much as 27 dp at the foot of its picture. */
    private static final int TV_BOTTOM_DP = 28;

    private final Context context;
    private final TextView view;
    private InputSource source;
    private int vendor;
    private CharSequence go;
    private CharSequence more;

    /** {@code view} may be null: a layout without the floating line. */
    HomeHints(Context context, TextView view, InputSource start) {
        this.context = context;
        this.view = view;
        this.source = start;
        write();
    }

    // A trial already has actions at the foot of the TV. Leave the full row to the focused game.
    private static boolean trial(PageMetrics metrics) {
        return metrics.form == GlassForm.TELEVISION && PluginSession.trial();
    }

    private static int bottomDp(PageMetrics metrics) {
        return metrics.form == GlassForm.TELEVISION ? TV_BOTTOM_DP : BOTTOM_DP;
    }

    /** What a page that scrolls keeps free at its foot for the line and its fade, in pixels, over what the window takes. */
    public static int room(PageMetrics metrics) {
        return trial(metrics) ? 0 : metrics.px(FADE_DP + LINE_DP + bottomDp(metrics));
    }

    /** What the line itself takes at the page's foot, in pixels. */
    public static int foot(PageMetrics metrics) {
        return trial(metrics) ? 0 : metrics.px(LINE_DP + bottomDp(metrics));
    }

    /** The same for this very line: large type makes it higher than the room every page keeps. */
    public static int foot(PageMetrics metrics, TextView line) {
        return trial(metrics) ? 0 : Math.max(foot(metrics), KeyCaps.lineHeight(line.getPaint()) + metrics.px(bottomDp(metrics)));
    }

    /** What Home's first row keeps free for the line while keys are in use, in pixels. For touch there is no line, and a TV has its own room. */
    static int overLine(PageMetrics metrics) {
        InputSource hand = InputSource.last();
        return metrics.form != GlassForm.HANDHELD || hand == null || hand == InputSource.NONE ? 0 : room(metrics);
    }

    /** The line's place at the page's foot, between what the window and the page's margin take. */
    public static void place(TextView line, PageMetrics metrics, int left, int right, int bottom) {
        line.setPadding(left + metrics.marginPx(), metrics.px(FADE_DP), right + metrics.marginPx(), bottom + metrics.px(bottomDp(metrics)));
    }

    /**
     * For a line over a page that scrolls: the page passes under a fade of its canvas, so the keys never stand on its words. The fade is
     * the room over the words, however much the window takes under them.
     */
    public static void fade(TextView line) {
        int canvas = MaterialColors.getColor(line, R.attr.glassCanvas);
        // Without a shape it never asks for its shader and stays black.
        ShapeDrawable fade = new ShapeDrawable(new RectShape());
        fade.setShaderFactory(new ShapeDrawable.ShaderFactory() {
            @Override public Shader resize(int width, int height) {
                float solid = Math.min(1f, line.getPaddingTop() / (float) Math.max(1, height));
                return new LinearGradient(0, 0, 0, height, new int[] {canvas & 0x00FFFFFF, canvas, canvas}, new float[] {0f, solid, 1f},
                        Shader.TileMode.CLAMP);
            }
        });
        line.setBackground(fade);
    }

    /** The next input came from {@code next} (null says nothing) on a device of {@code nextVendor}. */
    void onInput(InputSource next, int nextVendor) {
        if (next == null || (next == source && nextVendor == vendor)) return;
        source = next;
        vendor = nextVendor;
        write();
    }

    /** What Go and More do on what has focus now; a null word has no hint, two nulls no line. */
    void onFocus(CharSequence goWord, CharSequence moreWord) {
        go = goWord;
        more = moreWord;
        write();
    }

    InputSource source() {
        return source;
    }

    int vendor() {
        return vendor;
    }

    private void write() {
        if (view == null) return;
        CharSequence text = line(context, source, vendor, go, more);
        boolean shown = text != null;
        if (shown) view.setText(text);
        view.setVisibility(shown ? View.VISIBLE : View.GONE);
        // A hero's refresh changes the word during a layout pass, whose request can get lost: the line would keep its old width.
        if (shown && view.isInLayout()) view.post(view::requestLayout);
    }

    /** The line with its keys drawn as key caps; null when there is nothing to say on this source. */
    public static CharSequence line(Context context, InputSource source, int vendor, CharSequence go, CharSequence more) {
        if (PluginSession.trial() && GlassForm.of(context) == GlassForm.TELEVISION) return null;
        return source == null ? null : KeyCaps.line(context, source.goKey(context, vendor), go, source.moreKey(context, vendor), more);
    }
}
