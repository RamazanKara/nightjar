package com.limelight.computers;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.preference.PreferenceManager;

import androidx.core.app.NotificationCompat;
import androidx.core.app.ServiceCompat;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.preferences.SettingsCatalogGen;
import com.limelight.preferences.StreamSettings;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Keeps the Android TV away wake relay running in standby: a quiet connectedDevice foreground
 * service driving the shared Rust relay worker, paused while a stream runs, with no wake lock or
 * multicast lock and a high-performance Wi-Fi lock only while Wi-Fi is the active transport.
 * The manifest declares CHANGE_WIFI_STATE, which connectedDevice requires.
 */
public final class WakeRelayService extends Service {
    static final String ACTION_START = "com.limelight.computers.wake.RELAY_START";
    static final String ACTION_STOP = "com.limelight.computers.wake.RELAY_STOP";
    static final String ACTION_TURN_OFF = "com.limelight.computers.wake.RELAY_TURN_OFF";
    static final String ACTION_STREAMS_CHANGED = "com.limelight.computers.wake.RELAY_STREAMS_CHANGED";
    private static final String CHANNEL = "wake_relay";
    private static final int NOTIFICATION = 0x5752;
    /** How often it looks for a stream whose process died and for the first or last pairing, which nobody reports. */
    static final long CHECK_MS = 60_000;

    /** The JNI worker calls, replaceable in Robolectric tests. */
    interface Engine {
        long open(String filesDir, String deviceName);
        /** Whether the relay is eligible to serve, which takes a pairing. */
        boolean sync(long handle, boolean enabled, boolean streaming);
        /** Synchronous engines are ready on success. The JNI worker starts asynchronously. */
        default int status(long handle) { return R.string.wake_relay_host_running; }
        void stop(long handle);
    }

    static Engine engine = new Engine() {
        @Override
        public long open(String filesDir, String deviceName) {
            return NightjarJni.wakeRelayHostOpen(filesDir, deviceName);
        }

        @Override
        public boolean sync(long handle, boolean enabled, boolean streaming) {
            return NightjarJni.wakeRelayHostSync(handle, enabled, streaming);
        }

        @Override
        public int status(long handle) {
            return workerMessage(NightjarJni.wakeRelayHostStatus(handle));
        }

        @Override
        public void stop(long handle) {
            NightjarJni.wakeRelayHostStop(handle);
        }
    };

    /** Whether this process has a live service object (possibly just started, before onStartCommand). */
    static volatile boolean alive;
    private final Handler main = new Handler(Looper.getMainLooper());
    private volatile long relay;
    private volatile boolean running;
    private volatile int latestStart;
    private volatile boolean closed;
    private int workerMessage;
    private boolean eligible;
    private final Runnable refreshStatus = () -> readStatus(latestStart);
    private boolean streaming;
    private final Runnable checkAgain = this::checkAgain;
    private boolean foregroundStarted;
    private ExecutorService worker;
    private ConnectivityManager connMgr;
    private ConnectivityManager.NetworkCallback networkCallback;
    private WifiManager.WifiLock wifiLock;

    @Override
    public void onCreate() {
        super.onCreate();
        alive = true;
        // JNI open/sync/stop read files and stop waits for the worker; keep them off the main thread.
        worker = Executors.newSingleThreadExecutor(task -> new Thread(task, "Wake relay"));
        connMgr = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (connMgr != null) {
            networkCallback = new ConnectivityManager.NetworkCallback() {
                @Override
                public void onAvailable(Network network) {
                    main.post(WakeRelayService.this::networkChanged);
                }

                @Override
                public void onCapabilitiesChanged(Network network, NetworkCapabilities caps) {
                    main.post(WakeRelayService.this::networkChanged);
                }

                @Override
                public void onLost(Network network) {
                    main.post(WakeRelayService.this::networkChanged);
                }
            };
            try {
                connMgr.registerDefaultNetworkCallback(networkCallback);
            } catch (RuntimeException e) {
                networkCallback = null;
            }
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        latestStart = startId;
        String action = intent == null ? ACTION_START : intent.getAction();
        streaming = WakeRelayHost.streaming(this);
        // Every startForegroundService must be answered with startForeground before any stop.
        if (!enterForeground()) {
            shutdown();
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        if (ACTION_TURN_OFF.equals(action)) {
            PreferenceManager.getDefaultSharedPreferences(this).edit()
                    .putBoolean(SettingsCatalogGen.WAKE_RELAY_PREF_STRING, false).apply();
            shutdown();
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        if (ACTION_STOP.equals(action) || !WakeRelayHost.enabled(this)) {
            shutdown();
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        running = true;
        if (streaming) releaseWifiLock();
        serve(startId);
        return START_STICKY;
    }

    private void serve(int startId) {
        main.removeCallbacks(refreshStatus);
        main.removeCallbacks(checkAgain);
        main.postDelayed(checkAgain, CHECK_MS);
        boolean paused = streaming;
        worker.execute(() -> {
            if (closed || !running || latestStart != startId) return;
            try {
                if (relay == 0) relay = engine.open(getFilesDir().getAbsolutePath(), deviceName());
                if (closed || !running || latestStart != startId) return;
                if (relay == 0) {
                    main.post(() -> relayFailed(startId));
                    return;
                }
                boolean eligible = engine.sync(relay, true, paused);
                int message = eligible && !paused ? readWorkerMessage() : 0;
                main.post(() -> synced(startId, eligible, message));
            } catch (LinkageError | RuntimeException e) {
                main.post(() -> relayFailed(startId));
            }
        });
    }

    static int workerMessage(String raw) {
        try {
            Json.Obj state = Json.parseObject(raw);
            if (!state.isNull("problem") || state.optBoolean("conflict")) return R.string.pcview_menu_header_offline;
            if (state.optBoolean("paused_for_stream")) return R.string.wake_relay_host_paused;
            if (!state.getBoolean("running")) return 0;
            return state.optBoolean("hard_to_reach") ? R.string.wake_relay_host_hard_to_reach : R.string.wake_relay_host_running;
        } catch (Json.SyntaxException e) {
            return R.string.pcview_menu_header_offline;
        }
    }

    /** Whether the relay runs, however far away it can be reached from. */
    private static boolean serves(int message) {
        return message == R.string.wake_relay_host_running || message == R.string.wake_relay_host_hard_to_reach;
    }

    private int readWorkerMessage() {
        try {
            return engine.status(relay);
        } catch (LinkageError | RuntimeException e) {
            return R.string.pcview_menu_header_offline;
        }
    }

    private void readStatus(int startId) {
        if (closed || !running || !eligible || streaming) return;
        worker.execute(() -> {
            if (closed || !running || latestStart != startId || relay == 0) return;
            int message = readWorkerMessage();
            main.post(() -> showStatus(startId, message));
        });
    }

    private void networkChanged() {
        updateWifiLock();
        if (running && eligible && !streaming) scheduleStatus();
    }

    private void scheduleStatus() {
        // Let asynchronous startup and the worker's first two-second retry finish.
        main.removeCallbacks(refreshStatus);
        main.postDelayed(refreshStatus, 2500);
    }

    private void synced(int startId, boolean eligible, int message) {
        if (closed || !running || latestStart != startId) return;
        this.eligible = eligible;
        showStatus(startId, message);
        if (eligible && !streaming && !serves(message)) scheduleStatus();
    }

    private void showStatus(int startId, int message) {
        if (closed || !running || latestStart != startId) return;
        if (workerMessage != message) {
            workerMessage = message;
            enterForeground();
        }
        updateWifiLock();
    }

    private void checkAgain() {
        if (closed || !running) return;
        boolean before = streaming;
        streaming = WakeRelayHost.streaming(this);
        if (streaming != before) {
            enterForeground();
            updateWifiLock();
        }
        serve(latestStart);
    }

    private void relayFailed(int startId) {
        if (closed || !running || latestStart != startId) return;
        LimeLog.warning("Wake relay: the engine is unavailable");
        shutdown();
        stopSelf(startId);
    }

    @Override
    public void onDestroy() {
        if (!closed) {
            closed = true;
            alive = false;
            WakeRelayHost.serviceWanted = false;
            if (networkCallback != null && connMgr != null) {
                try {
                    connMgr.unregisterNetworkCallback(networkCallback);
                } catch (RuntimeException ignored) {
                }
                networkCallback = null;
            }
            shutdown();
            if (worker != null) worker.shutdown();
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private static String deviceName() {
        return Build.MODEL != null && !Build.MODEL.isEmpty() ? Build.MODEL : "Nightjar";
    }

    private boolean enterForeground() {
        try {
            if (!foregroundStarted) createChannel();
            int type = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                    ? ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE : 0;
            ServiceCompat.startForeground(this, NOTIFICATION, notification(), type);
            foregroundStarted = true;
            return true;
        } catch (RuntimeException e) {
            LimeLog.warning("Wake relay: the foreground service was refused: " + e);
            return false;
        }
    }

    private void createChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return;
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager == null || manager.getNotificationChannel(CHANNEL) != null) return;
        NotificationChannel channel = new NotificationChannel(CHANNEL,
                getString(R.string.title_checkbox_wake_relay), NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        channel.enableLights(false);
        channel.enableVibration(false);
        channel.setSound(null, null);
        manager.createNotificationChannel(channel);
    }

    private Notification notification() {
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, StreamSettings.class).putExtra(StreamSettings.EXTRA_SECTION, "streaming"),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent turnOff = PendingIntent.getService(this, 1,
                new Intent(this, WakeRelayService.class).setAction(ACTION_TURN_OFF),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        // Before the first pairing it neither runs nor pauses, and the title alone says what is on.
        String state = streaming ? getString(R.string.wake_relay_host_paused)
                : workerMessage != 0 ? getString(workerMessage) : null;
        return new NotificationCompat.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_gamepad)
                .setContentTitle(getString(R.string.title_checkbox_wake_relay))
                .setContentText(state)
                .setStyle(new NotificationCompat.BigTextStyle().bigText(state))
                .setContentIntent(open)
                .setOngoing(true).setOnlyAlertOnce(true).setSilent(true).setShowWhen(false)
                .setCategory(NotificationCompat.CATEGORY_SERVICE)
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .addAction(R.drawable.ic_stream_leave, getString(R.string.wake_relay_host_turn_off), turnOff)
                .build();
    }

    private boolean wifiActive() {
        if (connMgr == null) return false;
        Network network = connMgr.getActiveNetwork();
        if (network == null) return false;
        NetworkCapabilities caps = connMgr.getNetworkCapabilities(network);
        return caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI);
    }

    /** One Wi-Fi lock only while Wi-Fi is the active transport and the relay actually serves. */
    private void updateWifiLock() {
        if (closed) return;
        boolean hold = running && serves(workerMessage) && !streaming && wifiActive();
        if (hold) {
            if (wifiLock == null) {
                WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
                if (wifi != null) {
                    try {
                        wifiLock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF,
                                BuildConfig.BRAND_NAME + " Wake relay");
                        wifiLock.setReferenceCounted(false);
                    } catch (RuntimeException e) {
                        wifiLock = null;
                    }
                }
            }
            if (wifiLock != null && !wifiLock.isHeld()) {
                try {
                    wifiLock.acquire();
                } catch (RuntimeException e) {
                    wifiLock = null;
                }
            }
        } else {
            releaseWifiLock();
        }
    }

    private void releaseWifiLock() {
        if (wifiLock != null) {
            if (wifiLock.isHeld()) {
                try {
                    wifiLock.release();
                } catch (RuntimeException ignored) {
                }
            }
            wifiLock = null;
        }
    }

    /** Stops serving for now; the service object may still receive another start before onDestroy. */
    private void shutdown() {
        running = false;
        eligible = false;
        workerMessage = 0;
        main.removeCallbacksAndMessages(null);
        if (foregroundStarted) {
            foregroundStarted = false;
            try {
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE);
            } catch (RuntimeException ignored) {
            }
        }
        releaseWifiLock();
        if (worker != null && !worker.isShutdown()) {
            worker.execute(() -> {
                long handle = relay;
                relay = 0;
                if (handle != 0) {
                    try {
                        engine.stop(handle);
                    } catch (LinkageError ignored) {
                    }
                }
            });
        }
    }
}
