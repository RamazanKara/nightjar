/** A game as one line of a look's table: a small cover, its name, its store, when it was last played and for how long. */
package com.limelight.console;

import android.content.Context;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;

final class PluginLine {
    /** From this content width on, in dp, what is known of a game stands in columns of its own instead of under its name: "Vor 12 Tagen
     *  gespielt" is whole there. */
    private static final int COLUMNS_FROM = 660;
    private static final int COVER = 32;

    private final Context context;
    private final PageMetrics metrics;
    private final TextView title, said, badge, store, played, time;

    /** Null where the look's library is no list. */
    static PluginLine create(View item, View frame, TextView title, TextView said, TextView badge) {
        PluginContext look = PluginContext.of(item.getContext());
        return look == null || frame == null || said == null || !"list".equals(look.home.optString("library")) ? null
                : new PluginLine((LinearLayout) item, frame, title, said, badge);
    }

    private PluginLine(LinearLayout item, View frame, TextView title, TextView said, TextView badge) {
        context = item.getContext();
        metrics = PageMetrics.of(context);
        this.title = title;
        this.said = said;
        this.badge = badge;
        item.setMinimumHeight(metrics.px(metrics.form == GlassForm.TELEVISION ? 50 : 56));
        item.setPaddingRelative(item.getPaddingStart(), metrics.px(4), item.getPaddingEnd(), metrics.px(4));
        ViewGroup.LayoutParams cover = frame.getLayoutParams();
        int wide = metrics.px(metrics.form == GlassForm.TELEVISION ? COVER - 4 : COVER);
        cover.width = wide;
        cover.height = wide * 3 / 2;
        LinearLayout.LayoutParams words = (LinearLayout.LayoutParams) ((View) title.getParent()).getLayoutParams();
        words.weight = 4.4f;
        store = column(item, 2.2f, Gravity.START);
        played = column(item, 3.6f, Gravity.START);
        time = column(item, 1.4f, Gravity.END);
        played.setCompoundDrawablePadding(badge.getCompoundDrawablePadding());
        said.setMaxLines(context.getResources().getConfiguration().fontScale > 1.3f ? 3 : 2);
    }

    private TextView column(LinearLayout item, float weight, int gravity) {
        TextView view = new TextView(context);
        view.setTextAppearance(R.style.TextAppearance_Nightjar_Supporting);
        view.setTextColor(MaterialColors.getColor(item, com.google.android.material.R.attr.colorOnSurfaceVariant));
        view.setGravity(gravity | Gravity.CENTER_VERTICAL);
        view.setMaxLines(1);
        view.setEllipsize(android.text.TextUtils.TruncateAt.END);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams at = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, weight);
        if (gravity == Gravity.START) at.setMarginEnd(metrics.px(12));
        item.addView(view, at);
        return view;
    }

    /** Fills the line for a page of {@code width} pixels. The badge holds what the game is doing now. */
    void bind(HomeModel.GameCard card, int width) {
        float large = Math.max(0, context.getResources().getConfiguration().fontScale - 1);
        boolean columns = width >= metrics.px(COLUMNS_FROM * (1 + large));
        String last = ConsoleHomeListAdapter.listLine(context, null, card.lastPlayed, System.currentTimeMillis() / 1000);
        String long_ = HomeStage.playtime(context, card.playtimeMinutes());
        for (View column : new View[] {store, played, time}) column.setVisibility(columns ? View.VISIBLE : View.GONE);
        title.setMaxLines(columns ? 1 : 2);
        if (!columns) {
            said.setText(HomeStage.join(card.storeName(), last, long_));
            said.setVisibility(said.length() == 0 ? View.GONE : View.VISIBLE);
            return;
        }
        said.setVisibility(View.GONE);
        // What it is doing now says more than when it was last played.
        boolean now = badge.getVisibility() == View.VISIBLE && badge.length() > 0;
        store.setText(card.storeName());
        played.setText(now ? badge.getText() : last);
        android.graphics.drawable.Drawable[] dot = badge.getCompoundDrawablesRelative();
        played.setCompoundDrawablesRelative(now ? dot[0] : null, null, null, null);
        time.setText(long_);
        badge.setVisibility(View.GONE);
    }
}
