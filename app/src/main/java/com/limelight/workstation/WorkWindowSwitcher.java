/** Compact multi-surface window and display switcher for Nightjar Work. */
package com.limelight.workstation;

import android.app.ActivityOptions;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Rect;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

/**
 * A compact horizontal strip of the workstation's app windows and displays. On Android devices
 * that support freeform windows it also exposes an explicit launch intent hook; elsewhere the
 * in-app switcher remains available.
 */
public final class WorkWindowSwitcher extends LinearLayout {
    public static final String ACTION_WORK_APP_WINDOW =
            "com.limelight.action.WORK_APP_WINDOW";
    public static final String EXTRA_APP_ID = "com.limelight.extra.WORK_APP_ID";

    /** Notified when the user picks an app window or display surface. */
    public interface SelectionListener {
        default void onSelectApp(@NonNull WorkHostState.App app) { }
        default void onSelectDisplay(@NonNull WorkHostState.Display display) { }
        default void onNextWindow() { }
    }

    private final WorkHostState state;
    @Nullable private SelectionListener selectionListener;
    private final LinearLayout strip;
    private final TextView emptyView;
    @Nullable private Long selectedAppId;
    @Nullable private Long selectedDisplayId;
    private boolean open;
    private int windowShown;
    private int openWindows;
    /** The running program that was tapped and didn't come to the front, and why. */
    @Nullable private Long explained;
    private boolean explainedOpen;
    /** It was tapped elsewhere on the page, where nothing else answers. */
    private boolean explainedElsewhere;

    public WorkWindowSwitcher(@NonNull Context context, @NonNull WorkHostState state) {
        super(context);
        this.state = state;
        setOrientation(VERTICAL);
        setClipChildren(false);
        setClipToPadding(false);
        setSaveEnabled(false);
        setSaveFromParentEnabled(false);

        strip = WorkStyle.row(context);
        addView(WorkStyle.strip(context, strip));

        emptyView = WorkStyle.supporting(context, "");
        addView(emptyView, new LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        render();
        super.setVisibility(View.GONE);
        open = false;
    }

    public void setSelectionListener(@Nullable SelectionListener listener) {
        selectionListener = listener;
    }

    /** With several windows open, says which one is shown and offers the next. */
    public void setWindows(int shown, int count) {
        if (windowShown == shown && openWindows == count) return;
        // An answer to a tap elsewhere is about the windows of that moment.
        if (explainedElsewhere) explained = null;
        windowShown = shown;
        openWindows = count;
        render();
    }

    /** Says of a running program that it has no window yet or is open already, while that is so. */
    void explain(long appId, boolean open) {
        explained = appId;
        explainedOpen = open;
        explainedElsewhere = false;
        render();
    }

    /** The same for a tap outside this bar, which is hidden until somebody opens it. */
    void answer(long appId, boolean open) {
        explain(appId, open);
        explainedElsewhere = true;
        show();
        post(() -> requestRectangleOnScreen(new Rect(0, 0, getWidth(), getHeight())));
    }

    private boolean explanationHolds() {
        if (explained == null) return false;
        for (WorkHostState.App app : state.apps()) {
            if (app.appId != explained || !"running".equals(app.state)) continue;
            // A single open window is the one on the screen.
            return explainedOpen ? openWindows > 1 || explainedElsewhere : app.presentation == null;
        }
        return false;
    }

    /** Rebuilds the strip from the current state without contacting the host. */
    public void render() {
        Context context = getContext();
        strip.removeAllViews();
        int surfaces = 0;

        if (openWindows > 1) {
            MaterialButton next = WorkStyle.segment(context, context.getString(
                    R.string.ws_switcher_next_window, windowShown, openWindows));
            next.setOnClickListener(v -> {
                explained = null;
                if (selectionListener != null) selectionListener.onNextWindow();
                render();
            });
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            params.setMarginEnd(WorkStyle.dp(context, 6));
            strip.addView(next, params);
            surfaces++;
        }

        for (WorkHostState.App app : state.apps()) {
            MaterialButton button = WorkStyle.segment(context,
                    context.getString(R.string.ws_apps_item_id, app.appId)
                            + " · " + WorkSubViews.localizedAppState(context, app.state));
            button.setSelected(selectedAppId != null && selectedAppId == app.appId);
            final WorkHostState.App target = app;
            button.setOnClickListener(v -> {
                explained = null;
                selectedAppId = target.appId;
                selectedDisplayId = null;
                if (selectionListener != null) selectionListener.onSelectApp(target);
                else if (!"running".equals(target.state)) state.launchApp(target.appId);
                render();
            });
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            params.setMarginEnd(WorkStyle.dp(context, 6));
            strip.addView(button, params);
            surfaces++;

            if (supportsFreeformWindows(context)) {
                MaterialButton window = WorkStyle.button(context,
                        context.getString(R.string.ws_apps_open_in_window), false);
                window.setOnClickListener(v -> launchInFreeformWindow(context, target.appId, null));
                LinearLayout.LayoutParams windowParams = new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                windowParams.setMarginEnd(WorkStyle.dp(context, 8));
                strip.addView(window, windowParams);
            }
        }

        int number = 0;
        for (WorkHostState.Display display : state.displays()) {
            String label = context.getString(R.string.ws_displays_item_title, ++number)
                    + " · " + display.width + " × " + display.height;
            MaterialButton button = WorkStyle.segment(context, label);
            button.setSelected(selectedDisplayId != null && selectedDisplayId == display.id);
            final WorkHostState.Display target = display;
            button.setOnClickListener(v -> {
                selectedDisplayId = target.id;
                selectedAppId = null;
                if (selectionListener != null) selectionListener.onSelectDisplay(target);
                render();
            });
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            params.setMarginEnd(WorkStyle.dp(context, 6));
            strip.addView(button, params);
            surfaces++;
        }

        if (surfaces == 0) {
            MaterialButton apps = WorkStyle.button(context,
                    context.getString(R.string.ws_switcher_load_apps), false);
            apps.setOnClickListener(v -> state.refreshApps());
            strip.addView(apps);
            MaterialButton displays = WorkStyle.button(context,
                    context.getString(R.string.ws_switcher_load_displays), false);
            displays.setOnClickListener(v -> state.refreshDisplays());
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            params.setMarginStart(WorkStyle.dp(context, 6));
            strip.addView(displays, params);
            emptyView.setText(context.getString(R.string.ws_switcher_empty));
            emptyView.setVisibility(View.VISIBLE);
        } else if (explanationHolds()) {
            emptyView.setText(context.getString(!explainedOpen ? R.string.ws_switcher_no_window_yet
                    : openWindows > 1 ? R.string.ws_switcher_already_open
                    : R.string.ws_switcher_is_open, explained));
            emptyView.setVisibility(View.VISIBLE);
        } else {
            emptyView.setVisibility(View.GONE);
        }
        requestLayout();
    }

    public void toggle() {
        if (open) hide(); else show();
    }

    public void show() {
        open = true;
        super.setVisibility(View.VISIBLE);
        render();
    }

    public void hide() {
        open = false;
        explained = null;
        super.setVisibility(View.GONE);
    }

    public boolean isOpen() {
        return open;
    }

    public LinearLayout strip() {
        return strip;
    }

    public int surfaceCount() {
        return state.apps().size() + state.displays().size();
    }

    /** True when the Android device advertises system freeform window management. */
    public static boolean supportsFreeformWindows(@NonNull Context context) {
        return context.getPackageManager().hasSystemFeature(
                PackageManager.FEATURE_FREEFORM_WINDOW_MANAGEMENT);
    }

    /**
     * Builds the explicit freeform-window launch intent for one Work app. The caller checks
     * {@link #supportsFreeformWindows(Context)} first; the intent never carries attachment tokens.
     */
    @NonNull
    public static Intent freeformWindowIntent(@NonNull Context context, long appId) {
        Intent intent = new Intent(ACTION_WORK_APP_WINDOW);
        intent.setPackage(context.getPackageName());
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK);
        intent.putExtra(EXTRA_APP_ID, appId);
        return intent;
    }

    /**
     * Tries to open one app surface in a system freeform window when the device supports it.
     * Returns false without throwing when freeform windows are unavailable or no activity handles
     * the launch hook.
     */
    public static boolean launchInFreeformWindow(@NonNull Context context, long appId,
                                                 @Nullable Rect bounds) {
        if (!supportsFreeformWindows(context)) return false;
        Intent intent = freeformWindowIntent(context, appId);
        try {
            if (bounds != null) {
                ActivityOptions options = ActivityOptions.makeBasic();
                options.setLaunchBounds(bounds);
                Bundle bundle = options.toBundle();
                context.startActivity(intent, bundle);
            } else {
                context.startActivity(intent);
            }
            return true;
        } catch (ActivityNotFoundException | SecurityException | IllegalArgumentException ignored) {
            return false;
        }
    }
}
