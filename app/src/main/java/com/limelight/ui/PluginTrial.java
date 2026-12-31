/** Preview controls use the activity's original resources even when all of the content below uses a plugin. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.Icon;
import android.os.Build;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.RequiresApi;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

import java.util.Collections;

final class PluginTrial {
    private static final String SHORTCUT = "nightjar-own";
    private final NightjarActivity host;
    private final LinearLayout bar;
    private final TextView keep;
    private final PageMetrics metrics;
    private final View content;
    private final int barWidth;
    /** A page up to this wide has the bar from margin to margin, in dp. */
    private static final int PAGE_WIDE = 840;

    PluginTrial(NightjarActivity host) {
        this.host = host;
        metrics = PageMetrics.of(host);
        FrameLayout root = host.findViewById(android.R.id.content);
        content = root.getChildAt(0);
        bar = line();
        android.content.res.Configuration config = host.getResources().getConfiguration();
        boolean tv = metrics.form == GlassForm.TELEVISION;
        // A second line of buttons takes the shelf's space at large text sizes on a TV.
        barWidth = tv ? Math.max(640, Math.round(570 * config.fontScale)) : 640;
        bar.setOrientation(LinearLayout.HORIZONTAL);
        int space = metrics.px(12);
        bar.setPadding(space, space, space, space);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(MaterialColors.getColor(bar, com.google.android.material.R.attr.colorSurfaceContainerHigh));
        bg.setCornerRadius(metrics.px(20));
        bar.setBackground(bg);
        bar.setElevation(metrics.px(12));
        LinearLayout words = line();
        words.setOrientation(LinearLayout.VERTICAL);
        words.setGravity(Gravity.START);
        TextView title = new TextView(host);
        title.setText(host.getString(R.string.plugin_trial, PluginSession.name()));
        title.setTypeface(AppTheme.boldFace(host));
        title.setTextSize(17);
        title.setTextColor(MaterialColors.getColor(bar, com.google.android.material.R.attr.colorOnSurface));
        words.addView(title);
        TextView hint = new TextView(host);
        hint.setText(R.string.plugin_look_around);
        hint.setTextSize(14);
        hint.setTextColor(MaterialColors.getColor(bar, com.google.android.material.R.attr.colorOnSurfaceVariant));
        if (tv && config.fontScale >= 1.5f) {
            title.setContentDescription(title.getText() + " " + hint.getText());
        } else {
            words.addView(hint);
        }
        bar.addView(words, new LinearLayout.LayoutParams(0, -2, 1));
        LinearLayout actions = line();
        keep = button(actions, true);
        button(actions, false);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        lp.setMarginStart(space);
        bar.addView(actions, lp);
        // Its margins are its edges. A centred view would be moved once more by the difference between them, half open off the page.
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM | Gravity.LEFT);
        int insetStart = inset(metrics.px(config.screenWidthDp));
        params.setMargins(insetStart, 0, insetStart, space);
        stack(metrics.px(config.screenWidthDp) - 2 * insetStart);
        root.addView(bar, params);
        ViewCompat.setAccessibilityPaneTitle(bar, title.getText());
        // A shell may consume insets before this sibling sees them. The root still knows about
        // the pinned taskbar, the three buttons and a navigation bar along either short edge.
        root.getViewTreeObserver().addOnGlobalLayoutListener(() -> fit(root, params, space));
        ViewCompat.setOnApplyWindowInsetsListener(bar, (v, insets) -> {
            fit(root, params, space);
            return insets;
        });
        bar.post(() -> {
            fit(root, params, space);
            if (home() && (metrics.form == GlassForm.TELEVISION || !bar.isInTouchMode())) enter();
        });
    }

    private boolean home() {
        return host instanceof com.limelight.console.ConsoleHomeActivity;
    }

    private void fit(FrameLayout root, FrameLayout.LayoutParams params, int space) {
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(root);
        if (insets == null || root.getWidth() == 0) return;
        androidx.core.graphics.Insets edges = insets.getInsetsIgnoringVisibility(
                WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
        // Half open like a book, it stands on the page of the games and leaves the fold and Play alone.
        android.graphics.Rect hinge = content instanceof GlassHost ? ((GlassHost) content).hinge() : null;
        int left = edges.left, right = edges.right;
        if (GlassHost.isBook(hinge)) {
            android.graphics.Rect half = FoldHalf.of(hinge, root.getWidth(), root.getHeight(), root.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL);
            left = Math.max(left, half.left);
            right = Math.max(right, root.getWidth() - half.right);
        }
        int inset = inset(root.getWidth() - left - right);
        int bottom = edges.bottom;
        View tabs = host.findViewById(R.id.shell_bottom);
        if (tabs != null && tabs.isShown() && tabs.getHeight() > 0) {
            int[] xy = new int[2];
            root.getLocationInWindow(xy);
            int base = xy[1] + root.getHeight();
            tabs.getLocationInWindow(xy);
            bottom = Math.max(bottom, base - xy[1]);
        }
        if (content instanceof ShellFrame && bar.getHeight() != 0) {
            ((ShellFrame) content).trialFoot(bottom + bar.getHeight() + 2 * space);
        }
        if (params.leftMargin == inset + left && params.rightMargin == inset + right
                && params.bottomMargin == bottom + space) return;
        params.setMargins(inset + left, 0, inset + right, bottom + space);
        stack(root.getWidth() - 2 * inset - left - right);
        bar.setLayoutParams(params);
    }

    /** It ends at the page's own margins, and on a page much wider than itself it stands in the middle. */
    private int inset(int width) {
        int margin = metrics.marginPx();
        boolean tv = metrics.form == GlassForm.TELEVISION;
        return !tv && width - 2 * margin <= metrics.px(PAGE_WIDE) ? margin : Math.max(margin, (width - metrics.px(barWidth)) / 2);
    }

    /** The two buttons under the words where they would leave them no room beside. */
    private void stack(int width) {
        boolean column = metrics.form != GlassForm.TELEVISION && width < metrics.px(530 * host.getResources().getConfiguration().fontScale);
        if (column == (bar.getOrientation() == LinearLayout.VERTICAL)) return;
        bar.setOrientation(column ? LinearLayout.VERTICAL : LinearLayout.HORIZONTAL);
        View words = bar.getChildAt(0), actions = bar.getChildAt(1);
        LinearLayout.LayoutParams of = (LinearLayout.LayoutParams) words.getLayoutParams(), at = (LinearLayout.LayoutParams) actions.getLayoutParams();
        of.width = column ? -1 : 0;
        of.weight = column ? 0 : 1;
        at.width = column ? -1 : -2;
        at.topMargin = column ? metrics.px(12) : 0;
        at.setMarginStart(column ? 0 : metrics.px(12));
        for (int i = 0; i < ((LinearLayout) actions).getChildCount(); i++) {
            LinearLayout.LayoutParams button = (LinearLayout.LayoutParams) ((LinearLayout) actions).getChildAt(i).getLayoutParams();
            button.width = column ? 0 : -2;
            button.weight = column ? 1 : 0;
        }
    }

    void back() {
        if (!bar.isInTouchMode() && !bar.hasFocus() && enter()) return;
        PluginSession.event(host, "back", null);
    }

    private LinearLayout line() {
        LinearLayout line = new LinearLayout(host);
        line.setClipChildren(false);
        line.setClipToPadding(false);
        line.setGravity(Gravity.CENTER_VERTICAL);
        return line;
    }

    private TextView button(LinearLayout actions, boolean save) {
        TextView button = (TextView) host.getLayoutInflater().inflate(
                save ? R.layout.settings_button_main : R.layout.settings_button, actions, false);
        button.setText(save ? R.string.plugin_keep : R.string.plugin_back);
        button.setMinHeight(metrics.px(48));
        button.setOnClickListener(v -> PluginSession.event(host, save ? "keep" : "back", null));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        if (!save) lp.setMarginStart(metrics.px(14));
        actions.addView(button, lp);
        return button;
    }

    boolean focused() { return bar.hasFocus(); }

    private boolean enter() {
        return keep.requestFocusFromTouch();
    }

    boolean key(KeyEvent event) {
        if (event.getAction() != KeyEvent.ACTION_DOWN || event.getKeyCode() != KeyEvent.KEYCODE_DPAD_UP
                || !bar.hasFocus()) return false;
        View play = host.findViewById(R.id.hero_play);
        if (play == null || !play.isShown() || !play.requestFocus()) content.requestFocus(View.FOCUS_DOWN);
        return true;
    }

    // Consume a completed hold, let a normal tap or OK continue through the existing click handler.
    static void rescue(Activity activity, View settings) {
        if (PluginSession.id().isEmpty()) return;
        class Hold implements Runnable {
            boolean fired;
            @Override public void run() {
                if (!settings.isAttachedToWindow() || !activity.hasWindowFocus()) return;
                fired = true;
                settings.setPressed(false);
                ask(activity, null);
            }
            boolean press(int action) {
                if (action == MotionEvent.ACTION_DOWN) {
                    fired = false;
                    settings.postDelayed(this, 1000);
                } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                    settings.removeCallbacks(this);
                }
                return fired;
            }
        }
        Hold hold = new Hold();
        settings.setOnTouchListener((v, e) -> {
            if (e.getX() < 0 || e.getY() < 0 || e.getX() > v.getWidth() || e.getY() > v.getHeight()) {
                v.removeCallbacks(hold);
            }
            return hold.press(e.getActionMasked());
        });
        settings.setOnKeyListener((v, code, e) -> {
            if (code != KeyEvent.KEYCODE_DPAD_CENTER && code != KeyEvent.KEYCODE_BUTTON_A
                    && code != KeyEvent.KEYCODE_ENTER && code != KeyEvent.KEYCODE_NUMPAD_ENTER) return false;
            return e.getRepeatCount() > 0 || hold.press(e.getAction());
        });
        ViewCompat.addAccessibilityAction(settings, activity.getString(R.string.plugin_reset), (v, args) -> {
            ask(activity, null);
            return true;
        });
    }

    static void ask(Activity activity, Runnable closed) {
        new NavigationDialogBuilder(activity)
                .setTitle(R.string.plugin_reset)
                .setMessage(activity.getString(R.string.plugin_saved, PluginSession.name()))
                .setPositiveButton(R.string.plugin_back, (d, which) -> PluginSession.event(activity, "own", null))
                .setNegativeButton(activity.getString(R.string.plugin_keep_name, PluginSession.name()), null)
                .setOnDismissListener(d -> { if (closed != null) closed.run(); })
                .show();
    }

    @RequiresApi(Build.VERSION_CODES.R)
    static void shortcut(Context c, boolean on) {
        ShortcutManager manager = c.getSystemService(ShortcutManager.class);
        if (manager == null) return;
        try {
            if (on) {
                manager.pushDynamicShortcut(new ShortcutInfo.Builder(c, SHORTCUT)
                        .setShortLabel(c.getString(R.string.plugin_own))
                        .setIcon(Icon.createWithResource(c, R.mipmap.ic_launcher))
                        .setIntent(new Intent(c, OwnLookActivity.class).setAction(Intent.ACTION_VIEW))
                        .setRank(0).build());
            } else manager.removeDynamicShortcuts(Collections.singletonList(SHORTCUT));
        } catch (IllegalStateException | SecurityException ignored) {
            // A locked user profile cannot publish launcher shortcuts. Hold Settings still works.
        }
    }
}
