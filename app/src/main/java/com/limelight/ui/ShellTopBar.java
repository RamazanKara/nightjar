package com.limelight.ui;

import android.content.Context;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewGroup;

import com.limelight.R;

/**
 * The bar of a wide window: Nightjar's mark and name, the destinations, then Search, split screen's button and the PC picker at the end side. Where a narrow
 * window, a large font or a long translation leaves too little room, the name goes first, then the mark; the picker's name shortens
 * before the destinations have to scroll.
 */
public final class ShellTopBar extends ViewGroup {
    /** How far under the bar's middle its controls stand. */
    private final int shift;
    private static final int MAX_WIDTH = 1760, PICKER_LEAST = 120;
    private final PageMetrics metrics;
    private final int markGap, brandEnd, endGap;
    private View mark, name, tabs, search, split, picker;
    private final boolean look;
    /** On artwork nothing in the bar has a field, and the mark stands for the name. */
    private final boolean bare;
    /** On a sideways phone in Showcase, the bar shows icon-only destinations at the start so the center stays clear. */
    private boolean slim;
    /** What Home's split screen button took: a look's other pages leave the name out where Home has no room for both, so the
     *  destinations stand in one place on every page. */
    private static int splitTook;

    public ShellTopBar(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        look = PluginContext.of(context) != null;
        bare = look && PluginContext.of(context).artPage;
        markGap = metrics.px(metrics.large ? 10 : 8);
        brandEnd = metrics.px(metrics.large ? 20 : 12);
        endGap = metrics.px(8);
        shift = getResources().getDimensionPixelSize(R.dimen.shell_top_shift);
        setClipChildren(false);
        setClipToPadding(false);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        mark = findViewById(R.id.shell_mark);
        name = findViewById(R.id.shell_name);
        PluginContext plugin = PluginContext.of(getContext());
        if (plugin != null) ((android.widget.TextView) name).setTypeface(AppTheme.boldFace(plugin.getBaseContext()));
        tabs = findViewById(R.id.shell_bar);
        search = findViewById(R.id.home_search);
        split = findViewById(R.id.home_split);
        picker = findViewById(R.id.home_pc);
        if (bare) bare(search, split, picker);
        if (!metrics.large) return;
        mark.getLayoutParams().width = mark.getLayoutParams().height = metrics.px(30);
        ((android.widget.TextView) name).setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 19);
    }

    /** What of a control without a field stands past its sign or its word: with it the sign ends where the page does. */
    static final int PICKER_PAD_DP = 12, ICON_PAD_DP = 16;

    /** There the arrow behind the PC's name is small and close to it. Its glyph has this much air at each side. */
    private static final int ARROW_DP = 15, ARROW_GAP_DP = 4, ARROW_AIR_DP = 3;

    /** Takes the fields of the controls that stand right on artwork. */
    static void bare(View... controls) {
        for (View control : controls) {
            if (!(control instanceof GlassSurface)) continue;
            ((GlassSurface) control).setPlain(true);
            if (control.getId() != R.id.home_pc) continue;
            ViewGroup line = (ViewGroup) ((ViewGroup) control).getChildAt(0);
            int pad = Math.round(PICKER_PAD_DP * control.getResources().getDisplayMetrics().density);
            line.setPaddingRelative(pad, 0, pad, 0);
            ViewGroup.LayoutParams arrow = line.getChildAt(line.getChildCount() - 1).getLayoutParams();
            arrow.width = arrow.height = Math.round(ARROW_DP * control.getResources().getDisplayMetrics().density);
            markChoice(control, false);
        }
    }

    /** On artwork the PC's name has an arrow only where it opens a choice. Elsewhere its field says that it can be pressed. */
    public static void markChoice(View picker, boolean choice) {
        PluginContext look = PluginContext.of(picker.getContext());
        if (look == null || !look.artPage) return;
        ViewGroup line = (ViewGroup) ((ViewGroup) picker).getChildAt(0);
        View arrow = line.getChildAt(line.getChildCount() - 1);
        float density = picker.getResources().getDisplayMetrics().density;
        arrow.setVisibility(choice ? VISIBLE : GONE);
        line.setPaddingRelative(line.getPaddingStart(), 0, Math.round((PICKER_PAD_DP - (choice ? ARROW_AIR_DP : 0)) * density), 0);
        View name = line.findViewById(R.id.home_pc_name);
        MarginLayoutParams place = (MarginLayoutParams) name.getLayoutParams();
        place.setMarginEnd(choice ? Math.round(ARROW_GAP_DP * density) : 0);
        // Set anew: only so does the margin count in the next layout already.
        name.setLayoutParams(place);
    }

    /** The page's side margin; a window wider than the page centres it. */
    private int side(int width) {
        return Math.max(metrics.marginPx(), (width - metrics.px(MAX_WIDTH)) / 2 + metrics.marginPx());
    }

    /** The width the view asks for: the one its layout gives it, else what its content needs. */
    private static int wish(View view) {
        if (view.getVisibility() == GONE) return 0;
        view.measure(sizeOf(view.getLayoutParams().width), heightOf(view));
        return view.getMeasuredWidth();
    }

    private static int heightOf(View view) {
        return sizeOf(view.getLayoutParams().height);
    }

    private static int sizeOf(int given) {
        return given > 0 ? MeasureSpec.makeMeasureSpec(given, MeasureSpec.EXACTLY) : MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
    }

    private static void give(View view, int width) {
        view.measure(MeasureSpec.makeMeasureSpec(Math.max(0, width), MeasureSpec.EXACTLY), heightOf(view));
    }

    /** Where a screen held like a book folds: the destinations keep to one side of it, the picker and Search to the other. */
    private int foldFrom, foldTo;

    void setHinge(android.graphics.Rect hinge) {
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int from = hinge == null ? 0 : rtl ? getWidth() - hinge.right : hinge.left, to = hinge == null ? 0 : rtl ? getWidth() - hinge.left : hinge.right;
        if (foldFrom == from && foldTo == to) return;
        foldFrom = from;
        foldTo = to;
        requestLayout();
    }

    /** Switches the bar to icon-only destinations and no app name on a sideways phone in Showcase. */
    public void setSlim(boolean slim) {
        if (this.slim == slim) return;
        this.slim = slim;
        ViewGroup items = findViewById(R.id.shell_bar_items);
        if (items != null) {
            for (int i = 0; i < items.getChildCount(); i++) {
                View child = items.getChildAt(i);
                if (child instanceof ShellItem) ((ShellItem) child).setIconOnly(slim);
            }
        }
        requestLayout();
    }

    public boolean isSlim() {
        return slim;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        int side = side(width - getPaddingLeft() - getPaddingRight());
        int room = width - getPaddingLeft() - getPaddingRight() - 2 * side;
        int marks = wish(mark) + brandEnd, word = wish(name) + markGap, places = wish(tabs), find = wish(search), two = wish(split), pc = wish(picker);
        int end = (find > 0 ? find + endGap : 0) + (two > 0 ? two + endGap : 0) + (pc > 0 ? endGap : 0);
        if (two > 0) splitTook = two + endGap;
        int elsewhere = look && two == 0 ? splitTook : 0;
        boolean showName = !bare && !slim && marks + word + places + end + pc + elsewhere <= room;
        boolean showMark = showName || marks + places + end + Math.min(pc, metrics.px(PICKER_LEAST)) + elsewhere <= room;
        if (foldTo > 0) {
            int before = foldFrom - Math.max(getPaddingLeft(), getPaddingRight()) - side - endGap;
            showName &= marks + word + places <= before;
            showMark = showName || marks + places <= before;
            places = Math.min(places, before - (showMark ? marks : 0) - (showName ? word : 0));
            pc = Math.min(pc, width - foldTo - Math.max(getPaddingLeft(), getPaddingRight()) - side - end);
        }
        int left = room - end - (showMark ? marks : 0) - (showName ? word : 0);
        if (places + pc > left) pc = Math.max(Math.min(pc, metrics.px(PICKER_LEAST)), left - places);
        give(mark, showMark ? marks - brandEnd : 0);
        give(name, showName ? word - markGap : 0);
        give(tabs, Math.min(places, left - pc));
        if (pc > 0) give(picker, pc);
        setMeasuredDimension(width, MeasureSpec.getSize(heightSpec));
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, inner = width - getPaddingLeft() - getPaddingRight();
        int side = side(inner);
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int at = 0;
        // What has no room now may have had some before: it must not stay standing under the destinations.
        for (View brand : new View[] {mark, name}) if (brand.getMeasuredWidth() == 0) brand.layout(0, 0, 0, 0);
        if (mark.getMeasuredWidth() > 0) {
            at = place(mark, at, width, side, rtl);
            if (name.getMeasuredWidth() > 0) at = place(name, at + markGap, width, side, rtl);
            at += brandEnd;
        }
        // A destination's word starts at the margin where nothing stands before it.
        else at = -((com.limelight.ui.GlassTabs) findViewById(R.id.shell_bar_items)).wordInset();
        place(tabs, at, width, side, rtl);
        int end = inner - 2 * side;
        if (bare) end += metrics.px(picker.getVisibility() != GONE ? PICKER_PAD_DP : ICON_PAD_DP);
        if (picker.getVisibility() != GONE) {
            end -= picker.getMeasuredWidth();
            place(picker, end, width, side, rtl);
            end -= endGap;
        }
        if (split.getVisibility() != GONE) {
            end -= split.getMeasuredWidth();
            place(split, end, width, side, rtl);
            end -= endGap;
        }
        if (search.getVisibility() != GONE) place(search, end - search.getMeasuredWidth(), width, side, rtl);
    }

    private int place(View view, int at, int width, int side, boolean rtl) {
        int w = view.getMeasuredWidth(), h = view.getMeasuredHeight();
        int start = side + at;
        int left = rtl ? width - getPaddingRight() - start - w : getPaddingLeft() + start;
        int top = getPaddingTop() + (getHeight() - getPaddingTop() - getPaddingBottom() - h) / 2 + shift;
        view.layout(left, top, left + w, top + h);
        return at + w;
    }

    @Override
    public boolean shouldDelayChildPressedState() {
        return false;
    }

    @Override
    protected LayoutParams generateDefaultLayoutParams() {
        return new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
    }
}
