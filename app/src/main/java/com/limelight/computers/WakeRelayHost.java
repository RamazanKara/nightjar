package com.limelight.computers;

import android.app.ActivityManager;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Process;
import android.preference.PreferenceManager;

import androidx.annotation.VisibleForTesting;
import androidx.core.content.ContextCompat;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.preferences.SettingsCatalogGen;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileReader;
import java.io.IOException;
import java.util.UUID;

/**
 * Whether this TV can act as the away wake relay (docs/remote-setup.md, "Wake the PC from
 * away") and starts or stops {@link WakeRelayService}. The switch and service exist only in the
 * GitHub build on Android TV; the store build removes the service and hides the switch.
 */
public final class WakeRelayHost {
    @VisibleForTesting
    static String processNameForTest;
    @VisibleForTesting
    static File processes = new File("/proc");
    /** A start was asked and the service may not have reached onCreate yet. */
    static volatile boolean serviceWanted;

    private WakeRelayHost() {
    }

    static boolean isTelevision(Context context) {
        return (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
    }

    /** GitHub build on an Android TV: the switch and the service are available here. */
    public static boolean supported(Context context) {
        return BuildConfig.WAKE_RELAY_HOST && isTelevision(context);
    }

    private static String processName(Context context) {
        if (processNameForTest != null) return processNameForTest;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return Application.getProcessName();
        }
        ActivityManager manager = (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
        java.util.List<ActivityManager.RunningAppProcessInfo> processes =
                manager == null ? null : manager.getRunningAppProcesses();
        if (processes != null) {
            for (ActivityManager.RunningAppProcessInfo info : processes) {
                if (info.pid == Process.myPid()) return info.processName;
            }
        }
        return null;
    }

    /** Only the main process follows the setting and owns the service; stream processes just send tokens. */
    public static boolean isMainProcess(Context context) {
        String name = processName(context);
        return context.getPackageName().equals(name);
    }

    /** Whether this process is the one that listens to the setting and starts the service. */
    public static boolean supportedInThisProcess(Context context) {
        return supported(context) && isMainProcess(context);
    }

    public static boolean enabled(Context context) {
        if (!supported(context)) {
            return false;
        }
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        return prefs.getBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, false);
    }

    public static void start(Context context) {
        if (!enabled(context) || serviceWanted) {
            return;
        }
        serviceWanted = true;
        try {
            ContextCompat.startForegroundService(context,
                    new Intent(context, WakeRelayService.class).setAction(WakeRelayService.ACTION_START));
        } catch (RuntimeException e) {
            serviceWanted = false;
            LimeLog.warning("Wake relay: the service could not be started: " + e);
        }
    }

    public static void stop(Context context) {
        // A pending start observes the disabled preference itself. Never cancel it with
        // stopService before it has had a chance to promote the service.
        if (!serviceWanted && !WakeRelayService.alive) return;
        serviceWanted = false;
        try {
            context.startService(new Intent(context, WakeRelayService.class)
                    .setAction(WakeRelayService.ACTION_STOP));
        } catch (RuntimeException e) {
            LimeLog.warning("Wake relay: the stop action could not be sent: " + e);
        }
    }

    /** Follows a setting change or app start while the switch is on. */
    public static void sync(Context context) {
        if (enabled(context)) {
            start(context);
        } else {
            stop(context);
        }
    }

    /** Names one stream and its process, which the relay stops waiting for once it is gone. */
    public static String newStreamToken() {
        String process = String.valueOf(Process.myPid());
        return process + ":" + startOf(process) + ":" + UUID.randomUUID();
    }

    /**
     * Whether the process of a stream still runs: /proc shows an app its own processes. A later one may have
     * its number, but not its start.
     */
    static boolean streamRuns(String token) {
        String[] parts = token.split(":", 3);
        return parts.length == 3 && new File(processes, parts[0]).isDirectory() && startOf(parts[0]).equals(parts[1]);
    }

    /** When a process started, in ticks since the device did: field 22 of its stat, counted after the name. */
    private static String startOf(String process) {
        try (BufferedReader stat = new BufferedReader(new FileReader(new File(new File(processes, process), "stat")))) {
            String line = stat.readLine();
            String[] fields = line == null ? new String[0] : line.substring(line.lastIndexOf(')') + 1).trim().split(" ");
            return fields.length > 19 ? fields[19] : "";
        } catch (IOException e) {
            return "";
        }
    }

    /** Tells a running relay that a stream started or ended, so it pauses while streaming. */
    public static void noteStreaming(Context context, String token, boolean active) {
        if (!enabled(context)) {
            return;
        }
        Intent intent = new Intent(context, WakeRelayService.class)
                .setAction(active ? WakeRelayService.ACTION_STREAM_STARTED : WakeRelayService.ACTION_STREAM_ENDED)
                .putExtra(WakeRelayService.EXTRA_TOKEN, token);
        try {
            context.startService(intent);
        } catch (RuntimeException e) {
            LimeLog.warning("Wake relay: stream state could not be sent: " + e);
        }
    }
}
