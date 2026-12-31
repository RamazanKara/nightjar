/**
 * The Control Center over a stream. Its first page is one row at the bottom of the game with Return to stream in the middle
 * ({@link ControlCenterLine}); More opens the modules in a grid ({@link ControlCenterModules}) and a module its page of tiles, switches
 * and rows, over Return to stream, Leave and Quit game. Over a split screen the switch between its sides ({@link ControlCenterSides})
 * stands with each. Where each stands is {@link ControlCenterFrame}'s decision; the game is never dimmed around it.
 *
 * <p>Closed, it holds nothing. Open, {@code LT}/{@code RT} step through the row's landmarks or the modules, {@code LB}/{@code RB} and
 * {@code Y}/{@code X} run the tiles bound to them, and {@code B}, {@code Escape} and {@code Back} go one level up and then close. What it
 * is drawn on is {@link ControlCenterSurface}'s decision.
 */
package com.limelight.ui;

import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.content.res.Resources;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.Consumer;
import java.util.function.IntPredicate;

public final class ControlCenterDock extends Dialog implements ControlCenterFrame.Listener {
    private static final int START = 1, SELECT = 2, LB = 4, RB = 8, CHORD = START | SELECT | LB | RB;

    /** What the Control Center shows now. */
    enum Level {
        /** The first page's row, or the row with the picture's one slider. */
        LINE,
        /** The grid of modules behind More. */
        MODULES,
        /** A module's page, which the triggers step on from. */
        MODULE,
        /** A page a level under one. */
        PAGE
    }

    /** A sheet in a window lower than this, for type at its usual size, has its ways out in the page. */
    private static final int LOW_SHEET_DP = 400;
    /** A low window this much wider than high is a phone's; a handheld's screen is as a TV's. */
    private static final float PHONE_SHAPE = 1.9f;

    private final Activity owner;
    private final Context context;
    private final boolean television;
    private final int spacing;
    private final LinearLayout panel, footer;
    private final android.widget.FrameLayout pageBox;
    private final ActionSheet.FooterBar exits;
    private final Map<MaterialButton, Integer> exitMarks = new LinkedHashMap<>();
    private final ControlCenterHeader header;
    private final ControlCenterSides sides;
    private final ControlCenterModules rail;
    private final ControlCenterFrame frame;
    private final ControlCenterPage page;
    private final ControlCenterSurface.Glass glass;
    private final ControlCenterSurface surface;
    private final DpadEchoFilter dpadEchoes = new DpadEchoFilter();
    private final Set<Integer> handledKeys = new HashSet<>();
    private List<String> modules = new ArrayList<>();
    private String placement, shownModule;
    private Level level = Level.MODULE;
    // The first page's row while it shows, and where that stands.
    private ControlCenterLine line;
    private ControlCenterFrame.Place linePlace = ControlCenterFrame.Place.ROW;
    private boolean compact, footInPage, overBoth;
    boolean compactFirstPage;
    private int windowWidth, windowHeight, pictureWidth = 16, pictureHeight = 9;
    private MaterialButton primary;
    private CharSequence primaryLabel;
    private Runnable backHandler, onClosed, onClosing, onLeaving;
    private IntPredicate keyHandler;
    private Consumer<String> onSelect;
    private Consumer<Boolean> onStep;
    private View startFocus;
    // Where the row stands in the panel, for its surfaces.
    private final android.graphics.Rect lineAt = new android.graphics.Rect();
    private boolean capsShown, focusPlaced, guideDown, chordArmed;
    private int held, padVendor, windowHeightDp;
    // A trigger as a key and as an axis: one pull is one step, whichever of them says it, and a trigger already held when
    // the Control Center opened steps nothing.
    private final boolean[] triggerKey = new boolean[2];
    private final Boolean[] triggerAxis = new Boolean[2];

    private static Context controls(Activity owner) {
        Context prepared = owner instanceof StreamWindow ? ((StreamWindow) owner).preparedControls() : null;
        return prepared == null ? AppTheme.wrapControlCenter(owner, R.style.ControlCenterWindow) : prepared;
    }

    public ControlCenterDock(Activity owner, CharSequence title) {
        super(controls(owner), R.style.ControlCenterWindow);
        this.owner = owner;
        setOwnerActivity(owner);
        context = getContext();
        // The window's theme is the stream's night palette whatever the app's is; high contrast and the font go on top.
        AppTheme.applyOverlays(owner, context.getTheme());
        television = ControlCenterCards.television(context);
        Resources res = context.getResources();
        spacing = Math.round(8 * res.getDisplayMetrics().density);
        Window window = getWindow();
        window.requestFeature(Window.FEATURE_NO_TITLE);
        window.clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        window.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        WindowCompat.setDecorFitsSystemWindows(window, false);
        window.setStatusBarColor(android.graphics.Color.TRANSPARENT);
        window.setNavigationBarColor(android.graphics.Color.TRANSPARENT);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.P) {
            WindowManager.LayoutParams params = window.getAttributes();
            params.layoutInDisplayCutoutMode = android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R
                    ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                    : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(params);
        }

        glass = new ControlCenterSurface.Glass(context);
        panel = new LinearLayout(context);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setBackground(glass);
        panel.setClipToOutline(true);
        ViewCompat.setAccessibilityPaneTitle(panel, title);
        // The ring of a control at the panel's side stands in the panel's own padding.
        panel.setClipChildren(false);
        panel.setClipToPadding(false);
        header = new ControlCenterHeader(context, title, () -> { if (backHandler != null) backHandler.run(); });
        panel.addView(header.view);
        sides = new ControlCenterSides(context);
        panel.addView(sides.view(), new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        rail = new ControlCenterModules(context);
        rail.setOnSelect(module -> { if (onSelect != null) onSelect.accept(module); });
        page = new ControlCenterPage(context);
        // What scrolls ends at this box, whose sides reach into the panel's padding by the room the page keeps for the focus ring.
        pageBox = new android.widget.FrameLayout(context);
        pageBox.addView(page.scroll(), new android.widget.FrameLayout.LayoutParams(
                android.widget.FrameLayout.LayoutParams.MATCH_PARENT, android.widget.FrameLayout.LayoutParams.MATCH_PARENT));
        LinearLayout.LayoutParams pageParams = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1);
        pageParams.setMarginStart(-spacing);
        pageParams.setMarginEnd(-spacing);
        panel.addView(pageBox, pageParams);
        footer = new LinearLayout(context);
        footer.setOrientation(LinearLayout.VERTICAL);
        footer.setClipChildren(false);
        footer.setClipToPadding(false);
        exits = new ActionSheet.FooterBar(context, res.getDimensionPixelSize(R.dimen.control_center_gap));
        exits.setClipChildren(false);
        exits.setClipToPadding(false);
        panel.addView(footer, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        frame = new ControlCenterFrame(context, panel, this);
        setContentView(frame);
        // After the content: with none set by then, the window takes its style's.
        window.setWindowAnimations(Motion.reduced(context) ? 0 : R.style.ControlCenterAnimation);
        surface = new ControlCenterSurface(owner, panel, glass);
        // Over a whole split screen its shape is that screen's, as with one stream, and not the half's it acts on.
        Window over = StreamWindow.dialogWindow(owner);
        overBoth = over != null;
        View decor = (overBoth ? over : owner.getWindow()).getDecorView();
        float density = res.getDisplayMetrics().density;
        android.content.res.Configuration config = (overBoth ? over.getContext().getResources() : res).getConfiguration();
        decide(decor.getWidth() > 0 ? decor.getWidth() : Math.round(config.screenWidthDp * density),
                decor.getHeight() > 0 ? decor.getHeight() : Math.round(config.screenHeightDp * density));
        assemble();
    }

    // Where it sits in a window of this size, whether at the narrower width, and which height the tiles take.
    private boolean decide(int width, int height) {
        Resources res = context.getResources();
        boolean sized = width != windowWidth || height != windowHeight;
        windowWidth = width;
        windowHeight = height;
        float density = res.getDisplayMetrics().density;
        float widthDp = width / density;
        float heightDp = height / density;
        android.content.res.Configuration config = res.getConfiguration();
        if (overBoth) {
            config = new android.content.res.Configuration(config);
            config.orientation = width > height ? android.content.res.Configuration.ORIENTATION_LANDSCAPE
                    : android.content.res.Configuration.ORIENTATION_PORTRAIT;
        }
        String form = ViewportScaler.form(config, widthDp);
        // The window became as small as a phone's, as a fold's does when it closes.
        if (frame.drops() && !ControlCenterModel.drops(widthDp, heightDp)) frame.dropFrom(null);
        // What drops from the round button is no sheet, however narrow the window.
        String now = frame.drops() ? ControlCenterModel.DOCK : ControlCenterModel.placement(form, widthDp, heightDp);
        int nextHeightDp = Math.round(heightDp);
        boolean tight = television || widthDp < 600f || ControlCenterCards.isMediumWindow(context, nextHeightDp);
        boolean inPage = ControlCenterModel.SHEET.equals(now) && heightDp < LOW_SHEET_DP * res.getConfiguration().fontScale;
        boolean changed = (sized && level == Level.LINE) || !now.equals(placement) || tight != compact || inPage != footInPage
                || ControlCenterCards.cardHeight(context, nextHeightDp) != ControlCenterCards.cardHeight(context, windowHeightDp);
        placement = now;
        compact = tight;
        footInPage = inPage;
        windowHeightDp = nextHeightDp;
        page.setWindowHeightDp(nextHeightDp);
        return changed;
    }

    private boolean isSheet() {
        return ControlCenterModel.SHEET.equals(placement);
    }

    /**
     * The round button over the stream opens this: all of it drops down from there, or up where the button is low, and the button
     * stays in sight to close it. Before {@link #show}. On a phone and over a whole split screen it stands where it always does.
     */
    public void dropFrom(View button) {
        float density = context.getResources().getDisplayMetrics().density;
        if (overBoth || button == null || !ControlCenterModel.drops(windowWidth / density, windowHeight / density)) return;
        frame.dropFrom(button);
        ControlCenterModel.Dropdown from = frame.dropdown(windowWidth, windowHeight);
        if (from == null) {
            frame.dropFrom(null);
            return;
        }
        if (!from.upward && !Motion.reduced(context)) getWindow().setWindowAnimations(R.style.ControlCenterDropAnimation);
        decide(windowWidth, windowHeight);
        assemble();
    }

    /** Whether the round button over the stream opened it. */
    public boolean dropsFromButton() {
        return frame.drops();
    }

    // The same parts everywhere, one under the other; a low window and a TV have a little less around and between them.
    private void assemble() {
        Resources res = context.getResources();
        boolean sheet = isSheet(), low = ControlCenterCards.isLowWindow(context, windowHeightDp);
        boolean tight = compact && !sheet, first = level == Level.LINE;
        float r = res.getDimension(R.dimen.nj_radius_sheet);
        glass.setRadii(new float[] {r, r, r, r, r, r, r, r});
        header.view.setVisibility(first ? View.GONE : View.VISIBLE);
        placeSides();
        if (first) {
            linePlace = lineFor(windowWidth);
            // The page keeps the ring's room around what it holds; the surfaces around the tiles are the row's own.
            boolean whole = stacked();
            int side = whole ? res.getDimensionPixelSize(R.dimen.control_center_pad_tight) - spacing : 0;
            panel.setPadding(side, side, side, side);
            margins(pageBox, 0, 0, 0);
            fitLine();
            frame.place(linePlace, sheet, compact, page.scroll());
            return;
        }
        int side = res.getDimensionPixelSize(tight ? R.dimen.control_center_pad_tight : R.dimen.control_center_pad);
        panel.setPadding(side, res.getDimensionPixelSize(tight ? R.dimen.control_center_pad_top_tight : R.dimen.control_center_pad_top), side, side);
        int gap = partGap();
        // A long name has two lines where the window is tall enough for them.
        header.heading.setMaxLines(low ? 1 : 2);
        // The page brings the ring's room itself: it starts and ends this much closer to its neighbours.
        margins(pageBox, -spacing, gap - spacing, footInPage || level == Level.MODULES ? -spacing : gap - spacing);
        placeFooter();
        placeActions();
        frame.place(level == Level.MODULES ? ControlCenterFrame.Place.GRID : ControlCenterFrame.Place.PAGE, sheet, compact, page.scroll());
    }

    private int partGap() {
        boolean tight = compact && !isSheet();
        return context.getResources().getDimensionPixelSize(tight && !television ? R.dimen.control_center_part_gap_tight : R.dimen.control_center_part_gap);
    }

    // A phone on its side is long enough for rails beside the picture; a handheld, a tablet and a TV have one row, and what is too
    // narrow for it two short ones.
    private ControlCenterFrame.Place lineFor(int width) {
        if (isSheet()) return ControlCenterFrame.Place.STACK;
        if (compactFirstPage || frame.drops()) return ControlCenterFrame.Place.CARD;
        boolean low = ControlCenterCards.isLowWindow(context, windowHeightDp);
        boolean rails = low && ControlCenterLine.railsFit(context, frame.lineWidth(ControlCenterFrame.Place.RAILS, width),
                frame.lineHeight(ControlCenterFrame.Place.RAILS, windowWidth, windowHeight));
        if (rails && width >= windowHeight * PHONE_SHAPE) return ControlCenterFrame.Place.RAILS;
        if (ControlCenterLine.rowFits(context, frame.lineWidth(ControlCenterFrame.Place.ROW, width), low)) return ControlCenterFrame.Place.ROW;
        return rails ? ControlCenterFrame.Place.RAILS : ControlCenterFrame.Place.CARD;
    }

    // Two short rows on one surface, which is the whole panel.
    private boolean stacked() {
        return linePlace == ControlCenterFrame.Place.STACK || linePlace == ControlCenterFrame.Place.CARD;
    }

    /** Settles the first page's row for the window it is in: its tiles came, or the window, its cutout or what the stream says changed. */
    void fitLine() {
        if (line == null) return;
        int around = stacked() ? 2 * context.getResources().getDimensionPixelSize(R.dimen.control_center_pad_tight) : 0;
        int width = frame.lineWidth(linePlace, windowWidth) - around, height = frame.lineHeight(linePlace, windowWidth, windowHeight);
        android.graphics.Rect insets = frame.insets();
        // The picture stands in the middle of the window, as wide or as high as that: what it leaves is the tiles'.
        float picture = pictureWidth / (float) pictureHeight;
        int beside = Math.max(0, Math.round((windowWidth - windowHeight * picture) / 2f)), under = Math.max(0, (int) ((windowHeight - windowWidth / picture) / 2f));
        boolean rtl = panel.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL;
        int left = beside - insets.left, right = beside - insets.right;
        line.fit(stacked() ? ControlCenterLine.Form.STACK : linePlace == ControlCenterFrame.Place.RAILS ? ControlCenterLine.Form.RAILS
                : ControlCenterLine.Form.ROW, width, height, rtl ? right : left, rtl ? left : right,
                frame.drops() ? height - around : stacked() ? under - frame.lineFoot(linePlace) - around : 0, isSheet());
    }

    /** The stream's own size: the row leaves its picture alone where the window has room beside it. */
    void setPicture(int width, int height) {
        pictureWidth = width > 0 && height > 0 ? width : 16;
        pictureHeight = width > 0 && height > 0 ? height : 9;
    }

    /** The first page's row while it shows, in the page that scrolls it where it does not fit; null behind More. */
    ControlCenterLine line() {
        return line;
    }

    // A split screen's side switch stands with what the stream says on the first page, and under the title behind it.
    private void placeSides() {
        View view = sides.view();
        ViewGroup home = level == Level.LINE && line != null ? line.pill.notes : panel;
        if (view.getParent() != home) {
            if (view.getParent() != null) ((ViewGroup) view.getParent()).removeView(view);
            home.addView(view, home == panel ? 1 : 0, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT));
        }
        margins(view, 0, home == panel ? partGap() : 0, 0);
    }

    // Under the page, always in sight; a phone's low window with large type has no room for both, so there they scroll with it.
    private void placeFooter() {
        ViewGroup home = footInPage ? page.holder() : panel;
        if (footer.getParent() != home) {
            if (footer.getParent() != null) ((ViewGroup) footer.getParent()).removeView(footer);
            home.addView(footer);
        }
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        // The page is wider than its tiles by the focus ring's room.
        if (footInPage) params.setMargins(spacing, 0, spacing, spacing);
        footer.setLayoutParams(params);
    }

    private static void margins(View view, int side, int top, int bottom) {
        LinearLayout.LayoutParams params = (LinearLayout.LayoutParams) view.getLayoutParams();
        params.setMarginStart(side);
        params.setMarginEnd(side);
        params.topMargin = top;
        params.bottomMargin = bottom;
        view.setLayoutParams(params);
    }

    /** The modules that have something, in order, the chosen one, and what each says of the stream. */
    void setModules(List<String> shown, String selected, Map<String, CharSequence> states) {
        modules = new ArrayList<>(shown);
        rail.setModules(shown, selected, states);
        shownModule = selected;
        showTriggers();
    }

    /**
     * The two sides of a split screen, with the row and over the modules: the one this Control Center acts on is marked, and choosing the
     * other shows that one. Null names for a stream with the screen to itself.
     */
    void setSides(String[] names, int shown, Runnable showOther) {
        sides.set(names, shown, showOther);
        placeSides();
    }

    /** A side's name in the switch, or null without a split screen. */
    MaterialButton side(int side) {
        return sides.entry(side);
    }

    private void showTriggers() {
        int at = modules.indexOf(shownModule);
        header.showTriggers(capsShown && level == Level.MODULE && modules.size() > 1,
                at > 0, at < modules.size() - 1);
    }

    /** {@link ControlCenterModel#SHEET} or {@link ControlCenterModel#DOCK}. */
    public String placement() {
        return placement;
    }

    ControlCenterPage page() {
        return page;
    }

    ControlCenterFrame frame() {
        return frame;
    }

    /** The Control Center itself, inside its window. */
    View panel() {
        return panel;
    }

    /** The grid of modules behind More; null until More was first opened. */
    View railView() {
        return rail.made() ? rail.view() : null;
    }

    /** A module's tile in it, or null when it is not shown. */
    MaterialButton railEntry(String module) {
        return rail.entry(module);
    }

    /** The key of the trigger that steps on (RT) or back (LT), in the header. */
    TextView hint(boolean forward) {
        return header.hint(forward);
    }

    ControlCenterSurface surface() {
        return surface;
    }

    /** The blur under the Control Center while it is open and blurred; null otherwise. */
    MenuBlurWindow blurWindow() {
        return surface.blurWindow();
    }

    /** A module was chosen; LB/RB, the triggers, an arrow or a swipe asked for the next one (true) or the one before. */
    void setNavigation(Consumer<String> onSelect, Consumer<Boolean> onStep) {
        this.onSelect = onSelect;
        this.onStep = onStep;
    }

    /** The tiles' buttons: true when the key ran something. */
    public void setKeyHandler(IntPredicate handler) {
        keyHandler = handler;
    }

    /** Runs when the Control Center closes, however it closes. */
    public void setOnClosed(Runnable onClosed) {
        this.onClosed = onClosed;
    }

    /** Runs before {@link #setOnClosing} where the player closes the Control Center, and not where the stream or the app does. */
    void setOnLeaving(Runnable onLeaving) {
        this.onLeaving = onLeaving;
    }

    private void leave() {
        if (onLeaving != null) onLeaving.run();
        cancel();
    }

    /** Runs as the Control Center starts to close, its views still in their window: the focus is still where it was. */
    void setOnClosing(Runnable onClosing) {
        this.onClosing = onClosing;
    }

    @Override
    public void dismiss() {
        if (isShowing() && onClosing != null && android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            Runnable closing = onClosing;
            onClosing = null;
            closing.run();
        }
        super.dismiss();
    }

    /**
     * What shows next, on an empty page. Back, Escape and B run {@code handler}, or close where it is null. Every level but a page under
     * a module can switch a split screen's sides.
     */
    void setLevel(Runnable handler, Level level) {
        backHandler = handler;
        this.level = level;
        line = null;
        header.setOnPage(handler != null);
        sides.setHidden(level == Level.PAGE);
        if (level == Level.LINE) {
            linePlace = lineFor(windowWidth);
            line = new ControlCenterLine(context);
            page.content().addView(line, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        }
        if (rail.made()) rail.view().setVisibility(View.GONE);
        assemble();
        showTriggers();
    }

    /** The modules on their own page, the focus on the one last opened. */
    void showModules() {
        View grid = rail.view();
        grid.setVisibility(View.VISIBLE);
        page.content().addView(grid, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        page.setFirstAction(rail.current());
    }

    public void setHeading(CharSequence title) {
        header.heading.setText(title);
        ViewCompat.setAccessibilityPaneTitle(panel, title);
    }

    CharSequence heading() {
        return header.heading.getText();
    }

    /** The line of facts under the title; null or empty for none. */
    public void setSubtitle(CharSequence text) {
        header.subtitle.setText(text);
        header.subtitle.setVisibility(text != null && text.length() > 0 ? View.VISIBLE : View.GONE);
    }

    public TextView subtitle() {
        return header.subtitle;
    }

    /** Shows the controller's buttons beside what they run; they work either way. */
    void setCapsShown(boolean shown) {
        capsShown = shown;
        page.setCapsShown(shown);
        sides.setCapsShown(shown);
        showTriggers();
    }

    /**
     * Return to stream, in the middle of the first page's row, beside the title over the modules and under a page. The ways out keep their
     * names even where the window is low and Return is its icon beside them. Null on a row that has another way back.
     */
    MaterialButton setPrimary(CharSequence label) {
        boolean had = primary != null && primary.hasFocus();
        footer.removeAllViews();
        exits.removeAllViews();
        exitMarks.clear();
        header.setHome(null);
        primaryLabel = label;
        primary = null;
        footer.setVisibility(level == Level.MODULE || level == Level.PAGE ? View.VISIBLE : View.GONE);
        if (label == null) return null;
        primary = ControlCenterCards.primary(context, footer, label, capsShown && backHandler == null ? "B" : null);
        primary.setOnClickListener(view -> leave());
        if (level == Level.LINE) {
            // In the middle of the row, its icon before its words.
            primary.setIconResource(R.drawable.ic_glass_play);
            primary.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
            line.setHome(primary);
            page.setFirstAction(primary);
        } else if (level == Level.MODULES) {
            asIcon(primary);
            header.setHome(primary);
        } else {
            footer.addView(primary);
            footer.addView(exits);
            placeActions();
        }
        if (had) primary.requestFocus();
        return primary;
    }

    // Return to stream as its icon alone, its name said and shown to a pointer.
    private void asIcon(MaterialButton button) {
        int touch = context.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        button.setText(null);
        ViewCompat.setTooltipText(button, primaryLabel);
        button.setIconResource(R.drawable.ic_glass_play);
        button.setIconPadding(0);
        int side = (touch - button.getIconSize()) / 2;
        button.setPaddingRelative(side, 0, side, 0);
    }

    private void placeActions() {
        if (primary == null || primary.getParent() != footer) return;
        boolean inline = !isSheet() && ControlCenterCards.isLowWindow(context, windowHeightDp);
        Resources res = context.getResources();
        int gap = res.getDimensionPixelSize(R.dimen.control_center_gap);
        int touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
        int full = LinearLayout.LayoutParams.MATCH_PARENT, wrap = LinearLayout.LayoutParams.WRAP_CONTENT;
        footer.setOrientation(inline ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        footer.setGravity(android.view.Gravity.CENTER_VERTICAL);
        footer.setBaselineAligned(false);
        primary.setText(inline ? null : primaryLabel);
        ViewCompat.setTooltipText(primary, inline ? primaryLabel : null);
        if (inline) primary.setIconResource(R.drawable.ic_glass_play);
        else primary.setIcon(null);
        primary.setIconPadding(0);
        int side = inline ? (touch - primary.getIconSize()) / 2 : gap * 2;
        primary.setPaddingRelative(side, 0, side, 0);
        primary.setLayoutParams(new LinearLayout.LayoutParams(inline ? touch : full, inline ? touch : wrap));
        LinearLayout.LayoutParams actions = new LinearLayout.LayoutParams(inline ? 0 : full, wrap, inline ? 1f : 0f);
        if (inline) actions.setMarginStart(gap);
        else actions.topMargin = gap;
        exits.setLayoutParams(actions);
        markExits(!inline);
    }

    // Beside Return to stream's icon the ways out are their names alone: with icons a long one would take a line of its own.
    private void markExits(boolean marks) {
        for (Map.Entry<MaterialButton, Integer> exit : exitMarks.entrySet()) {
            if (!marks) exit.getKey().setIcon(null);
            else if (exit.getKey().getIcon() == null) exit.getKey().setIconResource(exit.getValue());
        }
    }

    /** A way out under Return to stream; a {@code destructive} one ends something and is in the danger ink. */
    MaterialButton addExit(int icon, CharSequence label, boolean destructive, String hotkey) {
        if (line != null) {
            TileGrid.Tile tile = ControlCenterCards.stacked(context, icon, label, null, null, hotkey, capsShown);
            if (destructive) ControlCenterCards.setDanger(tile);
            line.addExit(tile);
            return tile;
        }
        MaterialButton button = ActionSheetRows.addFooterAction(context, exits, icon, label, destructive, hotkey, spacing,
                capsShown, television);
        int touch = context.getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        button.setMinHeight(touch);
        button.setMinimumHeight(touch);
        exitMarks.put(button, icon);
        markExits(footer.getOrientation() == LinearLayout.VERTICAL);
        return button;
    }

    /** Return to stream. */
    MaterialButton primary() {
        return primary;
    }

    /** The ways out, in order. */
    ViewGroup exits() {
        return exits;
    }

    /** Where the focus goes when the Control Center opens, such as the card it was on when it closed; null for the first. */
    void setStartFocus(View view) {
        startFocus = view;
    }

    private View start() {
        if (startFocus != null && startFocus.isAttachedToWindow() && startFocus.isShown()) return startFocus;
        return first();
    }

    private View first() {
        return page.firstAction() != null ? page.firstAction() : primary;
    }

    /**
     * Opened by a controller after a touch: the window leaves touch mode and the starting card shows focus at once.
     */
    public void focusFirstActionFromController() {
        panel.post(() -> {
            View start = start();
            if (start != null && isShowing()) start.requestFocusFromTouch();
        });
    }

    /** Moves D-pad and keyboard focus to the page's first card or row, as when a page opens. */
    public void focusFirstAction() {
        View first = first();
        if (!panel.isInTouchMode() && first != null) first.requestFocus();
    }

    /** The module whose tile has the focus, or null. */
    String focusedModule() {
        for (String module : rail.made() ? modules : List.<String>of()) if (rail.entry(module).hasFocus()) return module;
        return null;
    }

    void focusModule(String module) {
        MaterialButton entry = rail.entry(module);
        if (entry != null && !panel.isInTouchMode()) entry.requestFocus();
    }

    @Override
    public void show() {
        if (isShowing()) return;
        surface.open();
        try {
            super.show();
        } catch (RuntimeException e) {
            surface.close();
            throw e;
        }
        View start = start();
        if (!panel.isInTouchMode() && start != null) start.requestFocus();
        panel.post(() -> {
            View now = start();
            if (!panel.isInTouchMode() && isShowing() && panel.findFocus() == null && now != null) now.requestFocus();
        });
    }

    @Override
    protected void onStop() {
        super.onStop();
        surface.close();
        if (onClosed != null) onClosed.run();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        if (!hasFocus) {
            dpadEchoes.reset();
            held = 0;
            chordArmed = guideDown = false;
            triggerKey[0] = triggerKey[1] = false;
        }
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && !focusPlaced) {
            focusPlaced = true;
            View start = start();
            if (!owner.getWindow().getDecorView().isInTouchMode() && panel.findFocus() == null && start != null) {
                start.requestFocusFromTouch();
            }
        }
    }

    @Override
    public void onBackPressed() {
        Haptics.feedback(panel, Haptics.Event.BACK);
        if (backHandler != null) backHandler.run();
        else leave();
    }

    @Override
    public void onOutsideTap() {
        leave();
    }

    @Override
    public void onDraggedAway() {
        if (getWindow() != null) getWindow().setWindowAnimations(0);
        leave();
    }

    @Override
    public void onSwipe(boolean forward) {
        if (level == Level.MODULE) step(forward);
    }

    @Override
    public void onPanelLaidOut() {
        if (surface == null) return;
        List<ControlCenterLine.Part> parts = line == null ? List.of() : line.parts();
        lineAt.setEmpty();
        if (!parts.isEmpty()) panel.offsetDescendantRectToMyCoords(line, lineAt);
        glass.setParts(parts, lineAt.left, lineAt.top);
        panel.invalidateOutline();
        surface.place();
    }

    // Its surfaces move with it: only the blur, a window of its own, has to be told.
    @Override
    public void onPanelMoved() {
        surface.place();
    }

    @Override
    public boolean onSurface(float x, float y) {
        return glass.covers(x, y);
    }

    @Override
    public void onInsets() {
        if (level == Level.LINE) assemble();
    }

    @Override
    public void onResized(int width, int height) {
        if (!decide(width, height)) return;
        panel.post(() -> {
            View focus = getCurrentFocus();
            surface.bake();
            assemble();
            if (focus != null && focus.isAttachedToWindow()) focus.requestFocus();
        });
    }

    private void step(boolean forward) {
        if (level == Level.LINE || level == Level.MODULES) {
            if (level == Level.LINE ? line != null && line.jump(forward) : nextModule(forward)) Haptics.feedback(panel, Haptics.Event.FOCUS_TICK);
            return;
        }
        if (onStep == null || modules.size() < 2) return;
        Haptics.feedback(panel, Haptics.Event.FOCUS_TICK);
        onStep.accept(forward);
    }

    // In the grid a trigger moves the focus to the module before or after, in their order.
    private boolean nextModule(boolean forward) {
        int at = -1;
        for (int i = 0; i < modules.size(); i++) if (rail.entry(modules.get(i)).hasFocus()) at = i;
        int to = at < 0 ? modules.indexOf(shownModule) : at + (forward ? 1 : -1);
        return to >= 0 && to < modules.size() && rail.entry(modules.get(to)).requestFocus();
    }

    private void padSeen(int vendor) {
        if (vendor != padVendor) {
            padVendor = vendor;
            header.setPadVendor(vendor);
            sides.setPadVendor(vendor);
        }
        if (!capsShown) {
            setCapsShown(true);
            if (primary != null && backHandler == null) {
                primary.setContentDescription(primaryLabel + ", B");
            }
            for (int i = 0; i < exits.getChildCount(); i++) {
                View child = exits.getChildAt(i);
                if (child instanceof TileGrid.Tile) {
                    TileGrid.Tile tile = (TileGrid.Tile) child;
                    tile.setCapShown(true);
                    if (tile.hotkey() != null && tile.getText() != null) {
                        tile.setContentDescription(tile.getText() + ", " + tile.hotkey());
                    }
                }
            }
        }
    }

    // "Buttons to show/hide the Control Center": Start+Select+LB+RB is the chord below, as before the setting;
    // another chosen combo's buttons go through the gate (nightjar-policy menu_combo); none when Unset.
    private boolean builtInChord = true;
    private int menuCombo;
    private final int[] menuComboGate = new int[4];

    /**
     * The chosen Control Center combo as button flags (NightjarInputJni.menuComboMask), which closes the Control
     * Center: Start+Select+LB+RB works as it always has, another one's buttons do nothing here on the way; 0 for none.
     */
    public void setMenuCombo(int mask) {
        builtInChord = mask == com.limelight.nvstream.jni.NightjarInputJni.menuComboMask("start_select_lb_rb", "off");
        menuCombo = builtInChord ? 0 : mask;
        java.util.Arrays.fill(menuComboGate, 0);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            InputSource source = InputSource.of(event);
            if (source != null) InputSource.remember(source);
            if (source == InputSource.PAD) padSeen(InputSource.vendorOf(event));
        }
        if (menuCombo != 0 && fromController(event)) {
            int bit = com.limelight.nvstream.jni.NightjarInputJni.quitButtonFlag(event.getKeyCode());
            if (bit != 0) {
                if (event.getRepeatCount() > 0) {
                    if ((menuComboGate[1] & bit) != 0) return true;
                } else if (event.getAction() == KeyEvent.ACTION_DOWN || event.getAction() == KeyEvent.ACTION_UP) {
                    int step = com.limelight.nvstream.jni.NightjarInputJni.menuComboGateStep(menuComboGate, bit,
                            event.getAction() == KeyEvent.ACTION_DOWN, menuCombo);
                    if (step == 1) return true;
                    if (step == 3) {
                        leave();
                        return true;
                    }
                    // A combo button held back on its press runs now, as a whole press; not when the release
                    // was cancelled (focus taken, the pad gone), which never let go of it here.
                    if (step == 2 && event.isCanceled()) return true;
                    if (step == 2) {
                        KeyEvent press = KeyEvent.changeAction(event, KeyEvent.ACTION_DOWN);
                        if (!steer(press.getKeyCode(), press)) super.dispatchKeyEvent(press);
                    }
                }
            }
        }
        return dpadEchoes.drop(event) || steer(event.getKeyCode(), event) || super.dispatchKeyEvent(event);
    }

    // Real controller keys; the USB driver's keys come already gated (UsbInputStates::steer_menu_with_triggers).
    private static boolean fromController(KeyEvent event) {
        int source = event.getSource();
        return (source & android.view.InputDevice.SOURCE_GAMEPAD) == android.view.InputDevice.SOURCE_GAMEPAD
                || (source & android.view.InputDevice.SOURCE_JOYSTICK) == android.view.InputDevice.SOURCE_JOYSTICK;
    }

    private static int chordBit(int key) {
        switch (key) {
            case KeyEvent.KEYCODE_BUTTON_START: return START;
            case KeyEvent.KEYCODE_BUTTON_SELECT: return SELECT;
            case KeyEvent.KEYCODE_BUTTON_L1: return LB;
            case KeyEvent.KEYCODE_BUTTON_R1: return RB;
            default: return 0;
        }
    }

    // Keys handled by the Control Center: LB/RB and LT/RT step through the modules; Y/X run the tiles bound to them.
    private boolean steer(int key, KeyEvent event) {
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN, up = event.getAction() == KeyEvent.ACTION_UP;
        boolean first = down && event.getRepeatCount() == 0;
        if (key == KeyEvent.KEYCODE_ESCAPE || key == KeyEvent.KEYCODE_BUTTON_B) {
            if (!event.hasNoModifiers()) return false;
            if (up && !event.isCanceled()) onBackPressed();
            return true;
        }
        if (key == KeyEvent.KEYCODE_BUTTON_L2 || key == KeyEvent.KEYCODE_BUTTON_R2) {
            int side = key == KeyEvent.KEYCODE_BUTTON_R2 ? 1 : 0;
            if (first) pull(side, true, true);
            else if (up) pull(side, true, false);
            return true;
        }
        if (key == KeyEvent.KEYCODE_BUTTON_MODE) {
            if (first) guideDown = true;
            else if (up) {
                boolean close = guideDown && !event.isCanceled();
                guideDown = false;
                if (close) leave();
            }
            return true;
        }
        int bit = chordBit(key);
        if (bit != 0) {
            boolean chording = (held & (START | SELECT)) != 0;
            if (first) {
                held |= bit;
                // Another chosen menu combo, or Unset, replaces the built-in chord (setMenuCombo).
                if (held == CHORD && builtInChord) chordArmed = true;
            } else if (up) {
                held &= ~bit;
                if (chordArmed && held == 0) {
                    chordArmed = false;
                    leave();
                    return true;
                }
            }
            if ((bit == LB || bit == RB) && (chording || chordArmed)) return true;
        }
        if (keyHandler != null && event.hasNoModifiers()) {
            if (down) {
                if (event.getRepeatCount() > 0 ? handledKeys.contains(key) : keyHandler.test(key)) {
                    handledKeys.add(key);
                    return true;
                }
            } else if (up && handledKeys.remove(key)) {
                return true;
            }
        }
        return UiNavigation.swallowsPadY(key, getCurrentFocus());
    }

    private void pull(int side, boolean key, boolean pressed) {
        boolean was = triggerKey[side] || Boolean.TRUE.equals(triggerAxis[side]);
        if (key) triggerKey[side] = pressed;
        else triggerAxis[side] = pressed;
        if (pressed && !was) step(side == 1);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if ((event.getSource() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                && event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            axis(0, Math.max(event.getAxisValue(MotionEvent.AXIS_LTRIGGER), event.getAxisValue(MotionEvent.AXIS_BRAKE)));
            axis(1, Math.max(event.getAxisValue(MotionEvent.AXIS_RTRIGGER), event.getAxisValue(MotionEvent.AXIS_GAS)));
        }
        return super.dispatchGenericMotionEvent(event);
    }

    private void axis(int side, float value) {
        if (triggerAxis[side] == null) {
            triggerAxis[side] = value >= 0.5f;
        } else if (value >= 0.5f && !triggerAxis[side]) {
            pull(side, false, true);
        } else if (value <= 0.25f && triggerAxis[side]) {
            pull(side, false, false);
        }
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            InputSource source = InputSource.of(event);
            if (source != null) InputSource.remember(source);
        }
        return super.dispatchTouchEvent(event);
    }
}
