package com.limelight.ui;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.binding.input.keyboard.PcKeyboardController;
import com.limelight.binding.input.keyboard.PcKeyboardEngine;
import com.limelight.binding.input.keyboard.PcKeyboardLayout;

import java.util.Locale;

/**
 * The full PC keyboard over the bottom of the stream: a thin header with the layout name and a close
 * button, then the keys. Touch, controller and remote all drive the same {@link PcKeyboardController}.
 * A controller or remote reaches the close button through that selection (Up from the top row), not
 * through Android's view focus, which stays on the stream so that their keys keep coming here.
 */
public final class PcKeyboardOverlay extends LinearLayout {
    private final PcKeyboardController controller;
    private final PcKeyboardView keys;
    private final GlassPanelDrawable background;
    private final TextView layoutName;
    private final ImageButton closeButton;
    private final GradientDrawable closeRing;
    private final int sizePercent;

    public PcKeyboardOverlay(Context context, String layoutPreference, int sizePercent, int opacityPercent,
                             PcKeyboardEngine.Output output, Runnable close) {
        super(context);
        this.sizePercent = sizePercent;
        float density = context.getResources().getDisplayMetrics().density;
        setOrientation(VERTICAL);
        // The stream's see-through glass, round at the top like a sheet; no blur under it while the game plays.
        float corner = 18 * density;
        // Scale the tray backdrop softer than the keys below 100% so the two dark layers do not
        // double-composite into a near-opaque background at low opacity settings (Rubylight #145).
        background = GlassPanelDrawable.hud(context, new float[] {corner, corner, corner, corner, 0, 0, 0, 0});
        background.setFillOpacity(panelOpacity(opacityPercent));
        setBackground(background);
        // Keys must not take focus from the stream or draw the system focus ring around the panel.
        setFocusable(false);
        setClickable(true);

        PcKeyboardView[] view = new PcKeyboardView[1];
        controller = new PcKeyboardController(PcKeyboardLayout.resolve(layoutPreference, Locale.getDefault()), output,
                new PcKeyboardController.Host() {
                    @Override public void close() { close.run(); }
                    @Override public void changed() {
                        if (view[0] != null) view[0].changed();
                        showCloseSelection();
                    }
                });
        keys = new PcKeyboardView(context, controller, opacityPercent);
        view[0] = keys;

        LinearLayout header = new LinearLayout(context);
        header.setOrientation(HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        int pad = Math.round(8 * density);
        header.setPadding(pad, 0, 0, 0);

        TextView title = new TextView(context);
        title.setText(R.string.pc_keyboard_title);
        title.setTextColor(androidx.core.content.ContextCompat.getColor(context, R.color.nj_color_label));
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextSize(13);
        header.addView(title, new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT));

        // Touch users switch layouts here for this stream; the setting picks the starting one.
        layoutName = new TextView(context);
        layoutName.setTextColor(androidx.core.content.ContextCompat.getColor(context, R.color.nj_color_label_secondary));
        layoutName.setTextSize(13);
        layoutName.setPadding(pad * 2, pad, pad * 2, pad);
        layoutName.setGravity(Gravity.CENTER_VERTICAL);
        layoutName.setMinHeight(context.getResources().getDimensionPixelSize(R.dimen.touch_target));
        layoutName.setOnClickListener(v -> cycleLayout());
        layoutName.setContentDescription(context.getString(R.string.pc_keyboard_layout_title));
        header.addView(layoutName, new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT));
        showLayoutName();

        View spacer = new View(context);
        header.addView(spacer, new LayoutParams(0, 1, 1f));

        closeButton = new ImageButton(context);
        closeButton.setImageResource(R.drawable.ic_close);
        closeButton.setColorFilter(Color.WHITE);
        closeButton.setBackground(null);
        closeButton.setContentDescription(context.getString(R.string.pc_keyboard_close));
        closeButton.setFocusable(false);
        closeButton.setOnClickListener(v -> close.run());
        int button = context.getResources().getDimensionPixelSize(R.dimen.touch_target);
        header.addView(closeButton, new LayoutParams(button, button));
        // The keys' focus ring, round around the X while a controller or remote has it selected.
        closeRing = new GradientDrawable();
        closeRing.setShape(GradientDrawable.OVAL);
        closeRing.setStroke(Math.max(2, Math.round(2 * density)), keys.focusRing(false));

        addView(header, new LayoutParams(LayoutParams.MATCH_PARENT,
                context.getResources().getDimensionPixelSize(R.dimen.touch_target)));
        addView(keys, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT));
    }

    static float panelOpacity(int opacityPercent) {
        float opacity = Math.max(0f, Math.min(1f, opacityPercent / 100f));
        return opacity >= 0.99f ? 1f : opacity * 0.5f;
    }

    /** Updates the tray and key transparency when the cached overlay is re-shown. */
    public void setOpacityPercent(int opacityPercent) {
        background.setFillOpacity(panelOpacity(opacityPercent));
        keys.setOpacityPercent(opacityPercent);
        invalidate();
    }

    public PcKeyboardController controller() {
        return controller;
    }

    /** Whether keys vibrate as they go down: the stream's Vibrate on press. */
    public void setHaptics(boolean haptics) {
        keys.setHaptics(haptics);
    }

    /** Everything this panel pressed on the host is let go; call when it closes or the stream loses input. */
    public void releaseInputs() {
        controller.release();
        keys.changed();
    }

    private void showCloseSelection() {
        // The controller is built before the button exists.
        if (closeButton == null) return;
        boolean selected = controller.isFocusVisible() && controller.isCloseSelected();
        closeButton.setBackground(selected ? closeRing : null);
    }

    /** Whether the close button shows the controller's or remote's selection. */
    boolean closeShownSelected() {
        return closeButton.getBackground() == closeRing;
    }

    private void cycleLayout() {
        String[] ids = PcKeyboardLayout.IDS;
        int next = 0;
        for (int i = 0; i < ids.length; i++) {
            if (ids[i].equals(controller.layout().id)) next = (i + 1) % ids.length;
        }
        controller.setLayout(PcKeyboardLayout.byId(ids[next]));
        showLayoutName();
        keys.requestLayout();
        keys.changed();
    }

    private void showLayoutName() {
        String id = controller.layout().id;
        layoutName.setText(PcKeyboardLayout.FR.equals(id) ? R.string.pc_keyboard_layout_fr
                : PcKeyboardLayout.DE.equals(id) ? R.string.pc_keyboard_layout_de
                : R.string.pc_keyboard_layout_us);
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int available = MeasureSpec.getSize(heightSpec);
        if (available > 0 && MeasureSpec.getMode(heightSpec) != MeasureSpec.UNSPECIFIED) {
            int header = getResources().getDimensionPixelSize(R.dimen.touch_target);
            keys.setHeightLimit(Math.max(1, Math.round(available * sizePercent / 100f) - header
                    - getPaddingTop() - getPaddingBottom()));
        }
        super.onMeasure(widthSpec, heightSpec);
    }
}
