package com.limelight.console;

import android.content.Context;
import android.graphics.Canvas;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.core.widget.TextViewCompat;

import com.limelight.R;
import com.limelight.ui.GlassButton;
import com.limelight.ui.PageMetrics;

/**
 * What Home or one PC's library shows without games: the PC's name where a game's title would stand, what is wrong and the action
 * that helps, in ruby. It is only as high as its words and scrolls when large type needs more room than the window has.
 */
public final class LibraryRecovery extends ScrollView {
    private static final int WORDS_DP = 480, UNDER_PHONE_ROW_DP = 24, UNDER_BAR_DP = 16;
    private final PageMetrics metrics;
    private GlassButton primary, pcs, add, check;
    private TextView title, status, hint;
    private int offlineHint = R.string.console_pc_off_body;

    public LibraryRecovery(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
    }

    @Override protected void onFinishInflate() {
        super.onFinishInflate();
        primary = findViewById(R.id.library_retry);
        pcs = findViewById(R.id.console_empty_hosts);
        add = findViewById(R.id.console_empty_add);
        check = findViewById(R.id.library_check_again);
        title = findViewById(R.id.console_empty_title);
        status = findViewById(R.id.app_list_status);
        hint = findViewById(R.id.console_empty_body);
        TextViewCompat.setTextAppearance(title, GameStage.titleStyle(metrics));
        for (View action : new View[] {pcs, add, check}) {
            ((ViewGroup.MarginLayoutParams) action.getLayoutParams()).setMarginStart(PageMetrics.actionGap(getContext()));
        }
        status.setMaxWidth(metrics.px(WORDS_DP));
        hint.setMaxWidth(metrics.px(WORDS_DP));
        int margin = metrics.marginPx();
        getChildAt(0).setPadding(margin, metrics.px(metrics.phone() ? UNDER_PHONE_ROW_DP : UNDER_BAR_DP), margin, metrics.px(24));
    }

    @Override protected void dispatchDraw(Canvas canvas) {
        // The content leaves room for focus rings. Scrolled, it stops at the two bars.
        int save = canvas.save();
        canvas.clipRect(0, getScrollY(), getWidth(), getScrollY() + getHeight());
        super.dispatchDraw(canvas);
        canvas.restoreToCount(save);
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        // A phone's main action is as wide as the page, the others stand under it.
        if (metrics.phone()) {
            View content = getChildAt(0), first = firstAction();
            int wide = MeasureSpec.getSize(widthSpec) - content.getPaddingLeft() - content.getPaddingRight();
            for (View action : new View[] {primary, pcs}) {
                action.getLayoutParams().width = action == first ? wide : ViewGroup.LayoutParams.WRAP_CONTENT;
            }
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    /** The window's insets and the frame's bars. The page's own margins are inside. */
    public void place(int left, int top, int right, int bottom) {
        View container = (View) getParent();
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) container.getLayoutParams();
        if (params.leftMargin == left && params.topMargin == top
                && params.rightMargin == right && params.bottomMargin == bottom) return;
        params.setMargins(left, top, right, bottom);
        container.setLayoutParams(params);
    }

    /** What to do about a PC that is offline, for the next {@link #bind}: Away.adviceText from another network. */
    public void setOfflineHint(int text) {
        offlineHint = text;
    }

    /** The label always describes the action attached to this PC and this state. */
    public void bind(String name, int message, int action, OnClickListener onAction,
                     OnClickListener openPcs, OnClickListener addPc) {
        boolean noPc = message == R.string.console_empty_body;
        boolean offline = message == R.string.console_pc_off_body;
        String heading = noPc ? getContext().getString(R.string.console_empty_title)
                : name == null || name.trim().isEmpty() ? getContext().getString(R.string.console_section_library) : name;
        if (!heading.contentEquals(title.getText())) {
            title.setText(heading);
            scrollTo(0, 0);
        }
        label(status, offline ? R.string.console_pc_off_title : message);
        if (message == R.string.library_nobody_playing) {
            hint.setVisibility(VISIBLE);
            String next = getContext().getString(R.string.library_nobody_playing_hint, heading);
            if (!next.contentEquals(hint.getText())) hint.setText(next);
        } else {
            label(hint, offline ? offlineHint
                    : message == R.string.library_no_apps ? R.string.library_empty_hint : 0);
        }
        label(primary, action);
        primary.setOnClickListener(onAction);
        primary.setIconResource(action == R.string.console_empty_wake_pc ? R.drawable.ic_glass_power
                : action == R.string.library_open ? R.drawable.ic_gamepad
                : action == R.string.library_show_hidden ? R.drawable.ic_visibility
                : action == R.string.library_clear_search ? R.drawable.ic_close : R.drawable.ic_refresh);
        // A PC that answers and has no games needs games, not another page of PCs.
        pcs.setVisibility(openPcs == null || message == R.string.library_no_apps && action != 0 ? GONE : VISIBLE);
        pcs.setOnClickListener(openPcs);
        pcs.setMoon(noPc);
        add.setVisibility(addPc == null ? GONE : VISIBLE);
        add.setOnClickListener(addPc);
        if (action != R.string.console_empty_wake_pc) offerCheck(null);
    }

    /** A PC may already be starting. Checking reachability never sends a wake packet. */
    public void offerCheck(OnClickListener onCheck) {
        check.setVisibility(onCheck == null ? GONE : VISIBLE);
        check.setOnClickListener(onCheck);
    }

    private static void label(TextView view, int text) {
        view.setVisibility(text == 0 ? GONE : VISIBLE);
        if (text == 0) return;
        String next = view.getContext().getString(text);
        if (!next.contentEquals(view.getText())) view.setText(next);
    }

    public View firstAction() {
        return primary.getVisibility() == VISIBLE ? primary : pcs;
    }
}
