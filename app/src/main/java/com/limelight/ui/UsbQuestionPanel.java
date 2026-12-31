package com.limelight.ui;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.UsbQuestionCard.Stage;

import java.util.HashSet;
import java.util.Set;
import java.util.function.Consumer;

/**
 * The question about a USB device over a stream, which plays on around it: a view of the stream's own window that never takes the
 * focus, so a button pressed for the game answers nothing. A finger answers, and so do a remote's and a keyboard's keys
 * ({@link #key}). It stands at the foot, wholly on one side of a crease: on a half-open fold that is the half without the picture.
 */
@SuppressLint("ViewConstructor") // Made for one question, never inflated.
public final class UsbQuestionPanel extends FrameLayout {
    /** Free under it, where a cable is. The card's own foot adds to it. */
    private static final int EDGE_DP = 24;

    private final Activity activity;
    private final AdaptiveLayout layout;
    private final UsbQuestionCard card;
    private final LinearLayout body;
    private final Consumer<Rect> placed;
    private final Rect at = new Rect();
    /** The keys pressed for it and not let go yet. */
    private final Set<Integer> taken = new HashSet<>();
    private Boolean chosen;
    private int width, height;

    /** {@code placed} hears where the card stands in the window, and null once it is gone. */
    public UsbQuestionPanel(Activity activity, String device, String pc, Consumer<Boolean> answer, Consumer<Rect> placed) {
        super(activity);
        this.activity = activity;
        this.placed = placed;
        Context context = StreamGlass.themed(activity);
        int pad = context.getResources().getDimensionPixelSize(R.dimen.space_l);
        card = new UsbQuestionCard(context, pc, null, 0, answer);
        layout = AdaptiveLayout.attach(activity, activity.findViewById(android.R.id.content));
        body = new LinearLayout(context);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(pad, pad, pad, pad);
        body.setClipToPadding(false);
        body.setClipChildren(false);
        float radius = context.getResources().getDimension(R.dimen.nj_radius_panel);
        body.setBackground(GlassPanelDrawable.stream(context, new float[] {radius, radius, radius, radius, radius, radius, radius, radius}));
        // A tap beside the words must not go to the PC.
        body.setClickable(true);
        body.setFocusable(false);
        body.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        TextView title = new TextView(context);
        title.setTextAppearance(R.style.TextAppearance_Nightjar_ScreenTitle);
        title.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        title.setMaxLines(1);
        title.setEllipsize(android.text.TextUtils.TruncateAt.END);
        title.setText(device);
        ViewCompat.setAccessibilityHeading(title, true);
        LinearLayout words = new LinearLayout(context);
        words.setOrientation(LinearLayout.VERTICAL);
        words.addView(title);
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        under.topMargin = context.getResources().getDimensionPixelSize(R.dimen.space_s);
        words.addView(card.words, under);
        // In a low window the words scroll; the answers stay.
        androidx.core.widget.NestedScrollView scroll = new androidx.core.widget.NestedScrollView(context);
        scroll.setFocusable(false);
        scroll.addView(words);
        body.addView(scroll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        card.buttons.setPadding(0, pad, 0, 0);
        for (GlassButton button : new GlassButton[] {card.buttons.no, card.buttons.yes}) button.setFocusable(false);
        body.addView(card.buttons, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        addView(body);
        setClipChildren(false);
        card.show(Stage.ASK, null);
    }

    public void show(Stage stage, String why) {
        card.show(stage, why);
        // The ring does not stay on an answer that takes no more presses.
        if (stage == Stage.WORKING && Boolean.TRUE.equals(chosen)) choose(false);
    }

    public Stage stage() {
        return card.stage();
    }

    public void open() {
        ((ViewGroup) activity.getWindow().getDecorView()).addView(this,
                new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        layout.setCreaseObserver(this::reshaped);
        card.still();
    }

    public void close() {
        if (getParent() == null) return;
        layout.setCreaseObserver(null);
        ((ViewGroup) getParent()).removeView(this);
        placed.accept(null);
    }

    /**
     * A remote's or keyboard's key while it is up: the arrows choose an answer, OK and Enter press the one chosen, Back closes it
     * with nothing decided. False for a key that belongs to the game: every other one, one held since before the question came,
     * and OK with nothing chosen.
     */
    public boolean key(KeyEvent event, Runnable dismiss) {
        int code = event.getKeyCode();
        boolean ok = code == KeyEvent.KEYCODE_DPAD_CENTER || code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER;
        boolean back = code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_ESCAPE;
        if (event.getAction() == KeyEvent.ACTION_UP) {
            if (!taken.remove(code)) return false;
            if (ok) card.press(chosen);
            else if (back) dismiss.run();
            return true;
        }
        if (taken.contains(code)) return true;
        boolean arrow = switch (code) {
            case KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_TAB -> true;
            default -> false;
        };
        if (!arrow && !back && !(ok && chosen != null) || event.getRepeatCount() > 0 || !card.takes()) return false;
        taken.add(code);
        if (arrow) choose(chosen == null || !chosen);
        return true;
    }

    private void choose(boolean yes) {
        chosen = yes;
        card.buttons.yes.setChosen(yes);
        card.buttons.no.setChosen(!yes);
    }

    private void reshaped() {
        card.still();
        requestLayout();
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int wide = MeasureSpec.getSize(widthSpec), high = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(wide, high);
        if (width != 0 && (wide != width || high != height)) card.still();
        width = wide;
        height = high;
        Rect side = side(wide, high);
        float density = getResources().getDisplayMetrics().density;
        int across = Math.min(side.width(), Math.round(UsbQuestionCard.WIDTH_DP * density));
        // As high as its words, the scroll's share taken out of the measuring.
        View scroll = body.getChildAt(0);
        int inner = across - body.getPaddingLeft() - body.getPaddingRight(), free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        scroll.measure(MeasureSpec.makeMeasureSpec(inner, MeasureSpec.EXACTLY), free);
        card.buttons.measure(MeasureSpec.makeMeasureSpec(inner, MeasureSpec.EXACTLY), free);
        int tall = Math.min(side.height(), scroll.getMeasuredHeight() + card.buttons.getMeasuredHeight() + body.getPaddingTop() + body.getPaddingBottom());
        body.measure(MeasureSpec.makeMeasureSpec(across, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(tall, MeasureSpec.EXACTLY));
    }

    /** Where it may stand: the last side of the crease, clear of the system's bars, a cutout and the edges. */
    private Rect side(int wide, int high) {
        float density = getResources().getDisplayMetrics().density;
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(this);
        androidx.core.graphics.Insets clear = insets == null ? androidx.core.graphics.Insets.NONE
                : insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
        int margin = getResources().getDimensionPixelSize(R.dimen.space_l), edge = Math.round(EDGE_DP * density);
        Rect all = new Rect(0, 0, wide, high);
        Rect[] sides = layout.besideCrease(all, 0);
        Rect side = new Rect(sides[sides.length - 1]);
        // The strip at the crease is wide enough by itself.
        if (side.left == 0) side.left = Math.max(margin, clear.left);
        if (side.right == wide) side.right = wide - Math.max(margin, clear.right);
        if (side.top == 0) side.top = Math.max(margin, clear.top);
        side.bottom = high - Math.max(edge, clear.bottom);
        return side;
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        Rect side = side(r - l, b - t);
        int left = side.left + (side.width() - body.getMeasuredWidth()) / 2, top = side.bottom - body.getMeasuredHeight();
        body.layout(left, top, left + body.getMeasuredWidth(), side.bottom);
        Rect now = new Rect(left, top, left + body.getMeasuredWidth(), side.bottom);
        if (now.equals(at)) return;
        at.set(now);
        // The touch controls it moves are views of this window too, and this is their layout.
        post(() -> {
            if (getParent() != null) placed.accept(new Rect(at));
        });
    }
}
