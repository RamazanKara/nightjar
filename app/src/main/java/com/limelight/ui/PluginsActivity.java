/** Browse the bundled looks and try one on Home. This page always uses Nightjar's original resources. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.text.format.Formatter;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.core.view.ViewCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.preferences.RowPage;
import com.limelight.preferences.SubPage;
import com.limelight.utils.UiHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class PluginsActivity extends NightjarActivity {
    private static final String DETAIL = "detail", RETURN = "return", PALETTE = "palette", FOCUS = "focusedPalette";
    private static final int WIDE_DP = 720;
    private final ExecutorService pictures = Executors.newSingleThreadExecutor();
    private PageMetrics metrics;
    private LinearLayout body;
    private String palette;
    private boolean wide;
    private View use;
    private final List<GlassButton> colors = new ArrayList<>();

    public static void open(Activity from) {
        Intent intent = new Intent(from, PluginsActivity.class);
        if (from instanceof ConsoleHomeActivity) intent.putExtra(RETURN, from.getComponentName());
        from.startActivity(intent);
    }

    @Override protected boolean followsForm() { return true; }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (!PluginSession.supported()) {
            finish();
            return;
        }
        metrics = PageMetrics.of(this);
        FrameLayout root = SubPage.inFrame(this, R.string.plugin_title, this::finish);
        UiHelper.notifyNewRootView(this);
        ((ContentFrame) root.getParent().getParent()).setMaxContentWidth(metrics.px(1400));
        PageScroll scroll = new PageScroll(this);
        scroll.setId(R.id.plugin_scroll);
        scroll.setVerticalScrollBarEnabled(false);
        root.addView(scroll, -1, -1);
        body = stack();
        int gutter = getResources().getDimensionPixelSize(R.dimen.screen_gutter);
        body.setPadding(gutter, metrics.px(10), gutter, metrics.px(36));
        scroll.addView(body, -1, -2);
        fill(state);
        // Folded half, the page has one half's width. The window learns of the fold after its first page.
        Object layout = findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        if (layout instanceof AdaptiveLayout) ((AdaptiveLayout) layout).onFold(this::refit, true);
        scroll.addOnLayoutChangeListener((v, l, t, r, b, oldL, oldT, oldR, oldB) -> {
            if (r - l != oldR - oldL) v.post(this::refit);
        });
    }

    /** Whether the page has the width for three pictures in a row, or for a look's pictures beside its words. */
    private boolean roomy() {
        Object layout = findViewById(android.R.id.content).getTag(R.id.adaptive_layout);
        Rect half = layout instanceof AdaptiveLayout ? ((AdaptiveLayout) layout).half() : null;
        return half == null ? getResources().getConfiguration().screenWidthDp >= WIDE_DP : half.width() >= metrics.px(WIDE_DP);
    }

    /** Lays the page out again where folding or opening the screen changed its room. The colour and the focus stay. */
    private void refit() {
        if (isFinishing() || isDestroyed() || roomy() == wide) return;
        Bundle now = new Bundle();
        keep(now);
        View focused = getCurrentFocus();
        Object card = focused == null ? null : focused.getTag();
        body.removeAllViews();
        colors.clear();
        fill(now);
        View again = card == null ? null : body.findViewWithTag(card);
        if (again != null) again.requestFocus();
    }

    private void fill(Bundle state) {
        wide = roomy();
        String id = getIntent().getStringExtra(DETAIL);
        try {
            JSONArray cards = PluginSession.cards(this);
            if (id == null) gallery(cards);
            else {
                for (int i = 0; i < cards.length(); i++) {
                    JSONObject card = cards.getJSONObject(i);
                    if (id.equals(card.getString("id")) && card.getBoolean("available")) {
                        detail(card, state);
                        return;
                    }
                }
                finish();
            }
        } catch (JSONException | RuntimeException | LinkageError failure) {
            android.util.Log.w("Plugins", "Cannot show plugin page", failure);
            Toast.makeText(this, R.string.plugin_invalid, Toast.LENGTH_LONG).show();
            finish();
        }
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        keep(state);
    }

    private void keep(Bundle state) {
        state.putString(PALETTE, palette);
        if (use != null && use.hasFocus()) state.putBoolean("focusedUse", true);
        for (GlassButton chip : colors) {
            if (chip.hasFocus()) state.putString(FOCUS, (String) chip.getTag());
        }
    }

    @Override protected void onDestroy() {
        pictures.shutdownNow();
        super.onDestroy();
    }

    private LinearLayout stack() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setClipChildren(false);
        box.setClipToPadding(false);
        return box;
    }

    private LinearLayout row(LinearLayout parent, int gap) {
        LinearLayout row = stack();
        row.setOrientation(LinearLayout.HORIZONTAL);
        add(parent, row, gap);
        return row;
    }

    private void add(LinearLayout parent, View v, int gap) {
        boolean column = parent.getOrientation() == LinearLayout.VERTICAL;
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(column ? -1 : 0, -2, column ? 0 : 1);
        if (column) lp.topMargin = metrics.px(gap);
        else lp.setMarginStart(metrics.px(gap));
        parent.addView(v, lp);
    }

    private TextView text(LinearLayout parent, String words, int size, int gap, boolean strong) {
        TextView line = new TextView(this);
        line.setText(words);
        line.setTextSize(size);
        line.setTypeface(strong ? AppTheme.boldFace(this) : AppTheme.face(this));
        line.setTextColor(MaterialColors.getColor(line, strong ? com.google.android.material.R.attr.colorOnSurface
                : com.google.android.material.R.attr.colorOnSurfaceVariant));
        add(parent, line, gap);
        return line;
    }

    private void gallery(JSONArray catalog) throws JSONException {
        text(body, getString(R.string.plugin_intro), 16, 0, false);
        List<JSONObject> cards = new ArrayList<>();
        cards.add(new JSONObject().put("id", "").put("name", getString(R.string.plugin_own))
                .put("summary", getString(R.string.plugin_own_summary)).put("available", true));
        String device = metrics.form == GlassForm.HANDHELD && !metrics.large ? "handheld" : PluginSession.form(this);
        int next = 1;
        for (int i = 0; i < catalog.length(); i++) {
            JSONObject card = catalog.getJSONObject(i);
            JSONArray best = card.getJSONArray("best");
            boolean matches = false;
            for (int n = 0; n < best.length(); n++) matches |= device.equals(best.getString(n));
            cards.add(matches ? next++ : cards.size(), card);
        }
        int columns = wide ? 3 : getResources().getConfiguration().fontScale > 1.5f ? 1 : 2;
        for (int at = 0; at < cards.size(); at += columns) {
            LinearLayout row = row(body, wide ? 24 : 18);
            for (int col = 0; col < columns; col++) {
                int i = at + col;
                View cell = i < cards.size() ? card(cards.get(i)) : new View(this);
                add(row, cell, col == 0 ? 0 : wide ? 20 : 14);
                if (i == 1 && metrics.form == GlassForm.TELEVISION) cell.requestFocus();
            }
        }
    }

    private int accent(JSONObject card) {
        JSONArray swatches = card.optJSONArray("palettes");
        return swatches == null ? getColor(R.color.nj_color_moon) : swatches.optJSONObject(0).optInt("accent");
    }

    private LinearLayout card(JSONObject card) throws JSONException {
        String id = card.getString("id");
        boolean available = card.getBoolean("available");
        boolean active = id.equals(PluginSession.id());
        LinearLayout box = stack();
        FrameLayout shot = new FrameLayout(this);
        shot.addView(new PluginPreview(this, pictures, id, "home", true, accent(card)), -1, -2);
        add(box, shot, 0);
        if (active) {
            TextView mark = new TextView(this);
            mark.setText(R.string.plugin_active);
            mark.setTextColor(Color.WHITE);
            mark.setTextSize(13);
            mark.setTypeface(AppTheme.strongFace(this));
            int pad = metrics.px(8);
            mark.setPadding(pad, pad / 2, pad, pad / 2);
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(0xe60b0a0e);
            bg.setCornerRadius(pad);
            mark.setBackground(bg);
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(-2, -2, Gravity.START | Gravity.TOP);
            lp.setMargins(pad, pad, pad, pad);
            shot.addView(mark, lp);
        }
        String title = card.getString("name");
        String summary = available ? card.getString("summary") : getString(R.string.plugin_needs);
        text(box, title, 16, 9, true);
        text(box, summary, 14, 1, false);
        box.setContentDescription(title + ". " + summary + " " + getString(active ? R.string.plugin_active : R.string.plugin_inactive));
        box.setTag(id);
        box.setFocusable(true);
        box.setForeground(getDrawable(R.drawable.focus_ring_control));
        box.setEnabled(available);
        box.setOnClickListener(v -> {
            if (id.isEmpty()) {
                if (!active) PluginTrial.ask(this, null);
                return;
            }
            startActivity(new Intent(getIntent()).setFlags(0).putExtra(DETAIL, id));
        });
        return box;
    }

    private void detail(JSONObject card, Bundle state) throws JSONException {
        String id = card.getString("id"), name = card.getString("name");
        boolean active = id.equals(PluginSession.id());
        LinearLayout page = wide ? row(body, 0) : body;
        LinearLayout left = stack(), right = stack();
        add(page, left, 0);
        add(page, right, wide ? 32 : 16);
        int accent = accent(card);
        if (wide) {
            FrameLayout previews = new FrameLayout(this);
            PluginPreview home = new PluginPreview(this, pictures, id, "home", false, accent);
            PluginPreview game = new PluginPreview(this, pictures, id, "game", false, accent);
            previews.addView(home, -1, -2);
            previews.addView(game, -1, -2);
            game.setVisibility(View.GONE);
            add(left, previews, 0);
            LinearLayout strip = row(left, 12);
            for (String part : new String[]{"home", "game"}) {
                FrameLayout thumb = new FrameLayout(this);
                thumb.addView(new PluginPreview(this, pictures, id, part, false, accent), -1, -2);
                thumb.setForeground(getDrawable(R.drawable.focus_ring_control));
                thumb.setFocusable(true);
                boolean first = "home".equals(part);
                thumb.setSelected(first);
                thumb.setAlpha(first ? 1f : .65f);
                thumb.setContentDescription(getString(first ? R.string.console_title : R.string.title_details));
                thumb.setOnClickListener(v -> {
                    for (int i = 0; i < strip.getChildCount(); i++) {
                        View other = strip.getChildAt(i);
                        other.setSelected(v == other);
                        other.setAlpha(v == other ? 1f : .65f);
                    }
                    home.setVisibility(first ? View.VISIBLE : View.GONE);
                    game.setVisibility(first ? View.GONE : View.VISIBLE);
                });
                add(strip, thumb, first ? 0 : 12);
            }
        } else {
            LinearLayout strip = row(left, 0);
            add(strip, new PluginPreview(this, pictures, id, "home", false, accent), 0);
            add(strip, new PluginPreview(this, pictures, id, "game", false, accent), 12);
        }
        ViewCompat.setAccessibilityHeading(text(right, name, wide ? 32 : 28, 0, true), true);
        if (wide) text(right, card.getString("description"), 15, 8, false);
        JSONArray swatches = card.getJSONArray("palettes");
        palette = active ? PluginSession.palette() : swatches.getJSONObject(0).getString("id");
        if (state != null) palette = state.getString(PALETTE, palette);
        RowPage rows = new RowPage(right);
        GlassButton tryIt = (GlassButton) getLayoutInflater().inflate(R.layout.settings_button_main, right, false);
        tryIt.setText(R.string.plugin_try);
        tryIt.setMinHeight(metrics.px(52));
        tryIt.setOnClickListener(v -> {
            PluginSession.choose(this, "try", id, palette);
            if (!PluginSession.trial()) return;
            Intent home = new Intent(this, ConsoleHomeActivity.class);
            if (getIntent().hasExtra(RETURN)) home.setComponent(getIntent().getParcelableExtra(RETURN));
            startActivity(home.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
            finish();
        });
        add(right, tryIt, 14);
        use = rows.toggle(rows.group(null), getString(R.string.plugin_use, name), null, active,
                on -> PluginSession.choose(this, on ? "use" : "own", id, palette));
        if (!wide) text(right, card.getString("description"), 16, 14, false);
        if (AppTheme.isHighContrast(this)) text(right, getString(R.string.plugin_contrast), 14, 10, false);
        else if (!swatches.getJSONObject(0).getBoolean("day")) text(right, getString(R.string.plugin_dark, name), 14, 10, false);
        rows.heading(getString(R.string.plugin_colors));
        WrapRow chips = rows.buttons();
        ((LinearLayout.LayoutParams) chips.getLayoutParams()).topMargin = 0;
        TextView corrections = text(right, "", 14, 8, false);
        showCorrections(corrections, id);
        for (int i = 0; i < swatches.length(); i++) {
            JSONObject item = swatches.getJSONObject(i);
            String selection = item.getString("id");
            GlassButton chip = rows.button(chips, R.string.plugin_colors, false, () -> {
                palette = selection;
                for (GlassButton other : colors) select(other);
                showCorrections(corrections, id);
                if (active) PluginSession.choose(this, PluginSession.trial() ? "try" : "use", id, palette);
            });
            chip.setTag(selection);
            colors.add(chip);
            chip.setText(item.getString("name"));
            chip.setMinHeight(metrics.px(48));
            GradientDrawable dot = new GradientDrawable();
            dot.setShape(GradientDrawable.OVAL);
            dot.setColor(0xff000000 | item.getInt("accent"));
            chip.setIcon(dot);
            chip.setIconSize(metrics.px(16));
            chip.setIconTint(null);
            select(chip);
        }
        LinearLayout changes = wide ? left : right;
        text(changes, getString(R.string.plugin_changes), 17, 18, true);
        change(changes, R.drawable.ic_tune, R.string.plugin_shapes);
        if (card.getBoolean("changes_home")) change(changes, R.drawable.ic_glass_home, R.string.plugin_home);
        change(changes, R.drawable.ic_menu_button, R.string.plugin_center);
        if (card.getBoolean("changes_sounds")) change(changes, R.drawable.ic_speaker, R.string.plugin_sounds);
        info(right, R.string.plugin_author, card.getString("author"));
        if (!card.isNull("idea")) info(right, R.string.plugin_idea, card.getString("idea"));
        List<String> devices = new ArrayList<>();
        JSONArray best = card.getJSONArray("best");
        for (int i = 0; i < best.length(); i++) devices.add(getString(device(best.getString(i))));
        info(right, R.string.plugin_best, String.join(", ", devices));
        info(right, R.string.plugin_version, String.valueOf(card.getInt("version")));
        info(right, R.string.plugin_size, Formatter.formatShortFileSize(this, card.getLong("size")));
        if (state != null && state.getBoolean("focusedUse")) {
            use.post(use::requestFocus);
            return;
        }
        String focus = state == null ? null : state.getString(FOCUS);
        for (GlassButton chip : colors) {
            if (chip.getTag().equals(focus)) {
                chip.post(chip::requestFocus);
                return;
            }
        }
        if (!metrics.phone()) tryIt.requestFocus();
    }

    private void showCorrections(TextView note, String id) {
        StringBuilder lines = new StringBuilder();
        try {
            JSONArray corrections = PluginSession.corrections(this, id, palette);
            for (int i = 0; i < corrections.length(); i++) {
                JSONObject item = corrections.getJSONObject(i);
                if (lines.length() != 0) lines.append('\n');
                lines.append(getString(R.string.plugin_correction, item.getString("field"),
                        String.format(Locale.ROOT, "#%06X", item.getInt("from")),
                        String.format(Locale.ROOT, "#%06X", item.getInt("to"))));
            }
        } catch (JSONException e) {
            lines.append(getString(R.string.plugin_invalid));
        }
        note.setText(lines);
        note.setVisibility(lines.length() == 0 ? View.GONE : View.VISIBLE);
    }

    private void select(GlassButton chip) {
        boolean on = palette.equals(chip.getTag());
        chip.setSelected(on);
        GradientDrawable dot = (GradientDrawable) chip.getIcon();
        dot.setStroke(on ? metrics.px(2) : 0, chip.getCurrentTextColor());
        chip.setTypeface(on ? AppTheme.boldFace(this) : AppTheme.face(this));
    }

    private void change(LinearLayout parent, int icon, int title) {
        TextView line = text(parent, getString(title), 15, 8, false);
        android.graphics.drawable.Drawable image = getDrawable(icon).mutate();
        image.setTint(line.getCurrentTextColor());
        line.setCompoundDrawablesRelativeWithIntrinsicBounds(image, null, null, null);
        line.setCompoundDrawablePadding(metrics.px(10));
    }

    private void info(LinearLayout parent, int label, String value) {
        LinearLayout line = row(parent, label == R.string.plugin_author ? 26 : 12);
        text(line, getString(label), 14, 0, false);
        text(line, value, 14, 8, true);
    }

    private static int device(String kind) {
        switch (kind) {
            case "tv": return R.string.plugin_tv;
            case "desktop": return R.string.plugin_desktop;
            case "tablet": return R.string.plugin_tablet;
            case "handheld": return R.string.plugin_handheld;
            default: return R.string.plugin_phone;
        }
    }
}
