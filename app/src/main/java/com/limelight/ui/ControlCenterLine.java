/**
 * The Control Center's first page ({@link ControlCenterDock}): one solid row at the bottom of the game with Return to stream in its
 * middle, what is switched in a moment on one side of it and the picture, More and the ways out on the other, and what the stream says of
 * itself over it ({@link ControlCenterPill}). A phone on its side has the same tiles under its thumbs, in the bars beside the picture; an
 * upright one has them in the bar under it. The row with the one slider for the picture ({@link ControlCenterTrack}) is this one with the
 * slider in Return's place.
 *
 * <p>{@link #parts()} are the surfaces its panel is drawn on; between them nothing is painted and the game is untouched.
 */
package com.limelight.ui;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Canvas;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.text.Layout;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.view.View;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.text.BreakIterator;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

final class ControlCenterLine extends TileGrid {
    enum Form {
        /** One row along the bottom: a handheld, a tablet, a TV, a desktop. */
        ROW,
        /** Two rails at the sides and Return between them: a phone on its side. */
        RAILS,
        /** Two short rows over Return and the ways out: an upright phone, or anything too narrow for one row. */
        STACK
    }

    /** One surface: where it lies in this view and how round it is. */
    static final class Part {
        final RectF box = new RectF();
        final float radius;

        Part(float radius) {
            this.radius = radius;
        }
    }

    /** A tile and how much it is needed: where there is no room for all, the lowest stays behind More. */
    private static final class Slot {
        final MaterialButton view;
        final int rank;

        Slot(MaterialButton view, int rank) {
            this.view = view;
            this.rank = rank;
        }
    }

    /** The most tiles at one side of the middle, and the least at which one row is still worth having. */
    static final int SIDE_MOST = 5, SIDE_LEAST = 4;
    /** The same in a tight row, a small handheld's: closer together, and one fewer before Return, where words are longer. */
    private static final int TIGHT_START = 3, TIGHT_TILE_DP = 56, TIGHT_HOME_DP = 108, TIGHT_PAD_DP = 8, TIGHT_GAP_DP = 4;
    /** The slider between the rails: under the picture's middle it covers no more than Return and the figures did. */
    private static final int RAILS_TRACK_DP = 410;
    /** How much smaller Return's words may get to stand whole. */
    private static final float[] HOME_STEPS = {1f, .9f, .8f, .7f, .6f};
    private static final int STACK_COLUMNS = 4;
    /** Type larger than this needs a tile's whole width under the thumbs: the rails give way to two rows that scroll. */
    private static final float RAIL_TYPE = 1.3f;
    /** The shortest rail: More and the two ways out. */
    private static final int RAIL_LEAST = 3;

    final ControlCenterPill pill;
    private final List<Slot> start = new ArrayList<>(), end = new ArrayList<>(), exits = new ArrayList<>();
    private final List<Part> parts = new ArrayList<>();
    private final boolean television;
    private final float dp;
    private final int pad, tileMost, tileHigh, touch;
    private final Part pillPart, rowPart, startRail, endRail, caps;
    private View middle;
    private float homeSize;
    // The middle is a control with a track rather than Return: it takes all the width there is.
    private boolean wide;
    private boolean tight;
    private Form form = Form.ROW;
    // The free room beside the picture at both sides, for the rails, and under it, for the stack.
    private int barStart, barEnd, room, high;
    private int cell, cellHigh, railWide;
    // The stack's parts closer together and its foot lower, where that keeps it under the picture.
    private boolean close;
    private boolean draggable;
    boolean ordered;
    private Drawable grabber;

    ControlCenterLine(Context context) {
        super(context, context.getResources().getDimensionPixelSize(R.dimen.control_center_gap), 2 * SIDE_MOST + 1, 48);
        Resources res = context.getResources();
        dp = res.getDisplayMetrics().density;
        television = ControlCenterCards.television(context);
        pad = res.getDimensionPixelSize(R.dimen.control_center_line_pad);
        tileMost = Math.round(type(res) * res.getDimensionPixelSize(R.dimen.control_center_line_tile));
        tileHigh = res.getDimensionPixelSize(R.dimen.control_center_line_tile_height);
        touch = res.getDimensionPixelSize(R.dimen.nj_size_touch_min);
        float sheet = res.getDimension(R.dimen.nj_radius_sheet), rail = res.getDimension(R.dimen.nj_radius_panel);
        pillPart = new Part(res.getDimension(R.dimen.control_center_pill_radius));
        rowPart = new Part(sheet);
        startRail = new Part(rail);
        endRail = new Part(rail);
        caps = new Part(rail);
        setClipChildren(false);
        setClipToPadding(false);
        pill = new ControlCenterPill(context);
    }

    /** Return to stream in the middle, the first thing the focus and a screen reader come to. */
    void setHome(MaterialButton home) {
        setMiddle(home, false);
    }

    /** The control in the middle; a {@code wide} one is a track, which needs a row of its own where the tiles have no single one. */
    void setMiddle(View view, boolean wide) {
        if (middle != null) removeView(middle);
        middle = view;
        this.wide = wide;
        homeSize = view instanceof MaterialButton home ? home.getTextSize() : 0f;
        addView(view, 0);
        if (pill.getParent() == null) addView(pill);
    }

    /** A tile before the middle, the last one next to it. */
    void addStart(MaterialButton tile, int rank) {
        add(start, tile, rank);
    }

    /** A tile after the middle, the first one next to it. */
    void addEnd(MaterialButton tile, int rank) {
        add(end, tile, rank);
    }

    /** A way out, behind those. */
    void addExit(MaterialButton tile) {
        add(exits, tile, Integer.MAX_VALUE);
    }

    private void add(List<Slot> side, MaterialButton tile, int rank) {
        side.add(new Slot(tile, rank));
        if (tile.getId() == NO_ID) tile.setId(View.generateViewId());
        addView(tile);
    }

    Form form() {
        return form;
    }

    View middle() {
        return middle;
    }

    /** The surfaces it stands on, in this view; none in a stack, which has its whole panel. */
    List<Part> parts() {
        return parts;
    }

    private static List<MaterialButton> shown(List<Slot> side) {
        List<MaterialButton> tiles = new ArrayList<>();
        for (Slot slot : side) if (slot.view.getVisibility() != GONE) tiles.add(slot.view);
        return tiles;
    }

    /** The tiles in sight before the middle, from the row's start. */
    List<MaterialButton> startTiles() {
        return shown(start);
    }

    /** Those after it, the ways out last. */
    List<MaterialButton> endTiles() {
        List<MaterialButton> tiles = shown(end);
        tiles.addAll(shown(exits));
        return tiles;
    }

    /** Whether one row with Return in its middle has room in {@code width} pixels for enough tiles at both sides; a low window takes a tight one. */
    static boolean rowFits(Context context, int width, boolean low) {
        if (capacity(context, width) >= SIDE_LEAST) return true;
        Resources res = context.getResources();
        float least = type(res) * (TIGHT_HOME_DP + 2 * SIDE_LEAST * TIGHT_TILE_DP) + 2 * SIDE_LEAST * TIGHT_GAP_DP + 2 * TIGHT_PAD_DP;
        return low && width >= least * res.getDisplayMetrics().density;
    }

    private static float type(Resources res) {
        return Math.max(1f, Math.min(1.5f, res.getConfiguration().fontScale));
    }

    /** Whether the rails can carry names, which with very large type they cannot, and are long enough for More over the two ways out. */
    static boolean railsFit(Context context, int width, int height) {
        Resources res = context.getResources();
        float dp = res.getDisplayMetrics().density;
        return res.getConfiguration().fontScale <= RAIL_TYPE && width >= Math.round(560 * dp)
                && height >= RAIL_LEAST * res.getDimensionPixelSize(R.dimen.nj_size_touch_min) + (RAIL_LEAST - 1) * Math.round(4 * dp) + 2 * Math.round(6 * dp);
    }

    private static int capacity(Context context, int width) {
        Resources res = context.getResources();
        int tile = Math.round(type(res) * res.getDimensionPixelSize(R.dimen.control_center_line_tile_least)) + res.getDimensionPixelSize(R.dimen.control_center_gap);
        int free = width - 2 * res.getDimensionPixelSize(R.dimen.control_center_line_pad) - res.getDimensionPixelSize(R.dimen.control_center_line_home_least);
        return Math.min(SIDE_MOST, Math.max(0, free) / 2 / tile);
    }

    /**
     * Settles its shape for the room it has, before it is measured: which tiles stand there, how large their icons and names are and
     * whether their states fit. {@code width} and {@code height} are its own room; {@code barStart} and {@code barEnd} what is free beside
     * the picture and {@code room} what is under it, where the stack is to stay.
     */
    void fit(Form form, int width, int height, int barStart, int barEnd, int room, boolean draggable) {
        this.form = form;
        this.barStart = barStart;
        this.barEnd = barEnd;
        this.room = room;
        high = height;
        tight = form == Form.ROW && capacity(getContext(), width) < SIDE_LEAST;
        setDraggable(draggable && form == Form.STACK);
        pill.setForm(form == Form.RAILS, form == Form.ROW || (form == Form.RAILS && wide) ? px(6) : 0);
        // On a phone's side the slider is the one line over the game, unless there is something to say.
        pill.setVisibility(form == Form.RAILS && wide && pill.quiet() ? GONE : VISIBLE);
        switch (form) {
            case ROW: fitRow(width); break;
            case RAILS: fitRails(height); break;
            default: fitStack(width);
        }
        setHomeForm();
        // Beside the track the arrows move it: Up leads to the switches that stand before it, as they do over it in a stack.
        if (middle instanceof ControlCenterTrack track) {
            List<MaterialButton> before = startTiles();
            track.slider.setNextFocusUpId(form == Form.STACK || before.isEmpty() ? NO_ID : before.get(before.size() - 1).getId());
        }
        requestLayout();
    }

    private void setDraggable(boolean draggable) {
        this.draggable = draggable;
        if (draggable && grabber == null) grabber = androidx.core.content.ContextCompat.getDrawable(getContext(), R.drawable.glass_grabber);
        setWillNotDraw(!draggable);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (!handle() || grabber == null) return;
        int wide = getResources().getDimensionPixelSize(R.dimen.nj_size_grabber_w), high = getResources().getDimensionPixelSize(R.dimen.nj_size_grabber_h);
        int left = (getWidth() - wide) / 2;
        grabber.setBounds(left, 0, left + wide, high);
        grabber.draw(canvas);
    }

    private void show(int startMost, int endMost) {
        keep(start, startMost);
        // More has the highest rank there, and what has no place is behind it: it stays whatever else goes.
        keep(end, Math.max(1, endMost - exits.size()));
    }

    private static void keep(List<Slot> side, int most) {
        List<Slot> kept = new ArrayList<>(side);
        kept.sort((a, b) -> Integer.compare(b.rank, a.rank));
        for (int i = 0; i < kept.size(); i++) {
            int now = i < Math.max(0, most) ? VISIBLE : GONE;
            if (kept.get(i).view.getVisibility() != now) kept.get(i).view.setVisibility(now);
        }
    }

    private List<TileGrid.Tile> tiles() {
        List<TileGrid.Tile> tiles = new ArrayList<>();
        for (List<Slot> side : List.of(start, end, exits)) {
            for (MaterialButton view : shown(side)) if (view instanceof TileGrid.Tile tile) tiles.add(tile);
        }
        return tiles;
    }

    // One size for all their names: the largest at which each stands whole in its cell.
    private void size(int icon, int above, boolean states, float most, int startCell, int endCell) {
        float size = most;
        List<TileGrid.Tile> tiles = tiles();
        List<MaterialButton> before = startTiles();
        for (TileGrid.Tile tile : tiles) {
            tile.setStacked(icon, above);
            tile.setStateShown(states);
            size = Math.min(size, tile.wholeAt(before.contains(tile) ? startCell : endCell));
        }
        for (TileGrid.Tile tile : tiles) tile.setNameSize(size);
    }

    // Icons and the room over and under them, the largest that leaves the words theirs in cells this high; then the names get smaller, and
    // only where that is not enough either do the states go.
    private void sizeIn(int cell, int high, int icon) {
        float least = getResources().getDimension(R.dimen.control_center_line_name_least);
        for (boolean states : new boolean[] {true, false}) {
            for (float most : new float[] {Float.MAX_VALUE, least}) {
                for (int[] form : new int[][] {{24, 5}, {20, 3}, {20, 1}}) {
                    if (form[0] > icon) continue;
                    size(px(form[0]), px(form[1]), states, most, cell, cell);
                    if (tallest(tiles(), cell) <= high) return;
                }
            }
        }
    }

    private int px(float dps) {
        return Math.round(dps * dp);
    }

    private void fitRow(int width) {
        int capacity = wide ? SIDE_MOST : Math.max(SIDE_LEAST, capacity(getContext(), width));
        show(tight && !wide ? TIGHT_START : capacity, capacity);
        cell = rowCell(width);
        size(px(tight ? 20 : 24), px(tight ? 3 : television ? 5 : 6), true, Float.MAX_VALUE, share(startTiles().size()), share(endTiles().size()));
    }

    // The fewer of two unlike sides stand as wide as the more, so Return is in the middle.
    private int share(int count) {
        return wide || count == 0 ? cell : sides() * (cell + between()) / count - between();
    }

    private int between() {
        return tight ? px(TIGHT_GAP_DP) : gap();
    }

    private int inside() {
        return tight ? px(TIGHT_PAD_DP) : pad;
    }

    private int sides() {
        return Math.max(1, Math.max(startTiles().size(), endTiles().size()));
    }

    private int middleLeast() {
        if (tight && !wide) return Math.round(type(getResources()) * px(TIGHT_HOME_DP));
        return getResources().getDimensionPixelSize(wide ? R.dimen.control_center_line_track_least : R.dimen.control_center_line_home_least);
    }

    /** A tile's width in one row: its usual one, or its share of what the middle at its narrowest leaves. */
    private int rowCell(int width) {
        int inner = width - 2 * inside(), count = wide ? startTiles().size() + endTiles().size() : 2 * sides();
        return Math.max(1, Math.min(tileMost, (inner - middleLeast()) / Math.max(1, count) - between()));
    }

    private void fitRails(int height) {
        int inside = height - 2 * px(6), between = px(4);
        int most = Math.min(SIDE_MOST, (inside + between) / (touch + between));
        show(most, most);
        int count = sides();
        cellHigh = Math.max(touch, Math.min(px(72), (inside - between * (count - 1)) / count));
        // Wide enough for the longest name, within what a thumb reaches; only then do they get smaller.
        int widest = px(76);
        for (TileGrid.Tile tile : tiles()) {
            for (int wide = widest; wide <= px(92) && tile.wholeAt(wide) < tile.wholeAt(px(400)); wide += px(4)) widest = wide;
        }
        railWide = Math.min(px(92), widest);
        sizeIn(railWide, cellHigh, 24);
    }

    // Under the picture is only so much: first the row at the foot gets lower and all of it closer together, then the two rows of tiles
    // become one.
    private void fitStack(int width) {
        cell = (width - 3 * px(4)) / STACK_COLUMNS;
        int most = 2 * STACK_COLUMNS;
        close = false;
        if (wide) {
            // What stands beside the slider in one row stands under it here, before its ways out.
            keepStack(start.size() + end.size());
            close = room > 0 && fixedStack(width) > room;
            sizeIn(baseCell(width), baseHigh(), 20);
            return;
        }
        cellHigh = stackCell(fixedStack(width), rowsFor(most));
        if (cellHigh < touch) {
            close = true;
            int near = fixedStack(width);
            cellHigh = stackCell(near, rowsFor(most));
            if (cellHigh < touch) {
                most = STACK_COLUMNS;
                cellHigh = stackCell(near, 1);
            }
        }
        keepStack(most);
        cellHigh = Math.max(touch, Math.min(px(68), cellHigh));
        sizeIn(cell, cellHigh, 20);
    }

    private int baseHigh() {
        return close ? touch : Math.max(touch, px(56));
    }

    private int stackGap() {
        return close ? px(4) : gap();
    }

    // The slider's row at the foot: what stands before it and its ways out, all as wide.
    private int baseCell(int width) {
        int count = Math.max(1, startTiles().size() + endTiles().size());
        return (width - gap() * (count - 1)) / count;
    }

    private int stackCell(int fixed, int rows) {
        return room <= 0 ? px(68) : rows == 0 ? 0 : (room - fixed - (rows - 1) * px(4)) / rows;
    }

    private int rowsFor(int most) {
        return (Math.min(most, start.size() + end.size()) + STACK_COLUMNS - 1) / STACK_COLUMNS;
    }

    // The tiles both sides share; which side one came from says nothing any more in two short rows.
    private void keepStack(int most) {
        List<Slot> both = new ArrayList<>(start);
        both.addAll(end);
        keep(both, most);
        keep(exits, exits.size());
    }

    // All of the stack but its tiles: the grabber, what the stream says, the slider, the row at the foot and the gaps.
    private int fixedStack(int width) {
        pill.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
        int track = 0;
        if (wide && middle != null) {
            middle.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            track = middle.getMeasuredHeight();
        }
        return grabber() + pill.getMeasuredHeight() + 2 * stackGap() + track + baseHigh();
    }

    // Close together over the slider there is no room for it; the sheet is dragged the same.
    private boolean handle() {
        return draggable && !(close && wide);
    }

    private int grabber() {
        return handle() ? px(10) : 0;
    }

    private void setHomeForm() {
        if (!(middle instanceof MaterialButton home)) return;
        // In a tight row it is as the tiles beside it, its icon over its words.
        int gravity = tight ? MaterialButton.ICON_GRAVITY_TEXT_TOP : MaterialButton.ICON_GRAVITY_TEXT_START;
        if (home.getIconGravity() != gravity) {
            // The button moves its icon only as it gets one, or where the words leave room over them.
            Drawable icon = home.getIcon();
            home.setIcon(null);
            home.setIconGravity(gravity);
            home.setIcon(icon);
        }
        home.setIconPadding(px(tight ? 2 : 8));
        int side = px(tight ? 6 : 10);
        home.setPadding(side, 0, side, 0);
        home.setMinHeight(touch);
        home.setMinimumHeight(touch);
    }

    private static int spec(int size) {
        return MeasureSpec.makeMeasureSpec(Math.max(0, size), MeasureSpec.EXACTLY);
    }

    private static final int ANY = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);

    private static int tallest(List<? extends View> views, int width) {
        int high = 0;
        for (View view : views) {
            view.measure(spec(width), ANY);
            high = Math.max(high, view.getMeasuredHeight());
        }
        return high;
    }

    /** Return's own width: its words in one line where the row has that room, or in two. */
    private int home(int least, int most) {
        TextView home = (TextView) middle;
        int asks = (int) Math.ceil(Layout.getDesiredWidth(home.getText(), paint(home, homeSize))) + home.getCompoundPaddingLeft() + home.getCompoundPaddingRight();
        return Math.max(least, Math.min(most, asks + px(12)));
    }

    private static TextPaint paint(TextView view, float size) {
        TextPaint paint = new TextPaint(view.getPaint());
        paint.setTextSize(size);
        return paint;
    }

    // Whether it need not be broken where a line may not end: Japanese may between most of its letters, English only between words.
    private static boolean piecesFit(TextPaint paint, String text, int room) {
        BreakIterator breaks = BreakIterator.getLineInstance();
        breaks.setText(text);
        for (int from = breaks.first(), to = breaks.next(); to != BreakIterator.DONE; from = to, to = breaks.next()) {
            if (paint.measureText(text.substring(from, to).trim()) > room) return false;
        }
        return true;
    }

    // The largest size at which Return's words stand whole in its lines. It is worked out aside: set only where it changes, it asks for no
    // second layout.
    private void fitHome(int width) {
        if (!(middle instanceof MaterialButton home) || homeSize <= 0f) return;
        int room = Math.max(1, width - home.getCompoundPaddingLeft() - home.getCompoundPaddingRight());
        float size = homeSize;
        for (float step : HOME_STEPS) {
            size = homeSize * step;
            TextPaint paint = paint(home, size);
            if (piecesFit(paint, home.getText().toString(), room)
                    && StaticLayout.Builder.obtain(home.getText(), 0, home.length(), paint, room).setBreakStrategy(home.getBreakStrategy())
                            .setHyphenationFrequency(home.getHyphenationFrequency()).build().getLineCount() <= home.getMaxLines()) break;
        }
        if (Math.abs(size - home.getTextSize()) > .1f) home.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size);
    }

    // Where everything goes, worked out as it is measured: x, y, width and height of each child, by its place among them.
    private int[][] at = new int[0][];

    private void put(View view, int x, int y, int width, int height) {
        view.measure(spec(width), spec(height));
        at[indexOfChild(view)] = new int[] {x, y};
    }

    private static void set(Part part, int x, int y, int width, int height) {
        part.box.set(x, y, x + width, y + height);
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        at = new int[getChildCount()][];
        parts.clear();
        int height;
        if (middle == null) height = 0;
        else if (form == Form.ROW) height = measureRow(width);
        else if (form == Form.RAILS) height = measureRails(width, high);
        else height = measureStack(width);
        for (int i = 0; i < getChildCount(); i++) if (at[i] == null) getChildAt(i).measure(spec(0), spec(0));
        if (getLayoutDirection() == LAYOUT_DIRECTION_RTL) {
            for (Part part : parts) part.box.set(width - part.box.right, part.box.top, width - part.box.left, part.box.bottom);
        }
        setMeasuredDimension(width, height);
    }

    private int measureRow(int width) {
        List<MaterialButton> before = startTiles(), after = endTiles();
        setColumns(before.size() + after.size() + 1);
        int gap = between(), pad = inside(), inner = width - 2 * pad;
        // Return stands in the row's very middle: both sides are as wide as the fuller one, whose tiles the other's share.
        int cell = rowCell(width), startWide = (wide || (ordered && before.isEmpty()) ? before.size() : sides()) * (cell + gap), endWide = (wide ? after.size() : sides()) * (cell + gap);
        int most = getResources().getDimensionPixelSize(wide ? R.dimen.control_center_line_track_most : R.dimen.control_center_line_home_most);
        int free = inner - startWide - endWide;
        // The middle takes what the tiles leave, up to its widest; on a very wide window the row ends where its tiles do.
        int home = Math.min(free, most), strip = startWide + home + endWide + 2 * pad, x = (width - strip) / 2;
        // Close together, the ring around Return keeps clear of the words beside it.
        int edge = tight && !wide ? px(2) : 0;
        int high = Math.max(tight ? px(60) : tileHigh, middle(home - 2 * edge));
        for (MaterialButton tile : before) high = Math.max(high, tallest(List.of(tile), startWide / before.size() - gap));
        for (MaterialButton tile : after) high = Math.max(high, tallest(List.of(tile), endWide / after.size() - gap));
        pill.measure(MeasureSpec.makeMeasureSpec(strip, MeasureSpec.AT_MOST), ANY);
        int said = pill.getMeasuredHeight(), y = said + gap();
        put(pill, x, 0, pill.getMeasuredWidth(), said);
        set(pillPart, x, 0, pill.getMeasuredWidth(), said);
        set(rowPart, x, y, strip, high + 2 * pad);
        Collections.addAll(parts, pillPart, rowPart);
        int top = y + pad, left = x + pad;
        for (int i = 0; i < before.size(); i++) {
            int from = i * startWide / before.size(), to = (i + 1) * startWide / before.size();
            put(before.get(i), left + from, top, to - from - gap, high);
        }
        put(middle, left + startWide + edge, top, home - 2 * edge, high);
        for (int i = 0; i < after.size(); i++) {
            int from = i * endWide / after.size(), to = (i + 1) * endWide / after.size();
            put(after.get(i), left + startWide + home + gap + from, top, to - from - gap, high);
        }
        return y + high + 2 * pad;
    }

    private int middle(int width) {
        fitHome(width);
        middle.measure(spec(width), ANY);
        return middle.getMeasuredHeight();
    }

    private int measureRails(int width, int height) {
        setColumns(2);
        int inside = px(6), between = px(4), rail = railWide + 2 * inside;
        List<MaterialButton> before = startTiles(), after = endTiles();
        Collections.reverse(after);
        if (ordered) Collections.reverse(after.subList(Math.min(after.size(), exits.size() + 1), after.size()));
        // In the bar beside the picture where one is wide enough, with a hair's room to the edge.
        int startAt = Math.max(px(2), Math.min(px(12), (barStart - rail) / 2)), endAt = Math.max(px(2), Math.min(px(12), (barEnd - rail) / 2));
        for (boolean first : new boolean[] {true, false}) {
            List<MaterialButton> tiles = first ? before : after;
            if (tiles.isEmpty()) continue;
            int high = tiles.size() * (cellHigh + between) - between + 2 * inside;
            int x = first ? startAt : width - endAt - rail, y = height - high;
            Part part = first ? startRail : endRail;
            set(part, x, y, rail, high);
            parts.add(part);
            for (int i = 0; i < tiles.size(); i++) put(tiles.get(i), x + inside, y + inside + i * (cellHigh + between), railWide, cellHigh);
        }
        int from = startAt + rail + gap(), to = width - endAt - rail - gap();
        if (wide) measureTrackBetween(from, to, height);
        else measureCaps(from, to, height, inside);
        return height;
    }

    /** Return with the figures before it, on one surface at the bottom of the picture's middle. */
    private void measureCaps(int from, int to, int height, int inside) {
        int free = to - from - 2 * inside, high = px(television ? 72 : 56);
        int home = Math.min(free, home(getResources().getDimensionPixelSize(R.dimen.control_center_line_home_least), px(220)));
        pill.measure(MeasureSpec.makeMeasureSpec(free - home - inside, MeasureSpec.AT_MOST), ANY);
        // What is wrong needs lines of its own: then the words stand over Return.
        boolean over = pill.getMeasuredHeight() > high;
        if (over) pill.measure(MeasureSpec.makeMeasureSpec(free, MeasureSpec.AT_MOST), ANY);
        int said = pill.getMeasuredWidth(), tall = over ? pill.getMeasuredHeight() : high;
        int across = over ? Math.max(said, home) : said + inside + home;
        int box = across + 2 * inside, boxHigh = (over ? tall + inside + high : high) + 2 * inside;
        int x = from + (to - from - box) / 2, y = height - boxHigh;
        set(caps, x, y, box, boxHigh);
        parts.add(caps);
        put(pill, x + inside, y + inside, over ? across : said, tall);
        fitHome(over ? across : home);
        put(middle, over ? x + inside : x + inside + said + inside, height - inside - high, over ? across : home, high);
    }

    /** The slider at the bottom of the middle, and what the stream says over it on its own surface. */
    private void measureTrackBetween(int from, int to, int height) {
        int inside = pad, box = Math.min(to - from, px(RAILS_TRACK_DP) + 2 * inside);
        int high = middle(box - 2 * inside), boxHigh = high + 2 * px(6);
        int x = from + (to - from - box) / 2;
        set(caps, x, height - boxHigh, box, boxHigh);
        parts.add(caps);
        put(middle, x + inside, height - boxHigh + px(6), box - 2 * inside, high);
        if (pill.getVisibility() == GONE) return;
        pill.measure(MeasureSpec.makeMeasureSpec(box, MeasureSpec.AT_MOST), ANY);
        int said = pill.getMeasuredHeight(), y = height - boxHigh - gap() - said;
        put(pill, x, y, pill.getMeasuredWidth(), said);
        set(pillPart, x, y, pill.getMeasuredWidth(), said);
        parts.add(pillPart);
    }

    /** The order of the two short rows: what stood next to Return first, then what stood behind it. */
    private List<MaterialButton> stackTiles() {
        List<MaterialButton> before = startTiles(), after = shown(end), tiles = new ArrayList<>();
        if (ordered) {
            before.addAll(after);
            return before;
        }
        Collections.reverse(before);
        int first = Math.min(STACK_COLUMNS, before.size());
        tiles.addAll(before.subList(0, first));
        if (!after.isEmpty()) tiles.add(after.get(0));
        tiles.addAll(before.subList(first, before.size()));
        if (after.size() > 1) tiles.addAll(after.subList(1, after.size()));
        return tiles;
    }

    private int measureStack(int width) {
        int gap = stackGap(), between = px(4), y = grabber();
        pill.measure(spec(width), ANY);
        int said = pill.getMeasuredHeight();
        put(pill, 0, y, width, said);
        y += said + gap;
        List<MaterialButton> tiles = wide ? List.of() : stackTiles();
        int columns = tiles.size() > STACK_COLUMNS ? (tiles.size() + 1) / 2 : Math.max(1, tiles.size());
        setColumns(columns);
        for (int from = 0; from < tiles.size(); from += columns) {
            List<MaterialButton> row = tiles.subList(from, Math.min(tiles.size(), from + columns));
            int each = (width - between * (row.size() - 1)) / row.size();
            int high = Math.max(cellHigh, tallest(row, each));
            for (int i = 0; i < row.size(); i++) put(row.get(i), i * (each + between), y, each, high);
            y += high + between;
        }
        if (!tiles.isEmpty()) y += gap - between;
        if (wide) {
            int high = middle(width);
            put(middle, 0, y, width, high);
            y += high + gap;
        }
        List<MaterialButton> out = wide ? startTiles() : shown(exits);
        if (wide) out.addAll(endTiles());
        int beside = wide ? baseCell(width) : Math.max(cell, px(76));
        int home = width - out.size() * (beside + gap());
        int high = Math.max(baseHigh(), tallest(out, beside));
        if (!wide) high = Math.max(high, middle(home));
        int x = 0;
        // Leave, Return, Quit: Return in the middle here too.
        for (int i = 0; i < out.size(); i++) {
            if (!wide && i == Math.min(1, out.size() - 1) && out.size() > 1) {
                put(middle, x, y, home, high);
                x += home + gap();
            }
            put(out.get(i), x, y, beside, high);
            x += beside + gap();
        }
        if (!wide && out.size() < 2) put(middle, x, y, home, high);
        return y + high;
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int width = right - left;
        for (int i = 0; i < getChildCount() && i < at.length; i++) {
            View child = getChildAt(i);
            int[] where = at[i];
            if (where == null) {
                child.layout(0, 0, 0, 0);
                continue;
            }
            int x = rtl ? width - where[0] - child.getMeasuredWidth() : where[0];
            child.layout(x, where[1], x + child.getMeasuredWidth(), where[1] + child.getMeasuredHeight());
        }
    }

    /** Down from what the stream says leads back to the tile the focus came from. */
    @Override
    public void requestChildFocus(View child, View focused) {
        super.requestChildFocus(child, focused);
        if (child != pill && form == Form.ROW && child.getId() != NO_ID) pill.facts.setNextFocusDownId(child.getId());
    }

    /**
     * A trigger: to the next of the row's landmarks or the one before, which are its first tile, the ones beside Return, Return itself
     * and the first way out. False at an end.
     */
    boolean jump(boolean forward) {
        if (wide || middle == null) return false;
        List<View> order = new ArrayList<>(startTiles());
        int home = order.size();
        order.add(middle);
        order.addAll(shown(end));
        int out = order.size();
        order.addAll(shown(exits));
        View focused = getFocusedChild();
        int from = focused == null || focused == pill ? home : order.indexOf(focused);
        int[] stops = {0, home - 1, home, home + 1, out};
        View target = null;
        for (int stop : stops) {
            if (stop < 0 || stop >= order.size()) continue;
            if (forward && stop > from && target == null) target = order.get(stop);
            else if (!forward && stop < from) target = order.get(stop);
        }
        return target != null && target.requestFocus();
    }
}
