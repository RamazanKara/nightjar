package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.computers.WakeRelayHost;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.SettingsCatalogGen;
import com.limelight.utils.AppStart;
import com.limelight.utils.CrashCapture;

/**
 * Application entry point installing crash capture, start-up timing, PIN lock gating, OpenPlay, startup setup
 * checks, leftover Work copies, and persistent USB forwarding permissions.
 */
public class NightjarApplication extends Application {
    private CrashCapture crashCapture;
    private SharedPreferences.OnSharedPreferenceChangeListener wakeRelaySetting;

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(base);
        crashCapture = new CrashCapture(this);
        crashCapture.installHandler();
        AppStart.attached();
        // The PIN lock and the theme need these before the first screen: they load while Android sets up the providers.
        new Thread(() -> {
            if (NightjarJni.isAvailable()) com.limelight.computers.PrivateNetworks.start(this);
        }, "native-load").start();
        PreferenceManager.getDefaultSharedPreferences(this);
    }

    @Override
    public void onCreate() {
        super.onCreate();
        AppStart.install(this);
        crashCapture.start(this);
        com.limelight.utils.RecentStreams.keepIn(this);
        com.limelight.pin.PinGate.install(this);
        com.limelight.console.OpenPlay.install(this);
        com.limelight.console.SetupCard.atStartAsync(this);
        com.limelight.tips.StreamTips.followSetting(this);
        com.limelight.outside.GamesOutside.install(this);
        NotPausedForSleep.install(this);
        com.limelight.workstation.WorkClipboardLeftovers.install(this);
        AppStart.whenUsable(() -> new Thread(() -> com.limelight.files.PickedDownload.sweep(this),
                "Download cache cleanup").start());
        AppStart.whenUsable(() -> com.limelight.binding.usb.UsbForwarding.syncPersistentPermission(this));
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
