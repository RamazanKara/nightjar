package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Shader;
import android.graphics.drawable.Drawable;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.util.LruCache;
import android.view.Gravity;

import androidx.appcompat.content.res.AppCompatResources;
import androidx.appcompat.widget.AppCompatTextView;
import androidx.core.content.ContextCompat;
import androidx.core.content.res.ResourcesCompat;
import androidx.core.widget.TextViewCompat;

import com.limelight.R;

import java.nio.charset.StandardCharsets;
import java.util.Locale;

/**
 * What a game with no art shows in its cover's slot: a stone in one of eight hues, cut into four flat facets by the title's hash, and
 * the title at its bottom start. The same title looks the same on Android and the desktop client (nightjar_policy::tile, and
 * client/design/README.md, "No-art tile"). The loaders write the title and show or hide this view like the plain text it replaces.
 */
public class NoArtTile extends AppCompatTextView {
    private static final int FNV_OFFSET = 0x811C9DC5;
    private static final int FNV_PRIME = 0x01000193;
    private static final int HUES = 8;
    /** Where the facets meet, as fractions of the tile's width and height. */
    private static final float[][] MEET = {{.64f, .30f}, {.34f, .36f}, {.72f, .42f}, {.44f, .24f}};
    /** Each facet's light: white at this strength above zero, black at its absolute value below. */
    private static final float[] LIGHT = {.10f, .05f, -.08f, -.16f};
    /** CSS's 145 degrees: down and to the end. */
    private static final float GRADIENT_X = (float) Math.sin(Math.toRadians(145));
    private static final float GRADIENT_Y = (float) -Math.cos(Math.toRadians(145));
    private static final float LINE_HEIGHT = 1.08f;
    private static final float TRACKING = -.01f;
    private static final float GLYPH_TOP = .22f;
    private static final float GLYPH_WIDTH = .46f;
    /** The symbol where it stands alone, in the tile's middle. */
    private static final float GLYPH_ALONE = .56f;
    private static final int[][] PAIR = {
            {R.color.nj_tile_pair0_top, R.color.nj_tile_pair0_bottom}, {R.color.nj_tile_pair1_top, R.color.nj_tile_pair1_bottom},
            {R.color.nj_tile_pair2_top, R.color.nj_tile_pair2_bottom}, {R.color.nj_tile_pair3_top, R.color.nj_tile_pair3_bottom},
            {R.color.nj_tile_pair4_top, R.color.nj_tile_pair4_bottom}, {R.color.nj_tile_pair5_top, R.color.nj_tile_pair5_bottom},
            {R.color.nj_tile_pair6_top, R.color.nj_tile_pair6_bottom}, {R.color.nj_tile_pair7_top, R.color.nj_tile_pair7_bottom},
    };
    private static final int AMBIENT_W = 64;
    private static final int AMBIENT_H = 96;
    private static final LruCache<Integer, Bitmap> AMBIENTS = new LruCache<>(HUES);

    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint light = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path[] faces = {new Path(), new Path(), new Path(), new Path()};
    private final float titleScale;
    private final float titleMinScale;
    private final float insetScale;
    private Drawable glyph;
    private boolean besideName, captioned;
    private int shapedW;
    private int shapedH;
    private String shapedTitle;
    private int fittedWidth;
    private String fittedTitle;
    private int foot;

    public NoArtTile(Context context) {
        this(context, null);
    }

    public NoArtTile(Context context, AttributeSet attrs) {
        super(context, attrs);
        Resources res = context.getResources();
        titleScale = ResourcesCompat.getFloat(res, R.dimen.nj_tile_title_scale);
        titleMinScale = ResourcesCompat.getFloat(res, R.dimen.nj_tile_title_min_scale);
        insetScale = ResourcesCompat.getFloat(res, R.dimen.nj_tile_inset_scale);
        TextViewCompat.setTextAppearance(this, R.style.TextAppearance_Nightjar_Title);
        setTextColor(Color.WHITE);
        setGravity(Gravity.BOTTOM | Gravity.START);
        setMaxLines(3);
        setEllipsize(TextUtils.TruncateAt.END);
        setIncludeFontPadding(false);
        setLetterSpacing(TRACKING);
    }

    /**
     * For a tile whose title stands beside it in large words: one with a symbol shows the symbol alone, so "Desktop" is not
     * read twice. A tile without a symbol keeps its title, as a cover has it too.
     */
    public void setBesideName(boolean besideName) {
        if (this.besideName == besideName) return;
        this.besideName = besideName;
        shapedTitle = null;
        invalidate();
    }

    /** Keeps the title over what stands on the tile's foot, {@code px} high: a chip. 0 while nothing does. */
    public void setFoot(int px) {
        if (foot == px) return;
        foot = px;
        fittedTitle = null;
        requestLayout();
    }

    /** A caption painted over this tile already supplies its name. */
    public void setCaptioned(boolean captioned) {
        if (this.captioned == captioned) return;
        this.captioned = captioned;
        shapedTitle = null;
        invalidate();
    }

    boolean writes(String title) {
        return !captioned && (!besideName || glyphOf(title) == 0);
    }

    /** FNV-1a over the lowercase title's UTF-8. */
    public static int hash(String title) {
        int hash = FNV_OFFSET;
        for (byte b : title.toLowerCase(Locale.ROOT).getBytes(StandardCharsets.UTF_8)) {
            hash ^= b & 0xFF;
            hash *= FNV_PRIME;
        }
        return hash;
    }

    /** Which of the eight hues this title gets, by the rule the console's generated covers use. */
    public static int pairOf(String title) {
        int hash = hash(title);
        return ((hash >>> 5) ^ hash) & (HUES - 1);
    }

    /** The four facets' corners as fractions of the tile, three points each: as {@code tile_facets} in nightjar_policy places them. */
    static float[][] facets(String title) {
        int hash = hash(title);
        float[] meet = MEET[(hash >>> 8) & 3];
        float start = .62f + .04f * ((hash >>> 10) & 3);
        float end = .66f + .04f * ((hash >>> 12) & 3);
        return new float[][] {
                {meet[0], meet[1], 0f, 0f, 1f, 0f},
                {meet[0], meet[1], 0f, 0f, 0f, start},
                {meet[0], meet[1], 1f, 0f, 1f, end},
                {meet[0], meet[1], 0f, start, 1f, end},
        };
    }

    /** The title's gradient across a {@code w} by {@code h} face, from the hue's top at the top start to its bottom. */
    public static Shader gradient(Context context, String title, int w, int h) {
        int[] pair = PAIR[pairOf(title)];
        // The ends of a CSS gradient line, so the corners get the pure colours.
        float half = (Math.abs(w * GRADIENT_X) + Math.abs(h * GRADIENT_Y)) / 2f;
        float cx = w / 2f;
        float cy = h / 2f;
        return new LinearGradient(cx - GRADIENT_X * half, cy - GRADIENT_Y * half, cx + GRADIENT_X * half, cy + GRADIENT_Y * half,
                ContextCompat.getColor(context, pair[0]), ContextCompat.getColor(context, pair[1]), Shader.TileMode.CLAMP);
    }

    /**
     * What a tile gives the backdrop where a cover would give its art: its gradient, alone. One small bitmap per hue, the blur
     * reads it like a cover.
     */
    public static Bitmap ambientSource(Context context, String title) {
        int pair = pairOf(title);
        Bitmap made = AMBIENTS.get(pair);
        if (made != null) return made;
        made = Bitmap.createBitmap(AMBIENT_W, AMBIENT_H, Bitmap.Config.ARGB_8888);
        Paint paint = new Paint();
        paint.setShader(gradient(context, title, AMBIENT_W, AMBIENT_H));
        new Canvas(made).drawRect(0, 0, AMBIENT_W, AMBIENT_H, paint);
        AMBIENTS.put(pair, made);
        return made;
    }

    /** The PC's desktop and launchers show what they are; every other title is only its name. */
    static int glyphOf(String title) {
        switch (title.trim().toLowerCase(Locale.ROOT)) {
            case "desktop": return R.drawable.ic_glass_pcs;
            case "big picture": case "steam big picture": return R.drawable.ic_gamepad;
            case "playnite (fullscreen)": case "playnite fullscreen": case "playnite big picture":
                return R.drawable.ic_library;
            default: return 0;
        }
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        int width = MeasureSpec.getSize(widthMeasureSpec);
        String title = String.valueOf(getText());
        if (width > 0 && (width != fittedWidth || !title.equals(fittedTitle))) fit(width, title);
        super.onMeasure(widthMeasureSpec, heightMeasureSpec);
    }

    /** Sizes come from the width: a tile is the same picture in a list as in a hero. */
    private void fit(int width, String title) {
        fittedWidth = width;
        fittedTitle = title;
        int inset = Math.round(width * insetScale);
        setPadding(inset, inset, inset, Math.max(inset, foot));
        float size = width * titleScale;
        Paint measure = new Paint(getPaint());
        measure.setTextSize(size);
        if (measure.measureText(longestWord(title)) > width - 2 * inset) size = width * titleMinScale;
        setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size);
        TextViewCompat.setLineHeight(this, Math.max(1, Math.round(size * LINE_HEIGHT)));
    }

    static String longestWord(String title) {
        String longest = "";
        for (String word : title.trim().split("\\s+")) {
            if (word.length() > longest.length()) longest = word;
        }
        return longest;
    }

    /** The size the title is set in now, for tests. */
    float titleSize() {
        return getTextSize();
    }

    private void shape(int w, int h, String title) {
        shapedW = w;
        shapedH = h;
        shapedTitle = title;
        fill.setShader(gradient(getContext(), title, w, h));
        float[][] facets = facets(title);
        for (int i = 0; i < faces.length; i++) {
            float[] at = facets[i];
            faces[i].rewind();
            faces[i].moveTo(at[0] * w, at[1] * h);
            faces[i].lineTo(at[2] * w, at[3] * h);
            faces[i].lineTo(at[4] * w, at[5] * h);
            faces[i].close();
        }
        int id = glyphOf(title);
        glyph = id == 0 ? null : AppCompatResources.getDrawable(getContext(), id);
        if (glyph == null) return;
        glyph = glyph.mutate();
        glyph.setTint(Color.WHITE);
        boolean alone = !writes(title);
        int size = Math.round(w * (alone ? GLYPH_ALONE : GLYPH_WIDTH));
        int top = alone ? (h - size) / 2 : Math.round(h * GLYPH_TOP);
        glyph.setBounds((w - size) / 2, top, (w + size) / 2, top + size);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        int w = getWidth();
        int h = getHeight();
        String title = String.valueOf(getText());
        if (w != shapedW || h != shapedH || !title.equals(shapedTitle)) shape(w, h, title);
        canvas.drawRect(0, 0, w, h, fill);
        for (int i = 0; i < faces.length; i++) {
            light.setColor((Math.round(Math.abs(LIGHT[i]) * 255f) << 24) | (LIGHT[i] > 0 ? 0xFFFFFF : 0));
            canvas.drawPath(faces[i], light);
        }
        if (glyph != null) glyph.draw(canvas);
        if (writes(title)) super.onDraw(canvas);
    }
}
