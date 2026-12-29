package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.view.View;
import android.view.ViewGroup;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

/**
 * The stream menu's grid, compact like desktop Nightjar's: tiles in equal columns, every tile in a row as tall as
 * the tallest. As many columns as fit while each tile stays wide enough for its label (six at most on a handheld,
 * four on a TV), at least two.
 */
public class TileGrid extends ViewGroup {
    private final int gap;
    private final int maxColumns;
    private final int minTile;
    private int columns = 4;

    /** {@code maxColumns} tiles to a row while each stays at least {@code minTileDp} wide at this font size. */
    public TileGrid(Context context, int gap, int maxColumns, int minTileDp) {
        super(context);
        setChildrenDrawingOrderEnabled(true);
        this.gap = gap;
        this.maxColumns = maxColumns;
        float scale = context.getResources().getConfiguration().fontScale;
        minTile = Math.round(minTileDp * Math.max(1f, scale) * context.getResources().getDisplayMetrics().density);
    }

    /** For a grid that lays its tiles out itself ({@link ControlCenterLine}). */
    final void setColumns(int columns) {
        this.columns = columns;
    }

    /** The gap between tiles, in pixels. */
    public int gap() {
        return gap;
    }

    /** How many tiles share a row now. */
    public int columns() {
        return columns;
    }

    /** How many tiles share a row {@code room} pixels wide. */
    final int columnsFor(int room) {
        int fit = maxColumns;
        while (fit > 2 && (room - gap * (fit - 1)) / fit < minTile) fit--;
        return fit;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        int room = width - getPaddingLeft() - getPaddingRight();
        columns = columnsFor(room);
        int columnWidth = Math.max(0, (room - gap * (columns - 1)) / columns);
        int count = getChildCount();
        int height = getPaddingTop() + getPaddingBottom();
        for (int start = 0; start < count; start += columns) {
            // Only the two-column Control Center uses a full-width final action. The compact
            // shortcut editor and keyboard grids keep a uniform key size on every row.
            int tile = maxColumns == 2 && count - start == 1 ? Math.max(0, room) : columnWidth;
            int tallest = 0;
            for (int i = start; i < Math.min(count, start + columns); i++) {
                View child = getChildAt(i);
                child.measure(MeasureSpec.makeMeasureSpec(tile, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
                tallest = Math.max(tallest, Math.max(child.getMeasuredHeight(), child.getMinimumHeight()));
            }
            for (int i = start; i < Math.min(count, start + columns); i++) {
                getChildAt(i).measure(MeasureSpec.makeMeasureSpec(tile, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(tallest, MeasureSpec.EXACTLY));
            }
            height += tallest + (start > 0 ? gap : 0);
        }
        setMeasuredDimension(width, height);
    }

    /** The focused tile last: its ring lies over its neighbours. */
    @Override
    protected int getChildDrawingOrder(int count, int position) {
        View focused = getFocusedChild();
        int at = focused == null ? -1 : indexOfChild(focused);
        if (at < 0 || position < at) return position;
        return position == count - 1 ? at : position + 1;
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int y = getPaddingTop();
        int count = getChildCount();
        for (int start = 0; start < count; start += columns) {
            int tallest = 0;
            for (int i = start; i < Math.min(count, start + columns); i++) {
                View child = getChildAt(i);
                int x = (i - start) * (child.getMeasuredWidth() + gap);
                int childLeft = rtl ? right - left - getPaddingRight() - x - child.getMeasuredWidth() : getPaddingLeft() + x;
                child.layout(childLeft, y, childLeft + child.getMeasuredWidth(), y + child.getMeasuredHeight());
                tallest = Math.max(tallest, child.getMeasuredHeight());
            }
            y += tallest + gap;
        }
    }

    /** Whether every word of it is at most this wide. */
    static boolean wordsFit(android.text.TextPaint paint, CharSequence text, float room) {
        for (String word : text.toString().split("\\s+")) if (paint.measureText(word) > room) return false;
        return true;
    }

    /**
     * A tile. In the Control Center its icon stands before its name and its state ({@link #setCard}); elsewhere the icon stands over a
     * label of up to two lines. The controller button that runs it stands at the end of a Control Center's tile and of a way out under
     * the pages; a tile too narrow for its name beside it has it under the icon. On the first page and among the modules the icon stands over
     * the words and the button in the corner ({@link #setStacked}). On, it takes the selected fill and its ink; focused, the app's ring.
     */
    public static final class Tile extends MaterialButton {
        private static final float[] NAME_STEPS = {1f, .933f, .867f};
        /** Stacked: beside the words, and between them and the icon. */
        private static final int STACK_SIDE_DP = 2, STACK_GAP_DP = 3;
        private final KeyCap key;
        private final float dp;
        // A remote has no Y or RB: the keys only show while a controller is there to press them.
        private boolean capShown = true;
        private String hotkey;
        private boolean isSwitch;
        private boolean card, hotkeyAtEnd, keyUnder;
        private android.graphics.drawable.Drawable cardIcon;
        private android.content.res.ColorStateList cardTint;
        private int iconSize, side, iconGap;
        private float nameSize, leastName;
        private boolean stacked, stateShown = true;
        private int above;
        private CharSequence label, state, said;

        public Tile(Context context) {
            this(context, com.google.android.material.R.attr.materialButtonOutlinedStyle);
        }

        Tile(Context context, int style) {
            super(context, null, style);
            dp = context.getResources().getDisplayMetrics().density;
            key = new KeyCap(context);
        }

        /** The controller button that runs it, {@code "Y"}, or null. */
        public void setHotkey(String hotkey) {
            this.hotkey = hotkey;
            if (card) pad();
            invalidate();
        }

        /** A way out has the button at its end, in the middle of its height; a tile whose icon stands over its label has it in the corner. */
        public void setHotkeyAtEnd(boolean atEnd) {
            hotkeyAtEnd = atEnd;
            invalidate();
        }

        /** A tile of the Control Center: its icon before its words. {@code least} is the smallest its name may get to keep a word whole. */
        void setCard(int iconRes, android.content.res.ColorStateList tint, int iconSize, int side, int iconGap, float least) {
            card = true;
            super.setIcon(null);
            cardTint = tint;
            nameSize = getTextSize();
            leastName = least;
            this.iconSize = iconSize;
            this.side = side;
            this.iconGap = iconGap;
            setIconResource(iconRes);
            pad();
        }

        private void pad() {
            if (stacked) {
                int beside = Math.round(STACK_SIDE_DP * dp);
                setPaddingRelative(beside, above + iconSize + Math.round(STACK_GAP_DP * dp), beside, above);
                return;
            }
            int above = Math.round(6 * dp);
            // The words end before the key, as before the tile's edge.
            setPaddingRelative(side + iconSize + iconGap, above, side + (keyUnder ? 0 : keyRoom()), above);
        }

        /** The icon over the words, both in the middle, with this much over and under them; the button stands in the corner. */
        void setStacked(int iconSize, int above) {
            if (stacked && this.iconSize == iconSize && this.above == above) return;
            stacked = true;
            this.iconSize = iconSize;
            this.above = above;
            setGravity(android.view.Gravity.CENTER);
            setTextAlignment(TEXT_ALIGNMENT_CENTER);
            pad();
            requestLayout();
            invalidate();
        }

        /** The largest size of a stacked tile's name at which none of its words is wider than this cell, or 0. */
        float wholeAt(int cell) {
            return nameSize(cell - 2 * Math.round(STACK_SIDE_DP * dp));
        }

        /** The names of tiles standing together have one size. 0 is the smallest, where a longer word breaks at a syllable. */
        void setNameSize(float size) {
            boolean whole = size > 0f;
            float now = whole ? size : Math.max(leastName, nameSize * NAME_STEPS[NAME_STEPS.length - 1]);
            int frequency = whole ? android.text.Layout.HYPHENATION_FREQUENCY_NONE : android.text.Layout.HYPHENATION_FREQUENCY_FULL;
            if (getHyphenationFrequency() != frequency) setHyphenationFrequency(frequency);
            if (Math.abs(now - getTextSize()) > .1f) setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, now);
        }

        /** What {@link ControlCenterCards#write} puts on it: its name and, where there is room for it, its state. */
        void setWords(CharSequence label, CharSequence state) {
            this.label = label;
            this.state = state;
        }

        CharSequence label() {
            return label;
        }

        /** What a screen reader calls it where that is not the name it shows: Mute audio for Sound. */
        void setSaid(CharSequence said) {
            this.said = said;
            if (label != null) ControlCenterCards.write(this, label, state);
        }

        CharSequence said() {
            return said != null ? said : label;
        }

        /** Its state in words; a tile without the room for it still says it with its fill and to a screen reader. */
        CharSequence state() {
            return state;
        }

        void setStateShown(boolean shown) {
            if (stateShown == shown) return;
            stateShown = shown;
            if (label != null) ControlCenterCards.write(this, label, state);
        }

        boolean stateShown() {
            return stateShown;
        }

        private int keyRoom() {
            return hotkey != null && capShown ? Math.round(key.width(hotkey) + 8 * dp) : 0;
        }

        /** The size at which no word of a tile's name is wider than {@code room}, or 0. */
        private float nameSize(float room) {
            for (float step : NAME_STEPS) {
                float size = Math.max(leastName, nameSize * step);
                if (wordsFit(size, room)) return size;
            }
            return 0f;
        }

        /** The height and the icon for a window as tall as it is now. */
        void fit(int height, int iconSize) {
            setMinHeight(height);
            setMinimumHeight(height);
            if (this.iconSize == iconSize) return;
            this.iconSize = iconSize;
            pad();
            requestLayout();
            invalidate();
        }

        boolean isCard() {
            return card;
        }

        void setCardTint(android.content.res.ColorStateList tint) {
            cardTint = tint;
            invalidate();
        }

        @Override
        public void setIconResource(int iconResourceId) {
            if (!card) {
                super.setIconResource(iconResourceId);
                return;
            }
            android.graphics.drawable.Drawable raw = androidx.appcompat.content.res.AppCompatResources.getDrawable(getContext(), iconResourceId);
            cardIcon = raw == null ? null : raw.mutate();
            invalidate();
        }

        @Override
        public android.graphics.drawable.Drawable getIcon() {
            return cardIcon != null ? cardIcon : super.getIcon();
        }

        private boolean wordsFit(float size, float room) {
            CharSequence text = getText();
            int end = text.toString().indexOf('\n');
            android.text.TextPaint paint = new android.text.TextPaint(getPaint());
            paint.setTextSize(size);
            return TileGrid.wordsFit(paint, text.subSequence(0, end < 0 ? text.length() : end), room);
        }

        /** Whether the button is shown; it works either way. */
        void setCapShown(boolean shown) {
            if (capShown == shown) return;
            capShown = shown;
            if (card) pad();
            // Said with its button from the moment one is there to press.
            if (label != null) ControlCenterCards.write(this, label, state);
            if (!card && hotkeyAtEnd && hotkey != null) {
                int spacing = Math.round(8 * dp);
                setPaddingRelative(getPaddingStart(), getPaddingTop(), shown ? spacing * 5 : spacing * 3 / 2, getPaddingBottom());
                requestLayout();
            }
            invalidate();
        }

        boolean capShown() {
            return capShown;
        }

        public String hotkey() {
            return hotkey;
        }

        // MaterialButton drops a change of checkable once a background of the app's own replaces its shape.
        @Override
        public void setCheckable(boolean checkable) {
            isSwitch = checkable;
            refreshDrawableState();
        }

        @Override
        public boolean isCheckable() {
            return isSwitch;
        }

        /** A switch's state, or null for an action. A switch flips {@code isChecked()} on click before its listener runs. */
        public void setOn(Boolean on) {
            setCheckable(on != null);
            setChecked(Boolean.TRUE.equals(on));
            invalidate();
        }

        /**
         * A word wider than the tile (Bildschirmtasten) first makes the name a little smaller, and breaks at a syllable only when that
         * is not enough. PC commands wraps between its words and not inside one.
         */
        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            // Stacked, the names' size is chosen for all of them together (setNameSize).
            if (!stacked && MeasureSpec.getMode(widthSpec) != MeasureSpec.UNSPECIFIED) {
                boolean fits;
                if (card) {
                    float room = MeasureSpec.getSize(widthSpec) - 2 * side - iconSize - iconGap;
                    float size = nameSize(room - keyRoom());
                    boolean under = size == 0f && keyRoom() > 0;
                    if (under != keyUnder) {
                        keyUnder = under;
                        pad();
                    }
                    if (under) size = nameSize(room);
                    fits = size > 0f;
                    if (!fits) size = Math.max(leastName, nameSize * NAME_STEPS[NAME_STEPS.length - 1]);
                    if (size != getTextSize()) setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, size);
                } else {
                    fits = wordsFit(getTextSize(), MeasureSpec.getSize(widthSpec) - getCompoundPaddingLeft() - getCompoundPaddingRight());
                }
                int frequency = fits ? android.text.Layout.HYPHENATION_FREQUENCY_NONE : android.text.Layout.HYPHENATION_FREQUENCY_FULL;
                if (getHyphenationFrequency() != frequency) setHyphenationFrequency(frequency);
            }
            super.onMeasure(widthSpec, heightSpec);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
            boolean cap = hotkey != null && capShown;
            int alpha = isEnabled() ? 255 : 102;
            if (!card) {
                if (!cap) return;
                float in = 10 * dp + key.width(hotkey) / 2f;
                key.draw(canvas, hotkey, rtl ? in : getWidth() - in, hotkeyAtEnd ? getHeight() / 2f : 8 * dp + key.height() / 2f, alpha);
                return;
            }
            float middle = stacked ? getWidth() / 2f : side + iconSize / 2f;
            if (rtl && !stacked) middle = getWidth() - middle;
            float below = cap && keyUnder ? 4 * dp + key.height() : 0f;
            int top = Math.round((getHeight() - iconSize - below) / 2f);
            if (stacked) {
                // Right over the words, which stand in the middle of what the icon's own room leaves them.
                int words = getLayout() == null ? 0 : getLayout().getHeight();
                top = Math.max(0, getPaddingTop() + (getHeight() - getPaddingTop() - getPaddingBottom() - words) / 2
                        - Math.round(STACK_GAP_DP * dp) - iconSize);
            }
            if (cardIcon != null) {
                int left = Math.round(middle - iconSize / 2f);
                if (cardTint != null) cardIcon.setTint(cardTint.getColorForState(getDrawableState(), getCurrentTextColor()));
                cardIcon.setAlpha(alpha);
                cardIcon.setBounds(left, top, left + iconSize, top + iconSize);
                cardIcon.draw(canvas);
            }
            if (!cap) return;
            if (stacked) {
                float corner = STACK_SIDE_DP * dp, half = key.width(hotkey) / 2f;
                key.draw(canvas, hotkey, rtl ? corner + half : getWidth() - corner - half, corner + key.height() / 2f, alpha);
                return;
            }
            float in = side + key.width(hotkey) / 2f;
            if (keyUnder) key.draw(canvas, hotkey, middle, top + iconSize + below - key.height() / 2f, alpha);
            else key.draw(canvas, hotkey, rtl ? in : getWidth() - in, getHeight() / 2f, alpha);
        }
    }
}
