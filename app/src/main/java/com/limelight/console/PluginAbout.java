/** A game's extra facts and up to six other games already known to the library. */
package com.limelight.console;

import android.content.Context;
import android.content.Intent;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.preferences.RowPage;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;
import com.limelight.ui.WrapRow;

import org.json.JSONArray;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

final class PluginAbout {
    private final Context context;
    private final PageMetrics metrics;
    private final String kind;
    private final LinearLayout alike;
    private final LinearLayout time;
    private final JSONArray blocks;

    PluginAbout(PluginContext plugin, LinearLayout body) {
        context = body.getContext();
        metrics = PageMetrics.of(context);
        kind = plugin.game.optString("facts");
        blocks = plugin.game.optJSONArray("blocks");
        time = new LinearLayout(context);
        time.setOrientation(LinearLayout.VERTICAL);
        time.setVisibility(View.GONE);
        alike = new LinearLayout(context);
        alike.setOrientation(LinearLayout.VERTICAL);
        alike.setVisibility(View.GONE);
        // Keep the existing synopsis, rings and Steam controls. Order optional sections after the synopsis.
        View ratings = body.findViewById(R.id.detail_ratings);
        if (PluginLibrary.has(blocks, "ratings")) body.removeView(ratings);
        for (int i = 0; blocks != null && i < blocks.length(); i++) {
            switch (blocks.optString(i)) {
                case "ratings": body.addView(ratings); break;
                case "time": body.addView(time); break;
                case "alike": body.addView(alike); break;
            }
        }
    }

    boolean wantsSimilar() { return PluginLibrary.has(blocks, "alike"); }

    void similar(GameDetailActivity activity, List<ConsoleSnapshot.Source> list) {
        alike.removeAllViews();
        alike.setVisibility(list.isEmpty() ? View.GONE : View.VISIBLE);
        if (list.isEmpty()) return;
        RowPage page = new RowPage(alike);
        ViewGroup group = page.group(context.getString(R.string.plugin_alike));
        for (ConsoleSnapshot.Source other : list) {
            page.action(group, other.title, other.storeName, page.open(group),
                    () -> activity.startActivity(new Intent(activity, activity.getClass())
                            .putExtra(GameDetailActivity.EXTRA_HOST_UUID, other.hostUuid)
                            .putExtra(GameDetailActivity.EXTRA_HOST_NAME, other.hostName)
                            .putExtra(GameDetailActivity.EXTRA_APP_ID, other.appId)
                            .putExtra(GameDetailActivity.EXTRA_TITLE, other.title)
                            .putExtra(GameDetailActivity.EXTRA_STABLE_ID, other.stableId())));
        }
    }

    /** Disk cache only, on a separate background worker. No lookups, even for a missing record. */
    static List<ConsoleSnapshot.Source> matches(GameInfo info, ConsoleSnapshot.Host host, int id, List<String> genres) {
        List<ConsoleSnapshot.Source> hits = new ArrayList<>();
        for (ConsoleSnapshot.Source other : host.sources) {
            if (Thread.currentThread().isInterrupted() || hits.size() == 6) break;
            if (other.appId == id || !other.added || other.hidden) continue;
            GameInfo.Game game = new GameInfo.Game(other.title, other.gameId, other.storeSource, other.storeId);
            GameInfoModel.Details details = GameInfoModel.details(info.cachedFacts(game));
            if (details != null && !Collections.disjoint(details.genres, genres)) hits.add(other);
        }
        return hits;
    }

    void splitTime(List<GameAbout.Fact> facts, GameAbout about) {
        if (!PluginLibrary.has(blocks, "time")) return;
        time.removeAllViews();
        time.setVisibility(View.GONE);
        for (int i = 0; i < facts.size(); i++) {
            if (!facts.get(i).name.equals(context.getString(R.string.game_info_time_to_beat))) continue;
            time.addView(about.cell(facts.remove(i)));
            time.setVisibility(View.VISIBLE);
            return;
        }
    }

    boolean fill(LinearLayout body, List<GameAbout.Fact> facts, GameAbout about) {
        if ("chips".equals(kind)) {
            WrapRow line = new WrapRow(context);
            for (GameAbout.Fact fact : facts) PluginChip.add(line, fact.name + " · " + fact.value, metrics);
            body.addView(line);
        } else if ("table".equals(kind) || "line".equals(kind)) {
            for (GameAbout.Fact fact : facts) {
                LinearLayout row = (LinearLayout) about.cell(fact);
                row.setOrientation(LinearLayout.HORIZONTAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setPadding(0, metrics.px(8), 0, metrics.px(8));
                row.getChildAt(0).setLayoutParams(new LinearLayout.LayoutParams(0, -2, 2));
                LinearLayout.LayoutParams value = new LinearLayout.LayoutParams(0, -2, 3);
                value.setMarginStart(metrics.px(12));
                row.getChildAt(1).setLayoutParams(value);
                body.addView(row);
            }
        } else return false;
        return true;
    }
}
