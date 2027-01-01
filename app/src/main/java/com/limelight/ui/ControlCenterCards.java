/**
 * What the Control Center's pages are made of ({@link ControlCenterDock}): a tile (icon, short name, state; on the soft ruby fill while
 * its switch is on), the wide tile that holds a slider's track, and the quiet line that only says something. Every colour is one of the
 * {@code surface.controlCenter.*} tokens, which are night in every theme: nothing here asks the theme for a surface colour, so a day
 * theme cannot put a white tile over a game.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Outline;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;

final class ControlCenterCards {
    private ControlCenterCards() { }

    /** A module's name: the {@code control_center_<key>} string, or 0 if unknown. */
    static int label(String module) {
        switch (module) {
            case ControlCenterModel.QUICK: return R.string.control_center_quick;
            case ControlCenterModel.PICTURE: return R.string.control_center_picture;
            case ControlCenterModel.AUDIO: return R.string.control_center_audio;
            case ControlCenterModel.CLIPS: return R.string.control_center_clips;
            case ControlCenterModel.PC: return R.string.control_center_pc;
            case ControlCenterModel.CONTROLLER: return R.string.control_center_controller;
            case ControlCenterModel.GUESTS: return R.string.control_center_guests;
            case ControlCenterModel.POWER: return R.string.control_center_power;
            case ControlCenterModel.SPLIT: return R.string.split_screen;
            default: return 0;
        }
    }

    // Under this height, in dp, a window gets the low tiles and its modules in one row: a phone on its side and the smallest
    // handhelds. Under the second one, a handheld's, the tiles are a little lower than a tablet's.
    private static final int LOW_WINDOW_DP = 480, MEDIUM_WINDOW_DP = 600;

    static boolean television(Context context) {
        return (context.getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
    }

    static boolean isLowWindow(Context context, int windowHeightDp) {
        return !television(context) && windowHeightDp > 0 && windowHeightDp < LOW_WINDOW_DP;
    }

    static boolean isMediumWindow(Context context, int windowHeightDp) {
        return !television(context) && windowHeightDp > 0 && windowHeightDp < MEDIUM_WINDOW_DP;
    }

    /**
     * The fill under a tile or a module: flat on the panel, never a blur of its own. On, a tile takes the soft ruby fill and a module the
     * neutral selected one; high contrast says it with the rim. Hovered or pressed it lifts, focused the app's ring stands around it.
     */
    static final class Tint extends Drawable {
        /** {@code TILE} is flat on the panel until it is on: a tile of the first page's row and a module in its grid. */
        enum Kind { CARD, MODULE, TILE }

        final Kind kind;
        private final float radius, rimWidth, onRimWidth;
        private final int fillRest, fillOn, rimRest, rimOn, lift;
        private final FocusRing ring;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();
        private boolean on, focused, active;

        Tint(Context context, Kind kind, float radius) {
            this.kind = kind;
            this.radius = radius;
            boolean card = kind == Kind.CARD, onRuby = kind != Kind.MODULE;
            boolean contrast = AppTheme.isHighContrast(context);
            float density = context.getResources().getDisplayMetrics().density;
            rimWidth = 2 * density;
            onRimWidth = onRuby ? 3 * density : rimWidth;
            ring = new FocusRing(StreamGlass.themed(context));
            lift = MaterialColors.getColor(StreamGlass.themed(context), R.attr.glassHover, 0);
            if (contrast) {
                fillRest = fillOn = 0;
                rimRest = card ? ContextCompat.getColor(context, R.color.nj_hc_color_rim) : 0;
                rimOn = ContextCompat.getColor(context, onRuby ? R.color.nj_hc_color_moon : R.color.nj_hc_color_label);
            } else {
                fillRest = card ? ContextCompat.getColor(context, R.color.nj_surface_control_center_card_fill) : 0;
                fillOn = ContextCompat.getColor(context, onRuby ? R.color.nj_surface_control_center_card_fill_on : R.color.nj_tint_selected_fill);
                rimRest = rimOn = 0;
            }
        }

        /** The fill and rim it draws now: for a test. */
        int fill() {
            return on ? fillOn : fillRest;
        }

        int rim() {
            return on ? rimOn : rimRest;
        }

        float rimWidth() {
            return on ? onRimWidth : rimWidth;
        }

        boolean ringShown() {
            return focused;
        }

        @Override
        public boolean isStateful() {
            return true;
        }

        /** Says the ring is the focus look: a view lays the system's grey square over a background that has none. */
        @Override
        public boolean hasFocusStateSpecified() {
            return true;
        }

        @Override
        protected boolean onStateChange(int[] states) {
            boolean nowOn = false, nowFocused = false, nowActive = false;
            for (int state : states) {
                if (state == android.R.attr.state_checked || state == android.R.attr.state_selected) nowOn = true;
                else if (state == android.R.attr.state_focused) nowFocused = true;
                else if (state == android.R.attr.state_pressed || state == android.R.attr.state_hovered) nowActive = true;
            }
            if (nowOn == on && nowFocused == focused && nowActive == active) return false;
            on = nowOn;
            focused = nowFocused;
            active = nowActive;
            invalidateSelf();
            return true;
        }

        @Override
        public void draw(Canvas canvas) {
            rect.set(getBounds());
            float corner = Math.min(radius, Math.min(rect.width(), rect.height()) / 2f);
            paint.setStyle(Paint.Style.FILL);
            for (int color : new int[] {fill(), active ? lift : 0}) {
                if (color >>> 24 == 0) continue;
                paint.setColor(color);
                canvas.drawRoundRect(rect, corner, corner, paint);
            }
            if (rim() != 0) {
                float inset = rimWidth() / 2f;
                rect.inset(inset, inset);
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(rimWidth());
                paint.setColor(rim());
                canvas.drawRoundRect(rect, corner - inset, corner - inset, paint);
            }
            if (focused) {
                android.graphics.Rect b = getBounds();
                ring.drawRing(canvas, b.left, b.top, b.right, b.bottom, corner);
            }
        }

        @Override
        public void getOutline(Outline outline) {
            outline.setRoundRect(getBounds(), radius);
        }

        @Override
        public void setAlpha(int alpha) {
            paint.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter filter) {
            // Nothing: a MaterialButton hands a background that is not its own the tint of its style as a colour filter,
            // clear at rest, which would paint every tile away. These colours are its own.
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }

    /** What says a tile is on beside its fill: the ink of its icon and its state. */
    private static int onInk(Context context) {
        return ContextCompat.getColor(context, AppTheme.isHighContrast(context) ? R.color.nj_hc_color_moon
                : R.color.nj_surface_control_center_card_rim_on);
    }

    /** The tiles of a page, two to a row; a last one alone has the row to itself. */
    static TileGrid grid(Context context) {
        TileGrid grid = new TileGrid(context, context.getResources().getDimensionPixelSize(R.dimen.control_center_gap), 2, 96);
        grid.setClipToPadding(false);
        grid.setClipChildren(false);
        return grid;
    }

    /** A tile: its icon, its name over its state, and the controller button that runs it. {@code on} is null for an action. */
    static TileGrid.Tile card(Context context, int icon, CharSequence label, CharSequence state, Boolean on, String hotkey,
                              boolean capsShown, int windowHeightDp) {
        // Across the room nothing is under the TV's least size; nearer, a long word may be a little smaller before it breaks.
        return card(context, icon, label, state, on, hotkey, capsShown, windowHeightDp, 0f,
                television(context) ? 14 * context.getResources().getDisplayMetrics().scaledDensity : 0f);
    }

    private static TileGrid.Tile card(Context context, int icon, CharSequence label, CharSequence state, Boolean on, String hotkey,
                                      boolean capsShown, int windowHeightDp, float size, float least) {
        Resources res = context.getResources();
        TileGrid.Tile card = new TileGrid.Tile(context);
        card.setAllCaps(false);
        card.setTextAppearance(context, R.style.TextAppearance_Nightjar_Label);
        if (size > 0f) card.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size);
        card.setTextColor(ContextCompat.getColor(context, R.color.nj_surface_control_center_label));
        card.setSingleLine(false);
        card.setMaxLines(4);
        card.setEllipsize(android.text.TextUtils.TruncateAt.END);
        //noinspection WrongConstant
        card.setBreakStrategy(android.text.Layout.BREAK_STRATEGY_SIMPLE);
        card.setHyphenationFrequency(android.text.Layout.HYPHENATION_FREQUENCY_NONE);
        card.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        card.setTextAlignment(View.TEXT_ALIGNMENT_VIEW_START);
        card.setMinWidth(0);
        card.setMinimumWidth(0);
        card.setInsetTop(0);
        card.setInsetBottom(0);
        card.setHotkey(hotkey);
        card.setCapShown(capsShown);
        int plain = ContextCompat.getColor(context, R.color.nj_surface_control_center_label);
        ColorStateList ink = new ColorStateList(new int[][] {new int[] {android.R.attr.state_checked}, new int[] {}},
                new int[] {onInk(context), plain});
        card.setCard(icon, ink, iconSize(context, windowHeightDp), res.getDimensionPixelSize(R.dimen.control_center_card_pad),
                res.getDimensionPixelSize(R.dimen.control_center_card_icon_gap), least);
        fitCard(card, windowHeightDp);
        card.setBackground(new Tint(context, Tint.Kind.CARD, res.getDimension(R.dimen.nj_radius_tile)));
        card.setOn(on);
        card.setStateListAnimator(Motion.press(context));
        write(card, label, state);
        return card;
    }

    /** A tile of the first page's one row, or a module in its grid: flat, its icon over its words. */
    static TileGrid.Tile stacked(Context context, int icon, CharSequence label, CharSequence state, Boolean on, String hotkey, boolean capsShown) {
        Resources res = context.getResources();
        TileGrid.Tile tile = card(context, icon, label, state, on, hotkey, capsShown, 0, res.getDimension(R.dimen.control_center_line_name),
                res.getDimension(R.dimen.control_center_line_name_least));
        tile.setMinHeight(0);
        tile.setMinimumHeight(0);
        tile.setBackground(new Tint(context, Tint.Kind.TILE, res.getDimension(R.dimen.nj_radius_tile)));
        tile.setStacked(Math.round(24 * res.getDisplayMetrics().density), Math.round(6 * res.getDisplayMetrics().density));
        return tile;
    }

    /** A tile that only says something has no surface of its own. */
    static void setFlat(TileGrid.Tile tile, boolean flat) {
        Tint.Kind kind = flat ? Tint.Kind.TILE : Tint.Kind.CARD;
        if (tile.getBackground() instanceof Tint && ((Tint) tile.getBackground()).kind == kind) return;
        Context context = tile.getContext();
        tile.setBackground(new Tint(context, kind, context.getResources().getDimension(R.dimen.nj_radius_tile)));
    }

    /** What ends or leaves the stream there: its name and its icon in the danger ink where it ends something. */
    static void setDanger(TileGrid.Tile tile) {
        Context context = tile.getContext();
        int ink = MaterialColors.getColor(StreamGlass.themed(context), R.attr.nightjarDangerText, 0);
        tile.setTextColor(ink);
        tile.setCardTint(ColorStateList.valueOf(ink));
        tile.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.DANGER, context.getResources().getDimension(R.dimen.nj_radius_tile)));
    }

    static void fitCard(TileGrid.Tile card, int windowHeightDp) {
        card.fit(cardHeight(card.getContext(), windowHeightDp), iconSize(card.getContext(), windowHeightDp));
    }

    private static int iconSize(Context context, int windowHeightDp) {
        return isLowWindow(context, windowHeightDp) ? Math.round(20 * context.getResources().getDisplayMetrics().density)
                : context.getResources().getDimensionPixelSize(R.dimen.control_center_card_icon);
    }

    /** A tile's least height: the design's, or a lower one where the window is low, so the row under two rows of them stays in sight. */
    static int cardHeight(Context context, int windowHeightDp) {
        return context.getResources().getDimensionPixelSize(isMediumWindow(context, windowHeightDp) ? R.dimen.control_center_card_low
                : R.dimen.nj_size_control_center_card);
    }

    /** A tile's name and, under it, its state; also what a screen reader says for it. */
    static void write(TileGrid.Tile card, CharSequence label, CharSequence state) {
        Context context = card.getContext();
        card.setWords(label, state);
        if (state == null || state.length() == 0 || !card.stateShown()) {
            card.setText(label);
        } else {
            android.text.SpannableStringBuilder text = new android.text.SpannableStringBuilder(label).append('\n');
            int start = text.length();
            text.append(state);
            text.setSpan(new android.text.style.TextAppearanceSpan(context, R.style.TextAppearance_Nightjar_TileState),
                    start, text.length(), 0);
            text.setSpan(new android.text.style.ForegroundColorSpan(card.isChecked() ? onInk(context)
                    : ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary)), start, text.length(), 0);
            card.setText(text);
        }
        StringBuilder said = new StringBuilder(card.said());
        // A switch says its own state; anything else says the line under its name, also where there is no room to show it.
        if (!card.isCheckable() && state != null && state.length() > 0) said.append(", ").append(state);
        if (card.hotkey() != null && card.capShown()) said.append(", ").append(card.hotkey());
        card.setContentDescription(said);
    }

    /** The state line of a switch: On or Off, in the words the app already has. */
    static CharSequence switchState(Context context, boolean on) {
        return context.getString(on ? R.string.native_on : R.string.native_off);
    }

    /**
     * The wide tile of a slider: its name and value over the track, which lies inside it. The tile takes the ring
     * while the slider has the focus; D-pad left and right move the slider. Answers the line showing the value.
     */
    static TextView sliderCard(Context context, LinearLayout content, CharSequence label, CharSequence value,
                               StepSlider slider, int windowHeightDp) {
        LinearLayout card = sliderTile(context, content, windowHeightDp);
        int gap = context.getResources().getDimensionPixelSize(R.dimen.control_center_gap);
        TextView shown = ActionSheetRows.addSliderRow(context, card, label, value, slider, gap);
        // The tile takes the ring, without a second ring along the edge of the inner row.
        card.getChildAt(card.getChildCount() - 1).setBackground(null);
        return shown;
    }

    static LinearLayout sliderTile(Context context, LinearLayout content, int windowHeightDp) {
        Resources res = context.getResources();
        int gap = res.getDimensionPixelSize(R.dimen.control_center_gap);
        LinearLayout card = new LinearLayout(context);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setGravity(Gravity.CENTER_VERTICAL);
        card.setMinimumHeight(cardHeight(context, windowHeightDp));
        card.setClipChildren(false);
        card.setBackground(new Tint(context, Tint.Kind.CARD, res.getDimension(R.dimen.nj_radius_tile)));
        card.setAddStatesFromChildren(true);
        // The tile's own inset, less what the slider's row brings.
        int side = res.getDimensionPixelSize(R.dimen.control_center_card_pad) - gap;
        card.setPadding(side, 0, side, 0);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        if (content.getChildCount() > 0) params.topMargin = gap;
        content.addView(card, params);
        return card;
    }

    /** What a pad calls its shoulder triggers: left first (L2/R2 Sony, ZL/ZR Nintendo, LT/RT default). */
    static String[] triggerCaps(int padVendor) {
        if (padVendor == InputSource.SONY) return new String[] {"L2", "R2"};
        if (padVendor == InputSource.NINTENDO) return new String[] {"ZL", "ZR"};
        return new String[] {"LT", "RT"};
    }

    /** A quiet line on a page: something the stream says, with nothing to press. A screen reader reads it in its place. */
    static TextView notice(Context context, LinearLayout content, int icon, CharSequence text) {
        int ink = ContextCompat.getColor(context, R.color.nj_surface_control_center_label_secondary);
        return line(context, content, icon, text, ink, ink);
    }

    /** What is wrong with the stream now: a notice in full ink behind the warning's triangle. */
    static TextView problem(Context context, LinearLayout content, CharSequence text) {
        return line(context, content, R.drawable.ic_stream_warning, text,
                ContextCompat.getColor(context, R.color.nj_surface_control_center_label),
                ContextCompat.getColor(context, AppTheme.isHighContrast(context) ? R.color.nj_hc_color_warn : R.color.nj_color_warn));
    }

    private static TextView line(Context context, LinearLayout content, int icon, CharSequence text, int ink, int markInk) {
        Resources res = context.getResources();
        float density = res.getDisplayMetrics().density;
        TextView notice = new TextView(context);
        notice.setText(text);
        notice.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        notice.setTextColor(ink);
        notice.setGravity(Gravity.CENTER_VERTICAL);
        Drawable mark = androidx.appcompat.content.res.AppCompatResources.getDrawable(context, icon);
        if (mark != null) {
            int size = Math.round(20 * density);
            mark = mark.mutate();
            mark.setBounds(0, 0, size, size);
            mark.setTint(markInk);
            notice.setCompoundDrawablesRelative(mark, null, null, null);
            notice.setCompoundDrawablePadding(Math.round(10 * density));
        }
        int side = Math.round(4 * density), above = Math.round(6 * density);
        notice.setPaddingRelative(side, above, side, above);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        params.topMargin = content.getChildCount() == 0 ? 0 : Math.round(4 * density);
        params.bottomMargin = Math.round(4 * density);
        content.addView(notice, params);
        return notice;
    }

    /** The PC's update as one more tile, as wide as the page: what it does over what that means for the stream. */
    static TileGrid.Tile updateTile(Context context, LinearLayout content, CharSequence label, CharSequence detail, int windowHeightDp) {
        TileGrid.Tile tile = card(context, R.drawable.ic_download, label, detail, null, null, false, windowHeightDp);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        if (content.getChildCount() > 0) params.topMargin = context.getResources().getDimensionPixelSize(R.dimen.control_center_gap);
        content.addView(tile, params);
        return tile;
    }

    /** Return to stream. {@code back} is the key that also does it ({@code "B"}), said with its name while a controller is there. */
    static MaterialButton primary(Context context, android.view.ViewGroup footer, CharSequence label, String back) {
        MaterialButton button = (MaterialButton) android.view.LayoutInflater.from(context)
                .inflate(R.layout.control_center_primary, footer, false);
        button.setText(label);
        button.setContentDescription(back == null ? label : label + ", " + back);
        return button;
    }
}
