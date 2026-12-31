package com.limelight.ui;

import android.content.Context;
import android.content.DialogInterface;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ListView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.limelight.R;

/**
 * The app's dialogs: the floating panel, one ruby action, and the same Back/B/Escape navigation as the action sheets. All of them
 * come from here, so they are one look on every form.
 */
public final class NavigationDialogBuilder extends MaterialAlertDialogBuilder {
    private DialogInterface.OnKeyListener keyListener;
    private boolean startOnCancel;
    private boolean ownSurface;
    private final boolean overStream;

    public NavigationDialogBuilder(Context context) {
        super(context);
        // Over a stream, the stream menu's glass: StreamGlass.show puts a blur under it where the device affords one.
        overStream = StreamGlass.overStream(getContext());
        setBackground(overStream ? GlassPanelDrawable.menu(getContext(), false) : GlassPanelDrawable.dialog(getContext()));
    }

    /** For a confirmation that ends or loses something: a pad's or a remote's first press is Cancel, not the moon. */
    public NavigationDialogBuilder startOnCancel() {
        startOnCancel = true;
        return this;
    }

    /**
     * For a dialog that is a task of its own (a pairing PIN): it stands on the stage instead of over the page, so its panel never
     * covers the page's heading or a card's edge. Over a stream it stays as any dialog there.
     */
    public NavigationDialogBuilder ownSurface() {
        ownSurface = true;
        return this;
    }

    @Override
    public MaterialAlertDialogBuilder setOnKeyListener(DialogInterface.OnKeyListener listener) {
        keyListener = listener;
        return super.setOnKeyListener(listener);
    }

    @Override
    public AlertDialog create() {
        AlertDialog dialog = super.create();
        // The platform's selector is a grey block, which is no focus language of ours.
        ListView list = dialog.getListView();
        if (list != null) {
            list.setSelector(R.drawable.dialog_row_focus);
            // A choice is felt like a switch, wherever the app offers one.
            android.widget.AdapterView.OnItemClickListener chosen = list.getOnItemClickListener();
            if (chosen != null && list.getChoiceMode() != ListView.CHOICE_MODE_NONE) {
                list.setOnItemClickListener((parent, row, position, id) -> {
                    Haptics.feedback(parent, Haptics.Event.TOGGLE);
                    chosen.onItemClick(parent, row, position, id);
                });
            }
            // The ring stands around a row: the first and the last one's was cut off at the list's edge (nightjar#445).
            int ring = PageMetrics.ringReach(getContext());
            list.setPadding(list.getPaddingLeft(), Math.max(list.getPaddingTop(), ring),
                    list.getPaddingRight(), Math.max(list.getPaddingBottom(), ring));
            list.setClipToPadding(false);
            // The dialog scrolls to the chosen entry as it opens. A list only learns its padding by being measured, so without
            // this that entry stood flush with the list's edge.
            list.measure(View.MeasureSpec.UNSPECIFIED, View.MeasureSpec.UNSPECIFIED);
            if (list.getParent() instanceof ViewGroup) {
                ViewGroup contentPanel = (ViewGroup) list.getParent();
                contentPanel.setClipChildren(true);
                contentPanel.setClipToPadding(true);
            }
        }
        boolean onStage = ownSurface && !overStream;
        if (dialog.getWindow() != null) {
            if (!overStream) {
                dialog.getWindow().setWindowAnimations(Motion.canAnimate(getContext()) ? R.style.TvSheetAnimation : 0);
            }
            // Over a stream the game stays in view around the glass, as around the stream menu; on its own surface the stage
            // is all there is behind it, as around the PIN lock.
            if (overStream || onStage) dialog.getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            else dialog.getWindow().setDimAmount(GlassPanelDrawable.dialogBackdropDim(getContext()));
        }
        // On a page, the page blurs behind the dialog where this device affords it; never over a stream, and not under a stage
        // that hides it.
        if (onStage) DialogStage.under(dialog);
        else PageBlur.behind(dialog);
        // Builds the views now: the buttons exist, and their bar can be laid out for capsules.
        dialog.create();
        styleButtons(dialog);
        FoldHalf.keep(dialog);
        DialogInterface.OnKeyListener custom = keyListener;
        // One filter per dialog: a pad that sends DPAD keys and a hat must not move its focus twice. The
        // dialog is short-lived, so it has no focus-loss reset (the listener has no hook for it).
        DpadEchoFilter dpadEchoes = new DpadEchoFilter();
        dialog.setOnKeyListener((target, key, event) -> {
            if (dpadEchoes.drop(event)) return true;
            if (custom != null && custom.onKey(target, key, event)) return true;
            // A dialog has its own window, out of the page's reach: Y would come back as Space and press its button.
            // This listener runs before the dialog's views, so a focused text field is asked for here.
            if (UiNavigation.swallowsPadY(key, dialog.getCurrentFocus())) return true;
            if (!event.hasNoModifiers() || (key != KeyEvent.KEYCODE_BUTTON_B && key != KeyEvent.KEYCODE_ESCAPE)) return false;
            // Use the normal Back path: cancel callbacks and non-cancelable dialogs retain their rules.
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) dialog.onBackPressed();
            return true;
        });
        if (!overStream) InterfaceSounds.follow(dialog);
        return dialog;
    }

    private void styleButtons(AlertDialog dialog) {
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        if (positive == null || !(positive.getParent() instanceof ViewGroup)) return;
        // Capsules want air the text buttons did not: the bar stands on the panel's own margin.
        android.content.res.Resources res = getContext().getResources();
        int edge = res.getDimensionPixelSize(R.dimen.space_l);
        boolean hasList = dialog.getListView() != null;
        ViewGroup bar = (ViewGroup) positive.getParent();
        bar.setPaddingRelative(edge, res.getDimensionPixelSize(R.dimen.space_m), edge, edge);
        // The focus ring stands outside a button: the bar and its ScrollView let it out, so the right-hand button's is
        // whole on a TV too (nightjar#7). List dialogs keep buttonPanel clipped so stacked or scrolled buttons can never
        // bleed over the list rows (nightjar#211).
        bar.setClipChildren(false);
        bar.setClipToPadding(false);
        final ViewGroup panel = bar.getParent() instanceof ViewGroup ? (ViewGroup) bar.getParent() : null;
        final int originalPanelMinHeight = panel != null ? panel.getMinimumHeight() : 0;
        // The bar's scroller took the window's first focus and showed the platform's grey highlight over the whole bar.
        if (panel != null) {
            panel.setClipChildren(hasList);
            panel.setClipToPadding(hasList);
            if (panel instanceof android.widget.ScrollView || panel instanceof androidx.core.widget.NestedScrollView) {
                panel.setFocusable(false);
                if (android.os.Build.VERSION.SDK_INT >= 26) panel.setDefaultFocusHighlightEnabled(false);
            }
            if (!hasList && panel.getParent() instanceof ViewGroup) {
                ((ViewGroup) panel.getParent()).setClipChildren(false);
            }
        }
        // A pad or a remote starts on the moon, the dialog's one way on. A list keeps its first focus on its rows, and a view that
        // brings its own actions says itself where it starts: the hidden bar's button would take that from it.
        Button negative = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        boolean cancelFirst = startOnCancel && negative != null && negative.getVisibility() == View.VISIBLE;
        boolean hasBar = panel == null || panel.getVisibility() == View.VISIBLE;
        if (android.os.Build.VERSION.SDK_INT >= 26 && !hasList && hasBar) (cancelFirst ? negative : positive).setFocusedByDefault(true);
        // Labels too long to share a row stack: as full-width capsules, not a staircase along the right edge. A row the
        // dialog's button scroller cannot scroll sideways is stacked too, so its last capsule is not cut at the panel.
        final int[] stackedAtWidth = {0};
        final java.util.Map<View, int[]> originalParams = new java.util.WeakHashMap<>();
        bar.addOnLayoutChangeListener((view, l, t, r, b, ol, ot, or, ob) -> {
            if (!(bar instanceof android.widget.LinearLayout)) return;
            android.widget.LinearLayout linear = (android.widget.LinearLayout) bar;
            int width = r - l;
            if (linear.getOrientation() == android.widget.LinearLayout.VERTICAL) {
                if (stackedAtWidth[0] > 0 && width > stackedAtWidth[0]) {
                    bar.post(() -> {
                        restoreHorizontalBar(linear, originalParams, panel, originalPanelMinHeight, hasList);
                        stackedAtWidth[0] = 0;
                    });
                } else {
                    bar.post(() -> stretchStacked(linear, originalParams, panel, originalPanelMinHeight));
                }
            } else if (rowWiderThanBar(bar)) {
                stackedAtWidth[0] = width;
                linear.setOrientation(android.widget.LinearLayout.VERTICAL);
                bar.post(() -> stretchStacked(linear, originalParams, panel, originalPanelMinHeight));
            } else if (panel != null && panel.getHeight() > 0 && bar.getMeasuredHeight() > panel.getHeight()) {
                panel.setClipChildren(true);
                panel.setClipToPadding(true);
            }
        });
    }

    /**
     * Whether the bar's visible buttons leave no room in its row, which would run the row past the panel: a dialog's
     * button scroller scrolls vertically only, so the last capsule would be cut on the right. A capsule the row
     * squeezed is clamped to the space left without a too-small state of its own (a TextView clamps itself that way),
     * so a row the buttons fill exactly counts too. The spacer and the other children take no width of their own.
     */
    static boolean rowWiderThanBar(ViewGroup bar) {
        int available = bar.getWidth() - bar.getPaddingLeft() - bar.getPaddingRight();
        if (available <= 0) return false;
        int needed = 0;
        for (int i = 0; i < bar.getChildCount(); i++) {
            View child = bar.getChildAt(i);
            if (!(child instanceof Button) || child.getVisibility() != View.VISIBLE) continue;
            if ((child.getMeasuredWidthAndState() & View.MEASURED_STATE_TOO_SMALL) != 0) return true;
            needed += child.getMeasuredWidth();
            ViewGroup.LayoutParams params = child.getLayoutParams();
            if (params instanceof ViewGroup.MarginLayoutParams) {
                ViewGroup.MarginLayoutParams margins = (ViewGroup.MarginLayoutParams) params;
                needed += margins.getMarginStart() + margins.getMarginEnd();
            }
        }
        return needed >= available;
    }

    private void stretchStacked(ViewGroup bar, java.util.Map<View, int[]> originalParams,
                                ViewGroup panel, int originalPanelMinHeight) {
        android.content.res.Resources res = getContext().getResources();
        int gap = res.getDimensionPixelSize(R.dimen.space_s);
        boolean first = true;
        for (int i = 0; i < bar.getChildCount(); i++) {
            View child = bar.getChildAt(i);
            if (!(child instanceof Button) || child.getVisibility() != View.VISIBLE) continue;
            ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) child.getLayoutParams();
            if (!originalParams.containsKey(child)) {
                originalParams.put(child, new int[] {params.width, params.getMarginStart(), params.topMargin});
            }
            int top = first ? 0 : gap;
            first = false;
            if (params.width == ViewGroup.LayoutParams.MATCH_PARENT && params.topMargin == top && params.getMarginStart() == 0) continue;
            params.width = ViewGroup.LayoutParams.MATCH_PARENT;
            params.topMargin = top;
            params.setMarginStart(0);
            child.setLayoutParams(params);
        }
        if (panel != null) {
            // Nightjar #211: AlertDialogLayout allocates buttonPanel only its minimumHeight before giving the rest to
            // a long ListView. Raise buttonPanel's minimumHeight to fit the stacked capsules (capped at 42% of screen
            // height so the list always stays scrollable) and clip the scroller so buttons never draw over list rows.
            panel.setClipChildren(true);
            panel.setClipToPadding(true);
            int width = bar.getWidth() > 0 ? bar.getWidth() : panel.getWidth();
            if (width > 0) {
                bar.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
                int needed = bar.getMeasuredHeight() + panel.getPaddingTop() + panel.getPaddingBottom();
                int maxPanel = Math.max(originalPanelMinHeight, Math.round(res.getDisplayMetrics().heightPixels * 0.42f));
                int targetMin = Math.max(originalPanelMinHeight, Math.min(needed, maxPanel));
                if (panel.getMinimumHeight() != targetMin) {
                    panel.setMinimumHeight(targetMin);
                    panel.requestLayout();
                    if (panel.getParent() != null) panel.getParent().requestLayout();
                }
            }
        }
    }

    private static void restoreHorizontalBar(android.widget.LinearLayout bar, java.util.Map<View, int[]> originalParams,
                                             ViewGroup panel, int originalPanelMinHeight, boolean hasList) {
        bar.setOrientation(android.widget.LinearLayout.HORIZONTAL);
        for (int i = 0; i < bar.getChildCount(); i++) {
            View child = bar.getChildAt(i);
            int[] orig = originalParams.get(child);
            if (orig == null || !(child.getLayoutParams() instanceof ViewGroup.MarginLayoutParams)) continue;
            ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) child.getLayoutParams();
            params.width = orig[0];
            params.setMarginStart(orig[1]);
            params.topMargin = orig[2];
            child.setLayoutParams(params);
        }
        if (panel != null) {
            panel.setClipChildren(hasList);
            panel.setClipToPadding(hasList);
            if (panel.getMinimumHeight() != originalPanelMinHeight) {
                panel.setMinimumHeight(originalPanelMinHeight);
                panel.requestLayout();
                if (panel.getParent() != null) panel.getParent().requestLayout();
            }
        }
    }
}
