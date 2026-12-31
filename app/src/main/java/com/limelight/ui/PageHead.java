package com.limelight.ui;

import android.content.Context;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.core.view.ViewCompat;
import androidx.core.widget.TextViewCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * The head of a page of games: its title and how many there are at the start, its tools (the one child from the layout) at the end, in
 * one line. Tools that would leave the words too little room get a line of their own under them, from edge to edge so a long one
 * scrolls out past the page's margin. Where the covers have no names the head has the one of the game the keys are on, and over it a
 * small line about that game, which stands in the title's place.
 */
public final class PageHead extends ViewGroup {
    private static final float TOOLS_ON_PHONE = .4f, TOOLS = .62f;
    private static final int BETWEEN_DP = 24, UNDER_DP = 24;
    private final PageMetrics metrics;
    /** What the small line and a name under it take. A TV's covers have no names, so its head keeps that room from the start. */
    private final int leastWords;
    private final TextView title, count, name;
    private CharSequence heading, number, about;
    private boolean stacked;
    private int left, right;

    public PageHead(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        setClipChildren(false);
        setClipToPadding(false);
        left = right = metrics.marginPx();
        leastWords = metrics.form != GlassForm.TELEVISION ? 0 : getResources().getDimensionPixelSize(R.dimen.nj_type_sub_line)
                + getResources().getDimensionPixelSize(R.dimen.nj_type_large_title_line);
        title = text(R.id.page_title, R.style.TextAppearance_Nightjar_PageTitle, com.google.android.material.R.attr.colorOnSurface, 2);
        ViewCompat.setAccessibilityHeading(title, true);
        count = text(R.id.page_count, R.style.TextAppearance_Nightjar_PageCount, com.google.android.material.R.attr.colorOnSurfaceVariant, 1);
        name = text(R.id.page_name, R.style.TextAppearance_Nightjar_PageTitle, com.google.android.material.R.attr.colorOnSurface, 1);
        // The card itself says it to a screen reader.
        name.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        name.setVisibility(GONE);
    }

    private TextView text(int id, int appearance, int color, int lines) {
        TextView view = new TextView(getContext());
        view.setId(id);
        look(view, appearance, color);
        view.setMaxLines(lines);
        view.setEllipsize(TextUtils.TruncateAt.END);
        addView(view);
        return view;
    }

    private void look(TextView view, int appearance, int color) {
        TextViewCompat.setTextAppearance(view, appearance);
        view.setTextColor(MaterialColors.getColor(this, color));
    }

    public void setTitle(CharSequence text) {
        heading = text;
        write();
    }

    /** A number, or null while it is not known. */
    public void setCount(CharSequence text) {
        number = text;
        write();
    }

    /** What the small line says of the game the keys are on (store, running, PC), or null to keep the page's title and number there. */
    public void setAbout(CharSequence text) {
        about = text;
        write();
    }

    private void write() {
        boolean game = about != null && name.getVisibility() == VISIBLE;
        put(title, game ? about : heading);
        put(count, game ? null : number);
        // A screen reader hears the page's name here in any case; the card in focus says what the line says.
        title.setContentDescription(game ? heading : null);
        title.setMaxLines(game ? 1 : 2);
    }

    private void put(TextView view, CharSequence text) {
        if (TextUtils.equals(text == null ? "" : text, view.getText())) return;
        view.setText(text);
        if (isInLayout()) post(view::requestLayout);
    }

    /** The line for the focused game's name, for a page that writes it itself; {@link #setNamed} shows it. */
    public TextView nameView() {
        return name;
    }

    /** Whether the head has the name of the game the keys are on. */
    public void setNamed(boolean named) {
        if ((name.getVisibility() == VISIBLE) == named) return;
        name.setVisibility(named ? VISIBLE : GONE);
        write();
        look(title, named ? R.style.TextAppearance_Nightjar_Supporting : R.style.TextAppearance_Nightjar_PageTitle,
                named ? com.google.android.material.R.attr.colorOnSurfaceVariant : com.google.android.material.R.attr.colorOnSurface);
        look(count, named ? R.style.TextAppearance_Nightjar_Supporting : R.style.TextAppearance_Nightjar_PageCount,
                com.google.android.material.R.attr.colorOnSurfaceVariant);
        // A cover can take focus while the page is being laid out. What is asked for then gets lost, and the words would keep their
        // old places: measured again with the same room they would have no lines to stand on.
        post(() -> {
            title.forceLayout();
            count.forceLayout();
            name.forceLayout();
            requestLayout();
        });
    }

    /** The name of the game the keys are on. */
    public void setName(CharSequence text) {
        put(name, text);
    }

    /** Whether the tools show: a page that is being searched has no use for its filters. */
    public void setToolsShown(boolean shown) {
        View last = getChildAt(getChildCount() - 1);
        if (last != name) last.setVisibility(shown ? VISIBLE : GONE);
    }

    /** What the window takes from each side; the page's margin comes on top. */
    public void place(int left, int right) {
        int margin = metrics.marginPx();
        if (this.left == left + margin && this.right == right + margin) return;
        this.left = left + margin;
        this.right = right + margin;
        requestLayout();
    }

    private View tools() {
        View last = getChildAt(getChildCount() - 1);
        return last == name || last.getVisibility() == GONE ? null : last;
    }

    private int gap() {
        return count.length() == 0 ? 0 : metrics.px(name.getVisibility() == VISIBLE ? 5 : 8);
    }

    private int wordsHeight() {
        return title.getMeasuredHeight() + (name.getVisibility() == VISIBLE ? name.getMeasuredHeight() : 0);
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec), room = Math.max(1, width - left - right);
        int free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        View tools = tools();
        if (tools != null) tools.measure(free, free);
        int needed = tools == null ? 0 : tools.getMeasuredWidth() - tools.getPaddingLeft() - tools.getPaddingRight();
        stacked = tools != null && needed > room * (metrics.phone() ? TOOLS_ON_PHONE : TOOLS);
        // A look's wider letters need more than their share on an opened foldable, where both still fit one line.
        if (stacked && metrics.phone() && heading != null && PluginContext.of(getContext()) != null) {
            count.measure(free, free);
            stacked = title.getPaint().measureText(heading.toString()) + gap() + count.getMeasuredWidth() + metrics.px(BETWEEN_DP) + needed > room;
        }
        if (tools != null) {
            // The same padding again asks for no other layout: a view that changed on every pass would be measured for ever.
            tools.setPadding(stacked ? left : 0, 0, stacked ? right : 0, 0);
            tools.measure(stacked ? MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY) : free, free);
        }
        int words = Math.max(1, room - (tools == null || stacked ? 0 : needed + metrics.px(BETWEEN_DP)));
        count.measure(free, free);
        int line = Math.max(1, words - count.getMeasuredWidth() - gap());
        // The page's name is often a PC's: "Living-room PC". What is said of a game stands on one line.
        if (title.getMaxLines() > 1) HyphenBreaks.fit(title, title.getTextSize(), line);
        title.measure(MeasureSpec.makeMeasureSpec(line, MeasureSpec.AT_MOST), free);
        name.measure(MeasureSpec.makeMeasureSpec(words, MeasureSpec.AT_MOST), free);
        setMeasuredDimension(width, stacked ? wordsHeight() + metrics.px(UNDER_DP) + tools.getMeasuredHeight()
                : Math.max(Math.max(wordsHeight(), leastWords), tools == null ? 0 : tools.getMeasuredHeight()));
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int height = b - t, start = rtl() ? right : left;
        int top = stacked ? 0 : (height - wordsHeight()) / 2;
        put(title, start, top);
        // The number follows the title's last line, on its baseline.
        android.text.Layout lines = title.getLayout();
        int last = lines == null ? 0 : lines.getLineCount() - 1;
        int along = lines == null ? title.getMeasuredWidth() : Math.round(lines.getLineWidth(last));
        int base = lines == null ? title.getBaseline() : title.getTotalPaddingTop() + lines.getLineBaseline(last);
        put(count, start + along + gap(), top + base - count.getBaseline());
        if (name.getVisibility() == VISIBLE) put(name, start, top + title.getMeasuredHeight());
        View tools = tools();
        if (tools == null) return;
        if (stacked) tools.layout(0, height - tools.getMeasuredHeight(), r - l, height);
        else put(tools, r - l - (rtl() ? left : right) - tools.getMeasuredWidth(), (height - tools.getMeasuredHeight()) / 2);
    }

    private boolean rtl() {
        return getLayoutDirection() == LAYOUT_DIRECTION_RTL;
    }

    private void put(View view, int start, int top) {
        int at = rtl() ? getWidth() - start - view.getMeasuredWidth() : start;
        view.layout(at, top, at + view.getMeasuredWidth(), top + view.getMeasuredHeight());
    }

    @Override
    protected LayoutParams generateDefaultLayoutParams() {
        return new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
    }

    @Override
    public boolean shouldDelayChildPressedState() {
        return false;
    }
}
