/**
 * Showcase's game page first screen: one centered row of up to five short facts under Play, a downward
 * chevron that scrolls to About and Options one screen lower, and short local-day formatting for Last played.
 */
package com.limelight.console;

import android.content.Context;
import android.graphics.Color;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;

import java.util.ArrayList;
import java.util.Calendar;
import java.util.List;
import java.util.TimeZone;

final class ShowcaseGameFront {
    static final int OVER_DP = 22;
    static final int MIN_HIGH_DP = 44;
    static final int PAD_DP = 22;
    static final int PAD_LEAST_DP = 6;
    static final int MORE_DP = 24;
    static final int MORE_HIT_DP = PageMetrics.TOUCH;

    private ShowcaseGameFront() {}

    /**
     * Whether a game's page opens on its full-viewport stage alone with one line of facts under Play
     * and About + Options one screen lower (Showcase only, flat screen only).
     */
    static boolean active(Context context, boolean halfOpen) {
        if (halfOpen) return false;
        PluginContext look = PluginContext.of(context);
        return look != null && look.showcase
                && "center".equals(look.game.optString("stage"))
                && "tiles".equals(look.game.optString("facts"));
    }

    /** Short local-day label matching desktop's {@code console::played_day}: Today, Yesterday, or N days ago. */
    static String playedDay(Context context, Long lastPlayedSec, long nowSec) {
        if (lastPlayedSec == null || lastPlayedSec <= 0) return null;
        long days = Math.max(0L, localDay(nowSec) - localDay(lastPlayedSec));
        if (days == 0) return context.getString(R.string.console_day_today);
        if (days == 1) return context.getString(R.string.console_day_yesterday);
        int count = (int) Math.min(days, Integer.MAX_VALUE);
        return context.getResources().getQuantityString(R.plurals.console_day_days_ago, count, count);
    }

    private static long localDay(long epochSec) {
        Calendar cal = Calendar.getInstance(TimeZone.getDefault());
        cal.setTimeInMillis(epochSec * 1000L);
        long offsetMs = cal.get(Calendar.ZONE_OFFSET) + cal.get(Calendar.DST_OFFSET);
        return Math.floorDiv(epochSec * 1000L + offsetMs, 86_400_000L);
    }

    /** Up to five short facts for the first screen: Play time, Last played, Time to beat, Critic rating, Released. */
    static List<GameAbout.Fact> shortFacts(Context context, GameDetailModel m, GameInfoModel.Details known) {
        List<GameAbout.Fact> out = new ArrayList<>(5);
        Long minutes = m != null && m.source != null && m.source.playtimeMinutes != null
                ? m.source.playtimeMinutes.longValue() : null;
        String playedTime = HomeStage.playtime(context, minutes);
        if (playedTime != null) out.add(new GameAbout.Fact(context.getString(R.string.home_view_sort_playtime), playedTime));

        Long lastPlayed = m != null && m.source != null ? m.source.lastPlayed : null;
        String when = playedDay(context, lastPlayed, System.currentTimeMillis() / 1000L);
        if (when != null) out.add(new GameAbout.Fact(context.getString(R.string.home_view_sort_last_played), when));

        if (known != null) {
            String beat = firstBeat(known.timeToBeat);
            if (beat != null) {
                out.add(new GameAbout.Fact(context.getString(R.string.game_info_time_to_beat),
                        context.getString(R.string.game_info_hours, beat)));
            }
            if (known.aggregatedRating != null && known.aggregatedRating > 0) {
                int score = (int) Math.round(Math.min(100.0, known.aggregatedRating));
                out.add(new GameAbout.Fact(context.getString(R.string.game_info_critics), String.valueOf(score)));
            }
            if (known.releaseYear != null && known.releaseYear > 0) {
                out.add(new GameAbout.Fact(context.getString(R.string.game_info_released), String.valueOf(known.releaseYear)));
            }
        }
        return out;
    }

    private static String firstBeat(GameInfoModel.TimeToBeat beat) {
        if (beat == null) return null;
        if (!TextUtils.isEmpty(beat.hastily)) return beat.hastily;
        if (!TextUtils.isEmpty(beat.normally)) return beat.normally;
        return !TextUtils.isEmpty(beat.completely) ? beat.completely : null;
    }

    /** Creates the downward chevron touch target at the foot of the first screen. */
    static ImageView createMoreCue(Context context, PageMetrics m) {
        ImageView cue = new ImageView(context);
        cue.setId(R.id.detail_front_more);
        cue.setImageResource(R.drawable.ic_glass_down);
        cue.setColorFilter(0xFFE6E6E6);
        int pad = Math.max(0, (m.px(MORE_HIT_DP) - m.px(MORE_DP)) / 2);
        cue.setPadding(pad, pad, pad, pad);
        cue.setScaleType(ImageView.ScaleType.FIT_CENTER);
        cue.setFocusable(false);
        cue.setClickable(true);
        cue.setContentDescription(context.getString(R.string.stream_menu_more));
        cue.setVisibility(View.GONE);
        return cue;
    }

    /** Populates and lays out the centered horizontal facts row inside {@code maxWidth}, dropping trailing items that do not fit. */
    static int populateFactsRow(LinearLayout row, List<GameAbout.Fact> facts, PageMetrics m, int maxWidth) {
        row.removeAllViews();
        if (facts == null || facts.isEmpty() || maxWidth <= 0) {
            row.setVisibility(View.GONE);
            return 0;
        }
        Context context = row.getContext();
        int free = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED);
        int minPad = m.px(PAD_LEAST_DP);
        int maxPad = m.px(PAD_DP);
        int dividerW = Math.max(1, m.px(1));
        List<View> cells = new ArrayList<>(facts.size());
        List<Integer> widths = new ArrayList<>(facts.size());
        int totalWords = 0;
        int maxH = m.px(MIN_HIGH_DP);
        for (GameAbout.Fact fact : facts) {
            View cell = factCell(context, fact);
            cell.measure(free, free);
            int w = cell.getMeasuredWidth();
            int nextCount = cells.size() + 1;
            int needed = totalWords + w + 2 * minPad * nextCount + Math.max(0, nextCount - 1) * dividerW;
            if (needed > maxWidth) break;
            cells.add(cell);
            widths.add(w);
            totalWords += w;
            maxH = Math.max(maxH, cell.getMeasuredHeight());
        }
        if (cells.isEmpty()) {
            row.setVisibility(View.GONE);
            return 0;
        }
        int dividers = (cells.size() - 1) * dividerW;
        int pad = Math.min(maxPad, Math.max(minPad, (maxWidth - totalWords - dividers) / (2 * cells.size())));
        for (int i = 0; i < cells.size(); i++) {
            if (i > 0) {
                View divider = new View(context);
                divider.setBackgroundColor(0x4DE6E6E6);
                divider.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
                LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(dividerW, maxH);
                row.addView(divider, dlp);
            }
            View cell = cells.get(i);
            cell.setPadding(pad, 0, pad, 0);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(widths.get(i) + 2 * pad, maxH);
            lp.gravity = Gravity.CENTER_VERTICAL;
            row.addView(cell, lp);
        }
        row.setVisibility(View.VISIBLE);
        return maxH;
    }

    private static View factCell(Context context, GameAbout.Fact fact) {
        LinearLayout cell = new LinearLayout(context);
        cell.setOrientation(LinearLayout.VERTICAL);
        cell.setGravity(Gravity.CENTER);
        TextView value = new TextView(context);
        value.setText(fact.value);
        value.setTextSize(20);
        value.setTypeface(AppTheme.boldFace(context));
        value.setTextColor(Color.WHITE);
        value.setSingleLine(true);
        value.setGravity(Gravity.CENTER);
        value.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        TextView label = new TextView(context);
        label.setText(fact.name);
        label.setTextSize(13);
        label.setTextColor(0xFFE6E6E6);
        label.setSingleLine(true);
        label.setGravity(Gravity.CENTER);
        label.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        cell.addView(value);
        cell.addView(label);
        cell.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        cell.setContentDescription(fact.name + ": " + fact.value);
        return cell;
    }
}
