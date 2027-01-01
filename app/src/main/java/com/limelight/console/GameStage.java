package com.limelight.console;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Shader;
import android.graphics.drawable.GradientDrawable;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.graphics.ColorUtils;
import androidx.core.widget.TextViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.CoverCard;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;
import com.limelight.ui.NoArtTile;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.StageArt;

import java.util.ArrayList;
import java.util.List;

/**
 * The stage a game stands on: its art from edge to edge and up behind the bar, a status line, its title, one line of facts and its
 * actions at the start side, and the sharp cover at the end side when there is no wide art (client/design/README.md, "The stage").
 * Home and a game's page share it. {@link PageMetrics} has the sizes of each form; a long title is set smaller before it is cut, and
 * large type makes the stage taller instead of running into the bar.
 */
public final class GameStage extends ViewGroup {
    private static final int MAX_WORDS = 600, BETWEEN = 48;
    private static final float WORDS_SHARE = .40f;
    /** A low stage gives up this much of its height; its words have a line each and more of the width for it. */
    private static final int LOW = 34;
    private static final float LOW_WORDS_SHARE = .62f;
    /** A phone's words end this far below the art, and carry a scrim of their own from this far above the status line. */
    private static final int PHONE_BELOW_ART = 74, WORDS_SCRIM = 104;
    private static final int PHONE_COVER = 148, PHONE_COVER_TOP = 12, COVER_UNDER_BAR = 8, STAGE_ACTION = 52, PANE_FOOT = 12;
    private float profileTextSize;
    private static final float[] TITLE_STEPS = {1f, .85f, .7f, .6f};

    final PluginStage plugin;
    private final PageMetrics metrics;
    /** Between two actions. */
    private final int actionGap;
    private final StageArt art;
    GameLaunchArt launchArt;
    private final View words;
    private final TextView status, title, facts;
    private final View statusLine, factsLine, statusDot, factsDot;
    private final StageActions actions;
    private final MaterialButton play;
    private final CoverCard cover;
    private final ImageView coverImage;
    private final TextView coverText;
    private final Paint scrim = new Paint(Paint.DITHER_FLAG);
    private final int canvasColor;
    private final float wordsStrength;
    private float titleSize;
    private int insetLeft, insetRight, windowTop, barFoot, over, follow;
    private int stageFoot, actionsFoot, scrimTop = -1;
    private boolean coverShown, coverOver, low;
    /** Where the cover stands, or would, so one that glides in has a place over wide art too ({@link #coverSlot}). */
    private int slotHigh, slotLeft, slotTop;
    /** What a low stage has needed over its height, and for which width: it does not move with every game the keys pass. */
    private int grown, grownWidth;

    public GameStage(Context context) {
        this(context, null);
    }

    public GameStage(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        actionGap = PageMetrics.actionGap(context);
        setClipChildren(false);
        setClipToPadding(false);
        LayoutInflater.from(context).inflate(R.layout.view_stage, this);
        art = findViewById(R.id.stage_art);
        words = findViewById(R.id.stage_words);
        status = findViewById(R.id.stage_status);
        statusLine = findViewById(R.id.stage_status_line);
        statusDot = findViewById(R.id.stage_status_dot);
        title = findViewById(R.id.hero_title);
        facts = findViewById(R.id.hero_line);
        factsLine = findViewById(R.id.stage_facts_line);
        factsDot = findViewById(R.id.stage_facts_dot);
        actions = findViewById(R.id.stage_actions);
        play = findViewById(R.id.hero_play);
        cover = findViewById(R.id.hero_cover);
        coverImage = findViewById(R.id.hero_cover_image);
        coverText = findViewById(R.id.hero_cover_text);
        ((NoArtTile) coverText).setBesideName(true);
        TextViewCompat.setTextAppearance(title, titleStyle(metrics));
        // The appearance brings Material's own ink.
        title.setTextColor(MaterialColors.getColor(title, com.google.android.material.R.attr.colorOnSurface));
        titleSize = title.getTextSize();
        ((LinearLayout.LayoutParams) title.getLayoutParams()).topMargin = metrics.px(metrics.titleTop);
        ((LinearLayout.LayoutParams) factsLine.getLayoutParams()).topMargin = metrics.px(metrics.factsTop);
        if (metrics.phone()) {
            // The ruby action fills the row beside the quiet ones.
            LinearLayout.LayoutParams wide = (LinearLayout.LayoutParams) play.getLayoutParams();
            wide.width = 0;
            wide.weight = 1f;
        }
        // The first key after a finger lands on Play, not on whatever comes first in the tree.
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) play.setFocusedByDefault(true);
        canvasColor = MaterialColors.getColor(this, R.attr.glassCanvas);
        com.limelight.ui.AppTheme.Look look = com.limelight.ui.AppTheme.look(context);
        wordsStrength = look == com.limelight.ui.AppTheme.Look.HIGH_CONTRAST ? .94f : look == com.limelight.ui.AppTheme.Look.DAY ? .84f : .74f;
        follow = metrics.phone() ? 20 : -4;
        plugin = PluginStage.create(this, com.limelight.ui.PluginContext.of(context));
    }

    /** The size a stage's title starts from in each form; a page without games has its PC's name in it. */
    static int titleStyle(PageMetrics metrics) {
        return metrics.phone() ? R.style.TextAppearance_Nightjar_Stage_Phone
                : metrics.form == GlassForm.HANDHELD && !metrics.large ? R.style.TextAppearance_Nightjar_Stage_Handheld
                : R.style.TextAppearance_Nightjar_Stage;
    }

    public StageArt art() {
        return art;
    }

    /** The one ruby action. */
    public MaterialButton play() {
        return play;
    }

    CoverCard cover() {
        return cover;
    }

    ImageView coverImage() {
        return coverImage;
    }

    TextView coverText() {
        return coverText;
    }

    TextView titleView() {
        return title;
    }

    /** A quiet action beside Play; without a word it is a square with its icon. */
    public MaterialButton addAction(int id, int icon, CharSequence word, CharSequence description) {
        GlassButton button = (GlassButton) LayoutInflater.from(getContext()).inflate(R.layout.view_stage_action, actions, false);
        button.setId(id);
        button.setIconResource(icon);
        button.setContentDescription(description);
        button.setTag(R.id.stage_actions, word);
        ((LinearLayout.LayoutParams) button.getLayoutParams()).setMarginStart(actionGap);
        actions.addView(button);
        word(button, metrics.phone() || plugin != null && plugin.ground() ? null : word);
        if (plugin != null && plugin.foot && id != R.id.hero_profile) button.setBare();
        return button;
    }

    /** A button's word, or its icon alone in a square; nothing changes when it has that already. */
    private void word(MaterialButton button, CharSequence word) {
        boolean alone = word == null || word.length() == 0;
        String next = alone ? "" : word.toString();
        if (next.equals(button.getTag(R.id.stage_words))) return;
        button.setTag(R.id.stage_words, next);
        int target = metrics.px(STAGE_ACTION);
        button.setText(next);
        button.setIconPadding(alone ? 0 : metrics.px(9));
        button.setMinWidth(alone ? target : 0);
        button.setMinimumWidth(alone ? target : 0);
        int side = alone ? 0 : metrics.px(18);
        button.setPaddingRelative(alone ? 0 : side - metrics.px(3), button.getPaddingTop(), side, button.getPaddingBottom());
        button.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
    }

    /** The word an action has where there is room for it. */
    void setActionWord(MaterialButton button, CharSequence word, CharSequence description) {
        button.setTag(R.id.stage_actions, word);
        button.setContentDescription(description);
        // A phone's has its word only where the row under Play gave it one.
        if ((plugin == null || !plugin.ground()) && (!metrics.phone() || button.length() > 0)) word(button, word);
        requestLayout();
    }

    /** {@code dot} is a colour attribute, 0 for a line without one. */
    public void setStatus(CharSequence text, int dot) {
        if (plugin != null && plugin.foot) {
            plugin.fact(text, dot);
            text = null;
        }
        line(statusLine, status, statusDot, text, dot);
    }

    public void setFacts(CharSequence text, int dot) {
        if (plugin != null && (plugin.foot || plugin.facts(text))) text = null;
        line(factsLine, facts, factsDot, text, dot);
        if (plugin == null || !plugin.turns() || factsLine.getVisibility() != GONE) return;
        // A game without facts leaves their line empty, so what stands under it keeps its place while the stage turns.
        facts.setText(" ");
        factsDot.setVisibility(GONE);
        factsLine.setVisibility(INVISIBLE);
    }

    public void setTitle(CharSequence text) {
        if (plugin != null) plugin.title(text);
        else if (!text.toString().contentEquals(title.getText())) title.setText(text);
    }

    private static void line(View line, TextView view, View dot, CharSequence text, int color) {
        boolean said = text != null && text.length() > 0;
        line.setVisibility(said ? VISIBLE : GONE);
        if (!said) return;
        if (!text.toString().contentEquals(view.getText())) view.setText(text);
        dot.setVisibility(color == 0 ? GONE : VISIBLE);
        if (color == 0) return;
        GradientDrawable round = new GradientDrawable();
        round.setShape(GradientDrawable.OVAL);
        round.setColor(MaterialColors.getColor(dot, color, Color.GRAY));
        dot.setBackground(round);
    }

    /** The sharp cover beside the words: for a game without wide art. */
    void showCover(boolean show) {
        if (plugin != null && plugin.ground()) show = false;
        if (coverShown == show) return;
        coverShown = show;
        cover.setVisibility(show ? VISIBLE : GONE);
    }

    /**
     * Where the stage stands in the window: the side insets, the window's own top inset, and where the bar over it ends (a phone's own
     * top row there). {@code follow} is the free space down to what comes next, in dp.
     */
    public void place(int left, int windowTop, int right, int barFoot, int follow) {
        if (insetLeft == left && this.windowTop == windowTop && insetRight == right && this.barFoot == barFoot && this.follow == follow) return;
        insetLeft = left;
        insetRight = right;
        this.windowTop = windowTop;
        this.barFoot = barFoot;
        this.follow = follow;
        grown = 0;
        art.setTopInset(windowTop);
        requestLayout();
    }

    /** The page's height between its bars, in pixels, and whether the stage has it to itself. */
    private int roomHeight, paneFoot, overLine;

    /**
     * How high the page is between the bar and what stands at its foot. {@code paneFoot} is where the stage's half of a folded screen
     * ends, from the window's top: the stage fills it; 0 for a flat page.
     */
    void setRoom(int height, int paneFoot) {
        int line = HomeHints.overLine(metrics);
        if (roomHeight == height && this.paneFoot == paneFoot && overLine == line) return;
        roomHeight = height;
        overLine = line;
        this.paneFoot = paneFoot;
        requestLayout();
    }

    /** A TV's Home with large covers: the shelves under the stage need more of the screen. The art behind keeps its size. */
    void setLow(boolean low) {
        if (plugin != null || this.low == low) return;
        this.low = low;
        grown = 0;
        title.setMaxLines(low ? 1 : 2);
        facts.setMaxLines(low ? 1 : 2);
        requestLayout();
    }

    /** What stands over the words under the bar, in pixels: a page's way back. The cover keeps its place beside it. */
    void setOver(int pixels) {
        if (over == pixels) return;
        over = pixels;
        requestLayout();
    }

    /** The page's margin inside a window this wide: a very wide one centres the page. */
    int side(int width) {
        return metrics.marginPx() + metrics.centring(width - insetLeft - insetRight);
    }

    private static int below(View view) {
        return view.getVisibility() == GONE ? 0 : view.getMeasuredHeight();
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        if (plugin != null) {
            int room = roomHeight > 0 ? roomHeight : PluginPlace.windowHeight(getContext()) - barFoot;
            stageFoot = plugin.measure(width, insetLeft, insetRight, barFoot + over, paneFoot > 0 ? paneFoot - barFoot - over : room - over, overLine, paneFoot > 0);
            setMeasuredDimension(width, stageFoot);
            return;
        }
        int content = Math.max(1, width - insetLeft - insetRight - 2 * side(width));
        boolean phone = metrics.phone();
        int gap = metrics.px(metrics.actionsTop);
        // A half that is higher than wide, as of a screen held like a book, has the cover over the words. Beside them it would lie on them.
        coverOver = paneFoot - barFoot > content && !phone;
        // The actions first: what they need is fixed, the words take what is left.
        fitActions(phone ? content : content - (coverShown && !coverOver ? metrics.px(BETWEEN + PHONE_COVER) : 0), phone);
        int wordsRoom = phone ? content : Math.round(Math.min(metrics.px(MAX_WORDS), content * (low ? LOW_WORDS_SHARE : WORDS_SHARE)));
        stageFoot = windowTop + metrics.px(low ? metrics.stage - LOW : metrics.stage);
        if (paneFoot > 0) stageFoot = paneFoot - metrics.px(phone ? PHONE_BELOW_ART + PANE_FOOT : PANE_FOOT);
        actionsFoot = phone ? stageFoot + metrics.px(PHONE_BELOW_ART) : stageFoot - metrics.px(metrics.underActions);
        int least = barFoot + over + metrics.px(phone ? 24 : 4);
        int room = actionsFoot - least - gap - actions.getMeasuredHeight();
        fitTitle(wordsRoom, room);
        int missing = words.getMeasuredHeight() - room;
        if (low) {
            if (grownWidth != width) grown = 0;
            grownWidth = width;
            missing = grown = Math.max(grown, missing);
        }
        if (missing > 0) {
            stageFoot += missing;
            actionsFoot += missing;
        }
        {
            slotTop = barFoot + (coverOver ? over : 0) + metrics.px(phone ? PHONE_COVER_TOP : COVER_UNDER_BAR);
            int wordsTop = actionsFoot - actions.getMeasuredHeight() - gap - words.getMeasuredHeight();
            int high = phone ? Math.min(metrics.px(PHONE_COVER) * 3 / 2, wordsTop - metrics.px(PHONE_COVER_TOP) - slotTop) : actionsFoot - slotTop;
            if (coverOver) high = Math.min(content * 3 / 2, wordsTop - metrics.px(BETWEEN / 2) - slotTop);
            else if (paneFoot > 0 && !phone) high = Math.min(high, (content - Math.max(words.getMeasuredWidth(), actions.getMeasuredWidth()) - metrics.px(BETWEEN)) * 3 / 2);
            slotHigh = high = Math.max(0, high);
            if (coverShown) cover.measure(MeasureSpec.makeMeasureSpec(high * 2 / 3, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(high, MeasureSpec.EXACTLY));
        }
        int artHeight = stageFoot + (phone ? 0 : metrics.px(low ? StageArt.BELOW_DP + LOW : StageArt.BELOW_DP));
        art.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(artHeight, MeasureSpec.EXACTLY));
        setMeasuredDimension(width, paneFoot > 0 ? Math.max(paneFoot, phone ? actionsFoot : stageFoot) : (phone ? actionsFoot : stageFoot) + metrics.px(follow));
    }

    /**
     * The quiet actions give up their words, the last one first and Quit game after them, before the row would run past its room.
     * Where even their icons leave Play too little, they stand under it. Decided from the words themselves and not by trying them on: a
     * view that changes while it is measured would be measured for ever.
     */
    void fitActions(int room, boolean phone) {
        int free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        List<GlassButton> quiet = new ArrayList<>();
        for (int i = 1; i < actions.getChildCount(); i++) {
            if (actions.getChildAt(i).getVisibility() != GONE) quiet.add((GlassButton) actions.getChildAt(i));
        }
        int icon = metrics.px(STAGE_ACTION), between = actionGap, icons = quiet.size() * (between + icon);
        play.measure(free, free);
        boolean under = !quiet.isEmpty() && play.getMeasuredWidth() + icons > room;
        View profileBelow = null;
        if (!quiet.isEmpty() && quiet.get(0).getId() == R.id.hero_profile) {
            GlassButton profile = quiet.get(0);
            CharSequence name = wordOf(profile);
            word(profile, name);
            profile.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_END);
            profile.setIconSize(metrics.px(17));
            profile.setIconPadding(metrics.px(phone ? 3 : 9));
            int side = metrics.px(phone ? 6 : 15);
            profile.setPaddingRelative(side, profile.getPaddingTop(), side, profile.getPaddingBottom());
            int freeWidth = room - icons + icon;
            int width = under ? (room + between) / quiet.size() - between :
                    freeWidth - (phone ? Math.max(metrics.px(140), play.getMeasuredWidth()) : play.getMeasuredWidth());
            int cap = Math.max(icon, width);
            // The translated default decides the layout even after a shorter name is chosen.
            if (profileTextSize == 0) profileTextSize = profile.getTextSize();
            String automatic = getContext().getString(R.string.ui_mode_auto);
            int inset = 2 * side + profile.getIconSize() + profile.getIconPadding() + 1;
            float label = profile.getPaint().measureText(automatic) * profileTextSize / profile.getTextSize();
            if (phone && quiet.size() == 2 && (under || cap - inset < label * .7f)) {
                profileBelow = profile;
                cap = room;
            }
            play.setNextFocusRightId(profileBelow == null ? profile.getId() : R.id.hero_more);
            profile.setNextFocusUpId(under || profileBelow != null ? play.getId() : NO_ID);
            if (profile.getMaxWidth() != cap) profile.setMaxWidth(cap);
            float size = profileTextSize;
            if (automatic.contentEquals(name)) size *= Math.min(1f, Math.max(.7f, (cap - inset) / label));
            if (Math.abs(size - profile.getTextSize()) > .1f) profile.setTextSize(TypedValue.COMPLEX_UNIT_PX, size);
        } else if (phone) {
            // Beside Play they are icons; under it all of them have their words or none.
            boolean words = under;
            int cell = (room + between) / Math.max(1, quiet.size()) - between;
            for (GlassButton button : quiet) words &= wide(button, wordOf(button)) <= cell;
            for (GlassButton button : quiet) word(button, words ? wordOf(button) : null);
        } else {
            int spare = (under ? room + between : room - play.getMeasuredWidth()) - icons;
            quiet.sort((a, b) -> Boolean.compare(b.isDanger(), a.isDanger()));
            for (GlassButton button : quiet) {
                spare -= wide(button, wordOf(button)) - icon;
                word(button, spare >= 0 ? wordOf(button) : null);
            }
        }
        actions.setUnder(under, phone, between, profileBelow);
        play.setNextFocusDownId(under || profileBelow != null ? quiet.get(0).getId() : NO_ID);
        // Play was just measured bare. At an unchanged width the row would answer from memory and leave it that small.
        actions.forceLayout();
        actions.measure(MeasureSpec.makeMeasureSpec(room, phone ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST), free);
    }

    private static CharSequence wordOf(MaterialButton button) {
        return (CharSequence) button.getTag(R.id.stage_actions);
    }

    private int wide(MaterialButton button, CharSequence word) {
        if (word == null) return metrics.px(STAGE_ACTION);
        return Math.round(button.getPaint().measureText(word.toString())) + button.getIconSize() + metrics.px(9 + 15 + 18) + 1;
    }

    /** The largest step of the title that keeps it on two lines (one on a low stage), breaks no word and leaves the bar free. */
    private void fitTitle(int width, int room) {
        int high = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        int around = 0;
        for (View line : new View[] {statusLine, factsLine}) {
            if (line.getVisibility() == GONE) continue;
            line.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.AT_MOST), high);
            around += line.getMeasuredHeight() + ((MarginLayoutParams) line.getLayoutParams()).topMargin;
        }
        around += ((MarginLayoutParams) title.getLayoutParams()).topMargin;
        CharSequence text = title.getText();
        TextPaint paint = new TextPaint(title.getPaint());
        float size = titleSize;
        for (float step : TITLE_STEPS) {
            size = titleSize * step;
            paint.setTextSize(size);
            StaticLayout set = StaticLayout.Builder.obtain(text, 0, text.length(), paint, width).build();
            if (set.getLineCount() <= (low ? 1 : 2) && whole(text, paint, width) && around + set.getLineCount() * lineOf(size) <= room) break;
        }
        if (title.getTextSize() != size) title.setTextSize(TypedValue.COMPLEX_UNIT_PX, size);
        if (title.getLineHeight() != lineOf(size)) {
            // The platform leaves the old spacing standing when the line asked for is the font's own height.
            title.setLineSpacing(0, 1);
            TextViewCompat.setLineHeight(title, lineOf(size));
        }
        words.measure(MeasureSpec.makeMeasureSpec(width, metrics.phone() ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST), high);
    }

    /** The title's line, rounded up: a line under its own share cuts the tails of large letters. */
    private int lineOf(float size) {
        return (int) Math.ceil(size * (metrics.phone() ? 38f / 32f : 1.15f));
    }

    private static boolean whole(CharSequence text, TextPaint paint, int width) {
        for (String word : text.toString().split("\\s+")) {
            if (paint.measureText(word) > width) return false;
        }
        return true;
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l;
        if (plugin != null) {
            plugin.layout(width);
            return;
        }
        art.layout(0, 0, width, art.getMeasuredHeight());
        int start = side(width) + (getLayoutDirection() == LAYOUT_DIRECTION_RTL ? insetRight : insetLeft);
        int end = side(width) + (getLayoutDirection() == LAYOUT_DIRECTION_RTL ? insetLeft : insetRight);
        int actionsTop = actionsFoot - actions.getMeasuredHeight();
        put(actions, start, actionsTop, width);
        int wordsTop = actionsTop - metrics.px(metrics.actionsTop) - below(words);
        put(words, start, wordsTop, width);
        int slotWide = slotHigh * 2 / 3;
        int slotStart = coverOver ? start : width - end - slotWide;
        slotLeft = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? width - slotStart - slotWide : slotStart;
        if (coverShown) put(cover, slotStart, slotTop, width);
        if (metrics.phone() && scrimTop != wordsTop - metrics.px(WORDS_SCRIM)) {
            scrimTop = wordsTop - metrics.px(WORDS_SCRIM);
            float height = Math.max(1, metrics.px(100));
            int[] colors = {veil(0f), veil(.14f), veil(.44f), veil(wordsStrength)};
            scrim.setShader(new LinearGradient(0, scrimTop, 0, scrimTop + height, colors, new float[] {0f, .30f, .64f, 1f}, Shader.TileMode.CLAMP));
        }
    }

    /** The cover's place on the screen, shown or not; false while the page is not laid out or has scrolled it away. */
    boolean coverSlot(android.graphics.RectF on) {
        if (!isAttachedToWindow() || slotHigh == 0) return false;
        int[] at = new int[2];
        getLocationOnScreen(at);
        on.set(at[0] + slotLeft, at[1] + slotTop, at[0] + slotLeft + slotHigh * 2 / 3f, at[1] + slotTop + slotHigh);
        int[] root = new int[2];
        getRootView().getLocationOnScreen(root);
        return on.centerY() > root[1];
    }

    boolean coverShown() {
        return coverShown;
    }

    @Override protected void dispatchDraw(Canvas canvas) {
        if (plugin != null) plugin.draw(canvas);
        super.dispatchDraw(canvas);
    }

    void put(View view, int start, int top, int width) {
        int w = view.getMeasuredWidth();
        int left = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? width - start - w : start;
        view.layout(left, top, left + w, top + view.getMeasuredHeight());
    }

    private int veil(float alpha) {
        return ColorUtils.setAlphaComponent(canvasColor, Math.round(255 * alpha));
    }

    /** On a phone the words bring their own scrim, so a title that wraps grows up over the art and stays readable. */
    @Override
    protected boolean drawChild(Canvas canvas, View child, long drawingTime) {
        if (plugin == null && child == words && metrics.phone()) {
            canvas.drawRect(0, scrimTop, getWidth(), actionsFoot, scrim);
        }
        return super.drawChild(canvas, child, drawingTime);
    }

    /** Where the art ends: what follows on the page starts over it. */
    int stageFoot() {
        return stageFoot;
    }

    @Override
    protected LayoutParams generateDefaultLayoutParams() {
        return new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
    }

    @Override
    public LayoutParams generateLayoutParams(AttributeSet attrs) {
        return new LayoutParams(getContext(), attrs);
    }

    @Override
    public boolean shouldDelayChildPressedState() {
        return false;
    }
}
