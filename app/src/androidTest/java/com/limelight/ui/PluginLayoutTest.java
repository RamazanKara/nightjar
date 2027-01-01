/** Device test of the production resource overlay, stage geometry and Android's arrow-key focus search. */
package com.limelight.ui;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.os.Bundle;
import android.util.Log;
import android.view.ContextThemeWrapper;
import android.view.FocusFinder;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.console.GameStage;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import org.json.JSONObject;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/** Run the debug test APK built with -PpluginLayoutTest on Android 11 or later. */
public final class PluginLayoutTest extends Instrumentation {
    private static final String[] IDS = {"", "showcase", "panorama", "almanac", "high-score", "ledger"};
    /** The page's width and height; 1 where the stage has a half of a folded screen to itself. */
    private static final int[][] FORMS = {{360, 800, 0}, {1200, 800, 0}, {720, 404, 0}, {960, 540, 0}, {320, 676, 0},
            // A foldable: its cover screen, opened upright and sideways, half open like a book and on a table, and a flip's small one.
            {411, 960, 0}, {750, 832, 0}, {832, 750, 0}, {375, 832, 1}, {832, 375, 1}, {379, 419, 0},
            // Two apps beside each other and over each other, a phone lying down, a tablet upright and a handheld.
            {375, 832, 0}, {750, 416, 0}, {851, 393, 0}, {800, 1280, 0}, {853, 533, 0}};
    private static final int BAR = 64, TABS = 72;
    private static final int[] ARROWS = {View.FOCUS_LEFT, View.FOCUS_RIGHT, View.FOCUS_UP, View.FOCUS_DOWN};
    private static final String TITLE = "The Lantern Keepers of the Long Northern Winter";
    private int checks, failures;
    private String current;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        for (int[] size : FORMS) for (boolean day : new boolean[]{false, true}) {
            for (String lang : new String[]{"en", "de", "ja", "ar", "large"}) {
                runOnMainSync(() -> matrix(size, day, lang));
            }
        }
        try {
            com.limelight.console.PluginViewsProbe.verifyBanners(getTargetContext());
            Log.i("PluginLayout", "1920x620 crops passed");
        } catch (Throwable problem) {
            failures++;
            Log.e("PluginLayout", "tiles", problem);
        }
        runOnMainSync(this::restore);
        Bundle result = new Bundle();
        result.putString("stream", "Stage cases " + checks + ", failures " + failures + "\n");
        finish(failures == 0 ? Activity.RESULT_OK : Activity.RESULT_CANCELED, result);
    }

    private void restore() {
        Context isolated = new ContextWrapper(getTargetContext()) {
            @Override public SharedPreferences getSharedPreferences(String name, int mode) {
                return super.getSharedPreferences("PluginLayoutTest-" + name, mode);
            }
        };
        try {
            PluginSession.choose(isolated, "use", "ledger", "");
            check("ledger".equals(PluginSession.id()), "selection");
            PluginSession.choose(isolated, "try", "showcase", "");
            check(PluginSession.trial(), "trial");
            PluginSession.beginRestore(isolated);
            JSONObject next = new JSONObject().put("saved", new JSONObject().put("id", "panorama"))
                    .put("guard", new JSONObject());
            check(PluginStore.write(isolated, next), "restore write");
            PluginSession.event(isolated, "keep", null);
            PluginSession.endRestore(isolated);
            check(!PluginSession.trial() && "panorama".equals(PluginSession.id()), "old trial after restore");
            PluginSession.event(isolated, "exit", null);
            check("panorama".equals(PluginStore.read(isolated).getJSONObject("saved").getString("id")), "stale exit");
            for (int i = 0; i < 10; i++) {
                PluginSession.event(isolated, "start", null);
                check(!PluginStore.read(isolated).getJSONObject("guard").isNull("started_ms"), "guard not persisted");
                PluginSession.event(isolated, "exit", null);
                check("panorama".equals(PluginSession.id()), "disabled after clean exits");
            }
            PluginSession.event(isolated, "start", null);
            PluginSession.event(isolated, "start", null); // First process died before Exit.
            check("panorama".equals(PluginSession.id()), "first crash disabled");
            PluginSession.event(isolated, "exit", null);
            PluginSession.event(isolated, "start", null);
            PluginSession.event(isolated, "start", null); // Another early death after a clean departure.
            check(PluginSession.id().isEmpty(), "second crash did not disable");
            if (android.os.Build.VERSION.SDK_INT < 33) {
                android.preference.PreferenceManager.getDefaultSharedPreferences(isolated).edit()
                        .putString("list_languages", "de").commit();
                JSONObject request = new JSONObject().put("op", "resolve").put("options", PluginSession.options(isolated))
                        .put("choice", new JSONObject().put("id", "panorama"));
                JSONObject look = new JSONObject(NightjarPolicyJni.plugin(request.toString())).getJSONObject("look");
                Context dock = PluginContext.controls(new ContextThemeWrapper(isolated, R.style.ControlCenterWindow), look);
                check("de".equals(dock.getResources().getConfiguration().getLocales().get(0).getLanguage()), "dock locale");
                Log.i("PluginLayout", "Dock language de, system " + getTargetContext().getResources()
                        .getConfiguration().getLocales().get(0) + ", " + dock.getString(R.string.plugin_keep));
            }
            com.limelight.console.PluginViewsProbe.verify(isolated);
            Log.i("PluginLayout", "Restore during trial, ten clean exits, two early deaths and scoped View passed");
        } catch (Throwable problem) {
            failures++;
            Log.e("PluginLayout", "restore", problem);
        } finally {
            isolated.getSharedPreferences(PluginStore.STORE, 0).edit().clear().commit();
        }
    }

    private void matrix(int[] size, boolean day, String lang) {
        int width = size[0], height = size[1];
        boolean tv = width == 960;
        Configuration config = new Configuration(getTargetContext().getResources().getConfiguration());
        config.densityDpi = 160;
        config.screenWidthDp = width;
        config.screenHeightDp = height;
        config.smallestScreenWidthDp = Math.min(width, height);
        config.orientation = width < height ? Configuration.ORIENTATION_PORTRAIT : Configuration.ORIENTATION_LANDSCAPE;
        config.uiMode = (tv ? Configuration.UI_MODE_TYPE_TELEVISION : Configuration.UI_MODE_TYPE_NORMAL)
                | (day ? Configuration.UI_MODE_NIGHT_NO : Configuration.UI_MODE_NIGHT_YES);
        config.fontScale = "large".equals(lang) ? 2f : "de".equals(lang) ? 1.3f : 1f;
        config.setLocale(Locale.forLanguageTag("large".equals(lang) ? "en" : lang));
        Context original = new ContextThemeWrapper(getTargetContext().createConfigurationContext(config),
                day ? R.style.AppTheme : R.style.DarkTheme);
        AppTheme.applyFace(original);
        for (boolean game : new boolean[]{false, true}) {
            Map<Integer, String> own = new HashMap<>();
            for (String id : IDS) {
                current = width + "x" + height + (size[2] == 1 ? " half " : " ") + lang + " day=" + day + " game=" + game + " " + id;
                checks++;
                try {
                    Context c = original;
                    if (!id.isEmpty()) {
                        JSONObject options = PluginSession.options(original).put("day", day).put("library", null);
                        JSONObject request = new JSONObject().put("op", "resolve").put("options", options)
                                .put("choice", new JSONObject().put("id", id));
                        JSONObject look = new JSONObject(NightjarPolicyJni.plugin(request.toString())).getJSONObject("look");
                        c = new PluginContext(original, look);
                        int accent = c.getColor(R.color.nj_color_moon) & 0xffffff;
                        check(accent == look.getJSONObject("colors").getInt("accent"), "palette missing");
                        if (!game && "en".equals(lang) && (width == 360 || tv)) {
                            contrast(c, original, look, request);
                        }
                        check(c.getResources().getConfiguration().screenWidthDp == width, "wrong window");
                        check(c.getResources().getConfiguration().getLocales().equals(config.getLocales()), "wrong locale");
                    }
                    GameStage stage = stage(c, game, width, height, size[2] == 1);
                    Map<Integer, String> names = walk(stage);
                    if (!id.isEmpty()) rules(stage, width, height, size[2] == 1, tv, game);
                    if (id.isEmpty()) own = names;
                    else check(names.equals(own), "actions differ " + names + " expected " + own);
                } catch (Throwable problem) {
                    if (failures++ < 25) Log.e("PluginLayout", current, problem);
                }
            }
        }
    }

    private void contrast(Context page, Context original, JSONObject look, JSONObject request) throws Exception {
        boolean night = (page.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK)
                == Configuration.UI_MODE_NIGHT_YES;
        check(night != look.getBoolean("day"), "system icon mode");
        TextView heading = (TextView) LayoutInflater.from(page).inflate(R.layout.settings_category, null);
        int label = heading.getCurrentTextColor();
        int quiet = com.google.android.material.color.MaterialColors.getColor(heading,
                com.google.android.material.R.attr.colorOnSurfaceVariant);
        double minimum = 100;
        for (int surface : new int[]{R.color.nj_color_canvas, R.color.nj_color_surface, R.color.nj_tint_control_fill}) {
            int fill = page.getColor(surface);
            minimum = Math.min(minimum, androidx.core.graphics.ColorUtils.calculateContrast(label, fill));
            minimum = Math.min(minimum, androidx.core.graphics.ColorUtils.calculateContrast(quiet, fill));
        }
        check(minimum >= 4.5, "page contrast " + minimum);
        request.getJSONObject("options").put("day", false);
        JSONObject dark = new JSONObject(NightjarPolicyJni.plugin(request.toString())).getJSONObject("look");
        Context base = new ContextThemeWrapper(original, R.style.ControlCenterWindow);
        Context dock = PluginContext.controls(base, dark);
        int warning = dock.getColor(R.color.nj_color_warn);
        int panel = dock.getColor(R.color.nj_surface_control_center_fill);
        check(warning == base.getColor(R.color.nj_color_warn) && panel == base.getColor(R.color.nj_surface_control_center_fill),
                "stream colours changed");
        int accent = dock.getColor(R.color.nj_surface_control_center_card_rim_on);
        int tile = dock.getColor(R.color.nj_surface_control_center_card_fill_on);
        check(accent == dock.getColor(R.color.nj_color_moon_ink), "active dock icon colour");
        double dockContrast = androidx.core.graphics.ColorUtils.calculateContrast(accent, tile);
        check(dockContrast >= 4.5, "active dock label contrast " + dockContrast);
        double ratio = androidx.core.graphics.ColorUtils.calculateContrast(warning, panel | 0xff000000);
        check(ratio >= 4.5, "stream warning contrast " + ratio);
        Log.i("PluginLayout", current + " page minimum=" + minimum + " warning=" + ratio + " active dock=" + dockContrast);
    }

    private static GameStage stage(Context context, boolean game, int width, int height, boolean half) {
        GameStage stage = game ? LayoutInflater.from(context).inflate(R.layout.activity_game_detail, null)
                .findViewById(R.id.detail_stage) : new GameStage(context);
        stage.setLayoutDirection(context.getResources().getConfiguration().getLayoutDirection());
        PluginContext look = PluginContext.of(context);
        if (look != null && !"center".equals((game ? look.game : look.home).optString("stage"))) {
            stage.findViewById(R.id.hero_cover).setVisibility(View.VISIBLE);
        }
        stage.setTitle(TITLE);
        stage.setStatus(context.getString(R.string.console_host_offline), 0);
        stage.setFacts("Steam · Adventure · 42 h", 0);
        stage.place(0, 0, 0, BAR, 16);
        com.limelight.console.PluginViewsProbe.room(stage, height - BAR - TABS, half ? height - TABS : 0);
        stage.play().setFocusableInTouchMode(true);
        if (game) {
            action(stage, R.id.detail_favourite, R.drawable.ic_star, R.string.console_favourite_add);
            action(stage, R.id.detail_options, R.drawable.ic_tune, R.string.console_hint_options);
            action(stage, R.id.detail_end, R.drawable.ic_glass_power, R.string.applist_menu_quit);
        } else {
            stage.addAction(R.id.hero_more, R.drawable.ic_glass_more, null, context.getString(R.string.console_hint_options))
                    .setFocusableInTouchMode(true);
        }
        stage.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        stage.layout(0, 0, width, stage.getMeasuredHeight());
        return stage;
    }

    private static void action(GameStage stage, int id, int icon, int word) {
        String name = stage.getContext().getString(word);
        stage.addAction(id, icon, name, name).setFocusableInTouchMode(true);
    }

    /** What client/plugins/README.md promises of every look, for the stage. */
    private static void rules(GameStage stage, int width, int height, boolean half, boolean tv, boolean game) {
        PluginContext look = PluginContext.of(stage.getContext());
        JSONObject page = game ? look.game : look.home;
        boolean center = "center".equals(page.optString("stage"));
        float letters = look.getResources().getConfiguration().fontScale;
        Rect play = bounds(stage, stage.play());
        // Play stands on the first screen, over the tabs, however small that is.
        check(tv || play.bottom <= height - TABS, "Play below the first screen " + play + " of " + height);
        if (half) check(stage.getMeasuredHeight() == height - TABS, "the stage leaves its half " + stage.getMeasuredHeight());
        TextView title = stage.findViewById(R.id.hero_title);
        String shown = title.getText().toString();
        check(shown.equals(TITLE) || shown.endsWith("\u2026") && TITLE.startsWith(shown.substring(0, shown.length() - 1).trim())
                && TITLE.charAt(shown.substring(0, shown.length() - 1).trim().length()) == ' ', "a name cut inside a word: " + shown);
        check(title.getLayout().getLineCount() <= 3, "a name of " + title.getLayout().getLineCount() + " lines");
        // One left edge and one right edge for the page: the picture, the words and the buttons.
        View cover = stage.findViewById(R.id.hero_cover);
        Rect words = bounds(stage, stage.findViewById(R.id.stage_words)), buttons = bounds(stage, stage.findViewById(R.id.stage_actions));
        Rect all = new Rect(words);
        all.union(buttons);
        boolean art = cover.getVisibility() == View.VISIBLE;
        if (art) all.union(bounds(stage, cover));
        int pad = page.optBoolean("panel") || "line".equals(page.optString("stage")) ? 1 : 0;
        int margin = all.left, other = width - all.right;
        check(margin >= 14 && other >= margin - 1, "margins " + margin + " and " + other);
        check(pad == 1 || width >= 1200 || margin == PageMetrics.of(look).marginPx() || center, "the page's margin is "
                + PageMetrics.of(look).marginPx() + " and the stage's " + margin);
        if (center) {
            check(Math.abs(play.centerX() - width / 2) <= 1, "Play beside the middle " + play);
            return;
        }
        if (!art) return;
        Rect picture = bounds(stage, cover);
        // Narrow pages put the picture over or beside the words; a wide one never stacks them.
        if (width - 2 * margin >= 560 + 90 * (letters - 1)) check(picture.bottom > words.top && picture.top < buttons.bottom,
                "stacked on a wide page " + picture + words);
        check(picture.width() >= 40 && picture.height() >= 40, "a picture of " + picture);
    }

    private static void check(boolean ok, String reason) {
        if (!ok) throw new AssertionError(reason);
    }

    private static Rect bounds(ViewGroup root, View v) {
        Rect rect = new Rect();
        v.getDrawingRect(rect);
        root.offsetDescendantRectToMyCoords(v, rect);
        return rect;
    }

    private static Map<Integer, String> walk(GameStage stage) {
        Map<Integer, String> names = new HashMap<>();
        ViewGroup controls = stage.findViewById(R.id.stage_actions);
        Rect words = bounds(stage, stage.findViewById(R.id.stage_words));
        List<Rect> used = new ArrayList<>();
        used.add(words);
        Rect page = new Rect(0, 0, stage.getWidth(), stage.getHeight());
        check(page.contains(words), "words outside stage " + words + " in " + page);
        View cover = stage.findViewById(R.id.hero_cover);
        if (cover.getVisibility() == View.VISIBLE) {
            Rect art = bounds(stage, cover);
            check(page.contains(art) && !Rect.intersects(art, words), "cover " + art + " and words " + words);
            used.add(art);
        }
        ArrayDeque<View> queue = new ArrayDeque<>();
        queue.add(stage.play());
        while (!queue.isEmpty()) {
            View button = queue.removeFirst();
            if (names.containsKey(button.getId())) continue;
            check(button.requestFocus(), "cannot focus " + button.getId());
            CharSequence spoken = button.getContentDescription();
            if (spoken == null) spoken = ((TextView) button).getText();
            check(spoken.length() > 0, "missing spoken name");
            names.put(button.getId(), spoken.toString());
            Rect box = bounds(stage, button);
            check(box.width() >= 48 && box.height() >= 48, spoken + " small " + box);
            check(box.left >= 0 && box.right <= stage.getWidth() && box.bottom <= stage.getHeight(), "outside " + box);
            for (Rect other : used) check(!Rect.intersects(box, other), "overlap " + box + " and " + other);
            used.add(box);
            for (int arrow : ARROWS) {
                View next = FocusFinder.getInstance().findNextFocus(controls, button, arrow);
                if (next != null) queue.add(next);
            }
        }
        check(names.size() == controls.getChildCount(), "unreachable " + names + " among " + controls.getFocusables(View.FOCUS_FORWARD));
        return names;
    }
}
