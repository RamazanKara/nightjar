/** Application entry point and main-process gating for Nightjar's Android processes. */
package com.limelight;

import android.app.ActivityManager;
import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.Process;
import android.preference.PreferenceManager;

import androidx.annotation.VisibleForTesting;

import com.limelight.computers.PrivateNetworks;
import com.limelight.computers.WakeRelayHost;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.SettingsCatalogGen;
import com.limelight.utils.AppStart;
import com.limelight.utils.CrashCapture;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.function.Consumer;

/**
 * Application entry point installing crash capture, start-up timing, PIN lock gating, OpenPlay, startup setup
 * checks, leftover Work copies, and persistent USB forwarding permissions.
 */
public class NightjarApplication extends Application {
    @VisibleForTesting
    static volatile String processNameForTest;
    @VisibleForTesting
    static volatile File selfCmdlineForTest;
    @VisibleForTesting
    static volatile Consumer<Context> privateNetworksStarter = PrivateNetworks::start;

    @VisibleForTesting
    volatile Thread nativeLoadThread;
    private CrashCapture crashCapture;
    private SharedPreferences.OnSharedPreferenceChangeListener wakeRelaySetting;

    /** Resolves this process's name using API 28+ {@link Application#getProcessName()} with pre-28 fallbacks. */
    public static String currentProcessName(Context context) {
        String testName = processNameForTest;
        if (testName != null) return testName;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return Application.getProcessName();
        }
        ActivityManager manager = context == null
                ? null
                : (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
        List<ActivityManager.RunningAppProcessInfo> processes =
                manager == null ? null : manager.getRunningAppProcesses();
        if (processes != null) {
            int pid = Process.myPid();
            for (ActivityManager.RunningAppProcessInfo info : processes) {
                if (info.pid == pid && info.processName != null && !info.processName.isEmpty()) {
                    return info.processName;
                }
            }
        }
        return readSelfCmdline();
    }

    private static String readSelfCmdline() {
        File cmdline = selfCmdlineForTest != null ? selfCmdlineForTest : new File("/proc/self/cmdline");
        try (FileInputStream in = new FileInputStream(cmdline)) {
            byte[] buf = new byte[256];
            int n = in.read(buf);
            if (n <= 0) return null;
            int end = 0;
            while (end < n && buf[end] != 0) end++;
            String name = new String(buf, 0, end, StandardCharsets.UTF_8).trim();
            return name.isEmpty() ? null : name;
        } catch (IOException | RuntimeException ignored) {
            return null;
        }
    }

    /** True only in the app's main process (not stream child processes {@code :screen2}, {@code :split1}, {@code :split2}). */
    public static boolean isMainProcess(Context context) {
        if (context == null) return false;
        String pkg = context.getPackageName();
        return pkg != null && pkg.equals(currentProcessName(context));
    }

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(base);
        crashCapture = new CrashCapture(this);
        crashCapture.installHandler();
        AppStart.attached();
        final boolean mainProcess = isMainProcess(this);
        // The PIN lock and the theme need these before the first screen: they load while Android sets up the providers.
        // Only the main process owns private-network leases; stream child processes (:screen2/:split1/:split2) must skip start.
        Thread loader = new Thread(() -> {
            if (NightjarJni.isAvailable() && mainProcess) {
                privateNetworksStarter.accept(this);
            }
        }, "native-load");
        nativeLoadThread = loader;
        loader.start();
        PreferenceManager.getDefaultSharedPreferences(this);
    }

    @Override
    public void onCreate() {
        super.onCreate();
        AppStart.install(this);
        final boolean mainProcess = isMainProcess(this);
        crashCapture.start(this);
        com.limelight.utils.RecentStreams.keepIn(this);
        com.limelight.pin.PinGate.install(this);
        com.limelight.tips.StreamTips.followSetting(this);
        NotPausedForSleep.install(this);
        if (mainProcess) {
            com.limelight.utils.ProblemReport.watchUsb(this);
            com.limelight.ui.UiSoundscape.install(this);
            com.limelight.console.OpenPlay.install(this);
            com.limelight.console.SetupCard.atStartAsync(this);
            com.limelight.outside.GamesOutside.install(this);
            com.limelight.workstation.WorkClipboardLeftovers.install(this);
            AppStart.whenUsable(() -> new Thread(() -> com.limelight.files.PickedDownload.sweep(this),
                    "Download cache cleanup").start());
            AppStart.whenUsable(() -> com.limelight.binding.usb.UsbForwarding.syncPersistentPermission(this));
        }
        if (WakeRelayHost.supportedInThisProcess(this)) {
            wakeRelaySetting = (prefs, key) -> {
                if (key == null || SettingsCatalogGen.WAKE_RELAY_PREF_STRING.equals(key)) {
                    WakeRelayHost.sync(this);
                }
            };
            PreferenceManager.getDefaultSharedPreferences(this)
                    .registerOnSharedPreferenceChangeListener(wakeRelaySetting);
            // A widget or another background component can also create this process.
            AppStart.whenUsable(() -> WakeRelayHost.start(this));
        }
    }
}
