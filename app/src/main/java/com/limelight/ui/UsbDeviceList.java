package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.binding.usb.UsbTable;
import com.limelight.binding.usb.UsbTable.Weight;
import com.limelight.nativeapi.UsbHostState;

import java.util.List;

/**
 * USB devices plugged in here, as desktop Nightjar's {@code usb_devices.rs} lists them: an icon, a name with one state line, one action
 * column as wide as the longest action word, and "…" for the rest. Every row has the same columns and the same height.
 */
public final class UsbDeviceList extends RowGroup {
    /**
     * The least the words keep beside the action, at the usual text size. With less the action goes under them, for every row of
     * the list alike. Desktop Nightjar has the same number.
     */
    static final int WORDS_LEAST_DP = 120;

    /** What a row's one button does. {@code USE} also tries again: the state line says why it failed. */
    public enum Press {
        USE(R.string.usb_use), GIVE_BACK(R.string.usb_give_back), KEEP(R.string.usb_keep_here), SET_UP(R.string.usb_setup_action);

        final int words;

        Press(int words) {
            this.words = words;
        }
    }

    /** One row. {@code press} is null where nothing is to be done, {@code more} whether "…" has anything to say. */
    public record Line(int icon, String name, String state, Weight weight, Press press, boolean more) {
        /** Without its button, while the PC takes no devices. */
        public Line without() {
            return new Line(icon, name, state, weight, null, more);
        }
    }

    public interface Listener {
        void press(int index, Press press);

        void more(int index);
    }

    /** The row of a device, as desktop Nightjar's {@code usb_devices::line}; {@code why} is what it waits for or what went wrong. */
    public static Line line(Context context, UsbTable.Row row, String why) {
        String state = switch (row.state) {
            case COMES_ALONG -> context.getString(R.string.usb_comes_along);
            case COMES_ONCE -> context.getString(R.string.usb_comes_once);
            case STAYS_HERE -> context.getString(R.string.usb_stays_here);
            case IN_STREAM -> context.getString(R.string.usb_in_stream);
            case ON_ITS_WAY -> context.getString(R.string.usb_on_its_way);
            case ON_PC -> context.getString(R.string.usb_on_pc);
            case WAITING, FAILED -> why != null ? why : context.getString(R.string.usb_failed_state);
        };
        return new Line(icon(row.kind), row.name, state, row.weight, row.act == null ? null : switch (row.act) {
            case USE -> Press.USE;
            case GIVE_BACK -> Press.GIVE_BACK;
            case KEEP -> Press.KEEP;
        }, true);
    }

    /** What a PC says about itself first in the list while it takes no USB devices yet, as desktop Nightjar's {@code pc_line}. */
    public static Line pcLine(Context context, String pc, UsbHostState state) {
        if (state == null) return null;
        int says = switch (state) {
            case READY, UNKNOWN -> 0;
            case NEEDS_SETUP -> R.string.usb_needs_one_step;
            case SETTING_UP, NEEDS_RESTART, NEEDS_ADMINISTRATOR -> state.waitsFor;
            case OFF -> R.string.usb_off_on_pc;
            case NOT_ALLOWED -> R.string.usb_not_allowed;
        };
        if (says == 0) return null;
        return new Line(R.drawable.ic_monitor, pc, context.getString(says), state == UsbHostState.SETTING_UP ? Weight.QUIET : Weight.WARN,
                state == UsbHostState.NEEDS_SETUP ? Press.SET_UP : null, false);
    }

    private static int icon(UsbTable.Kind kind) {
        return switch (kind) {
            case WHEEL, PEDALS -> R.drawable.ic_usb_wheel;
            case STICK, THROTTLE -> R.drawable.ic_usb_stick;
            case TABLET -> R.drawable.ic_edit;
            case SECURITY_KEY -> R.drawable.ic_usb_key;
            case DRIVE -> R.drawable.ic_usb_drive;
            case CAMERA -> R.drawable.ic_camera;
            case SOUND -> R.drawable.ic_speaker;
            case CONTROLLER -> R.drawable.ic_gamepad;
            case KEYBOARD -> R.drawable.ic_keyboard;
            case MOUSE -> R.drawable.ic_usb_mouse;
            case RECEIVER, NETWORK, HUB, OTHER -> R.drawable.ic_usb;
        };
    }

    private final int icon, gap, pad, line, touch, actWidth, wordsLeast;
    /** The action stands under the words. */
    private boolean under;

    public UsbDeviceList(Context context) {
        this(context, null);
    }

    public UsbDeviceList(Context context, AttributeSet attrs) {
        super(context, attrs);
        Resources res = getResources();
        icon = res.getDimensionPixelSize(R.dimen.space_xl);
        gap = res.getDimensionPixelSize(R.dimen.space_m);
        pad = res.getDimensionPixelSize(R.dimen.row_padding);
        line = res.getDimensionPixelSize(R.dimen.settings_line_height);
        touch = res.getDimensionPixelSize(R.dimen.touch_target);
        wordsLeast = Math.round(WORDS_LEAST_DP * res.getDisplayMetrics().density * res.getConfiguration().fontScale);
        GlassButton button = button(null);
        int widest = 0;
        for (Press press : Press.values()) {
            button.setText(press.words);
            button.measure(0, 0);
            widest = Math.max(widest, button.getMeasuredWidth());
        }
        actWidth = widest;
        setSeparatorStart(pad + icon + gap);
    }

    private GlassButton button(ViewGroup parent) {
        GlassButton button = (GlassButton) LayoutInflater.from(getContext()).inflate(R.layout.settings_button, parent == null ? this : parent, false);
        button.setMaxLines(1);
        return button;
    }

    /** The rows anew. The focus stays in its row and column. */
    public void show(List<Line> lines, Listener listener) {
        int focused = focused();
        boolean onMore = focused >= 0 && row(focused).more != null && row(focused).more.isFocused();
        removeAllViews();
        for (int i = 0; i < lines.size(); i++) addView(new Row(getContext(), lines.get(i), i, listener));
        if (focused < 0 || lines.isEmpty()) return;
        Row row = row(Math.min(focused, lines.size() - 1));
        View next = onMore || row.action == null ? row.more : row.action;
        if (next != null) next.requestFocus();
    }

    /** The row whose rest stands beside the list; -1 for none. */
    public void choose(int index) {
        for (int i = 0; i < getChildCount(); i++) getChildAt(i).setSelected(i == index);
    }

    public Row row(int index) {
        return (Row) getChildAt(index);
    }

    /** The row that has the focus, or -1. */
    public int focused() {
        for (int i = 0; i < getChildCount(); i++) if (getChildAt(i).hasFocus()) return i;
        return -1;
    }

    public boolean under() {
        return under;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        int start = pad + icon + gap, end = pad + icon + (touch - icon) / 2;
        int beside = width - start - gap - actWidth - end;
        boolean acts = false;
        for (int i = 0; i < getChildCount(); i++) acts |= row(i).action != null;
        under = acts && beside < wordsLeast;
        // Beside the words an action keeps its focus ring's room to the lines, on a TV with its lower rows too.
        // Without an action its room is the words'. Where the actions stand under the words, a row without one ends after its words
        // instead of leaving a hole; otherwise all are as high.
        int least = acts && !under ? Math.max(line, touch + 2 * getResources().getDimensionPixelSize(R.dimen.space_s)) : line;
        int[] height = {least, line};
        for (int i = 0; i < getChildCount(); i++) {
            Row row = row(i);
            int kind = under && row.action == null ? 1 : 0;
            height[kind] = Math.max(height[kind], row.natural(under || row.action == null ? width - start - end : beside));
        }
        for (int i = 0; i < getChildCount(); i++) row(i).height = height[under && row(i).action == null ? 1 : 0];
        super.onMeasure(widthSpec, heightSpec);
    }

    /** Icon, name over state, the action, "…". */
    public final class Row extends ViewGroup {
        public final ImageView mark;
        public final TextView name, state;
        /** Null where nothing is to be done. */
        public final GlassButton action;
        /** Null where "…" has nothing to say. */
        public final ImageButton more;
        private int height;

        Row(Context context, Line line, int index, Listener listener) {
            super(context);
            setClipChildren(false);
            setClipToPadding(false);
            setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.ROW, getResources().getDimension(R.dimen.nj_radius_control)));
            int ink = color(com.google.android.material.R.attr.colorOnSurface), muted = color(com.google.android.material.R.attr.colorOnSurfaceVariant);
            mark = new ImageView(context);
            mark.setImageResource(line.icon);
            mark.setImageTintList(ColorStateList.valueOf(ink));
            addView(mark);
            name = text(R.style.TextAppearance_Nightjar_RowName, ink, line.name);
            state = text(R.style.TextAppearance_Nightjar_Supporting, switch (line.weight) {
                case QUIET -> muted;
                case FULL -> ink;
                case WARN -> color(R.attr.glassWarn);
            }, line.state);
            if (line.press == null) {
                action = null;
            } else {
                action = button(this);
                action.setText(line.press.words);
                action.setContentDescription(getContext().getString(line.press.words) + ", " + line.name);
                action.setOnClickListener(view -> listener.press(index, line.press));
                addView(action);
            }
            if (!line.more) {
                more = null;
                return;
            }
            more = new androidx.appcompat.widget.AppCompatImageButton(context, null, 0);
            more.setImageResource(R.drawable.ic_more_horiz);
            more.setImageTintList(ColorStateList.valueOf(muted));
            more.setScaleType(ImageView.ScaleType.CENTER);
            more.setBackgroundResource(R.drawable.button_quiet);
            more.setContentDescription(getContext().getString(R.string.usb_more, line.name));
            more.setOnClickListener(view -> listener.more(index));
            addView(more);
        }

        private int color(int attr) {
            return MaterialColors.getColor(getContext(), attr, 0);
        }

        private TextView text(int style, int ink, CharSequence words) {
            TextView view = new TextView(getContext());
            view.setTextAppearance(style);
            view.setTextColor(ink);
            view.setText(words);
            view.setMaxLines(2);
            view.setEllipsize(TextUtils.TruncateAt.END);
            addView(view);
            return view;
        }

        /** How high the row stands with this much width for its words. */
        int natural(int words) {
            int spec = MeasureSpec.makeMeasureSpec(words, MeasureSpec.AT_MOST), free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
            name.measure(spec, free);
            state.measure(spec, free);
            int margin = getResources().getDimensionPixelSize(R.dimen.settings_line_padding);
            return 2 * margin + textHeight() + (under && action != null ? gap + touch : 0);
        }

        private int textHeight() {
            return name.getMeasuredHeight() + getResources().getDimensionPixelSize(R.dimen.settings_line_gap) + state.getMeasuredHeight();
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            mark.measure(exactly(icon), exactly(icon));
            if (action != null) action.measure(exactly(actWidth), exactly(touch));
            if (more != null) more.measure(exactly(touch), exactly(touch));
            setMeasuredDimension(MeasureSpec.getSize(widthSpec), height);
        }

        private int exactly(int size) {
            return MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY);
        }

        @Override
        protected void onLayout(boolean changed, int l, int t, int r, int b) {
            int width = r - l, words = textHeight();
            int block = words + (under && action != null ? gap + touch : 0);
            int top = (b - t - block) / 2, middle = top + words / 2, start = pad + icon + gap;
            put(mark, pad, middle - icon / 2, width);
            put(name, start, top, width);
            put(state, start, top + words - state.getMeasuredHeight(), width);
            int moreAt = width - pad - icon - (touch - icon) / 2;
            if (more != null) put(more, moreAt, middle - touch / 2, width);
            if (action != null) put(action, under ? start : moreAt - actWidth, under ? top + words + gap : middle - touch / 2, width);
        }

        private void put(View view, int x, int y, int width) {
            int left = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? width - x - view.getMeasuredWidth() : x;
            view.layout(left, y, left + view.getMeasuredWidth(), y + view.getMeasuredHeight());
        }
    }
}
