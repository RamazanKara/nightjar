package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Rect;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;

import androidx.coordinatorlayout.widget.CoordinatorLayout;

import com.limelight.ui.UsbQuestionCard.Stage;

import java.util.function.Consumer;

/** The question about a USB device on the launcher's pages: one sheet, wholly on one side of a crease. */
public final class UsbQuestionSheet {
    /** Free under the buttons, the system's bar included: a cable stands at that edge. */
    private static final int FOOT_DP = 40;

    private final ActionSheet sheet;
    private AdaptiveLayout layout;
    private final UsbQuestionCard card;
    private int width, height;

    /** {@code once}: what the question says where a yes is for the next stream alone; null where it lasts. */
    public UsbQuestionSheet(Activity activity, String device, String pc, Stage first, String once, Consumer<Boolean> answer) {
        sheet = new ActionSheet(activity, device);
        Context context = sheet.getContext();
        // A TV's card stands clear of the edge already: the same margin as at its sides.
        boolean television = (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
        card = new UsbQuestionCard(context, pc, once, television ? sheet.spacing() * 3
                : Math.round(FOOT_DP * context.getResources().getDisplayMetrics().density), answer);
        LinearLayout.LayoutParams wide = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        wide.setMargins(sheet.spacing(), 0, sheet.spacing(), 0);
        sheet.addGroup().addView(card.words, wide);
        card.buttons.setPadding(sheet.spacing() * 3, sheet.spacing(), sheet.spacing() * 3, sheet.spacing() * 2);
        sheet.setFoot(card.buttons);
        sheet.setFirstAction(card.buttons.yes);
        card.show(first, null);
    }

    public void show(Stage stage, String why) {
        card.show(stage, why);
    }

    public Stage stage() {
        return card.stage();
    }

    /** Runs once it is gone, however it went. */
    public void setOnClosed(Runnable closed) {
        sheet.setOnClosed(closed);
    }

    public void dismiss() {
        sheet.dismiss();
    }

    public boolean isShowing() {
        return sheet.isShowing();
    }

    ActionSheet sheet() {
        return sheet;
    }

    public void open() {
        sheet.show();
        sheet.getBehavior().setMaxWidth(Math.round(UsbQuestionCard.WIDTH_DP * sheet.getContext().getResources().getDisplayMetrics().density));
        layout = sheet.layout();
        layout.setCreaseObserver(this::reshaped);
        card.still();
        sheet.getWindow().getDecorView().addOnLayoutChangeListener((view, l, t, r, b, ol, ot, or, ob) -> {
            if (r - l == width && b - t == height) return;
            boolean first = width == 0;
            width = r - l;
            height = b - t;
            if (first) place();
            else reshaped();
        });
        place();
    }

    private void reshaped() {
        card.still();
        place();
    }

    /** Wholly below the crease, or wholly beside it. */
    private void place() {
        View panel = sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet);
        if (panel == null || width == 0) return;
        Rect[] sides = layout.besideCrease(new Rect(0, 0, width, height), 0);
        Rect side = sides[sides.length - 1];
        CoordinatorLayout.LayoutParams at = (CoordinatorLayout.LayoutParams) panel.getLayoutParams();
        at.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        at.leftMargin = side.left;
        at.rightMargin = width - side.right;
        sheet.getBehavior().setMaxHeight(height - side.top);
        panel.setLayoutParams(at);
        panel.post(panel::requestLayout);
    }
}
