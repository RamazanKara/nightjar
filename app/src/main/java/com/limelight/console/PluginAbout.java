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

    /** What stands in the second column of a wide page, over the stream's rows; on a narrow one it follows the description. */
    private final LinearLayout more;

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
        more = new LinearLayout(context);
        more.setId(R.id.detail_more);
        more.setOrientation(LinearLayout.VERTICAL);
        more.setClipChildren(false);
        more.setVisibility(View.GONE);
        // What may be asked for online stands clear of the facts.
        ((ViewGroup.MarginLayoutParams) body.findViewById(R.id.detail_steam).getLayoutParams()).topMargin = metrics.px(16);
        // The description and its rings keep their column, everything known in short goes into the other one.
        for (View part : new View[] {body.findViewById(R.id.detail_facts), time, alike, body.findViewById(R.id.detail_steam)}) {
            if (part.getParent() != null) body.removeView(part);
            more.addView(part);
        }
        ((ViewGroup) body.getParent()).addView(more);
    }

    /** The other column is there while it has something to say. */
    void show(boolean says) {
        boolean any = false;
        for (int i = 0; i < more.getChildCount(); i++) any |= more.getChildAt(i).getVisibility() == View.VISIBLE;
        more.setVisibility(says && any ? View.VISIBLE : View.GONE);
    }

    boolean wantsSimilar() { return PluginLibrary.has(blocks, "alike"); }

    void similar(GameDetailActivity activity, List<ConsoleSnapshot.Source> list) {
        alike.removeAllViews();
        alike.setVisibility(list.isEmpty() ? View.GONE : View.VISIBLE);
        show(more.getVisibility() == View.VISIBLE || !list.isEmpty());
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

    void fill(LinearLayout body, List<GameAbout.Fact> facts, GameAbout about) {
        String style = ShowcaseGameFront.active(context, false) ? "line" : kind;
        if ("chips".equals(style)) {
            WrapRow line = new WrapRow(context);
            for (GameAbout.Fact fact : facts) PluginChip.add(line, fact.name + " · " + fact.value, metrics);
            body.addView(line);
        } else if ("table".equals(style) || "line".equals(style)) {
            List<LinearLayout> rows = new ArrayList<>();
            for (GameAbout.Fact fact : facts) rows.add((LinearLayout) about.cell(fact));
            body.addView(new PluginFacts(context, rows, metrics));
        } else {
            List<View> boxes = new ArrayList<>();
            for (GameAbout.Fact fact : facts) boxes.add(about.cell(fact));
            for (View box : boxes) PluginChip.tile(box, metrics);
            body.addView(new PluginFacts(context, boxes, metrics.px(GameAbout.BETWEEN_TILES)));
        }
    }
}
