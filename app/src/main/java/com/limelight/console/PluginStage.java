/** Alternate placements of the same words, cover and actions on Home and the game page. */
package com.limelight.console;

import android.graphics.Canvas;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;
import com.limelight.ui.WrapRow;

import org.json.JSONObject;

import static android.view.View.MeasureSpec.EXACTLY;
import static android.view.View.MeasureSpec.UNSPECIFIED;
import static android.view.View.MeasureSpec.makeMeasureSpec;

final class PluginStage {
    private final GameStage stage;
    private final PageMetrics m;
    private final boolean detail, phone, tv, line, panel, poster, end, shortHome;
    final boolean center, wide;
    final JSONObject page;
    private final LinearLayout words;
    private final StageActions actions;
    private final TextView label;
    private final TextView summary;
    private final WrapRow chips;
    private CharSequence current;
    private final GradientDrawable plate;
    private final GradientDrawable pictureEdge;
    private final float spacing;
    private int pictureLeft, pictureTop;
    private int wordsX, wordsY, actionsX, actionsY;

    static PluginStage create(GameStage stage, PluginContext plugin) {
        if (plugin == null) return null;
        boolean detail = stage.getId() == R.id.detail_stage;
        JSONObject page = detail ? plugin.game : plugin.home;
        return "side".equals(page.optString("stage")) ? null : new PluginStage(stage, plugin, page, detail);
    }

    private PluginStage(GameStage stage, PluginContext plugin, JSONObject page, boolean detail) {
        this.stage = stage;
        this.page = page;
        this.detail = detail;
        m = PageMetrics.of(plugin);
        spacing = plugin.spacing;
        phone = m.phone();
        tv = m.form == GlassForm.TELEVISION;
        // The TV stage stays above the list. At large text sizes use the short layout so a full row fits.
        shortHome = !detail && !phone && (tv ? ShelfAdapter.largeType(plugin)
                : plugin.getResources().getConfiguration().screenHeightDp < 480);
        center = "center".equals(page.optString("stage"));
        line = "line".equals(page.optString("stage"));
        panel = page.optBoolean("panel") || line;
        poster = "cover".equals(page.optString("picture")) || line;
        wide = !center && !poster;
        end = "end".equals(page.optString("at"));
        pictureEdge = end && wide && "floor".equals(plugin.background.optString("kind")) ? new GradientDrawable() : null;
        if (pictureEdge != null) pictureEdge.setColor(plugin.getColor(R.color.nj_color_moon));
        words = stage.findViewById(R.id.stage_words);
        actions = stage.findViewById(R.id.stage_actions);
        chips = "chips".equals(page.optString("facts")) && !detail ? new WrapRow(plugin) : null;
        if (chips != null) words.addView(chips);
        summary = page.optBoolean("about") ? new TextView(plugin) : null;
        if (summary != null) {
            summary.setTextAppearance(R.style.TextAppearance_Nightjar_Body);
            summary.setVisibility(View.GONE);
            summary.setMaxLines(tv ? 2 : 3);
            summary.setEllipsize(android.text.TextUtils.TruncateAt.END);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
            lp.topMargin = m.px(10);
            words.addView(summary, lp);
        }
        TextView title = stage.titleView();
        if (AppTheme.figtreeCovers(plugin.getResources().getConfiguration().getLocales().get(0))) {
            title.setTypeface(androidx.core.content.res.ResourcesCompat.getFont(plugin, R.font.nj_face_title));
        }
        title.setTextSize(line ? (phone ? 18 : 22) : phone ? (center ? 34 : 30) : m.large ? 48 : shortHome ? 26 : tv ? 42 : 32);
        title.setLineSpacing(0, 1);
        title.setMaxLines(Integer.MAX_VALUE);
        TextView status = stage.findViewById(R.id.stage_status);
        TextView facts = stage.findViewById(R.id.hero_line);
        if (line || (phone && poster)) {
            status.setTextSize(14);
            facts.setTextSize(14);
        }
        status.setMaxLines(Integer.MAX_VALUE);
        facts.setMaxLines(Integer.MAX_VALUE);
        if (center) {
            words.setGravity(Gravity.CENTER_HORIZONTAL);
            for (TextView text : new TextView[]{status, title, facts}) text.setGravity(Gravity.CENTER);
            label = new TextView(plugin);
            label.setGravity(Gravity.CENTER);
            label.setTextSize(16);
            label.setTypeface(AppTheme.strongFace(plugin));
            label.setTextColor(title.getCurrentTextColor());
            label.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            stage.addView(label);
            stage.play().setTextSize(0);
            stage.play().setPadding(0, 0, 0, 0);
            stage.play().setIconPadding(0);
            stage.play().setIconSize(m.px(m.large ? 46 : 40));
            stage.art().center();
        } else label = null;
        if (panel) {
            plate = new GradientDrawable();
            plate.setColor(MaterialColors.getColor(stage, R.attr.glassGroupFill));
            plate.setCornerRadius(stage.getResources().getDimension(R.dimen.nj_radius_panel));
            plate.setStroke(m.px(plugin.line), MaterialColors.getColor(stage, R.attr.glassSeparator));
        } else plate = null;
    }

    void summary(String words) {
        if (summary == null) return;
        summary.setText(words);
        summary.setVisibility(android.text.TextUtils.isEmpty(words) ? View.GONE : View.VISIBLE);
    }

    boolean facts(CharSequence text) {
        if ("none".equals(page.optString("facts"))) return true;
        if (chips == null) return false;
        if (android.text.TextUtils.equals(current, text)) return true;
        current = text;
        chips.removeAllViews();
        if (text != null) {
            for (String part : text.toString().split(" · ")) PluginChip.add(chips, part, m);
        }
        return true;
    }

    private static void measure(View child, int width) {
        child.measure(makeMeasureSpec(Math.max(1, width), EXACTLY), makeMeasureSpec(0, UNSPECIFIED));
    }

    int measure(int width, int left, int right, int bar, int follow) {
        int start = left + stage.side(width);
        int room = width - start - right - stage.side(width);
        int top = bar + m.px(phone ? 6 : tv || center && !m.large ? 2 : 16);
        int pad = !panel ? 0 : m.px(line ? 12 : phone ? 16 : tv ? 14 : 22);
        int x = start + pad, inner = Math.max(1, room - pad * 2);
        int bottom;
        if (center) {
            measure(words, inner);
            actions.center(m.px(m.large ? 104 : shortHome ? 56 : tv ? 84 : phone ? 96 : 72), m.px(52), m.px(phone ? 12 : 22));
            measure(actions, inner);
            if (!stage.play().getText().equals(label.getText())) label.setText(stage.play().getText());
            measure(label, inner);
            actionsX = wordsX = x;
            wordsY = top + m.px(phone ? (detail ? 104 : 172) : m.large ? 24 : 0);
            actionsY = wordsY + words.getMeasuredHeight() + m.px(phone ? 24 : shortHome ? 6 : 16);
            bottom = actionsY + actions.getMeasuredHeight() + m.px(shortHome ? 4 : 12) + label.getMeasuredHeight();
            int height = stage.getResources().getConfiguration().screenHeightDp;
            int goal = m.px(phone ? (detail ? 430 : 586)
                    : detail ? 340 : Math.min(m.large ? 450 : tv && !shortHome ? 300 : 244, height - (m.large ? 300 : 220)));
            bottom = Math.max(bottom + m.px(phone || m.large ? 16 : 4), goal);
            stage.art().measure(makeMeasureSpec(width, EXACTLY), makeMeasureSpec(bottom + m.px(68), EXACTLY));
        } else {
            int gap = m.px(spacing * (line ? 20 : phone ? 16 : tv ? 28 : 36));
            boolean above = phone && (!poster || inner < m.px(line ? 164 : 280)
                    || !line && stage.getResources().getConfiguration().fontScale > 1.5f);
            boolean inline = line && !phone && inner >= m.px(680);
            int y = top + pad;
            // The TV shelf shares the remaining height with the game names and remote hints.
            int edge = m.px(tv ? 176 : m.large ? 300 : 168);
            int pictureWidth = line ? m.px(48) : above ? inner : poster ? Math.min(m.px(140), inner * 2 / 5)
                    : end ? Math.min(m.px(m.large ? 620 : tv ? 350 : 400), inner * 46 / 100) : Math.min(edge, inner / 3);
            if (poster && !phone && !line) pictureWidth = edge * 2 / 3;
            int pictureHeight = line ? m.px(64) : poster ? pictureWidth * 3 / 2
                    : end ? pictureWidth * 9 / 16 : above ? Math.round(pictureWidth * .62f) : pictureWidth;
            stage.cover().measure(makeMeasureSpec(pictureWidth, EXACTLY), makeMeasureSpec(pictureHeight, EXACTLY));
            pictureLeft = end && !above ? x + inner - pictureWidth : x;
            pictureTop = y;
            wordsX = above || end ? x : x + pictureWidth + gap;
            int w = above ? inner : inner - pictureWidth - gap;
            int space = phone ? inner : inline ? w / 2 : w;
            stage.fitActions(Math.max(1, space), phone);
            int ah = actions.getMeasuredHeight();
            if (inline) w -= actions.getMeasuredWidth() + gap;
            measure(words, w);
            int wh = words.getMeasuredHeight();
            int after = m.px(spacing * (line ? 14 : phone ? 16 : tv ? (shortHome ? 6 : 14) : 18));
            if (above) {
                wordsY = y + pictureHeight + m.px(panel ? 14 : 24);
                actionsX = x;
                actionsY = wordsY + wh + after;
                bottom = actionsY + ah;
            } else if (phone || inline) {
                int h = Math.max(pictureHeight, Math.max(wh, inline ? ah : 0));
                pictureTop += (h - pictureHeight) / 2;
                wordsY = y + (line ? (h - wh) / 2 : h - wh);
                actionsX = inline ? x + inner - actions.getMeasuredWidth() : x;
                actionsY = inline ? y + (h - ah) / 2 : y + h + after;
                bottom = inline ? y + h : actionsY + ah;
            } else {
                int h = Math.max(pictureHeight, wh + after + ah);
                pictureTop += (h - pictureHeight) / 2;
                wordsY = y + (h - wh - after - ah) / 2;
                actionsX = wordsX;
                actionsY = wordsY + wh + after;
                bottom = y + h;
            }
            bottom += pad;
            if (plate != null) plate.setBounds(start, top, start + room, bottom);
        }
        return bottom + m.px(shortHome && center ? 4 : Math.max(tv ? 12 : 16, follow));
    }

    void draw(Canvas canvas) {
        if (plate != null) plate.draw(canvas);
        if (pictureEdge != null && stage.cover().getVisibility() == View.VISIBLE) pictureEdge.draw(canvas);
    }

    void layout(int width) {
        stage.put(words, wordsX, wordsY, width);
        stage.put(actions, actionsX, actionsY, width);
        if (center) {
            stage.put(stage.art(), 0, 0, width);
            stage.put(label, wordsX, actionsY + actions.getMeasuredHeight() + m.px(shortHome ? 4 : 12), width);
        } else {
            stage.put(stage.cover(), pictureLeft, pictureTop, width);
            if (pictureEdge != null) {
                View art = stage.cover();
                int offset = m.px(phone ? 4 : 6);
                pictureEdge.setBounds(art.getLeft() + offset, art.getTop() + offset,
                        art.getRight() + offset, art.getBottom() + offset);
            }
        }
    }
}
