/** Alternate placements of the same words, cover and actions on Home and the game page. */
package com.limelight.console;

import android.graphics.Canvas;
import android.graphics.drawable.GradientDrawable;
import android.text.TextPaint;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassForm;
import com.limelight.ui.NameFit;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PluginContext;
import com.limelight.ui.WrapRow;

import org.json.JSONObject;

import static android.view.View.MeasureSpec.EXACTLY;
import static android.view.View.MeasureSpec.UNSPECIFIED;
import static android.view.View.MeasureSpec.makeMeasureSpec;

final class PluginStage {
    private final GameStage stage;
    private final PluginContext look;
    private final PageMetrics m;
    private final boolean detail, phone, tv, line, panel;
    final boolean center, wide;
    /** The artwork is the page, and everything stands at its foot. */
    final boolean foot;
    final JSONObject page;
    private final LinearLayout words;
    private final StageActions actions;
    private final TextView title, status, facts;
    private final TextView label;
    /** What is known of the game at the foot of its artwork: one quiet line, beside Play or under the name. */
    private final LinearLayout fact;
    private final TextView factText;
    private final View factDot;
    /** The switch at the end of Play's line, once a page has one. */
    private HomeStrip strip;
    private int factX, factY, stripX, stripY;
    private final TextView summary;
    private final WrapRow chips;
    private CharSequence current, name = "";
    private final GradientDrawable plate;
    private final GradientDrawable pictureEdge;
    private int pictureLeft, pictureTop;
    private int wordsX, wordsY, actionsX, actionsY, labelY;
    /** Showcase game page first-screen facts strip and downward scroll cue; null outside Showcase detail. */
    private final LinearLayout frontFacts;
    private final android.widget.ImageView frontMore;
    private java.util.List<GameAbout.Fact> shortFacts;
    private String shortFactsKey = "";
    private String laidFactsKey = "";
    private int laidFactsMaxWidth = -1;
    private int laidFactsHeight;
    private Runnable onFrontMore;
    private Runnable onFrontFitsChanged;
    private boolean frontFactsFit = true;
    private boolean frontActive;
    private int frontFactsX, frontFactsY, frontMoreX, frontMoreY;
    /** True when last measured as a sideways phone slim stage or a low-window horizontal strip. */
    private boolean slimActive, stripActive;
    /** True on TV Showcase when no "Your games" wide shelf sits under the stage, so the poster grid needs room above hints. */
    private boolean gridDirectlyUnder;
    /** What the words give up so that Play stays on the first screen: 1 second lines, 2 the name's too, 3 the facts. */
    private int given;

    boolean isSlim() { return slimActive; }
    boolean isStrip() { return stripActive; }
    boolean frontFactsFit() { return frontFactsFit; }

    void setGridDirectlyUnder(boolean grid) {
        if (this.gridDirectlyUnder == grid) return;
        this.gridDirectlyUnder = grid;
        stage.requestLayout();
    }

    void setFrontFacts(java.util.List<GameAbout.Fact> facts, Runnable onMore, Runnable onFitsChanged) {
        if (frontFacts == null) return;
        String key = factsKey(facts);
        boolean moreChanged = (this.onFrontMore == null) != (onMore == null);
        this.onFrontMore = onMore;
        this.onFrontFitsChanged = onFitsChanged;
        frontMore.setOnClickListener(onMore == null ? null : v -> onMore.run());
        if (key.equals(shortFactsKey) && !moreChanged) return;
        this.shortFacts = facts;
        this.shortFactsKey = key;
        stage.requestLayout();
    }

    private static String factsKey(java.util.List<GameAbout.Fact> facts) {
        if (facts == null || facts.isEmpty()) return "";
        StringBuilder sb = new StringBuilder();
        for (GameAbout.Fact f : facts) {
            sb.append(f.name).append('=').append(f.value).append('\n');
        }
        return sb.toString();
    }

    static PluginStage create(GameStage stage, PluginContext plugin) {
        if (plugin == null) return null;
        boolean detail = stage.getId() == R.id.detail_stage;
        JSONObject page = detail ? plugin.game : plugin.home;
        return "side".equals(page.optString("stage")) ? null : new PluginStage(stage, plugin, page, detail);
    }

    private PluginStage(GameStage stage, PluginContext plugin, JSONObject page, boolean detail) {
        this.stage = stage;
        this.look = plugin;
        this.page = page;
        this.detail = detail;
        m = PageMetrics.of(plugin);
        phone = m.phone();
        tv = m.form == GlassForm.TELEVISION;
        center = "center".equals(page.optString("stage"));
        line = "line".equals(page.optString("stage"));
        panel = page.optBoolean("panel") || line;
        foot = "foot".equals(page.optString("stage"));
        boolean poster = "cover".equals(page.optString("picture")) || line;
        wide = !center && !poster;
        pictureEdge = "end".equals(page.optString("at")) && wide && "floor".equals(plugin.background.optString("kind"))
                ? new GradientDrawable() : null;
        if (pictureEdge != null) pictureEdge.setColor(plugin.getColor(R.color.nj_color_moon));
        words = stage.findViewById(R.id.stage_words);
        actions = stage.findViewById(R.id.stage_actions);
        chips = "chips".equals(page.optString("facts")) && !detail ? new WrapRow(plugin) : null;
        if (chips != null) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
            lp.topMargin = m.px(2);
            words.addView(chips, lp);
        }
        summary = page.optBoolean("about") ? new TextView(plugin) : null;
        if (summary != null) {
            summary.setTextAppearance(R.style.TextAppearance_Nightjar_Body);
            summary.setVisibility(View.GONE);
            summary.setEllipsize(android.text.TextUtils.TruncateAt.END);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
            lp.topMargin = m.px(10);
            words.addView(summary, lp);
        }
        title = stage.titleView();
        if (AppTheme.figtreeCovers(plugin.getResources().getConfiguration().getLocales().get(0))) {
            title.setTypeface(androidx.core.content.res.ResourcesCompat.getFont(plugin, R.font.nj_face_title));
        }
        title.setLineSpacing(0, 1);
        status = stage.findViewById(R.id.stage_status);
        facts = stage.findViewById(R.id.hero_line);
        if (line || phone && poster) {
            status.setTextSize(14);
            facts.setTextSize(14);
        }
        // Two lines are about equally long, so the last word does not stand alone: "Running on" and "Living-room PC".
        for (TextView text : new TextView[]{status, facts}) {
            text.setMaxLines(2);
            //noinspection WrongConstant
            text.setBreakStrategy(android.text.Layout.BREAK_STRATEGY_BALANCED);
        }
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
            stage.art().center();
            if (detail && plugin.showcase && "tiles".equals(page.optString("facts"))) {
                frontFacts = new LinearLayout(plugin);
                frontFacts.setId(R.id.detail_front_facts);
                frontFacts.setOrientation(LinearLayout.HORIZONTAL);
                frontFacts.setGravity(Gravity.CENTER);
                frontFacts.setVisibility(View.GONE);
                stage.addView(frontFacts);
                frontMore = ShowcaseGameFront.createMoreCue(plugin, m);
                stage.addView(frontMore);
            } else {
                frontFacts = null;
                frontMore = null;
            }
        } else {
            label = null;
            frontFacts = null;
            frontMore = null;
        }
        if (plugin.artPage) ((com.limelight.ui.GlassButton) stage.play()).setLight();
        if (foot) {
            fact = new LinearLayout(plugin);
            fact.setGravity(Gravity.CENTER_VERTICAL);
            factDot = new View(plugin);
            LinearLayout.LayoutParams dot = new LinearLayout.LayoutParams(m.px(8), m.px(8));
            dot.setMarginEnd(m.px(8));
            fact.addView(factDot, dot);
            factText = new TextView(plugin);
            factText.setTextAppearance(R.style.TextAppearance_Nightjar_Body);
            factText.setTextColor(facts.getTextColors());
            factText.setSingleLine(true);
            factText.setEllipsize(android.text.TextUtils.TruncateAt.END);
            fact.addView(factText);
            fact.setVisibility(View.GONE);
            stage.addView(fact, stage.indexOfChild(actions));
            ((LinearLayout.LayoutParams) title.getLayoutParams()).topMargin = 0;
            stage.art().fillPage();
        } else {
            fact = null;
            factText = null;
            factDot = null;
        }
        if (panel) {
            plate = new GradientDrawable();
            plate.setColor(MaterialColors.getColor(stage, R.attr.glassGroupFill));
            plate.setCornerRadius(stage.getResources().getDimension(R.dimen.nj_radius_panel));
            plate.setStroke(m.px(plugin.line), MaterialColors.getColor(stage, R.attr.glassSeparator));
        } else plate = null;
    }

    /** Whether the picture is behind the words instead of beside them. */
    boolean ground() {
        return center || foot;
    }

    /** The line of facts at the foot of the artwork, with a dot of this colour attribute or 0 for none. */
    void fact(CharSequence text, int dot) {
        boolean said = text != null && text.length() > 0;
        fact.setVisibility(said ? View.VISIBLE : View.GONE);
        if (!said) return;
        if (!text.toString().contentEquals(factText.getText())) factText.setText(text);
        factDot.setVisibility(dot == 0 ? View.GONE : View.VISIBLE);
        if (dot == 0) return;
        GradientDrawable round = new GradientDrawable();
        round.setShape(GradientDrawable.OVAL);
        round.setColor(MaterialColors.getColor(stage, dot, 0));
        factDot.setBackground(round);
    }

    /** The switch this stage has at the end of Play's line. The page shows it where it has the room. */
    HomeStrip strip() {
        if (strip == null) {
            strip = HomeStrip.in(stage);
            strip.setVisibility(View.GONE);
            stage.addView(strip);
        }
        return strip;
    }

    void summary(String words) {
        if (summary == null) return;
        summary.setText(words);
        summary.setVisibility(android.text.TextUtils.isEmpty(words) ? View.GONE : View.VISIBLE);
    }

    /** The whole name; the stage shows as much of it as its two lines hold. */
    void title(CharSequence text) {
        name = text;
        title.setContentDescription(text);
        stage.requestLayout();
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

    /** The words, {@code width} wide. They give up lines, one after the other, until they are at most {@code most} high. */
    private void words(PluginPlace p, int width, int height, int most) {
        for (given = 0; ; given++) {
            words(p, width, height);
            // Where the stage turns from game to game, a long name takes one line before it makes the stage higher.
            int room = turns() && given < 2 ? Math.min(height, most) : most;
            if (given == 3 || words.getMeasuredHeight() <= room) return;
        }
    }

    /** Whether this is Home's stage that shows the game the player rests at, with its words in the middle. */
    boolean turns() {
        return center && !detail && !"none".equals(page.optString("facts"));
    }

    /** The title at the size that leaves it two lines, else its small size up to a word; then what is said around it. */
    private void words(PluginPlace p, int width, int height) {
        lines(status, given > 0 ? 1 : 2);
        lines(facts, given > 2 ? 0 : given > 0 ? 1 : 2);
        facts.setVisibility(View.VISIBLE);
        if (chips != null) chips.setVisibility(given > 2 ? View.GONE : View.VISIBLE);
        float scale = stage.getResources().getDisplayMetrics().scaledDensity;
        TextPaint paint = new TextPaint(title.getPaint());
        float size = p.title;
        for (float step : new float[]{p.title, (p.title + p.smallTitle) / 2, p.smallTitle}) {
            size = step;
            paint.setTextSize(step * scale);
            if (given < 2 && lines(paint, width) <= 2) break;
        }
        if (title.getTextSize() != size * scale) title.setTextSize(size);
        int most = given > 1 ? 1 : lines(paint, width) > 2 && threeLines(paint, width) <= height ? 3 : 2;
        lines(title, most);
        CharSequence shown = NameFit.of(name, paint, width, most);
        if (!shown.toString().contentEquals(title.getText())) title.setText(shown);
        if (summary != null) summary.setMaxLines(3);
        measure(words, width);
        if (summary == null || summary.getVisibility() == View.GONE) return;
        // The description has the room the rest leaves, up to eight lines.
        int spare = height - words.getMeasuredHeight() + summary.getMeasuredHeight();
        int fit = Math.max(0, Math.min(8, spare / Math.max(1, summary.getLineHeight())));
        if (fit < 2) fit = 0;
        if (summary.getMaxLines() != fit) {
            summary.setMaxLines(fit);
            measure(words, width);
        }
    }

    private static void lines(TextView text, int most) {
        if (text.getMaxLines() != most) text.setMaxLines(most);
    }

    /** How high the words are with a name of three lines, without the description. */
    private int threeLines(TextPaint paint, int width) {
        measure(words, width);
        int around = words.getMeasuredHeight() - title.getMeasuredHeight();
        if (summary != null && summary.getVisibility() != View.GONE) {
            around -= summary.getMeasuredHeight() + ((LinearLayout.LayoutParams) summary.getLayoutParams()).topMargin;
        }
        android.text.StaticLayout all = laid(paint, width);
        return around + all.getLineBottom(Math.min(2, all.getLineCount() - 1));
    }

    private android.text.StaticLayout laid(TextPaint paint, int width) {
        return android.text.StaticLayout.Builder.obtain(name, 0, name.length(), paint, Math.max(1, width)).setIncludePad(false).build();
    }

    /** How many lines the name needs, or too many where a word of it is wider than one. */
    private int lines(TextPaint paint, int width) {
        for (String word : name.toString().split("\\s+")) if (paint.measureText(word) > width) return Integer.MAX_VALUE;
        return laid(paint, width).getLineCount();
    }

    /**
     * Places everything in {@code height} pixels under {@code bar} and says where the stage ends. {@code alone}: the stage fills them,
     * for its half of a folded screen.
     */
    int measure(int width, int left, int right, int bar, int height, int hints, boolean alone) {
        int start = left + stage.side(width);
        int room = Math.max(1, width - start - right - stage.side(width));
        PluginPlace p = gridDirectlyUnder && tv && !detail && look.showcase
                ? PluginPlace.gridStageOf(look, room, height, hints, PluginViews.read(look, tv).coverScale(look), alone ? PluginPlace.Part.STAGE : PluginPlace.Part.WHOLE)
                : PluginPlace.of(look, detail, room, height, hints, detail ? 1f : PluginViews.read(look, tv).coverScale(look), alone ? PluginPlace.Part.STAGE : PluginPlace.Part.WHOLE);
        if (foot) return foot(p, width, bar, start, room, height, alone);
        int x = start + p.pad, inner = Math.max(1, room - p.pad * 2), y = bar + p.top + p.pad;
        // What the words, the picture and Play may take of the first screen.
        int screen = height - p.top - p.foot - 2 * p.pad;
        stripActive = center && p.order == PluginPlace.Order.STRIP;
        slimActive = center && p.slim;
        if (center) stage.art().setStrip(stripActive);
        int bottom = stripActive ? strip(p, bar, x, inner)
                : center ? center(p, bar, x, inner, screen, hints)
                : beside(p, x, y, inner, screen) + p.pad;
        frontActive = detail && !alone && frontFacts != null;
        int factsRoom = 0;
        int factsMeasuredH = 0;
        if (frontActive) {
            if (!shortFactsKey.equals(laidFactsKey) || inner != laidFactsMaxWidth) {
                laidFactsHeight = ShowcaseGameFront.populateFactsRow(frontFacts, shortFacts, m, inner);
                laidFactsKey = shortFactsKey;
                laidFactsMaxWidth = inner;
            }
            factsMeasuredH = laidFactsHeight;
            if (factsMeasuredH > 0) {
                if (frontFacts.getVisibility() != View.VISIBLE) frontFacts.setVisibility(View.VISIBLE);
                frontFacts.measure(makeMeasureSpec(inner, View.MeasureSpec.AT_MOST), makeMeasureSpec(factsMeasuredH, EXACTLY));
                factsRoom = m.px(ShowcaseGameFront.OVER_DP) + frontFacts.getMeasuredHeight();
            } else if (frontFacts.getVisibility() != View.GONE) {
                frontFacts.setVisibility(View.GONE);
            }
        } else if (frontFacts != null) {
            if (frontFacts.getVisibility() != View.GONE) frontFacts.setVisibility(View.GONE);
            if (frontMore.getVisibility() != View.GONE) frontMore.setVisibility(View.GONE);
        }
        int end = bottom + (gridDirectlyUnder && tv ? m.px(8) : slimActive && hints > 0 ? m.px(4) : p.foot);
        if (center && !stripActive && !(gridDirectlyUnder && tv)) end = Math.max(end, bar + p.fill);
        if (alone || frontActive) end = Math.max(end, bar + height);
        int contentBottom = bottom;
        if (frontActive) {
            boolean fits = factsRoom == 0 || bottom + factsRoom <= end - hints;
            if (fits != frontFactsFit) {
                frontFactsFit = fits;
                if (onFrontFitsChanged != null) stage.post(onFrontFitsChanged);
            }
            if (fits && factsRoom > 0) {
                contentBottom = bottom + factsRoom;
            } else {
                frontFacts.setVisibility(View.GONE);
                factsRoom = 0;
            }
        }
        // A stage with room to spare stands in the middle of it, on a narrow page a little lower: nearer to the thumb.
        int spare = Math.max(0, end - (frontActive ? hints : p.foot) - contentBottom);
        int down = center && !stripActive ? room < m.px(560) ? spare * 3 / 5 : spare / 2 : alone ? spare / 2 : 0;
        wordsY += down;
        actionsY += down;
        labelY += down;
        pictureTop += down;
        if (frontActive) {
            int afterButtons = bottom + down;
            if (factsRoom > 0) {
                frontFactsY = afterButtons + m.px(ShowcaseGameFront.OVER_DP);
                frontFactsX = x + Math.max(0, (inner - frontFacts.getMeasuredWidth()) / 2);
                afterButtons = frontFactsY + frontFacts.getMeasuredHeight();
            }
            int cueHit = m.px(ShowcaseGameFront.MORE_HIT_DP);
            frontMore.measure(makeMeasureSpec(cueHit, EXACTLY), makeMeasureSpec(cueHit, EXACTLY));
            int cueTop = end - hints - cueHit;
            boolean showCue = onFrontMore != null && afterButtons <= cueTop;
            frontMore.setVisibility(showCue ? View.VISIBLE : View.GONE);
            if (showCue) {
                frontMoreX = x + Math.max(0, (inner - cueHit) / 2);
                frontMoreY = cueTop;
            }
        }
        if (plate != null) plate.setBounds(start, bar + p.top + down, start + room, bottom + down);
        if (center) stage.art().measure(makeMeasureSpec(width, EXACTLY), makeMeasureSpec(end + (alone || frontActive ? 0 : m.px(68)), EXACTLY));
        return end;
    }

    /** The most a name is wide: it is a column beside the artwork, not a line across all of it. */
    private static final int WORDS_MOST_DP = 760;
    /** The least a line of facts needs beside Play. With less it stands under the name. */
    private static final int FACTS_LEAST_DP = 140;

    /** Everything from the foot of the artwork up: Play never moves, a long name takes some of the artwork. Gives where the games start. */
    private int foot(PluginPlace p, int width, int bar, int x, int inner, int height, boolean alone) {
        int end = bar + (alone ? height : p.most), free = makeMeasureSpec(0, UNSPECIFIED);
        boolean beside = strip != null && strip.getVisibility() != View.GONE;
        int taken = 0;
        if (beside) {
            strip.measure(makeMeasureSpec(inner, View.MeasureSpec.AT_MOST), makeMeasureSpec(m.px(PageMetrics.TOUCH), EXACTLY));
            // Its last sign ends where the page does.
            stripX = x + inner + m.px(HomeStrip.ICON_PAD_DP) - strip.getMeasuredWidth();
            taken = x + inner - stripX + p.gap;
        }
        LinearLayout.LayoutParams main = (LinearLayout.LayoutParams) stage.play().getLayoutParams();
        main.width = p.widePlay ? 0 : LinearLayout.LayoutParams.WRAP_CONTENT;
        main.weight = p.widePlay ? 1f : 0f;
        int offer = Math.max(1, inner - taken);
        stage.fitActions(offer, p.widePlay);
        int high = actions.getMeasuredHeight();
        actionsX = wordsX = x;
        actionsY = end - p.foot - high;
        stripY = actionsY + (stage.play().getMeasuredHeight() - m.px(PageMetrics.TOUCH)) / 2;
        int left = offer - actions.getMeasuredWidth() - p.gap, column = Math.min(inner, m.px(WORDS_MOST_DP));
        boolean said = fact.getVisibility() != View.GONE;
        boolean factBeside = p.strip != null && p.strip.facts && left >= m.px(FACTS_LEAST_DP);
        int under = 0;
        if (said) {
            fact.measure(makeMeasureSpec(factBeside ? left : column, View.MeasureSpec.AT_MOST), free);
            factX = factBeside ? x + actions.getMeasuredWidth() + p.gap : x;
            factY = factBeside ? actionsY + (stage.play().getMeasuredHeight() - fact.getMeasuredHeight()) / 2 : actionsY - p.after - fact.getMeasuredHeight();
            if (!factBeside) under = fact.getMeasuredHeight() + m.px(4);
        }
        int most = Math.max(1, end - bar - p.top - p.foot - high - p.after - under);
        words(p, column, most, most);
        wordsY = actionsY - p.after - under - words.getMeasuredHeight();
        // Very large letters on a low page: the page gets longer instead of running under the bar.
        int missing = alone ? 0 : Math.max(0, bar - wordsY);
        wordsY += missing;
        actionsY += missing;
        factY += missing;
        stripY += missing;
        end += missing;
        int paper = alone ? end : Math.max(end, phone ? bar + height : PluginPlace.windowHeight(look));
        stage.art().measure(makeMeasureSpec(width, EXACTLY), makeMeasureSpec(paper, EXACTLY));
        stage.art().words(wordsY, actionsY, end);
        // A TV's list clips what leaves it: the ring of a cover needs this much of the air over it.
        return tv ? end - m.px(OVER_COVERS_DP) : end;
    }

    static final int OVER_COVERS_DP = 12;

    /** Words, a round Play and its word in the middle, from {@code top}; gives where they end. */
    private int center(PluginPlace p, int top, int x, int inner, int screen, int hints) {
        words.setGravity(Gravity.CENTER_HORIZONTAL);
        for (TextView text : new TextView[] {status, title, facts}) text.setGravity(Gravity.CENTER);
        boolean compactTv = gridDirectlyUnder && tv;
        boolean tightSlim = p.slim && (hints > 0 && screen - hints < m.px(345) || hints == 0 && screen < m.px(320));
        boolean bare = p.slim || compactTv;
        int playSize = compactTv ? Math.min(p.play, m.px(56))
                : tightSlim ? Math.min(p.play, m.px(hints > 0 && screen - hints < m.px(310) ? 60 : 64)) : p.play;
        label.setVisibility(bare ? View.GONE : View.VISIBLE);
        if (!bare && !stage.play().getText().equals(label.getText())) label.setText(stage.play().getText());
        if (!bare) measure(label, inner);
        int under = bare ? 0 : m.px(playSize > m.px(64) ? 12 : 4);
        int labelH = bare ? 0 : label.getMeasuredHeight();
        actions.center(playSize, m.px(compactTv || tightSlim ? 48 : 52), m.px(phone ? 20 : 28), p.below,
                bare ? m.px(12) : under + labelH + m.px(16));
        stage.play().setIconSize(playSize * 7 / 16);
        measure(actions, inner);
        int said = playSize + under + labelH;
        int afterGap = compactTv || tightSlim ? m.px(8) : p.after;
        int around = afterGap + Math.max(said, actions.getMeasuredHeight());
        if (bare) {
            slimWords(p, inner);
        } else {
            words(p, inner, p.most - p.top - p.foot - around, screen - around);
        }
        actionsX = wordsX = x;
        // On a sideways touch phone (icon-only top bar, wide open center), rise into the bar's empty middle so the 3 wide covers fit whole.
        int slimRise = p.slim && hints == 0 && screen < m.px(320) ? m.px(24) : 0;
        wordsY = slimRise > 0 ? Math.max(stage.windowTop() + m.px(8), top - slimRise) : top + (compactTv ? 0 : p.top);
        actionsY = wordsY + words.getMeasuredHeight() + afterGap;
        labelY = actionsY + (actions.separate() ? playSize + under : actions.getMeasuredHeight() + under);
        return bare ? actionsY + actions.getMeasuredHeight()
                : Math.max(labelY + labelH, actionsY + actions.getMeasuredHeight());
    }

    /** Compact single-line title + status line for sideways phone (slim) and low-window strip stages. */
    private void slimWords(PluginPlace p, int width) {
        lines(status, 2);
        lines(facts, 0);
        facts.setVisibility(View.GONE);
        if (chips != null) chips.setVisibility(View.GONE);
        float scale = stage.getResources().getDisplayMetrics().scaledDensity;
        TextPaint paint = new TextPaint(title.getPaint());
        float size = p.title;
        for (float step : new float[] {p.title, (p.title + p.smallTitle) / 2, p.smallTitle}) {
            size = step;
            paint.setTextSize(step * scale);
            if (lines(paint, width) <= 1) break;
        }
        if (title.getTextSize() != size * scale) title.setTextSize(size);
        lines(title, 1);
        CharSequence shown = NameFit.of(name, paint, width, 1);
        if (!shown.toString().contentEquals(title.getText())) title.setText(shown);
        measure(words, width);
    }

    /** Low-window horizontal strip: single-line name + status on the start, quiet buttons + round Play on the end. */
    private int strip(PluginPlace p, int top, int x, int inner) {
        words.setGravity(Gravity.START);
        for (TextView text : new TextView[] {status, title, facts}) text.setGravity(Gravity.START);
        label.setVisibility(View.GONE);
        actions.strip(p.play, m.px(48), m.px(12));
        stage.play().setIconSize(p.play * 7 / 16);
        int taken = actions.stripWidth() + p.gap;
        int wordsWidth = Math.max(m.px(160), inner - taken);
        slimWords(p, wordsWidth);
        measure(actions, inner);
        int height = Math.max(Math.max(p.most - p.top - p.foot, words.getMeasuredHeight()), actions.getMeasuredHeight());
        wordsX = x;
        wordsY = top + p.top + (height - words.getMeasuredHeight()) / 2;
        actionsX = x;
        actionsY = top + p.top + (height - actions.getMeasuredHeight()) / 2;
        labelY = actionsY + actions.getMeasuredHeight();
        return top + p.top + height;
    }

    /** A picture with words and actions around it, from {@code y}; gives where they end. */
    private int beside(PluginPlace p, int x, int y, int inner, int screen) {
        boolean shown = stage.cover().getVisibility() != View.GONE;
        // The coloured edge under a picture stands inside the page's margin too.
        int edge = pictureEdge == null ? 0 : m.px(phone ? 4 : 6);
        int pw = shown ? p.pictureWidth : 0, ph = shown ? p.pictureHeight : 0, gap = shown ? p.gap : 0;
        int highest = p.most - p.top - p.foot - 2 * p.pad;
        boolean above = p.order == PluginPlace.Order.ABOVE, under = p.order == PluginPlace.Order.UNDER, row = p.order == PluginPlace.Order.LINE;
        int w = above ? inner : inner - pw - gap;
        if (row) stage.fitActions(Math.max(1, w * 3 / 5), false);
        else stage.fitActions(Math.max(1, above || under ? inner : w), p.widePlay);
        int ah = actions.getMeasuredHeight();
        if (row) w -= actions.getMeasuredWidth() + gap;
        int around = row ? 0 : p.after + ah + (above && shown ? p.gap + p.least : 0);
        int free = under || row ? ph : highest - around;
        words(p, w, Math.max(free, 0), screen - around);
        int wh = words.getMeasuredHeight();
        if (above && shown) {
            // The words keep what they need, the picture takes the rest.
            int fit = Math.max(p.least, Math.min(ph, highest - p.gap - wh - p.after - ah));
            if (!wide) pw = Math.round(pw * (fit / (float) ph));
            ph = fit;
        }
        if (shown && p.order == PluginPlace.Order.BESIDE && wh + p.after + ah > ph && pw > 0) {
            // As high as the words and buttons next to it, unless they would need another line for that.
            int all = wh + p.after + ah, tall = Math.min(all, p.grownHeight);
            int grown = p.grownHeight <= ph ? pw : pw + Math.round((p.grownWidth - pw) * ((tall - ph) / (float) (p.grownHeight - ph)));
            int narrower = w - (grown - pw);
            if (tall > ph) {
                stage.fitActions(Math.max(1, narrower), p.widePlay);
                words(p, narrower, Math.max(highest - p.after - actions.getMeasuredHeight(), 0));
                boolean fits = words.getMeasuredHeight() + p.after + actions.getMeasuredHeight() <= all;
                if (fits) {
                    pw = grown;
                    ph = tall;
                } else {
                    stage.fitActions(Math.max(1, w), p.widePlay);
                    words(p, w, Math.max(free, 0), screen - around);
                    // Then a wide picture is only a little higher than its art.
                    if (wide) ph = Math.min(tall, Math.round(ph * 1.2f));
                }
                wh = words.getMeasuredHeight();
                ah = actions.getMeasuredHeight();
            }
        }
        if (shown) stage.cover().measure(makeMeasureSpec(pw - edge, EXACTLY), makeMeasureSpec(ph - edge, EXACTLY));
        boolean end = "end".equals(page.optString("at")) && !above && !row;
        pictureLeft = end ? x + inner - pw : x;
        pictureTop = y;
        wordsX = above || end ? x : x + pw + gap;
        if (above) {
            wordsY = y + (shown ? ph + p.gap : 0);
            actionsX = x;
            actionsY = wordsY + wh + p.after;
            return actionsY + ah;
        }
        if (under) {
            int h = Math.max(ph, wh);
            pictureTop += (h - ph) / 2;
            wordsY = y + (h - wh) / 2;
            actionsX = x;
            actionsY = y + h + p.after;
            return actionsY + ah;
        }
        int h = row ? Math.max(ph, Math.max(wh, ah)) : Math.max(ph, wh + p.after + ah);
        pictureTop += (h - ph) / 2;
        if (row) {
            wordsY = y + (h - wh) / 2;
            actionsX = x + inner - actions.getMeasuredWidth();
            actionsY = y + (h - ah) / 2;
        } else {
            wordsY = y + (h - wh - p.after - ah) / 2;
            actionsX = wordsX;
            actionsY = wordsY + wh + p.after;
        }
        return y + h;
    }

    void draw(Canvas canvas) {
        if (plate != null) plate.draw(canvas);
        if (pictureEdge != null && stage.cover().getVisibility() == View.VISIBLE) pictureEdge.draw(canvas);
    }

    /** The dot stands at the first line of what it speaks for, also where that line is in the middle of a longer one. */
    private static void atFirstLine(View dot, TextView text) {
        if (text.getLayout() != null && text.getLayout().getLineCount() > 0) {
            dot.setTranslationX(text.getLayout().getLineLeft(0));
            dot.setTranslationY((text.getLayout().getLineBottom(0) - text.getLayout().getHeight()) / 2f);
        }
    }

    void layout(int width) {
        atFirstLine(stage.findViewById(R.id.stage_status_dot), status);
        atFirstLine(stage.findViewById(R.id.stage_facts_dot), facts);
        stage.put(words, wordsX, wordsY, width);
        stage.put(actions, actionsX, actionsY, width);
        if (center) {
            stage.put(stage.art(), 0, 0, width);
            if (label.getVisibility() != View.GONE) stage.put(label, wordsX, labelY, width);
            if (frontFacts != null && frontFacts.getVisibility() != View.GONE) stage.put(frontFacts, frontFactsX, frontFactsY, width);
            if (frontMore != null && frontMore.getVisibility() != View.GONE) stage.put(frontMore, frontMoreX, frontMoreY, width);
        } else if (foot) {
            stage.put(stage.art(), 0, 0, width);
            if (fact.getVisibility() != View.GONE) stage.put(fact, factX, factY, width);
            if (strip != null && strip.getVisibility() != View.GONE) stage.put(strip, stripX, stripY, width);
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
