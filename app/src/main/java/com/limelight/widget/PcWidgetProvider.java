/**
 * Configurable Obsidian Ruby Android Home Screen widget allowing one-tap Wake, Open Library,
 * and Quick Launch actions for a pinned paired PC.
 *
 * Adapted in widget architecture from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus,
 * GameListWidgetProvider.kt, GPL-3.0).
 */
package com.limelight.widget;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.RemoteViews;
import android.widget.Toast;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.computers.Away;
import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.nvstream.wol.WakeTargets;

import java.io.IOException;

/**
 * Android {@link AppWidgetProvider} pinning a paired PC onto the launcher with Wake-on-LAN,
 * Open Library, and Quick Launch actions routed through {@link ShortcutTrampoline}.
 */
public class PcWidgetProvider extends AppWidgetProvider {
    public static final String ACTION_WAKE_PC = "com.limelight.widget.ACTION_WAKE_PC";
    public static final String ACTION_REFRESH_WIDGET = "com.limelight.widget.ACTION_REFRESH_WIDGET";
    public static final String EXTRA_COMPUTER_UUID = "com.limelight.widget.EXTRA_COMPUTER_UUID";
    public static final String EXTRA_COMPUTER_NAME = "com.limelight.widget.EXTRA_COMPUTER_NAME";

    static final String PREFS_NAME = "pc_widget_prefs";

    /** Saved configuration for a single home-screen widget instance. */
    public static final class WidgetConfig {
        public final int appWidgetId;
        public final String computerUuid;
        public final String computerName;
        public final String quickAppId;
        public final String quickAppUuid;
        public final String quickAppName;

        public WidgetConfig(int appWidgetId, String computerUuid, String computerName,
                            String quickAppId, String quickAppUuid, String quickAppName) {
            this.appWidgetId = appWidgetId;
            this.computerUuid = computerUuid;
            this.computerName = computerName;
            this.quickAppId = quickAppId;
            this.quickAppUuid = quickAppUuid;
            this.quickAppName = quickAppName;
        }

        public boolean hasQuickApp() {
            return (quickAppUuid != null && !quickAppUuid.isEmpty())
                    || (quickAppId != null && !quickAppId.isEmpty())
                    || (quickAppName != null && !quickAppName.isEmpty());
        }
    }

    public static void saveConfig(Context context, WidgetConfig config) {
        SharedPreferences.Editor editor = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit();
        String p = prefix(config.appWidgetId);
        editor.putString(p + "uuid", config.computerUuid);
        editor.putString(p + "name", config.computerName);
        putOrRemove(editor, p + "app_id", config.quickAppId);
        putOrRemove(editor, p + "app_uuid", config.quickAppUuid);
        putOrRemove(editor, p + "app_name", config.quickAppName);
        editor.apply();
    }

    public static WidgetConfig loadConfig(Context context, int appWidgetId) {
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        String p = prefix(appWidgetId);
        String uuid = prefs.getString(p + "uuid", null);
        if (uuid == null || uuid.isEmpty()) {
            return null;
        }
        String name = prefs.getString(p + "name", context.getString(R.string.widget_pc_label));
        String appId = prefs.getString(p + "app_id", null);
        String appUuid = prefs.getString(p + "app_uuid", null);
        String appName = prefs.getString(p + "app_name", null);
        return new WidgetConfig(appWidgetId, uuid, name, appId, appUuid, appName);
    }

    public static void deleteConfig(Context context, int appWidgetId) {
        String p = prefix(appWidgetId);
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit()
                .remove(p + "uuid")
                .remove(p + "name")
                .remove(p + "app_id")
                .remove(p + "app_uuid")
                .remove(p + "app_name")
                .apply();
    }

    private static String prefix(int appWidgetId) {
        return "widget_" + appWidgetId + "_";
    }

    private static void putOrRemove(SharedPreferences.Editor editor, String key, String value) {
        if (value == null || value.isEmpty()) {
            editor.remove(key);
        } else {
            editor.putString(key, value);
        }
    }

    /** Builds the activity intent for opening the pinned PC's game library, whether or not a game runs there. */
    public static Intent buildOpenLibraryIntent(Context context, WidgetConfig config) {
        return pcIntent(context, config).putExtra(ShortcutTrampoline.EXTRA_LIBRARY_ONLY, true);
    }

    /** The pinned PC through {@link ShortcutTrampoline}: its running game, else its library. */
    private static Intent pcIntent(Context context, WidgetConfig config) {
        Intent intent = new Intent(context, ShortcutTrampoline.class);
        intent.setAction(Intent.ACTION_DEFAULT);
        intent.putExtra(AppView.UUID_EXTRA, config.computerUuid);
        intent.putExtra(AppView.NAME_EXTRA, config.computerName);
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        return intent;
    }

    /**
     * Builds the activity intent for Quick Launch: starts the configured game directly if chosen,
     * or resumes the running game / opens the PC's library otherwise.
     */
    public static Intent buildQuickLaunchIntent(Context context, WidgetConfig config) {
        Intent intent = pcIntent(context, config);
        if (config.hasQuickApp()) {
            if (config.quickAppId != null && !config.quickAppId.isEmpty()) {
                intent.putExtra(Game.EXTRA_APP_ID, config.quickAppId);
            }
            if (config.quickAppUuid != null && !config.quickAppUuid.isEmpty()) {
                intent.putExtra(Game.EXTRA_APP_UUID, config.quickAppUuid);
            }
            if (config.quickAppName != null && !config.quickAppName.isEmpty()) {
                intent.putExtra(Game.EXTRA_APP_NAME, config.quickAppName);
            }
        }
        return intent;
    }

    /** Builds the broadcast intent that sends Wake-on-LAN packets for the pinned PC. */
    public static Intent buildWakeIntent(Context context, int appWidgetId, String computerUuid, String computerName) {
        Intent intent = new Intent(context, PcWidgetProvider.class);
        intent.setAction(ACTION_WAKE_PC);
        intent.putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId);
        intent.putExtra(EXTRA_COMPUTER_UUID, computerUuid);
        intent.putExtra(EXTRA_COMPUTER_NAME, computerName);
        return intent;
    }

    /** Builds the {@link RemoteViews} hierarchy for a widget instance (configured or unconfigured). */
    public static RemoteViews buildRemoteViews(Context context, int appWidgetId, WidgetConfig config) {
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE;
        if (config == null) {
            RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget_pc_unconfigured);
            Intent configIntent = new Intent(context, WidgetConfigurationActivity.class);
            configIntent.putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId);
            configIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
            PendingIntent pi = PendingIntent.getActivity(context, appWidgetId * 10, configIntent, piFlags);
            views.setOnClickPendingIntent(R.id.widget_root_unconfigured, pi);
            return views;
        }

        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.widget_pc_card);
        views.setTextViewText(R.id.widget_pc_name, config.computerName);
        String subtitle = config.hasQuickApp() && config.quickAppName != null && !config.quickAppName.isEmpty()
                ? context.getString(R.string.widget_subtitle_quick_app, config.quickAppName)
                : context.getString(R.string.widget_subtitle_ready);
        views.setTextViewText(R.id.widget_subtitle, subtitle);

        PendingIntent launchPi = PendingIntent.getActivity(
                context, appWidgetId * 10 + 1, buildQuickLaunchIntent(context, config), piFlags);
        PendingIntent libraryPi = PendingIntent.getActivity(
                context, appWidgetId * 10 + 2, buildOpenLibraryIntent(context, config), piFlags);
        PendingIntent wakePi = PendingIntent.getBroadcast(
                context, appWidgetId * 10 + 3,
                buildWakeIntent(context, appWidgetId, config.computerUuid, config.computerName), piFlags);

        views.setOnClickPendingIntent(R.id.widget_header, libraryPi);
        views.setOnClickPendingIntent(R.id.widget_btn_launch, launchPi);
        views.setOnClickPendingIntent(R.id.widget_btn_library, libraryPi);
        views.setOnClickPendingIntent(R.id.widget_btn_wake, wakePi);
        return views;
    }

    public static void updateAppWidget(Context context, AppWidgetManager appWidgetManager, int appWidgetId) {
        WidgetConfig config = loadConfig(context, appWidgetId);
        appWidgetManager.updateAppWidget(appWidgetId, buildRemoteViews(context, appWidgetId, config));
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager appWidgetManager, int[] appWidgetIds) {
        if (appWidgetIds == null) {
            return;
        }
        for (int appWidgetId : appWidgetIds) {
            updateAppWidget(context, appWidgetManager, appWidgetId);
        }
    }

    @Override
    public void onDeleted(Context context, int[] appWidgetIds) {
        if (appWidgetIds == null) {
            return;
        }
        for (int appWidgetId : appWidgetIds) {
            deleteConfig(context, appWidgetId);
        }
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) {
            LimeLog.warning("Ignoring null widget broadcast");
            return;
        }
        try {
            super.onReceive(context, intent);
            String action = intent.getAction();
            if (ACTION_WAKE_PC.equals(action)) {
                handleWakeBroadcast(context, intent);
            } else if (ACTION_REFRESH_WIDGET.equals(action)) {
                handleRefreshBroadcast(context, intent);
            }
        } catch (RuntimeException e) {
            LimeLog.warning("Ignoring widget broadcast failure: " + e.getMessage());
        }
    }

    private void handleRefreshBroadcast(Context context, Intent intent) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        int appWidgetId = intent.getIntExtra(
                AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID);
        if (appWidgetId != AppWidgetManager.INVALID_APPWIDGET_ID) {
            if (loadConfig(context, appWidgetId) != null) {
                updateAppWidget(context, manager, appWidgetId);
            }
            return;
        }
        String uuid = intent.getStringExtra(EXTRA_COMPUTER_UUID);
        if (uuid == null || uuid.isEmpty()) {
            return;
        }
        int[] ids = manager.getAppWidgetIds(new ComponentName(context, PcWidgetProvider.class));
        for (int id : ids) {
            WidgetConfig config = loadConfig(context, id);
            if (config != null && uuid.equalsIgnoreCase(config.computerUuid)) {
                updateAppWidget(context, manager, id);
            }
        }
    }

    /**
     * Validates that an incoming {@link #ACTION_WAKE_PC} broadcast references a real configured
     * widget instance and that any supplied {@link #EXTRA_COMPUTER_UUID} matches the saved widget
     * configuration. Returns {@code null} for unconfigured or spoofed broadcasts.
     */
    static WidgetConfig resolveValidatedWakeConfig(Context context, Intent intent) {
        if (context == null || intent == null) {
            return null;
        }
        int appWidgetId = intent.getIntExtra(
                AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID);
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) {
            return null;
        }
        WidgetConfig config = loadConfig(context, appWidgetId);
        if (config == null || config.computerUuid == null || config.computerUuid.isEmpty()) {
            return null;
        }
        String extraUuid = intent.getStringExtra(EXTRA_COMPUTER_UUID);
        if (extraUuid != null && !extraUuid.isEmpty() && !config.computerUuid.equalsIgnoreCase(extraUuid)) {
            return null;
        }
        return config;
    }

    private void handleWakeBroadcast(Context context, Intent intent) {
        WidgetConfig config = resolveValidatedWakeConfig(context, intent);
        if (config == null) {
            return;
        }
        final String uuid = config.computerUuid;
        final String name = config.computerName;
        final Context appContext = context.getApplicationContext();
        final PendingResult pendingResult = goAsync();
        new Thread(() -> {
            try {
                ComputerDetails computer;
                ComputerDatabaseManager db = new ComputerDatabaseManager(appContext);
                try {
                    computer = db.getComputerByUUID(uuid);
                } finally {
                    db.close();
                }
                if (computer == null) {
                    showToast(appContext, appContext.getString(R.string.scut_pc_gone));
                    return;
                }
                if (!WakeOnLanSender.isEnabled(appContext)) {
                    showToast(appContext, appContext.getString(R.string.wol_disabled));
                    return;
                }
                if (!WakeTargets.hasMac(appContext, computer)) {
                    showToast(appContext, appContext.getString(R.string.widget_wake_no_mac));
                    return;
                }
                WakeOnLanSender.sendWolPacket(appContext, computer);
                String label = (name != null && !name.isEmpty()) ? name : computer.displayName();
                showToast(appContext, appContext.getString(Away.wakeRarelyArrives(appContext, computer)
                        ? R.string.widget_wake_away : R.string.widget_wake_sent, label));
            } catch (IOException | RuntimeException e) {
                LimeLog.warning("Widget Wake-on-LAN failed: " + e.getMessage());
                showToast(appContext, appContext.getString(R.string.widget_wake_failed));
            } finally {
                if (pendingResult != null) {
                    pendingResult.finish();
                }
            }
        }, "WidgetWakeOnLan").start();
    }

    // Android 12 and later cut a toast after two lines: the widget's are short in every language (TranslationResourcesTest).
    // The last toast the widget showed, so repeated taps do not stack the same words.
    private static String lastToastMessage;
    private static long lastToastAtMs;

    private static void showToast(Context context, String message) {
        long now = SystemClock.uptimeMillis();
        synchronized (PcWidgetProvider.class) {
            if (message.equals(lastToastMessage) && now - lastToastAtMs < 5000) return;
            lastToastMessage = message;
            lastToastAtMs = now;
        }
        new Handler(Looper.getMainLooper()).post(
                () -> Toast.makeText(context, message, Toast.LENGTH_LONG).show());
    }
}
