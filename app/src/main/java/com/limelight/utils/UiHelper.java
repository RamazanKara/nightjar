package com.limelight.utils;

import android.app.Activity;
import androidx.appcompat.app.AlertDialog;
import com.limelight.ui.NavigationDialogBuilder;
import android.app.GameManager;
import android.app.GameState;
import android.app.LocaleManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.BatteryManager;
import android.os.Build;
import android.os.LocaleList;
import android.view.View;
import android.view.WindowManager;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsControllerCompat;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.ui.AdaptiveLayout;
import com.limelight.ui.UiNavigation;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.Locale;

/**
 * Shared Android UI utilities for lifecycle-safe dialogs, Game Mode state notifications, app
 * locale application, edge-to-edge root setup, and crash/quit prompts.
 */
public class UiHelper {

    /**
     * This device's charge from the last {@link Intent#ACTION_BATTERY_CHANGED}, or -1 without a battery. Never ask
     * {@code BatteryManager.getIntProperty()} on the UI thread instead: it waits for the battery driver, for seconds
     * on some devices. From Moonlight V+ (qiin2333, GPL-3.0), commit a90ddfa3 (#768).
     */
    public static int batteryPercent(Intent battery) {
        if (battery == null || !battery.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)) return -1;
        int level = battery.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
        int scale = battery.getIntExtra(BatteryManager.EXTRA_SCALE, -1);
        return level < 0 || scale <= 0 ? -1 : Math.min(100, level * 100 / scale);
    }

    public static void showDialog(Context context, android.app.Dialog dialog) {
        showDialog(context, dialog, null);
    }

    public static void showDialog(Context context, android.app.Dialog dialog,
                                  DialogInterface.OnDismissListener onDismiss) {
        if (context instanceof Activity) {
            Activity activity = (Activity) context;
            if (activity.isFinishing() || activity.isDestroyed()) {
                return;
            }
        }
        if (context instanceof androidx.lifecycle.LifecycleOwner) {
            // Native preferences no longer own the lifecycle of their Material dialogs.
            androidx.lifecycle.Lifecycle lifecycle = ((androidx.lifecycle.LifecycleOwner) context).getLifecycle();
            androidx.lifecycle.LifecycleEventObserver observer = (owner, event) -> {
                if (event == androidx.lifecycle.Lifecycle.Event.ON_DESTROY && dialog.isShowing()) {
                    try {
                        dialog.dismiss();
                    } catch (IllegalArgumentException ignored) {
                        // Window already detached concurrently.
                    }
                }
            };
            dialog.setOnDismissListener(d -> {
                lifecycle.removeObserver(observer);
                if (onDismiss != null) onDismiss.onDismiss(d);
            });
            lifecycle.addObserver(observer);
        } else if (onDismiss != null) {
            dialog.setOnDismissListener(onDismiss);
        }
        // Pad the content before the window first lays out. Padding it after show() resized the
        // dialog mid-animation (the 24dp TV margin), so it looked like it opened twice.
        dialog.create();
        if (context instanceof Activity) {
            AdaptiveLayout.attach((Activity) context, dialog.findViewById(android.R.id.content));
        }
        dialog.show();
    }

    private static void setGameModeStatus(Context context, boolean streaming, boolean interruptible) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            try {
                GameManager gameManager = context.getSystemService(GameManager.class);
                if (gameManager == null) {
                    return; // Not supported on this device (e.g., Meta Quest)
                }

                if (streaming) {
                    gameManager.setGameState(new GameState(false, interruptible ? GameState.MODE_GAMEPLAY_INTERRUPTIBLE : GameState.MODE_GAMEPLAY_UNINTERRUPTIBLE));
                } else {
                    gameManager.setGameState(new GameState(false, GameState.MODE_NONE));
                }
            } catch (Throwable t) {
                // Swallow any failure. Some OEM builds ship partial/incompatible GameManager impls.
            }
        }
    }

    public static void notifyStreamConnecting(Context context) {
        setGameModeStatus(context, true, true);
    }

    public static void notifyStreamConnected(Context context) {
        setGameModeStatus(context, true, false);
    }

    public static void notifyStreamEnteringPiP(Context context) {
        setGameModeStatus(context, true, true);
    }

    public static void notifyStreamExitingPiP(Context context) {
        setGameModeStatus(context, true, false);
    }

    public static void notifyStreamEnded(Context context) {
        setGameModeStatus(context, false, false);
    }

    public static void setLocale(Activity activity)
    {
        SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(activity);
        String locale = PreferenceConfiguration.DEFAULT_LANGUAGE;
        try {
            String stored = prefs.getString("list_languages", PreferenceConfiguration.DEFAULT_LANGUAGE);
            if (stored != null) locale = stored;
        } catch (ClassCastException ignored) {
        }
        if (!locale.equals(PreferenceConfiguration.DEFAULT_LANGUAGE)) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                // On Android 13, migrate this non-default language setting into the OS native API
                LocaleManager localeManager = activity.getSystemService(LocaleManager.class);
                localeManager.setApplicationLocales(LocaleList.forLanguageTags(locale));
                PreferenceConfiguration.completeLanguagePreferenceMigration(activity);
            }
            else {
                Configuration config = new Configuration(activity.getResources().getConfiguration());

                // Some locales include both language and country which must be separated
                // before calling the Locale constructor.
                if (locale.contains("-"))
                {
                    config.locale = new Locale(locale.substring(0, locale.indexOf('-')),
                            locale.substring(locale.indexOf('-') + 1));
                }
                else
                {
                    config.locale = new Locale(locale);
                }

                activity.getResources().updateConfiguration(config, activity.getResources().getDisplayMetrics());
            }
        }
    }

    public static Context localeContext(Context context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return context;
        String language = android.preference.PreferenceManager.getDefaultSharedPreferences(context)
                .getString("list_languages", PreferenceConfiguration.DEFAULT_LANGUAGE);
        if (PreferenceConfiguration.DEFAULT_LANGUAGE.equals(language)) return context;
        Configuration config = new Configuration(context.getResources().getConfiguration());
        config.setLocale(Locale.forLanguageTag(language));
        return context.createConfigurationContext(config);
    }

    public static void notifyNewRootView(final Activity activity)
    {
        View rootView = activity.findViewById(android.R.id.content);

        // Set GameState.MODE_NONE initially for all activities
        setGameModeStatus(activity, false, false);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            // Allow this non-streaming activity to layout under notches.
            //
            // We should NOT do this for the Game activity unless
            // the user specifically opts in, because it can obscure
            // parts of the streaming surface.
            activity.getWindow().getAttributes().layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }

        WindowCompat.setDecorFitsSystemWindows(activity.getWindow(), false);
        activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_STATUS |
                WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION);
        boolean oledBlack = com.limelight.ui.AppTheme.isOledBlack(activity);
        int fallbackBarColor = oledBlack ? Color.BLACK : Color.rgb(17, 26, 31);
        activity.getWindow().setStatusBarColor(Color.TRANSPARENT);
        activity.getWindow().setNavigationBarColor(Build.VERSION.SDK_INT >= Build.VERSION_CODES.O ?
                Color.TRANSPARENT : fallbackBarColor);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            activity.getWindow().setStatusBarContrastEnforced(false);
            activity.getWindow().setNavigationBarContrastEnforced(false);
            rootView.setForceDarkAllowed(false);
        }
        android.content.Context page = com.limelight.ui.NightjarActivity.launcherContext(activity);
        boolean light = !com.limelight.ui.AppTheme.isDark(page) &&
                page.getResources().getBoolean(R.bool.light_system_bars);
        WindowInsetsControllerCompat controller = WindowCompat.getInsetsController(activity.getWindow(), rootView);
        controller.setAppearanceLightStatusBars(light);
        controller.setAppearanceLightNavigationBars(light);

        if (rootView.getTag(R.id.adaptive_layout) == null) UiNavigation.install(activity, rootView);
        AdaptiveLayout.attach(activity, rootView);
    }

    /** Shows the notice of a crash not acknowledged yet; false when there is none. */
    public static boolean showDecoderCrashDialog(Activity activity) {
        final SharedPreferences prefs = activity.getSharedPreferences("DecoderTombstone", 0);
        com.limelight.binding.video.CrashAccounting.promoteUncleanStreamExit(prefs, android.os.Process.myPid());
        final int crashCount = prefs.getInt("CrashCount", 0);
        int lastNotifiedCrashCount = prefs.getInt("LastNotifiedCrashCount", 0);

        if (crashCount == 0 || crashCount == lastNotifiedCrashCount) return false;
        // The next stream on this PC can try simpler playback without changing any saved settings.
        Dialog.displayDialog(activity, activity.getString(R.string.title_decoding_error),
                activity.getString(R.string.message_decoding_error),
                () -> prefs.edit().putInt("LastNotifiedCrashCount", crashCount).apply());
        return true;
    }

    public static void displayQuitConfirmationDialog(Activity parent, final Runnable onYes, final Runnable onNo) {
        displayQuitConfirmationDialog(parent, R.string.applist_quit_confirmation, R.string.applist_menu_quit, onYes, onNo);
    }

    /** {@code action} is the button that quits, in the words of the menu that led here. */
    public static void displayQuitConfirmationDialog(Activity parent, int message, int action, final Runnable onYes, final Runnable onNo) {
        DialogInterface.OnClickListener dialogClickListener = new DialogInterface.OnClickListener() {
            @Override
            public void onClick(DialogInterface dialog, int which) {
                switch (which){
                    case DialogInterface.BUTTON_POSITIVE:
                        if (onYes != null) {
                            onYes.run();
                        }
                        break;

                    case DialogInterface.BUTTON_NEGATIVE:
                        if (onNo != null) {
                            onNo.run();
                        }
                        break;
                }
            }
        };

        // Cancel has the first focus: two A presses must not lose the game's unsaved progress.
        AlertDialog.Builder builder = new NavigationDialogBuilder(parent).startOnCancel();
        AlertDialog dialog = builder.setMessage(parent.getResources().getString(message))
                .setPositiveButton(parent.getResources().getString(action), dialogClickListener)
                .setNegativeButton(parent.getResources().getString(android.R.string.cancel), dialogClickListener)
                .setOnCancelListener(ignored -> { if (onNo != null) onNo.run(); })
                .create();
        showDialog(parent, dialog);
        if (dialog.isShowing()) {
            markDestructive(dialog);
        }
    }

    public static void displayDeletePcConfirmationDialog(Activity parent, ComputerDetails computer, final Runnable onYes, final Runnable onNo) {
        DialogInterface.OnClickListener dialogClickListener = new DialogInterface.OnClickListener() {
            @Override
            public void onClick(DialogInterface dialog, int which) {
                switch (which){
                    case DialogInterface.BUTTON_POSITIVE:
                        if (onYes != null) {
                            onYes.run();
                        }
                        break;

                    case DialogInterface.BUTTON_NEGATIVE:
                        if (onNo != null) {
                            onNo.run();
                        }
                        break;
                }
            }
        };

        AlertDialog.Builder builder = new NavigationDialogBuilder(parent);
        AlertDialog dialog = builder.setMessage(parent.getResources().getString(R.string.delete_pc_msg))
                .setTitle(computer.displayName())
                .setPositiveButton(parent.getResources().getString(R.string.pcview_menu_delete_pc), dialogClickListener)
                .setNegativeButton(android.R.string.cancel, dialogClickListener)
                .setOnCancelListener(ignored -> { if (onNo != null) onNo.run(); })
                .create();
        showDialog(parent, dialog);
        if (dialog.isShowing()) {
            markDestructive(dialog);
        }
    }

    /**
     * A shown confirmation's positive button that removes or resets something: the one red, in place of the moon.
     */
    public static void markDestructive(AlertDialog dialog) {
        android.widget.Button confirm = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        confirm.setBackgroundResource(R.drawable.button_danger);
        // A pad's first press must not be the one that destroys: focus starts on the way out, not on the red.
        android.view.View safe = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        if (android.os.Build.VERSION.SDK_INT >= 26 && safe != null) {
            confirm.setFocusedByDefault(false);
            safe.setFocusedByDefault(true);
            if (confirm.isFocused()) safe.requestFocus();
        }
        confirm.setTextColor(com.google.android.material.color.MaterialColors.getColor(
                confirm, R.attr.nightjarDangerText,
                androidx.core.content.ContextCompat.getColor(dialog.getContext(), R.color.nj_color_danger_text)));
    }
}
