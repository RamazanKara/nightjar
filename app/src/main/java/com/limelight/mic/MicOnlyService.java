package com.limelight.mic;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.widget.Toast;

import androidx.core.app.NotificationCompat;
import androidx.core.app.ServiceCompat;
import androidx.core.content.ContextCompat;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.PcView;
import com.limelight.R;
import com.limelight.binding.PlatformBinding;
import com.limelight.binding.audio.MicRoute;
import com.limelight.binding.audio.SilentAudioRenderer;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.video.DiscardingDecoderRenderer;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.JniNativeApiTransport;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

/**
 * One sound-only session at a time, including when the screen is off. Speakers only uses a media playback
 * foreground service. Microphone only uses a microphone service and pauses for calls. Starting a game
 * stops either session because Nightjar shares one native connection.
 */
public class MicOnlyService extends Service {
    private static final String ACTION_START = BuildConfig.APPLICATION_ID + ".mic.START";
    private static final String ACTION_STOP = BuildConfig.APPLICATION_ID + ".mic.STOP";
    private static final String EXTRA_HOST = "host";
    private static final String EXTRA_PORT = "port";
    private static final String EXTRA_HTTPS_PORT = "httpsPort";
    private static final String EXTRA_UNIQUE_ID = "uniqueId";
    private static final String EXTRA_PC_NAME = "pcName";
    private static final String EXTRA_PC_UUID = "pcUuid";
    private static final String EXTRA_SERVER_ID = "serverId";
    private static final String EXTRA_SERVER_CERT = "serverCert";
    private static final String CHANNEL = "mic_only";
    private static final int NOTIFICATION = 0x4d49;
    private static final int ENDED_NOTIFICATION = 0x4d4a;
    // How often an unavailable microphone (another app holds it) is tried again, and how long a try has to fail.
    private static final long MIC_RETRY_MS = 5000;
    private static final long MIC_CONFIRM_MS = 2000;
    // How often the PC is asked whether another device's microphone plays (GET /session).
    private static final long BUSY_POLL_MS = 3000;

    // Whether a session runs in this process; a stream start asks it to end only then.
    private static volatile boolean running;
    private static volatile String speakersPc;
    private boolean speakers;
    private static final String EXTRA_SPEAKERS = "speakersOnly";

    public static boolean playingSpeakers(String uuid) {
        return uuid != null && uuid.equals(speakersPc);
    }

    public static void stopSpeakers(Context context, String uuid) {
        if (playingSpeakers(uuid)) {
            context.startService(new Intent(context, MicOnlyService.class).setAction(ACTION_STOP)
                    .putExtra(EXTRA_PC_UUID, uuid));
        }
    }

    /** Started by a visible PC menu, through {@link MicOnlyActivity}. Playback needs no microphone permission. */
    public static boolean startSpeakers(Context context, ComputerDetails computer, String uniqueId) {
        Intent service = speakersIntent(context, computer, uniqueId);
        return service != null && startSpeakers(context, service);
    }

    static Intent speakersIntent(Context context, ComputerDetails computer, String uniqueId) {
        Intent service = startIntent(context, computer, uniqueId);
        return service == null ? null : service.putExtra(EXTRA_SPEAKERS, true);
    }

    static String pcName(Intent service) {
        String name = service.getStringExtra(EXTRA_PC_NAME);
        return name == null ? "" : name;
    }

    static boolean isSpeakers(Intent service) {
        return service != null && service.getBooleanExtra(EXTRA_SPEAKERS, false);
    }

    static boolean startSpeakers(Context context, Intent service) {
        try {
            ContextCompat.startForegroundService(context, service);
            return true;
        } catch (RuntimeException e) {
            LimeLog.warning("Speakers only: the playback service was refused: " + e);
            return false;
        }
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private MicOnlySession session;
    private volatile NvConnection connection;
    // Where GET /session goes; null without the PC's pinned certificate.
    private HostEndpoint endpoint;
    private String pcName = "";
    private AudioManager audio;
    private AudioManager.OnModeChangedListener modeListener;
    private final Runnable callPoll = new Runnable() {
        @Override
        public void run() {
            int mode = audio.getMode();
            modeChanged(mode);
            main.postDelayed(this, MicOnlySession.callPollMs(mode));
        }
    };
    private final Runnable micRetry = this::retryMicrophone;
    private final Runnable micConfirm = this::confirmMicrophone;
    // A retry that has not failed yet.
    private boolean micRetrying;
    private WifiManager.WifiLock wifiLock;
    private WifiManager.WifiLock lowLatencyLock;
    // Asks the PC about the microphone; one per session, shut down with it.
    private ScheduledExecutorService busyPoll;
    private PowerManager.WakeLock wakeLock;
    // What the connection said last, shown when it fails.
    private volatile String lastMessage;

    /** The intent that starts a session with {@code computer}, or null when the PC has no address to reach. */
    public static Intent startIntent(Context context, ComputerDetails computer, String uniqueId) {
        if (computer.activeAddress == null) return null;
        Intent intent = new Intent(context, MicOnlyService.class).setAction(ACTION_START);
        intent.putExtra(EXTRA_HOST, computer.activeAddress.address);
        intent.putExtra(EXTRA_PORT, computer.activeAddress.port);
        intent.putExtra(EXTRA_HTTPS_PORT, computer.httpsPort);
        intent.putExtra(EXTRA_UNIQUE_ID, uniqueId);
        intent.putExtra(EXTRA_PC_NAME, computer.displayName());
        intent.putExtra(EXTRA_PC_UUID, computer.uuid);
        intent.putExtra(EXTRA_SERVER_ID, computer.serverId());
        try {
            if (computer.serverCert != null) intent.putExtra(EXTRA_SERVER_CERT, computer.serverCert.getEncoded());
        } catch (CertificateEncodingException e) {
            LimeLog.warning("Microphone only: the PC's certificate could not be encoded: " + e);
        }
        return intent;
    }

    /**
     * Effective classic Bluetooth SCO mic opt-in for MIC_ONLY sessions: since no game audio plays,
     * classic Bluetooth HFP/SCO does not degrade stream audio quality, so AUTO and BLUETOOTH input
     * modes default to allowing Bluetooth headsets (nightjar#297).
     */
    public static boolean effectiveAllowBluetoothMic(MicRoute.InputMode mode, boolean prefAllowBluetooth) {
        if (prefAllowBluetooth) {
            return true;
        }
        MicRoute.InputMode resolved = mode != null ? mode : MicRoute.InputMode.AUTO;
        return resolved == MicRoute.InputMode.AUTO || resolved == MicRoute.InputMode.BLUETOOTH;
    }

    /** Ends a running session, if there is one: a stream is about to start. */
    public static void stop(Context context) {
        if (!running) return;
        context.startService(new Intent(context, MicOnlyService.class).setAction(ACTION_STOP));
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        // Stop, or a restart by the system, which has no session to go back to. Neither came from
        // startForegroundService, so the service may stop without having been in the foreground.
        if (intent == null || !ACTION_START.equals(intent.getAction())) {
            // A previously opened menu must not stop another PC or a new microphone session.
            if (running && intent != null && intent.hasExtra(EXTRA_PC_UUID)
                    && !playingSpeakers(intent.getStringExtra(EXTRA_PC_UUID))) return START_NOT_STICKY;
            end(null);
            return START_NOT_STICKY;
        }
        // Another PC, or the same again: the old session closes, the service stays.
        teardown(null);
        lastMessage = null;
        pcName = pcName(intent);
        speakers = intent.getBooleanExtra(EXTRA_SPEAKERS, false);
        session = new MicOnlySession();
        if (!enterForeground()) {
            Toast.makeText(this, getString(R.string.mic_only_failed, pcName), Toast.LENGTH_LONG).show();
            session.end();
            // Stopping before startForeground succeeded would crash the app after startForegroundService;
            // enterForeground has put a short service in the foreground for this stop. Only this start's stop:
            // a newer start keeps the service.
            main.post(() -> stopSelf(startId));
            return START_NOT_STICKY;
        }
        // Audio can stay connected while a different PC's game library is in front.
        com.limelight.nvstream.AutoRateCheck.streamOpened();
        running = true;
        if (speakers) speakersPc = intent.getStringExtra(EXTRA_PC_UUID);
        X509Certificate cert = null;
        byte[] der = intent.getByteArrayExtra(EXTRA_SERVER_CERT);
        if (der != null) {
            try {
                cert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new java.io.ByteArrayInputStream(der));
            } catch (CertificateException e) {
                LimeLog.warning("Microphone only: the PC's certificate could not be read: " + e);
                end(getString(R.string.mic_only_failed, pcName));
                return START_NOT_STICKY;
            }
        }
        StreamConfiguration config = new StreamConfiguration.Builder()
                .setHostIdentity(intent.getStringExtra(EXTRA_PC_UUID), intent.getStringExtra(EXTRA_SERVER_ID))
                .setApp(speakers ? NvApp.speakersOnly(getString(R.string.speakers_only_action))
                        : NvApp.micOnly(getString(R.string.mic_only_action)))
                // The host negotiates a stream it never sends; these are the input-only defaults.
                .setResolution(1280, 720)
                .setLaunchRefreshRate(30)
                .setRefreshRate(30)
                .setBitrate(500)
                .enableLocalAudioPlayback(true)
                .setMaxPacketSize(1392)
                .setRemoteConfiguration(StreamConfiguration.STREAM_CFG_AUTO)
                .setSupportedVideoFormats(MoonBridge.VIDEO_FORMAT_H264)
                .setAudioConfiguration(MoonBridge.AUDIO_CONFIGURATION_STEREO)
                .build();
        connection = new NvConnection(getApplicationContext(),
                new ComputerDetails.AddressTuple(intent.getStringExtra(EXTRA_HOST), intent.getIntExtra(EXTRA_PORT, 0)),
                intent.getIntExtra(EXTRA_HTTPS_PORT, 0), intent.getStringExtra(EXTRA_UNIQUE_ID), config,
                PlatformBinding.getCryptoProvider(this), cert);
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(this);
        acquireLocks();
        if (speakers) {
            connection.start(new AndroidAudioRenderer(this, false, null,
                            prefs.audioOutputDevice, true, prefs.soundBufferMs),
                    new DiscardingDecoderRenderer(), new Listener(connection));
            return START_NOT_STICKY;
        }
        MicRoute.InputMode micMode = MicRoute.InputMode.fromKey(prefs.micInputDevice);
        connection.setMicrophoneInputSelection(micMode.key, effectiveAllowBluetoothMic(micMode, prefs.micAllowBluetooth));
        watchCalls();
        LimeLog.info("Microphone only: connecting to " + pcName);
        NvConnection started = connection;
        started.setMicrophoneNoticeListener(() -> microphoneNotice(started));
        endpoint = HostEndpoint.of(intent.getStringExtra(EXTRA_PC_UUID),
                new ComputerDetails.AddressTuple(intent.getStringExtra(EXTRA_HOST), intent.getIntExtra(EXTRA_PORT, 0)),
                intent.getIntExtra(EXTRA_HTTPS_PORT, 0), cert, intent.getStringExtra(EXTRA_UNIQUE_ID),
                PlatformBinding.getCryptoProvider(this));
        started.start(new SilentAudioRenderer(), new DiscardingDecoderRenderer(), new Listener(started));
        return START_NOT_STICKY;
    }

    /**
     * Puts the service in the foreground as a microphone service. Android 14 and later refuse that without the
     * microphone permission; the service then goes to the foreground as a short service instead, only so it can stop.
     */
    private boolean enterForeground() {
        try {
            ServiceCompat.startForeground(this, NOTIFICATION, notification(session.phase()),
                    speakers && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                            ? ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                            : Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ? ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE : 0);
            return true;
        } catch (RuntimeException e) {
            LimeLog.warning("Microphone only: the foreground service was refused: " + e);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            try {
                ServiceCompat.startForeground(this, NOTIFICATION, notification(session.phase()),
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_SHORT_SERVICE);
            } catch (RuntimeException e) {
                LimeLog.warning("Microphone only: the short foreground service was refused too: " + e);
            }
        }
        return false;
    }

    // Android 14: a short service (the failed-start fallback) that outlives its time.
    @Override
    public void onTimeout(int startId) {
        LimeLog.warning("Microphone only: the short foreground service timed out");
        stopSelf();
    }

    // Android 15 and later.
    @Override
    public void onTimeout(int startId, int fgsType) {
        LimeLog.warning("Microphone only: the foreground service timed out (" + fgsType + ")");
        end(null);
    }

    @Override
    public void onDestroy() {
        teardown(null);
        super.onDestroy();
    }

    /** Ends the session: the connection closes and the service goes; {@code reason} non-null stays as a notification. */
    private void end(String reason) {
        teardown(reason);
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE);
        if (reason != null) {
            if (androidx.core.app.NotificationManagerCompat.from(this).areNotificationsEnabled()) {
                notifications().notify(ENDED_NOTIFICATION, builder()
                        .setContentTitle(getString(speakers ? R.string.speakers_only_action : R.string.mic_only_stopped))
                        .setContentText(reason)
                        .setAutoCancel(true)
                        .build());
            } else {
                // Notifications are off, so the ended notification above would never be seen:
                // say the reason in-app instead of ending silently.
                LimeLog.severe("Microphone only ended (" + reason +
                        ") but notifications are disabled; showing the reason in-app instead");
                main.post(() -> Toast.makeText(this, reason, Toast.LENGTH_LONG).show());
            }
        }
        stopSelf();
    }

    /** Closes the session's connection and lets go of what it held; the service and its notification stay. */
    private void teardown(String reason) {
        main.removeCallbacks(callPoll);
        main.removeCallbacks(micRetry);
        main.removeCallbacks(micConfirm);
        micRetrying = false;
        if (busyPoll != null) busyPoll.shutdownNow();
        busyPoll = null;
        if (modeListener != null && audio != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            audio.removeOnModeChangedListener(modeListener);
        }
        modeListener = null;
        releaseLocks();
        NvConnection closing = connection;
        connection = null;
        lastMessage = null;
        if (session != null) session.end();
        if (running) com.limelight.nvstream.AutoRateCheck.streamClosed();
        running = false;
        speakersPc = null;
        if (closing != null) {
            LimeLog.info("Microphone only: ending" + (reason != null ? " (" + reason + ")" : ""));
            // Stopping waits for the native connection to close.
            closing.setMicrophoneNoticeListener(null);
            new Thread(closing::stop, "Microphone only stop").start();
        }
    }

    private void watchCalls() {
        audio = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
        if (audio == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            modeListener = this::modeChanged;
            audio.addOnModeChangedListener(ContextCompat.getMainExecutor(this), modeListener);
            modeChanged(audio.getMode());
        } else {
            callPoll.run();
        }
    }

    // On the main thread.
    private void modeChanged(int mode) {
        if (session == null || !session.audioMode(mode)) return;
        LimeLog.info("Microphone only: " + (session.muted() ? "paused for a call" : "the call ended, sending again"));
        applyMute();
        showPhase();
    }

    // On the capture thread: the microphone failed (another app holds it, or it stopped working).
    private void microphoneNotice(NvConnection owner) {
        if (!owner.takeMicrophoneFailure()) return;
        main.post(() -> {
            if (connection != owner) return;
            LimeLog.warning("Microphone only: the microphone is unavailable");
            micRetrying = false;
            main.removeCallbacks(micConfirm);
            if (session.unavailable()) showPhase();
            main.removeCallbacks(micRetry);
            main.postDelayed(micRetry, MIC_RETRY_MS);
        });
    }

    private void retryMicrophone() {
        if (connection == null || !session.retries()) return;
        micRetrying = true;
        connection.setMicrophoneMuted(false);
        main.postDelayed(micConfirm, MIC_CONFIRM_MS);
    }

    // A retry that did not fail within MIC_CONFIRM_MS has the microphone back if it is really capturing: the
    // capture may not have started at all (the system microphone switch, an app-op), which fires no failure.
    private void confirmMicrophone() {
        if (!micRetrying || connection == null) return;
        micRetrying = false;
        if (!connection.isMicrophoneCapturing()) {
            main.removeCallbacks(micRetry);
            main.postDelayed(micRetry, MIC_RETRY_MS);
            return;
        }
        if (session.available()) {
            LimeLog.info("Microphone only: the microphone is back");
            showPhase();
        }
    }

    // From connectionStarted: asks the PC every BUSY_POLL_MS whether another device's microphone plays instead.
    private void pollBusy() {
        if (endpoint == null) {
            LimeLog.warning("Microphone only: no pinned certificate, so the PC is not asked about the microphone");
            return;
        }
        NvConnection owner = connection;
        NativeApiClient client = new NativeApiClient(new JniNativeApiTransport(), endpoint);
        busyPoll = Executors.newSingleThreadScheduledExecutor(r -> new Thread(r, "Microphone only busy"));
        busyPoll.scheduleWithFixedDelay(new Runnable() {
            private String lastError;

            @Override
            public void run() {
                boolean busy;
                try {
                    busy = client.session().microphoneBusy;
                    lastError = null;
                } catch (NativeApiException | RuntimeException e) {
                    // Said once per kind of failure; the next answer counts again.
                    if (!String.valueOf(e.getMessage()).equals(lastError)) {
                        LimeLog.warning("Microphone only: the PC's session could not be read: " + e.getMessage());
                    }
                    lastError = String.valueOf(e.getMessage());
                    return;
                }
                main.post(() -> {
                    if (connection != owner || !session.busy(busy)) return;
                    LimeLog.info("Microphone only: " + (busy ? "another device's microphone plays on the PC"
                            : "the PC plays this microphone again"));
                    showPhase();
                });
            }
        }, BUSY_POLL_MS, BUSY_POLL_MS, TimeUnit.MILLISECONDS);
    }

    // While connecting too: the microphone starts with the connection, before connectionStarted gets here.
    private void applyMute() {
        if (connection != null) connection.setMicrophoneMuted(session.muted());
    }

    private void showPhase() {
        if (session.phase() == MicOnlySession.Phase.ENDED) return;
        notifications().notify(NOTIFICATION, notification(session.phase()));
    }

    private String channel() {
        return speakers ? "speakers_only" : CHANNEL;
    }

    private NotificationManager notifications() {
        NotificationManager manager = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && manager.getNotificationChannel(channel()) == null) {
            manager.createNotificationChannel(new NotificationChannel(channel(),
                    getString(speakers ? R.string.speakers_only_action : R.string.mic_only_action),
                    NotificationManager.IMPORTANCE_LOW));
        }
        return manager;
    }

    private NotificationCompat.Builder builder() {
        notifications();
        Intent open = new Intent(this, PcView.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        NotificationCompat.Builder builder = new NotificationCompat.Builder(this, channel())
                .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .setCategory(NotificationCompat.CATEGORY_SERVICE);
        return speakers ? builder.setSmallIcon(R.drawable.ic_stat_speaker) : builder.setSmallIcon(R.drawable.ic_stat_mic);
    }

    private Notification notification(MicOnlySession.Phase phase) {
        int title;
        switch (phase) {
            case LIVE:
                title = speakers ? R.string.speakers_only_action : R.string.mic_only_on;
                break;
            case PAUSED_FOR_CALL:
                title = R.string.mic_only_paused_call;
                break;
            case UNAVAILABLE:
                title = R.string.mic_only_unavailable;
                break;
            case BUSY:
                title = R.string.mic_only_busy;
                break;
            default:
                title = R.string.mic_only_connecting;
                break;
        }
        PendingIntent stop = PendingIntent.getService(this, 1,
                new Intent(this, MicOnlyService.class).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE);
        return builder()
                .setContentTitle(getString(title))
                .setContentText(pcName)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .addAction(R.drawable.ic_stop, getString(R.string.mic_only_stop), stop)
                .build();
    }

    // Wi-Fi at full power and the CPU awake while the screen is off. The low-latency lock works only with the
    // screen on and the app in front, so the high-performance one holds Wi-Fi up the rest of the time.
    private void acquireLocks() {
        // Each lock on its own: one the device refuses never costs the others. A field holds a lock only once
        // it is acquired, so releaseLocks never releases one that is not held.
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        if (wifi != null) {
            wifiLock = acquired(wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF,
                    BuildConfig.BRAND_NAME + " Microphone only"));
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                lowLatencyLock = acquired(wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY,
                        BuildConfig.BRAND_NAME + " Microphone only low latency"));
            }
        }
        PowerManager power = (PowerManager) getSystemService(Context.POWER_SERVICE);
        if (power != null) {
            PowerManager.WakeLock lock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK,
                    BuildConfig.BRAND_NAME + ":MicrophoneOnly");
            lock.setReferenceCounted(false);
            try {
                lock.acquire();
                wakeLock = lock;
            } catch (SecurityException e) {
                LimeLog.warning("Microphone only: a lock was refused: " + e);
            }
        }
    }

    /** {@code lock} once acquired, or null when the device refuses it (some Samsung devices do, as for streams). */
    private static WifiManager.WifiLock acquired(WifiManager.WifiLock lock) {
        lock.setReferenceCounted(false);
        try {
            lock.acquire();
            return lock;
        } catch (SecurityException e) {
            LimeLog.warning("Microphone only: a lock was refused: " + e);
            return null;
        }
    }

    private void releaseLocks() {
        if (wifiLock != null) wifiLock.release();
        if (lowLatencyLock != null) lowLatencyLock.release();
        if (wakeLock != null) wakeLock.release();
        wifiLock = null;
        lowLatencyLock = null;
        wakeLock = null;
    }

    /** The connection's events, on its own threads; each goes to the main thread for the session it belongs to. */
    private final class Listener implements NvConnectionListener {
        private final NvConnection owner;

        Listener(NvConnection owner) {
            this.owner = owner;
        }

        private void onMain(Runnable action) {
            main.post(() -> {
                if (connection == owner) action.run();
            });
        }

        @Override
        public void stageStarting(String stage) {
        }

        @Override
        public void stageComplete(String stage) {
        }

        @Override
        public void stageFailed(String stage, int portFlags, int errorCode) {
            LimeLog.warning("Microphone only: " + stage + " failed (" + errorCode + ")");
            onMain(() -> end(lastMessage != null ? lastMessage : getString(R.string.mic_only_failed, pcName)));
        }

        @Override
        public void connectionStarted() {
            onMain(() -> {
                if (!session.connected()) return;
                if (speakers) {
                    showPhase();
                    return;
                }
                // The PC took the session but not the microphone: nothing would reach it.
                int mic = MoonBridge.getMicrophoneState();
                if (mic != MoonBridge.MIC_STATE_READY) {
                    LimeLog.warning("Microphone only: the PC set up no microphone (" + mic + ")");
                    end(getString(R.string.mic_only_not_accepted, pcName));
                    return;
                }
                LimeLog.info("Microphone only: sending to " + pcName);
                pollBusy();
                applyMute();
                showPhase();
            });
        }

        @Override
        public void connectionTerminated(int errorCode) {
            LimeLog.info("Microphone only: the connection ended (" + errorCode + ")");
            onMain(() -> end(errorCode == MoonBridge.ML_ERROR_GRACEFUL_TERMINATION ? null
                    : getString(R.string.mic_only_failed, pcName)));
        }

        @Override
        public void connectionStatusUpdate(int connectionStatus) {
        }

        @Override
        public void displayMessage(String message) {
            if (connection == owner) {
                lastMessage = message;
            }
        }

        @Override
        public void displayTransientMessage(String message) {
        }

        @Override
        public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        }

        @Override
        public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        }

        @Override
        public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        }

        @Override
        public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {
        }

        @Override
        public void setControllerLED(short controllerNumber, byte r, byte g, byte b) {
        }
    }
}
