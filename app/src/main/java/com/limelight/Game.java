/**
 * Based on Moonlight Android by Cameron Gutman and contributors (GPL-3.0).
 * 2026-12-30 · RamazanKara's Rubylight (formerly Butterpollo) updated the stream layout for side cutouts.
 * https://github.com/RamazanKara/Rubylight
 */
package com.limelight;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.SteamControllerBleManager;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.pad.PointerMove;
import com.limelight.binding.input.touch.TrackpadPointer;
import com.limelight.binding.video.DecoderSetupFailure;
import com.limelight.binding.video.DisplayCapsReporter;
import com.limelight.binding.video.HdrFormatPolicy;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.LinkNoticeStatus;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PerfOverlayListener;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.StagedStreamExit;
import com.limelight.nvstream.AdaptiveBitrateController;
import com.limelight.nvstream.AdaptiveQualityController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.PyroWaveBitrateController;
import com.limelight.nvstream.RateChangeResult;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.LaunchConfirmation;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.GameGestures;
import com.limelight.ui.HostCursorShapes;
import com.limelight.ui.KeyboardOverlay;
import com.limelight.ui.LegacyKeyboardInsets;
import com.limelight.ui.PcKeyboardOverlay;
import com.limelight.ui.StreamOrientation;
import com.limelight.ui.StreamSafeAreaController;
import com.limelight.ui.StreamView;
import com.limelight.ui.VideoScaling;
import com.limelight.utils.ClipboardSync;
import com.limelight.utils.UiHelper;

import android.annotation.SuppressLint;
import android.annotation.TargetApi;
import android.app.Activity;
import android.app.KeyguardManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.hardware.display.DisplayManager;
import android.hardware.input.InputManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.View.OnGenericMotionListener;
import android.view.View.OnSystemUiVisibilityChangeListener;
import android.view.View.OnTouchListener;
import android.widget.TextView;

import java.util.Locale;

/**
 * Primary streaming session activity coordinating video surfaces, input routing, overlays,
 * recovery, and lifecycle helpers.
 */
public class Game extends Activity implements SurfaceHolder.Callback,
        OnGenericMotionListener, OnTouchListener, NvConnectionListener,
        OnSystemUiVisibilityChangeListener, GameGestures, StreamView.InputCallbacks,
        PerfOverlayListener, UsbDriverService.UsbDriverStateListener, View.OnKeyListener,
        com.limelight.ui.StreamWindow, com.limelight.binding.input.pad.PadPicturePicker.Host {
    // Each concern of the stream lives in a helper that holds this activity.
    final GameOverlays overlays = new GameOverlays(this);
    final GameKeyboardInput keyboardInput = new GameKeyboardInput(this);
    final GameTouchInput touchInput = new GameTouchInput(this);
    final com.limelight.binding.input.StylusButtonMapper stylusButtons =
            new com.limelight.binding.input.StylusButtonMapper(new com.limelight.binding.input.StylusButtonMapper.Dispatcher() {
                @Override public void sendMouseButton(byte button, boolean down) {
                    if (conn != null && conn.canSendInput()) {
                        if (down) conn.sendMouseButtonDown(button);
                        else conn.sendMouseButtonUp(button);
                    }
                }
                @Override public void sendKey(int keyCode, boolean down) {
                    if (keyboardTranslator == null) return;
                    if (down && (conn == null || !conn.canSendInput())) return;
                    keyboardInput.sendCustomKey(keyCode, down);
                }
                @Override public void sendShortcut(int... keyCodes) {
                    if (keyboardTranslator != null) {
                        keyboardInput.sendKeyboardShortcut(keyCodes);
                    }
                }
                @Override public void openControlCenter() {
                    showStreamMenu();
                }
            });
    final GameMenuActions menuActions = new GameMenuActions(this);

    String stylusButtonMapping(com.limelight.binding.input.StylusButtonMapper.Button button) {
        if (prefConfig == null || button == null) {
            return com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT;
        }
        switch (button) {
            case PRIMARY: return prefConfig.stylusButtonPrimary;
            case SECONDARY: return prefConfig.stylusButtonSecondary;
            case TERTIARY: return prefConfig.stylusButtonTertiary;
            case TAIL: return prefConfig.stylusButtonTail;
            default: return com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT;
        }
    }
    final GameAdaptation adaptation = new GameAdaptation(this);
    final GameStreamTips streamTips = new GameStreamTips(this);
    final GameRecovery streamRecovery = new GameRecovery(this);
    final GameVideoOutput videoOutput = new GameVideoOutput(this);
    final GameDeviceFrameGeneration deviceFrameGeneration = new GameDeviceFrameGeneration(this);
    final GameConnection streamConnection = new GameConnection(this);
    final GameStagedExit stagedExitController = new GameStagedExit(this);
    final GameRadialWheel radialWheel = new GameRadialWheel(this);
    final GameMagnifier magnifier = new GameMagnifier(this);
    final GameOnscreenControls onscreenControls = new GameOnscreenControls(this);
    private final GameStreamLoops streamLoops = new GameStreamLoops(this);
    final GameLifecycle lifecycle = new GameLifecycle(this);
    final GameBackground background = new GameBackground(this);
    final GameScreenHold screenHold = new GameScreenHold(this);
    final DarkSecondScreen darkSecondScreen = new DarkSecondScreen(this);
    private final RumbleLogFilter rumbleLogFilter = new RumbleLogFilter();

    static final class RumbleLogFilter {
        private static final int FIXED_SLOTS = 16;
        private final long[] motors = new long[FIXED_SLOTS];
        private final long[] triggers = new long[FIXED_SLOTS];
        private java.util.HashMap<Short, Long> extraMotors;
        private java.util.HashMap<Short, Long> extraTriggers;

        RumbleLogFilter() {
            java.util.Arrays.fill(motors, -1L);
            java.util.Arrays.fill(triggers, -1L);
        }

        synchronized boolean shouldLogMotor(short controller, short low, short high) {
            return record(motors, false, controller, low, high);
        }

        synchronized boolean shouldLogTriggers(short controller, short left, short right) {
            return record(triggers, true, controller, left, right);
        }

        private boolean record(long[] slots, boolean isTriggers, short controller, short first, short second) {
            long packed = (((long) first & 0xFFFFL) << 16) | ((long) second & 0xFFFFL);
            if (controller >= 0 && controller < slots.length) {
                if (slots[controller] == packed) return false;
                slots[controller] = packed;
                return true;
            }
            java.util.HashMap<Short, Long> map = isTriggers ? extraTriggers : extraMotors;
            if (map == null) {
                map = new java.util.HashMap<>();
                if (isTriggers) extraTriggers = map; else extraMotors = map;
            }
            Long prev = map.put(controller, packed);
            return prev == null || prev != packed;
        }
    }

    TrackpadPointer trackpadPointer;
    // Set while the host sends its cursor shapes for the Local cursor; read on the control thread.
    volatile HostCursorShapes hostCursorShapes;
    // Automatic mouse mode for this stream (GameTouchInput.updateHostCursorShapes), while the PC sends its cursor state.
    volatile com.limelight.binding.input.AutomaticMouse automaticMouse;
    boolean nativeTouchEnabled;
    // The modern controller's pointer touchpad, in the host's pixels as the screen touchpad is.
    final PointerMove pointerMove = new PointerMove();

    ControllerHandler controllerHandler;
    com.limelight.binding.input.pad.CoverControls coverControls;
    com.limelight.binding.audio.AudioHapticsEngine audioHapticsEngine;
    com.limelight.binding.input.haptics.UsbWaveformCompanion usbWaveformCompanion;
    com.limelight.binding.input.haptics.UsbRumbleCompanion usbRumbleCompanion;
    com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion btHidRumbleCompanion;
    KeyboardTranslator keyboardTranslator;
    KeyboardOverlay keyboardOverlay;
    PcKeyboardOverlay pcKeyboard;
    final InputManager.InputDeviceListener pcKeyboardDeviceListener = streamLoops.pcKeyboardDeviceListener();
    // The notice that Controllers is Off while a controller is connected, once a stream (GameConnection).
    com.limelight.preferences.ControllersChoice.OffNotice controllersOff;

    boolean desktopWindowFocused = true;
    boolean dispatchingDesktopTouch;
    // The on-screen controller, built the first time the controls are shown or their layout is edited.
    com.limelight.binding.input.pad.ModernController modernController;
    // An external gamepad is connected; with Hide while a controller is connected the on-screen controls leave.
    volatile boolean physicalControllerConnected;
    /** The connected external controllers, {model, name} in the order they connected (ControllerHandler.ModelListener). */
    java.util.List<String[]> controllerModels = java.util.Collections.emptyList();
    com.limelight.ui.MicButton micButton;
    com.limelight.ui.MenuButton menuButton;

    PreferenceConfiguration prefConfig;
    SharedPreferences tombstonePrefs;

    NvConnection conn;
    com.limelight.ui.ConnectingScreen spinner;
    volatile boolean displayedFailureDialog = false;
    volatile boolean connecting = false;
    // The second screen's stream has been started beside this one (DualScreen).
    boolean dualScreenStarted;
    // Names this first stream to its second (DualScreen.EXTRA_FIRST_STREAM).
    String dualScreenFirst;
    // Receives the other screen's stream's messages (DualScreen.link).
    BroadcastReceiver dualScreenLink;
    volatile boolean connected = false;
    boolean autoEnterPip = false;
    com.limelight.ui.AdaptiveLayout adaptiveLayout;
    boolean surfaceCreated = false;
    boolean attemptedConnection = false;
    volatile Thread connectionStopThread;
    int recoveryAttempts;
    long recoveryStartedAt;
    int recoveryAppId;
    String recoveryAppUuid;
    Runnable pendingRecovery;
    boolean recoveryHandoffInProgress;
    // Set when the last automatic recovery was refused because its attempts or window ran out.
    boolean recoveryBudgetExhausted;
    boolean recoveryCancelledOnPause;
    Intent stoppedStreamResumeIntent;
    // Set while an automatic Quick Suspend for device sleep is active so the stream survives sleep
    // even when Auto-reconnect is off and waits for unlock before reconnecting/unfreezing.
    boolean autoSuspendedForSleep;
    // Deduplicates ACTION_SCREEN_OFF, onPause() and onStop() within one sleep cycle.
    boolean sleepSuspendAttempted;
    // In-flight sleep-suspend request awaited on the background stop thread before ENet closes.
    java.util.concurrent.CountDownLatch pendingSleepSuspend;
    boolean screenStateReceiverRegistered;
    final BroadcastReceiver screenStateReceiver = streamLoops.screenStateReceiver();
    final Runnable recoveryTimeout = streamLoops::runRecoveryTimeout;
    int suppressPipRefCount = 0;
    android.app.Dialog streamMenu;
    Runnable streamMenuAction;
    LaunchConfirmation pendingConfirmation;
    String connectionErrorMessage;
    boolean hostActionInProgress;
    // Set while this device asks the host to end the session. Hosts drop the stream while
    // handling that request, often without an end message, so any termination is expected.
    volatile boolean hostExitRequested;
    volatile boolean foreground;
    // A screenshot worker can outlast a pause even when Android retains the same surface.
    volatile int foregroundGeneration;
    boolean restoreInputAfterMenu;
    final WindowFocusActionQueue windowFocusActions = new WindowFocusActionQueue();
    final Runnable runWindowFocusActions = streamLoops::runWindowFocusActions;
    int currentBitrate;
    // A bitrate the player set in the stream menu this session (0: none), which an automatic reconnect keeps
    // (GameRecovery.putSessionBitrate). Automatic bitrate stays off while it is set.
    int sessionManualBitrate;
    AdaptiveBitrateController adaptiveBitrate;
    PyroWaveBitrateController pyroWaveBitrate;
    boolean poorConnection;
    long adaptiveBitrateRetryAt;
    int adaptiveBitrateRetryTarget;
    // Automatic quality switched auto bitrate on for itself; the person's own choice was off.
    boolean qualityAutoBitrate;
    AdaptiveQualityController adaptiveQuality;
    AdaptiveQualityController.Target pendingQualityTarget;
    long qualityRequestSentAt;
    String qualityStatus;
    int qualityMaxWidth, qualityMaxHeight, qualityMaxFps;
    int qualityMaxFrameRateMilliHz;
    final Handler bitrateHandler = new Handler(Looper.getMainLooper());
    final com.limelight.utils.StreamHealth streamHealth = new com.limelight.utils.StreamHealth();
    com.limelight.utils.WifiDiagnostics wifiDiagnostics;
    com.limelight.utils.WifiDirectListening wifiDirect;
    int healthOriginalBitrate, healthTrialBitrate;
    // 0x553C rate changes, for a Rust stream whose host offered them; null otherwise.
    StreamRateChanges rateChanges;
    // Automatic bitrate on this device: one client-hint sample a second, as a 0x553C request.
    final Runnable updateRateChangeBitrate = streamLoops::runUpdateRateChangeBitrate;
    // Gives up on 0x553C requests the host left unanswered for StreamRateChanges.ANSWER_MS, loudly.
    final Runnable expireRateChanges = streamLoops::runExpireRateChanges;
    java.util.concurrent.ExecutorService streamHealthThread;
    // The quality tick, whole, through the decoder's door: ticks pause while a rebuild sets the decoder up again.
    final Runnable updateQuality = () -> videoOutput.whenDecoderReady("tick", streamLoops::runQualityTick);
    final Runnable updateBitrate = streamLoops::runUpdateBitrate;

    String pcName;
    String appName;
    NvApp app;
    float desiredRefreshRate;
    float panelMaxRefreshRate;
    // The rate chosen in Settings, before VRR raises it to the screen's top (nightjar#231).
    int requestedFrameRate;
    // The rate a stream votes and asks the PC for: the panel's top, or the rate chosen in Settings
    // when that is higher, so VRR never settles on a stale current mode. Equals panelMaxRefreshRate
    // with VRR off and under ARR.
    float vrrRefreshRate;
    // Mid-stream reconfigure (0x5532): a stream at the phone's native resolution, or at the
    // panel's top refresh rate, follows fold, window and panel changes without reconnecting.
    boolean nativeResolutionStream;
    // Any size but a preset, a custom one too: on a squarish screen the window keeps the shape the
    // stream was asked in (StreamOrientation.requested).
    boolean keepsRequestedShape;
    boolean fpsFollowsDisplay;
    int streamFps;
    // The size the decoder was set up for (the negotiated one) or a reconfigure changed it to; 0 until then.
    int streamWidth, streamHeight;
    float streamPanelHz;
    // The Orientation setting, and whether the host draws this stream at the shape asked for (its
    // virtual display), so a turned window can ask for a turned stream.
    int streamOrientation = StreamOrientation.AUTO;
    boolean hostShapesStream;
    int lastWindowOrientation = Configuration.ORIENTATION_UNDEFINED;
    final StreamReconfigureRequester reconfigureRequester = new StreamReconfigureRequester();
    final Runnable checkReconfigure = () -> videoOutput.whenDecoderReady("check", videoOutput::checkStreamReconfigure);
    final DisplayManager.DisplayListener inputDisplayListener = streamLoops.inputDisplayListener();
    // Whether this stream asked for HDR (setting on, HDR10 display and decoder).
    boolean streamHdr;
    // 10-bit formats offered for 10-bit SDR (the setting), without asking the PC for HDR.
    boolean streamSdr10;
    DisplayCapsReporter displayCapsReporter;

    boolean useArr;
    // The last successful vote made by this activity, not a measurement of the display's rate.
    Float appSurfaceFrameRateVote;
    PendingIntent pipDisconnectIntent;
    final BroadcastReceiver pipReceiver = streamLoops.pipReceiver();
    InputCaptureProvider inputCaptureProvider;
    int modifierFlags = 0;
    boolean grabbedInput = false;
    boolean cursorVisible = false;
    StreamView streamView;
    final StreamSafeAreaController safeArea = new StreamSafeAreaController(this);
    StreamView renderView;
    com.limelight.ui.StreamPresentation externalPresentation;
    com.limelight.ui.DesktopGestures desktopGestures;
    com.limelight.ui.GameTouchControls gameTouchControls;
    boolean outputSwitchPending;
    Surface videoSurface;
    int xrVideoWidth;
    int xrVideoHeight;
    /** Package-private factory set by GameStreamUiSetup for in-place OpenXR reconnect without a second Activity. */
    Runnable xrReconnectFactory;

    boolean isHidingOverlays;
    TextView notificationOverlayView;
    int requestedNotificationOverlayVisibility = View.GONE;
    TextView performanceOverlayView;
    View performanceOverlayScroll;
    // What the host last said about holding the bitrate down for the network; null when it has not.
    LinkNoticeStatus linkNotice;
    // The stream said once that the PC lowered the bitrate (GameAdaptation.noteLinkLowered).
    boolean linkLoweredTold;
    // The PC keeps this stream's bitrate: Never's takeover, the bitrate dialog's Keep my bitrate or a bitrate the
    // player chose in the stream went out (any bitrate change makes it stand back). GameAdaptation.keepBitrateFromMenu.
    boolean bitrateKept;
    // The bitrate the player last chose in this stream, which Keep my bitrate keeps; 0 for none.
    int playerBitrateKbps;
    // The bitrate this stream started with (negotiated), which Keep my bitrate keeps when the player chose none.
    int streamStartBitrateKbps;
    // The soft keyboard below Android 11, which tells an adjustNothing window nothing of it.
    LegacyKeyboardInsets legacyKeyboard;
    final Handler keyboardPanHandler = new Handler(Looper.getMainLooper());
    final Runnable keyboardPan = keyboardInput::updateKeyboardPan;
    // PerformanceOverlay.MODE_COMPACT, MODE_STATISTICS or MODE_DEBUG
    String overlayMode = PerformanceOverlay.MODE_COMPACT;
    // The corner the overlay prefers; OverlayPlacement moves it when controls cover that corner.
    com.limelight.ui.OverlayPlacement.Corner overlayCorner = com.limelight.ui.OverlayPlacement.Corner.TOP_LEFT;
    TextView streamMenuHint;
    // Every message of the stream goes through here: one at a time, lasting facts once per PC.
    private boolean controllersOnlyTold;
    final com.limelight.ui.StreamMessages messages = new com.limelight.ui.StreamMessages(
            this, () -> prefConfig != null && prefConfig.disableWarnings);
    /** USB devices during the stream: who comes along, the list and the question. */
    final GameUsb usb = new GameUsb(this);
    // Once the PC is known to take USB devices, until the stream stops.
    com.limelight.binding.usb.UsbForwarding usbForwarding;
    /** Join requests and guests of this device's game, on hosts that offer them. */
    StreamGuests streamGuests;
    // Instant Replay over 0x554A, on a host that offers Stream DVR for this stream (GameConnection.startStreamDvr).
    com.limelight.ui.StreamMenuDvrSection streamDvr;
    // Clipboard sync (0x5508) while this stream's PC runs it.
    volatile ClipboardSync clipboardSync;
    final Runnable showStreamMenuHint = overlays::showStreamMenuHint;
    // Says that a call paused the sound and the microphone, with the button that turns them on again.
    final GameCallNotice callNotice = new GameCallNotice(this);

    MediaCodecDecoderRenderer decoderRenderer;
    volatile com.limelight.binding.audio.AndroidAudioRenderer audioRenderer;
    int localStreamVolumePct = 100;
    boolean localStreamMuted;
    boolean reportedCrash;
    // The PC (or this device) ended the stream. A decoder failure after that is the stream going
    // away, not a decoder crash.
    volatile boolean streamTerminated;
    // Experimental: a TV that loses its HDMI signal takes the decoder down with it. Whether the
    // video display is off, invalid or gone, as of its last change.
    volatile boolean videoDisplayOff;

    // Experimental: on Android TV, an HDR stream ends in stages (see StagedStreamExit / GameStagedExit).
    final StagedStreamExit stagedExit = new StagedStreamExit();
    // True from the first finish() of a staged exit on; isFinishing() reports it so every
    // "is this stream ending" check in this class holds while the exit is staged.
    volatile boolean exiting;
    boolean exitFinished;

    WifiManager.WifiLock highPerfWifiLock;
    WifiManager.WifiLock lowLatencyWifiLock;

    boolean usbDriverServiceBound;
    boolean usbDriverReleased;
    UsbDriverService.UsbDriverBinder usbDriverBinder;
    final GameXboxRumbleQuestion xboxRumbleQuestion = new GameXboxRumbleQuestion(this);
    SteamControllerBleManager steamControllerBleManager;
    static final int REQUEST_BLUETOOTH_CONNECT = 0x5C26;
    final GameBluetoothRumbleQuestion bluetoothRumbleQuestion = new GameBluetoothRumbleQuestion(this);
    final com.limelight.ui.UsbControllerPromptHost usbControllerPrompt = new com.limelight.ui.UsbControllerPromptHost(
            this,
            true,
            () -> connected && foreground && streamMenu == null && !isInPictureInPictureMode()
                    && !isHidingOverlays && !bluetoothRumbleQuestion.isShowing()
                    && !usb.isQuestionOpen()
                    && !streamConnection.launchCurtain.isDown() && !(this instanceof GameSplitSide),
            kind -> {
                if (prefConfig != null) {
                    if (kind == com.limelight.binding.input.driver.UsbControllerPrompts.Kind.DUALSENSE) {
                        prefConfig.usbDualSense = true;
                        prefConfig.usbDualSenseHaptics = true;
                    } else if (kind == com.limelight.binding.input.driver.UsbControllerPrompts.Kind.SWITCH_PRO) {
                        prefConfig.usbSwitchPro = true;
                    }
                }
                if (usbDriverBinder != null) {
                    usbDriverBinder.reloadPreferencesAndScan();
                }
            },
            (dialog, onDismiss) -> menuActions.showStreamDialog(dialog, onDismiss),
            null);
    static final int REQUEST_BLUETOOTH_RUMBLE = 0x5C27;
    boolean btRumblePermissionInFlight;
    boolean btRumbleLeftForeground;
    ServiceConnection usbDriverServiceConnection = streamLoops.usbDriverServiceConnection();
    java.util.concurrent.ScheduledExecutorService nativeMenuThread;
    final Runnable hideSystemUi = streamLoops::runHideSystemUi;
    final Runnable toggleGrab = () -> touchInput.toggleInputGrab();
    private boolean backByController;

    public static final String ACTION_RETURN_TO_STREAM = BuildConfig.APPLICATION_ID + ".stream.RETURN";
    public static final String EXTRA_HOST = "Host";
    public static final String EXTRA_PORT = "Port";
    public static final String EXTRA_HTTPS_PORT = "HttpsPort";
    static final String EXTRA_SHORTCUT_TITLE = "ShortcutTitle";
    public static final String EXTRA_APP_NAME = "AppName";
    public static final String EXTRA_APP_ID = "AppId";
    public static final String EXTRA_APP_UUID = "AppUuid";
    /** Native library {@code install_id} when {@link #EXTRA_APP_UUID} is empty (Home launches on native hosts). */
    public static final String EXTRA_APP_STABLE_ID = "AppStableId";
    /** The cover's name in the art cache, for the connecting screen. */
    public static final String EXTRA_APP_ART_KEY = "AppArtKey";
    public static final String EXTRA_MONITOR_RESUME = "MonitorResume";
    public static final String EXTRA_SMALL_STREAM_INPUT_ONLY = "SmallStreamInputOnly";
    /** Joins the game already running on the host via {@code /resume} (e.g. "Stream here too" / "Join", nightjar#292). */
    public static final String EXTRA_JOIN_RUNNING = "rubylight.joinRunning";
    /** One PC-authorized launch that must never become an ordinary replacement. */
    public static final String EXTRA_PAUSE_AND_PLAY = "rubylight.pauseAndPlay";
    public static final String EXTRA_UNIQUEID = "UniqueId";
    public static final String EXTRA_PC_UUID = "UUID";
    public static final String EXTRA_SERVER_ID = "ServerId";
    public static final String EXTRA_PC_NAME = "PcName";
    /** The running game this start replaces, named in the host's confirmation prompt. */
    public static final String EXTRA_REPLACED_APP_NAME = "ReplacedAppName";
    public static final String EXTRA_APP_HDR = "HDR";
    public static final String EXTRA_SERVER_CERT = "ServerCert";
    // The network the stream started on (StreamLayers.Network), kept across reconnects and handoffs.
    static final String EXTRA_STREAM_NETWORK = "StreamNetwork";
    static final String EXTRA_STREAM_PROFILE = "StreamProfile";
    static final String EXTRA_RECOVERY_MEDIA_FAILURE = "RecoveryMediaFailure";
    // Packed full chroma failed in this session and the reconnect runs without it (not the setting).
    static final String EXTRA_PACKED_OFF = "PackedChromaOff";
    // No output took Dolby Digital in IEC 61937 bursts: this chain of starts goes on with Opus.
    static final String EXTRA_SPDIF_OFF = "SpdifOff";
    // Recovery carries the shown flag in the launch intent. Each connection reports its own status.
    private static final String EXTRA_PASSTHROUGH_NOTICE = "rubylight.passthroughNotice";
    static final String EXTRA_MICROPHONE_MUTED = "rubylight.microphoneMuted";
    // The mouse mode the player locked with the mouse mode hotkeys (AutomaticMouse.locked), which lasts for the stream
    // and its automatic reconnects.
    static final String EXTRA_MOUSE_MODE_LOCK = "rubylight.mouseModeLock";
    // Where the system keys go since the hotkey was used; an automatic reconnect starts from this intent.
    static final String EXTRA_SYSTEM_KEYS = "rubylight.systemKeys";
    // The magnifier is open, which lasts for the stream and its automatic reconnects.
    static final String EXTRA_MAGNIFIER_OPEN = "rubylight.magnifierOpen";
    // When the user returned from that trip: marks the resume and starts its own deadline.
    static final String EXTRA_TRIP_RESUME_STARTED = "rubylight.tripResumeStarted";

    /** Says that Controllers is Off, the one time it is due with {@code connected} controllers here. */
    void sayControllersOff(int connected) {
        if (controllersOff != null && !isFinishing() && controllersOff.take(connected)) {
            messages.follow(getString(R.string.stream_controllers_off));
        }
    }

    @Override
    public boolean isFinishing() {
        return exiting || super.isFinishing();
    }

    @Override
    public void finish() {
        com.limelight.ui.UiSoundscape.releaseForStream(this);
        if (stagedExitController.finish()) finishSuper();
    }

    void finishSuper() {
        super.finish();
        com.limelight.console.GameLaunchArt.returning(this);
    }

    // For a hand-off to a new stream activity (reconnect, new intent; GameRecovery.handOff): the stream is not ending.
    void finishNow() {
        exitFinished = true;
        super.finish();
    }

    private Context preparedControls;

    @Override public Context preparedControls() { return preparedControls; }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        com.limelight.ui.AppTheme.apply(this);
        com.limelight.nvstream.AutoRateCheck.streamOpened();
        super.onCreate(savedInstanceState);
        // A return notification that outlived its process has no authority to open a stream.
        if (ACTION_RETURN_TO_STREAM.equals(getIntent().getAction())) {
            finishNow();
            return;
        }
        // A hand-off in split screen starts this screen with CLEAR_TASK (GameRecovery.handOff). The copies of this
        // intent that later starts make (the next hand-off, the second screen) must not clear a task themselves, nor
        // go without an animation because a held picture came with this one.
        getIntent().setFlags(getIntent().getFlags()
                & ~(Intent.FLAG_ACTIVITY_CLEAR_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION));
        // One connection to a PC at a time: a stream ends Microphone only, whose close it then waits for.
        com.limelight.mic.MicOnlyService.stop(this);
        xboxRumbleQuestion.streamStarts();
        bluetoothRumbleQuestion.streamStarts();
        bluetoothRumbleQuestion.restore(savedInstanceState);
        usbControllerPrompt.restore(savedInstanceState);
        preparedControls = com.limelight.ui.PluginSession.prepareControls(this);
        streamConnection.onCreate(savedInstanceState);
        if (!streamConnection.streamFailed) {
            lifecycle.registerScreenStateReceiver();
        }
        // Settings › Show motion readings; does nothing while it is off.
        com.limelight.binding.input.GyroDiagnosticOverlay.attach(this);
    }

    static boolean isValidLaunch(String host, int port, String uniqueId, int appId, String appUuid) {
        return host != null && !host.trim().isEmpty() && port > 0 && port <= 65535
                && uniqueId != null && !uniqueId.isEmpty()
                && (appId != StreamConfiguration.INVALID_APP_ID || (appUuid != null && !appUuid.isEmpty()));
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (coverControls != null) coverControls.release();
        lifecycle.onConfigurationChanged(newConfig);
    }

    public void setMetaKeyCaptureState(boolean enabled) { keyboardInput.setMetaKeyCaptureState(enabled); }

    /** Split screen, a freeform window or picture-in-picture: the stream does not fill the screen. */
    boolean inWindow() { return isInMultiWindowMode() || isInPictureInPictureMode(); }

    /** Whether the device screen is interactive; defaults to true if PowerManager is unavailable. */
    boolean isScreenInteractive() {
        if (getBaseContext() == null) return true;
        PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
        return pm == null || pm.isInteractive();
    }

    /** Whether the lock screen is currently active; defaults to false if KeyguardManager is unavailable. */
    boolean isKeyguardLocked() {
        if (getBaseContext() == null) return false;
        KeyguardManager km = (KeyguardManager) getSystemService(Context.KEYGUARD_SERVICE);
        return km != null && km.isKeyguardLocked();
    }

    /** Returns and clears any in-flight sleep-suspend completion latch. */
    java.util.concurrent.CountDownLatch takePendingSleepSuspend() {
        java.util.concurrent.CountDownLatch latch = pendingSleepSuspend;
        pendingSleepSuspend = null;
        return latch;
    }

    void reapplySystemKeys() { lifecycle.reapplySystemKeys(); }

    /** A key or a click in such a stream says why nothing happens, once. */
    void controllersOnlyUsed() {
        if (!connected || controllersOnlyTold || !controllersOnly()) return;
        controllersOnlyTold = true;
        runOnUiThread(() -> messages.alert(R.string.stream_controllers_only, android.widget.Toast.LENGTH_LONG));
    }

    Boolean systemKeysToggled() {
        android.content.Intent intent = getIntent();
        return intent != null && intent.hasExtra(EXTRA_SYSTEM_KEYS)
                ? intent.getBooleanExtra(EXTRA_SYSTEM_KEYS, false) : null;
    }

    /** A co-op stream: the PC takes only controllers, so mouse and keyboard stay this device's. */
    boolean controllersOnly() {
        return conn != null && conn.controllersOnly();
    }

    boolean sendsSystemKeys() {
        return !controllersOnly() && prefConfig != null && prefConfig.sendsSystemKeys(inWindow(), systemKeysToggled());
    }

    /**
     * Strict runtime gate for {@link com.limelight.binding.input.KeyboardAccessibilityService}:
     * true only while this stream activity is active, focused, grabbed, unobstructed by menus or
     * dialogs, without the system soft keyboard open, and configured to send system keys.
     */
    boolean isCapturingAccessibilitySystemKeys() {
        return foreground
                && desktopWindowFocused
                && connected
                && grabbedInput
                && !isFinishing()
                && !isDestroyed()
                && streamMenu == null
                && spinner == null
                && (streamConnection == null || streamConnection.launchConfirmationDialog == null)
                && (keyboardInput == null || !keyboardInput.isSystemKeyboardVisible())
                && sendsSystemKeys();
    }

    @Override
    public void onUserLeaveHint() {
        super.onUserLeaveHint();
        lifecycle.onUserLeaveHint();
    }

    @Override
    @TargetApi(Build.VERSION_CODES.R)
    public boolean onPictureInPictureRequested() {
        return lifecycle.onPictureInPictureRequested();
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        screenHold.noteInput(event);
        // A direct press can reach a split-screen window before its focus notification.
        // Only callbacks inside this dispatch may use that press as evidence of interaction.
        boolean previous = dispatchingDesktopTouch;
        dispatchingDesktopTouch = lifecycle.isDesktopPointerTouch(event);
        try {
            return super.dispatchTouchEvent(event);
        } finally {
            dispatchingDesktopTouch = previous;
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (coverControls != null) coverControls.sync();
        lifecycle.onWindowFocusChanged(hasFocus);
    }

    @Override public boolean isWindowedStream() { return videoOutput.isWindowedStream(); }
    protected boolean windowCoversDisplay() { return videoOutput.windowCoversDisplay(); }
    @Override public boolean usesFullDisplayForVideo() { return videoOutput.usesFullDisplayForVideo(); }
    @Override public boolean fitsFullWidth(int width, int height) { return videoOutput.fitsFullWidth(width, height); }
    @Override public boolean keepsCornersClear() { return prefConfig != null && VideoScaling.keepsCornersClear(prefConfig.videoScaling); }

    @Override
    public void onTopResumedActivityChanged(boolean isTopResumedActivity) {
        super.onTopResumedActivityChanged(isTopResumedActivity);
        lifecycle.followFocusForAudio(isTopResumedActivity || playsWhilePaused());
    }

    @Override
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode) {
        super.onMultiWindowModeChanged(isInMultiWindowMode);
        if (coverControls != null) coverControls.sync();
        lifecycle.onMultiWindowModeChanged(isInMultiWindowMode);
    }

    @Override
    protected void onDestroy() {
        com.limelight.ui.UiSoundscape.releaseForStream(this);
        com.limelight.ui.UiSoundscape.resumeAfterStream(this);
        com.limelight.binding.input.GyroDiagnosticOverlay.detach(this);
        com.limelight.nvstream.AutoRateCheck.streamClosed();
        lifecycle.onDestroy();
        super.onDestroy();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // The notification only brings this task forward. The original intent still names the stream.
        if (!ACTION_RETURN_TO_STREAM.equals(intent.getAction())) lifecycle.onNewIntent(intent);
    }

    @Override
    protected void onStart() {
        super.onStart();
        com.limelight.ui.UiSoundscape.suspendForStream(this);
        background.onStart();
        // Keep a pairing link waiting even during a short trip to another app.
        com.limelight.preferences.LinkGate.hold(this);
        if (adaptiveLayout != null) adaptiveLayout.start();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (coverControls != null) coverControls.resume(true);
        com.limelight.ui.UiSoundscape.suspendForStream(this);
        if (!playedOnWhilePaused) lifecycle.onResume();
        playedOnWhilePaused = false;
    }

    @Override
    protected void onPause() {
        if (coverControls != null) coverControls.resume(false);
        playedOnWhilePaused = playsWhilePaused() && !isFinishing();
        if (!playedOnWhilePaused) lifecycle.onPause();
        super.onPause();
    }

    /** Paused with the stream playing on; what a pause does waits for the stop. */
    private boolean playedOnWhilePaused;

    /** A TV can start the lower window already paused. Give it the same lifecycle as a visible split side. */
    void playWhileVisibleBehind() {
        if (playedOnWhilePaused || foreground || isFinishing() || streamConnection.streamFailed) return;
        playedOnWhilePaused = true;
        lifecycle.onResume();
    }

    /** Off screen: what the pause left undone is due now. */
    private void endPlayingWhilePaused() {
        if (!playedOnWhilePaused) return;
        playedOnWhilePaused = false;
        lifecycle.onPause();
        // Its controllers played on without the focus; off screen nothing else stops them and their rumble.
        if (controllerHandler != null) controllerHandler.setInputEnabled(false);
    }

    /** Whether the stream plays on while it is paused but on screen: a split screen side under its own Control Center. */
    protected boolean playsWhilePaused() {
        return false;
    }

    /** Whether the controllers play and rumble: with the focus. A split screen side's do without it too. */
    protected boolean controllersPlay(boolean hasFocus) {
        return hasFocus;
    }

    /** A headset taken off keeps the stream, silent and unseen; links go on waiting for its end. */
    private boolean sleepsWithHeadset() {
        if (!holdsStreamAcrossXrSleep() || isFinishing() || isChangingConfigurations()) return false;
        silenceXrStreamForSleep();
        hideXrStreamOutput();
        return true;
    }

    @Override
    protected void onStop() {
        super.onStop();
        com.limelight.ui.UiSoundscape.releaseForStream(this);
        endPlayingWhilePaused();
        if (sleepsWithHeadset()) return;
        if (background.onStop()) return;
        // Home, or the screen going off; a finishing screen has been through finish or is handing off.
        if (!isFinishing() && !isChangingConfigurations()) streamConnection.playerLeft();
        if (!isChangingConfigurations()) com.limelight.ui.UiSoundscape.resumeAfterStream(this);
        com.limelight.preferences.LinkGate.release(this, this);
        lifecycle.onStopAfterLinkGate();
    }

    @Override
    public void onBackPressed() {
        onBack(backByController);
    }

    void onBack(boolean byController) {
        if (!lifecycle.onBack(byController)) super.onBackPressed();
    }

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(UiHelper.localeContext(base));
    }

    public void leaveStreamFromController() { menuActions.leaveStreamFromController(); }
    @Override public void onControllerInput() { screenHold.noteInput(); }
    public void showStreamMenu() { menuActions.showStreamMenu(false); }
    /** A controller, remote or key opened the menu: its first tile shows focus at once, so the next press moves it. */
    public void showStreamMenuFromController() { menuActions.showStreamMenu(true); }
    public void steerStreamMenu(int keyCode) { menuActions.steerStreamMenu(keyCode); }

    static StringBuilder healthText(Context context, com.limelight.utils.StreamHealth.Report report, String connection) {
        return GameStatusText.healthText(context, report, connection);
    }

    static boolean healthTrialAllowed(boolean adaptiveBitrate, boolean rateChangeBitrate, boolean adaptiveQuality) {
        return GameStatusText.healthTrialAllowed(adaptiveBitrate, rateChangeBitrate, adaptiveQuality);
    }

    boolean onscreenControlsShown() { return onscreenControls.onscreenControlsShown(); }
    void setPhysicalControllerConnected(boolean connected) {
        onscreenControls.setPhysicalControllerConnected(connected);
        streamConnection.controllerPresenceChanged(connected);
    }
    void setControllerModels(java.util.List<String[]> models) { onscreenControls.setControllerModels(models); }
    void onGameButtonsEditing() { onscreenControls.onGameButtonsEditing(); }
    void hideOnscreenControllers() { onscreenControls.hideOnscreenControllers(); }
    void showOnscreenController() { onscreenControls.showOnscreenController(); }
    void ensureOnscreenControllers() { onscreenControls.ensureOnscreenControllers(); }

    interface RouteProbe { String problem(String host, int port); }

    static String rateChangeText(Context context, RateChangeResult result) {
        return GameStatusText.rateChangeText(context, result);
    }

    static String rateChangeReason(Context context, int reason) {
        return GameStatusText.rateChangeReason(context, reason);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        com.limelight.binding.input.InputArrival.note(conn, event);
        screenHold.noteInput();
        if (event.getKeyCode() == KeyEvent.KEYCODE_UNKNOWN
                && (event.getFlags() & KeyEvent.FLAG_FALLBACK) == 0
                && (com.limelight.binding.input.JoyConMapping.isLeftDpadScanCode(event.getScanCode())
                        || com.limelight.binding.input.ControllerButtonMap.isScanCodeSource(
                                com.limelight.binding.input.ControllerButtonMap.sourceForKey(
                                        event.getKeyCode(), event.getScanCode())))) {
            int source = event.getSource();
            InputDevice dev = event.getDevice();
            boolean controller = (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                    || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
                    || (dev != null && ((dev.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                            || (dev.getSources() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK));
            if (controller) {
                if (event.getAction() == KeyEvent.ACTION_DOWN && handleKeyDown(event)) return true;
                if (event.getAction() == KeyEvent.ACTION_UP && handleKeyUp(event)) return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    boolean isSteamControllerLizardEvent(InputDevice device) {
        if (device == null) {
            return false;
        }
        // On a cable or the puck Android keeps the keyboard and mouse the controller's firmware plays.
        // A live Bluetooth link can have the same name as an unclaimed USB controller.
        if (SteamController2026Driver.isUsbOrPuck(device.getVendorId(), device.getProductId())) {
            return UsbDriverService.drivesSteamController(device.getVendorId(), device.getProductId());
        }
        return steamControllerBleManager != null
                && steamControllerBleManager.hasLiveLink()
                && ((device.getVendorId() == SteamController2026Driver.VALVE_VENDOR_ID
                        && device.getProductId() == SteamController2026Driver.PRODUCT_ID_BLE)
                    || SteamControllerBleManager.looksLikeSteamControllerName(device.getName()));
    }

    /** A connected Bluetooth controller would vibrate if Android allowed nearby devices. */
    public void askForBluetoothRumble() { bluetoothRumbleQuestion.ask(); }

    /** Starts Bluetooth Steam Controller handling once Nearby devices permission is already granted. */
    void maybeStartSteamControllerBle() {
        if (steamControllerBleManager == null || usbDriverReleased || isFinishing() || isDestroyed()) {
            return;
        }
        if (SteamControllerBleManager.hasPermission(this)) {
            steamControllerBleManager.start();
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        bluetoothRumbleQuestion.save(outState);
        usbControllerPrompt.save(outState);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQUEST_BLUETOOTH_CONNECT || requestCode == REQUEST_BLUETOOTH_RUMBLE) {
            boolean wasInFlight = btRumblePermissionInFlight;
            boolean dialogShown = btRumbleLeftForeground;
            btRumblePermissionInFlight = false;
            btRumbleLeftForeground = false;
            boolean granted = (grantResults != null && grantResults.length > 0
                    && grantResults[0] == android.content.pm.PackageManager.PERMISSION_GRANTED)
                    || com.limelight.binding.input.BluetoothRumblePermission.hasBluetoothConnect(this);
            boolean handledByCard = bluetoothRumbleQuestion.onRequestPermissionsResult(
                    grantResults, wasInFlight, dialogShown);
            if (!granted) {
                if (!handledByCard && wasInFlight && !dialogShown) {
                    com.limelight.binding.input.BluetoothRumblePermission.deniedWithoutPrompt(this);
                    com.limelight.ui.StreamMessages messages =
                            com.limelight.ui.StreamMessages.activeFor(this);
                    if (messages != null) {
                        messages.note(getString(R.string.bluetooth_rumble_settings_note, getString(R.string.app_label)));
                    }
                }
            } else if (!usbDriverReleased && !isFinishing() && !isDestroyed()) {
                com.limelight.binding.input.BluetoothRumblePermission.granted(this);
                if (steamControllerBleManager != null) {
                    steamControllerBleManager.start();
                }
                if (controllerHandler != null) {
                    controllerHandler.bluetoothPermissionGranted();
                }
                if (btHidRumbleCompanion != null) {
                    btHidRumbleCompanion.start();
                }
            }
        }
    }

    @Override public boolean onKeyDown(int keyCode, KeyEvent event) { return handleKeyDown(event) || super.onKeyDown(keyCode, event); }
    @Override public boolean handleKeyDown(KeyEvent event) { return usb.key(event) || keyboardInput.handleKeyDown(event); }

    @Override
    public boolean onKeyUp(int keyCode, KeyEvent event) {
        if (handleKeyUp(event)) return true;
        // A Back from a controller, D-pad or remote opens the menu focused, as Guide does; the touch Back does not.
        backByController = keyCode == KeyEvent.KEYCODE_BACK && (event.isFromSource(InputDevice.SOURCE_GAMEPAD)
                || event.isFromSource(InputDevice.SOURCE_DPAD) || event.isFromSource(InputDevice.SOURCE_JOYSTICK));
        try {
            return super.onKeyUp(keyCode, event);
        } finally {
            backByController = false;
        }
    }

    @Override public boolean handleKeyUp(KeyEvent event) { return usb.key(event) || keyboardInput.handleKeyUp(event); }
    @Override public boolean onKeyMultiple(int keyCode, int repeatCount, KeyEvent event) {
        return keyboardInput.handleKeyMultiple(event) || super.onKeyMultiple(keyCode, repeatCount, event);
    }
    @Override public boolean handleTextInput(CharSequence text) { return keyboardInput.handleTextInput(text); }
    @Override public void toggleKeyboard() { keyboardInput.toggleKeyboard(); }
    @Override public void onControllerMouseMove(int dx, int dy) { touchInput.onControllerMouseMove(dx, dy); }
    @Override public int controllerMouseLines() { return touchInput.controllerMouseLines(); }
    @Override public boolean onGenericMotionEvent(MotionEvent event) { return touchInput.handleMotionEvent(null, event) || super.onGenericMotionEvent(event); }
    @Override public boolean onGenericMotion(View view, MotionEvent event) { return touchInput.handleMotionEvent(view, event); }
    @SuppressLint("ClickableViewAccessibility")
    @Override public boolean onTouch(View view, MotionEvent event) { return touchInput.onTouch(view, event); }

    @Override public void stageStarting(final String stage) { streamConnection.stageStarting(stage); }

    @Override
    public void stageComplete(String stage) {
        // The host has accepted this stream's launch or resume: the second screen need not wait for the
        // rest of the handshake and the first frame. The user can leave before this reaches the UI.
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            DualScreen.start(this);
        });
    }

    @Override public void stageFailed(final String stage, final int portFlags, final int errorCode) { streamConnection.stageFailed(stage, portFlags, errorCode); }

    public static boolean isDecoderStageFailure(DecoderSetupFailure decoderFailure, String stage) {
        return GameStatusText.isDecoderStageFailure(decoderFailure, stage);
    }

    public static String startupFailureText(Context context, DecoderSetupFailure decoderFailure, String stage,
                                            String connectionErrorMessage, int errorCode) {
        return GameStatusText.startupFailureText(context, decoderFailure, stage, connectionErrorMessage, errorCode);
    }

    static String terminationDescription(int errorCode) { return GameStatusText.terminationDescription(errorCode); }
    static String errorCodeText(int errorCode) { return GameStatusText.errorCodeText(errorCode); }

    @Override public void connectionTerminated(final int reportedErrorCode) { streamConnection.connectionTerminated(reportedErrorCode); }
    @Override public void connectionStatusUpdate(final int connectionStatus) { streamConnection.connectionStatusUpdate(connectionStatus); }
    @Override public void streamNetworkLost() { streamConnection.streamNetworkLost(); }
    @Override public void streamNetworkReturned(final int change, final boolean metered) { streamConnection.streamNetworkReturned(change, metered); }
    @Override public void connectionStarted() { streamConnection.connectionStarted(); }
    @Override public void automaticStartStopped() { streamConnection.automaticStartStopped(); }
    @Override public void displayMessage(final String message) { streamConnection.displayMessage(message); }
    @Override public void fullColorLost(String message) { runOnUiThread(() -> messages.fullColorLost(message)); }
    @Override public void audioPassthroughFallback(String message) {
        runOnUiThread(() -> {
            if (!connected || isFinishing() || isDestroyed()) return;
            if (messages.status("passthrough", message) && performanceOverlayView != null) {
                overlays.updatePerformanceOverlay();
            }
            if (prefConfig.disableWarnings || messages.showing()
                    || getIntent().getBooleanExtra(EXTRA_PASSTHROUGH_NOTICE, false)) return;
            messages.alert(message, android.widget.Toast.LENGTH_LONG);
            getIntent().putExtra(EXTRA_PASSTHROUGH_NOTICE, true);
        });
    }
    @Override public void streamMoved(String device) { streamConnection.streamMoved(device); }
    @Override public void joinWaiting() { streamConnection.showStage(R.string.guest_waiting); }
    @Override public void steamAccountWaiting() { streamConnection.showStage(R.string.steam_account_waiting); }
    @Override public void launchConfirmationRequired(LaunchConfirmation confirmation) { streamConnection.launchConfirmationRequired(confirmation); }
    @Override public void launchConfirmationFinished() { streamConnection.launchConfirmationFinished(); }
    @Override public void launchActionCompleted(String message) { streamConnection.launchActionCompleted(message); }
    @Override public void displayTransientMessage(final String message) { streamConnection.displayTransientMessage(message); }

    @Override
    public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {
        if (rumbleLogFilter.shouldLogMotor(controllerNumber, lowFreqMotor, highFreqMotor)) {
            LimeLog.info(String.format((Locale)null, "Rumble on gamepad %d: %04x %04x", controllerNumber, lowFreqMotor, highFreqMotor));
        }
        controllerHandler.hostRumble(controllerNumber, lowFreqMotor, highFreqMotor);
    }

    @Override
    public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {
        if (rumbleLogFilter.shouldLogTriggers(controllerNumber, leftTrigger, rightTrigger)) {
            LimeLog.info(String.format((Locale)null, "Rumble on gamepad triggers %d: %04x %04x", controllerNumber, leftTrigger, rightTrigger));
        }
        controllerHandler.hostRumbleTriggers(controllerNumber, leftTrigger, rightTrigger);
    }

    @Override
    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        LimeLog.info("Display HDR mode: " + (enabled ? "enabled" : "disabled"));
        if (decoderRenderer == null) return;
        decoderRenderer.setHdrMode(enabled, hdrMetadata);
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            if (videoOutput != null) {
                videoOutput.updateHdrMaxBrightness();
                videoOutput.updateHdrWindowColorMode();
                videoOutput.sampleHdrDiagnostics();
            }
        });
    }

    @Override public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) { controllerHandler.handleSetMotionEventState(controllerNumber, motionType, reportRateHz); }
    @Override public void setControllerLED(short controllerNumber, byte r, byte g, byte b) { controllerHandler.hostControllerLED(controllerNumber, r, g, b); }

    @Override
    public void linkNotice(int state, int ceilingKbps, int currentKbps) {
        LinkNoticeStatus status = LinkNoticeStatus.parse(state, ceilingKbps, currentKbps);
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            linkNotice = status;
            // A cut before the PC's answer to the bitrate query: that answer may hold it.
            if (status != null) adaptation.pcLowered();
            if (!adaptation.clientTookBitrate && rateChanges != null && rateChanges.automatic() != null) {
                if (state == 0) rateChanges.automatic().syncHostLink(1, 1);
                else if (status != null) rateChanges.automatic().syncHostLink(status.currentKbps, status.ceilingKbps);
            }
            adaptation.noteLinkLowered(status);
            if (performanceOverlayView != null) overlays.updatePerformanceOverlay();
        });
    }

    @Override public void rateChange(RateChangeResult result) { runOnUiThread(() -> adaptation.onRateChange(result)); }
    @Override public void screenChange(int sequence, int reason, int panel) { runOnUiThread(() -> videoOutput.screens.onResult(sequence, reason, panel)); }
    @Override public void dvrState(int requestId, int state, int reason, int bufferedSecs, int capacitySecs, int recordingSecs,
                                   long quotaUsedBytes, long quotaLimitBytes) {
        runOnUiThread(() -> { if (streamDvr != null) streamDvr.onState(requestId, state, reason, bufferedSecs, recordingSecs); });
    }
    @Override public void dvrClip(int requestId, int outcome, int reason, int durationSecs, long fileBytes) {
        runOnUiThread(() -> { if (streamDvr != null) streamDvr.onClip(requestId, outcome, reason, durationSecs, fileBytes); });
    }
    @Override public void quickSuspend(int requestId, int state, int reason, int suspendedCount, long suspendedSinceUnixMs) {
        runOnUiThread(() -> menuActions.onQuickSuspendControl(requestId, state, reason, suspendedCount, suspendedSinceUnixMs));
    }
    @Override public void textInput(int kind, int inputType, int flags, int element) {
        runOnUiThread(() -> keyboardInput.onHostTextField(kind, inputType, flags, element));
    }
    @Override public void textInput(int kind, int inputType, int flags, int element,
                                    int left, int top, int right, int bottom) {
        runOnUiThread(() -> keyboardInput.onHostTextField(kind, inputType, flags, element, left, top, right, bottom));
    }
    private void fromClipboard(java.util.function.Consumer<ClipboardSync> copy) {
        ClipboardSync current = clipboardSync;
        if (current != null) current.fromHost(copy);
    }
    @Override public void clipboardSync(String text) { fromClipboard(sync -> sync.received(text)); }
    @Override public void clipboardSyncImage(byte[] png, String companionText) {
        fromClipboard(sync -> sync.receivedImage(png, companionText));
    }
    @Override public void clipboardSyncBlobRef(String id, String mime, long size, String companionText) {
        fromClipboard(sync -> sync.receivedBlobRef(id, mime, size, companionText));
    }
    @Override public void clipboardSyncRefused(int reason) { fromClipboard(sync -> sync.refused(reason)); }
    @Override public void launchCurtainChanged() { streamConnection.launchCurtain.changed(); }
    @Override public void accessNotice(int seconds) {
        if (seconds == 0) streamConnection.accessEnded = true;
        else runOnUiThread(() -> messages.alert(R.string.device_access_ending, android.widget.Toast.LENGTH_LONG));
    }
    @Override public void guestsChanged() {
        runOnUiThread(() -> {
            if (streamGuests != null) streamGuests.changed();
        });
    }
    @Override public void partyAudio(byte[] payload) { runOnUiThread(() -> menuActions.onPartyAudioWire(payload)); }

    @Override
    public void cursorShape(byte[] message) {
        HostCursorShapes shapes = hostCursorShapes;
        if (shapes != null) shapes.accept(message);
    }

    @Override
    public void cursorPosition(boolean visible, int xNorm, int yNorm, int seq) {
        HostCursorShapes shapes = hostCursorShapes;
        if (shapes != null) shapes.acceptPosition(visible, xNorm, yNorm);
    }

    private final Object cursorStateLock = new Object();
    private boolean cursorStatePosted;
    private int pendingCursorFlags, pendingCursorXNorm, pendingCursorYNorm;
    private int pendingCursorClipLeft, pendingCursorClipTop, pendingCursorClipRight, pendingCursorClipBottom;
    private final Runnable applyCursorState = () -> {
        int flags, xNorm, yNorm, clipLeft, clipTop, clipRight, clipBottom;
        synchronized (cursorStateLock) {
            cursorStatePosted = false;
            flags = pendingCursorFlags;
            xNorm = pendingCursorXNorm;
            yNorm = pendingCursorYNorm;
            clipLeft = pendingCursorClipLeft;
            clipTop = pendingCursorClipTop;
            clipRight = pendingCursorClipRight;
            clipBottom = pendingCursorClipBottom;
        }
        if (!isFinishing() && !isDestroyed()) {
            touchInput.onCursorState(flags, xNorm, yNorm, clipLeft, clipTop, clipRight, clipBottom);
        }
    };

    @Override
    public void cursorState(int flags, int xNorm, int yNorm, int clipLeft, int clipTop, int clipRight, int clipBottom,
                            int seq) {
        if (automaticMouse == null) return;
        synchronized (cursorStateLock) {
            pendingCursorFlags = flags;
            pendingCursorXNorm = xNorm;
            pendingCursorYNorm = yNorm;
            pendingCursorClipLeft = clipLeft;
            pendingCursorClipTop = clipTop;
            pendingCursorClipRight = clipRight;
            pendingCursorClipBottom = clipBottom;
            if (cursorStatePosted) return;
            cursorStatePosted = true;
        }
        runOnUiThread(applyCursorState);
    }

    @Override public void controllerAudio(int kind, byte[] payload) { controllerHandler.handleControllerAudio(kind, payload); }
    @Override public void controllerHaptics(short controllerNumber, int sequence, byte[] pcm) { controllerHandler.handleControllerHaptics(controllerNumber, sequence, pcm); }

    @Override
    public void setAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft,
                                    byte typeRight, byte[] left, byte[] right) {
        controllerHandler.hostAdaptiveTriggers(controllerNumber, eventFlags, typeLeft, typeRight, left, right);
    }

    @Override
    public void steamHaptic(short controllerNumber, byte[] report) {
        controllerHandler.hostSteamHaptic(controllerNumber, report);
    }

    @Override
    public void steamSettings(short controllerNumber, byte command, byte[] triples) {
        controllerHandler.handleSteamSettings(controllerNumber, command, triples);
    }

    /** Returns true when a subclass (such as an OpenXR headset activity) supplies its own video surface. */
    protected boolean usesExternalXrSurface() { return false; }

    /** Called on the UI thread whenever the decoded or reconfigured stream picture size changes. */
    protected void onXrVideoSizeChanged(int width, int height) {}

    /** Returns true while an OpenXR headset activity parks the stream across brief headset sleep. */
    protected boolean holdsStreamAcrossXrSleep() { return false; }

    protected final void silenceXrStreamForSleep() {
        if (conn != null) lifecycle.silenceForAppSwitch();
    }

    protected final void restoreXrStreamAfterWake() {
        if (conn != null) lifecycle.restoreAfterAppSwitch();
    }

    /** Attaches an external OpenXR video surface and starts/updates the stream decoder on it. */
    protected final void attachXrVideoSurface(Surface surface, int width, int height) {
        if (surface == null || isFinishing() || isDestroyed()) return;
        xrVideoWidth = Math.max(1, width);
        xrVideoHeight = Math.max(1, height);
        streamConnection.configureVideoSurface(surface);
        if (decoderRenderer != null) decoderRenderer.updateRenderSize(xrVideoWidth, xrVideoHeight);
        streamConnection.startConnectionOnSurface();
    }

    /** Detaches the decoder from the XR surface onto a draining sink during headset sleep. */
    protected final boolean hideXrStreamOutput() {
        return decoderRenderer != null && decoderRenderer.hideOutput();
    }

    protected final boolean isXrDecoderHidden() {
        return decoderRenderer != null && decoderRenderer.isOutputHidden();
    }

    /**
     * Reattaches the decoder onto a freshly created XR swapchain surface via a planned decoder
     * restart (which clears CSD and requests a fresh IDR keyframe without closing NvConnection).
     */
    protected final boolean reattachXrStreamOutput(Surface surface) {
        if (!connected || decoderRenderer == null || surface == null || !surface.isValid()) return false;
        return decoderRenderer.reattachOutputSurface(surface);
    }

    protected final boolean isXrStreamConnected() {
        return connected && conn != null;
    }

    /** Finishes an active OpenXR Big Screen task if the player switched back to the 2D panel. */
    public static void finishActiveXrBigScreenIfAny() {
        try {
            Class<?> cls = Class.forName(com.limelight.utils.ServerHelper.OPENXR_BIG_SCREEN_CLASS);
            cls.getMethod("finishActiveIfRunning").invoke(null);
        } catch (Throwable ignored) {
            // Ordinary builds do not include OpenXrBigScreenActivity.
        }
    }

    /**
     * Hook called on the UI thread when the stream disconnects or fails to start during an OpenXR
     * Big Screen session. Returning {@code true} lets the headset activity handle in-place
     * reconnect inside the same Activity and OpenXR session without finishing or spawning another
     * Activity.
     */
    protected boolean handleXrStreamEnded(int errorCode) {
        return false;
    }

    /**
     * Stops the active stream and waits (bounded) for the decoder to release its {@link Surface}
     * before the OpenXR swapchain and EGL context are destroyed.
     */
    protected final void stopXrStreamAndWaitForDecoder(long timeoutMs) {
        if (decoderRenderer != null) {
            decoderRenderer.prepareForStop();
        }
        streamConnection.stopConnection();
        Thread stopping = connectionStopThread;
        if (stopping != null) {
            try {
                stopping.join(timeoutMs);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        } else if (decoderRenderer != null) {
            decoderRenderer.stop();
        }
    }

    /**
     * Stops any active stream asynchronously (non-blocking on UI thread) and runs {@code onStopped}
     * on the UI thread once the previous {@code NvConnection} and decoder have exited (bounded).
     */
    protected final void stopXrStreamAsync(long timeoutMs, Runnable onStopped) {
        if (decoderRenderer != null) {
            decoderRenderer.prepareForStop();
        }
        streamConnection.stopConnection();
        final Thread stopping = connectionStopThread;
        if (stopping == null) {
            if (decoderRenderer != null) decoderRenderer.stop();
            if (onStopped != null) onStopped.run();
            return;
        }
        new Thread(() -> {
            try {
                stopping.join(timeoutMs);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            if (onStopped != null) runOnUiThread(onStopped);
        }, "XR stop wait").start();
    }

    /**
     * Rebuilds {@code MediaCodecDecoderRenderer} + {@code NvConnection} and connects onto
     * {@code surface} inside the same Activity and OpenXR session (never creates a second Activity).
     */
    protected final boolean restartXrStreamInPlace(Surface surface, int width, int height) {
        if (xrReconnectFactory == null || surface == null || !surface.isValid()
                || isFinishing() || isDestroyed()) {
            return false;
        }
        if (connectionStopThread != null && connectionStopThread.isAlive()) {
            return false;
        }
        streamConnection.dismissConnecting();
        xrReconnectFactory.run();
        attemptedConnection = false;
        connecting = false;
        connected = false;
        streamTerminated = false;
        displayedFailureDialog = false;
        connectionStopThread = null;
        streamConnection.streamFailed = false;
        attachXrVideoSurface(surface, width, height);
        return true;
    }

    /** Returns true when Nightjar's own controller pipeline sees an external Bluetooth or USB gamepad. */
    protected boolean hasExternalHardwareGamepad() {
        return controllerHandler != null
                && (controllerHandler.hasExternalControllers() || controllerHandler.hasUsbControllers());
    }

    protected final boolean hasUsbHardwareGamepad() {
        return controllerHandler != null && controllerHandler.hasUsbControllers();
    }

    protected NvConnection getActiveConnection() { return conn; }
    protected final MediaCodecDecoderRenderer getDecoderRenderer() { return decoderRenderer; }
    protected final int getRequestedStreamWidth() { return prefConfig != null && prefConfig.width > 0 ? prefConfig.width : 1920; }
    protected final int getRequestedStreamHeight() { return prefConfig != null && prefConfig.height > 0 ? prefConfig.height : 1080; }
    protected final float getRequestedStreamFps() { return prefConfig != null && prefConfig.fps > 0 ? (float) prefConfig.fps : 60.0f; }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (usesExternalXrSurface()) return;
        if (decoderRenderer != null) decoderRenderer.updateRenderSize(width, height);
        streamConnection.startConnectionOnSurface();
    }
    @Override public void surfaceCreated(SurfaceHolder holder) {
        if (usesExternalXrSurface()) return;
        streamConnection.configureVideoSurface(holder.getSurface());
    }
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        if (usesExternalXrSurface()) return;
        streamConnection.destroyVideoSurface();
    }

    static int hdrStatusText(HdrPolicy.Status status) { return hdrStatusText(status, false, false); }
    static int hdrStatusText(HdrPolicy.Status status, boolean pyroWaveHostUpdate, boolean pyroWaveHlgRefused) {
        return GameStatusText.hdrStatusText(status, pyroWaveHostUpdate, pyroWaveHlgRefused);
    }
    static int vulkanHdrLimitText(HdrFormatPolicy.DrawnLimit limit, boolean forFrameWarp) {
        return GameStatusText.vulkanHdrLimitText(limit, forFrameWarp);
    }
    static int pyroWaveHdrLimitText(HdrFormatPolicy.DrawnLimit limit) {
        return GameStatusText.pyroWaveHdrLimitText(limit);
    }

    @Override
    public void onSystemUiVisibilityChange(int visibility) {
        if (!connected) return;
        if ((visibility & View.SYSTEM_UI_FLAG_FULLSCREEN) == 0 || (visibility & View.SYSTEM_UI_FLAG_HIDE_NAVIGATION) == 0) {
            videoOutput.hideSystemUi(2000);
        }
    }

    @Override
    public void onPerfUpdate(final String video, final String network, final String decode, final CharSequence statisticsText,
                             final CharSequence compactText, final CharSequence microText) {
        overlays.onPerfUpdate(video, network, decode, statisticsText, compactText, microText);
    }

    @Override
    public void onPerfSnapshot(final com.limelight.binding.video.PerformanceHudConfig.Snapshot snapshot) {
        overlays.onPerfSnapshot(snapshot);
    }

    @Override
    public boolean isDebugOverlay() {
        return overlays.isDebugOverlay();
    }

    @Override
    public boolean canPickPadPicture() {
        return background.canHoldForAppSwitch();
    }

    @Override
    public void onPadPicturePicker(boolean open) {
        // Entering picture-in-picture closes the layout editor and discards its draft.
        suppressPipRefCount += open ? 1 : -1;
        videoOutput.updatePipAutoEnter();
    }

    @Override
    public void onUsbPermissionPromptStarting() {
        // Disable PiP auto-enter while the USB permission prompt is on-screen. This prevents
        // us from entering PiP while the user is interacting with the OS permission dialog.
        suppressPipRefCount++;
        videoOutput.updatePipAutoEnter();
    }

    @Override
    public void onUsbPermissionPromptCompleted() {
        suppressPipRefCount--;
        videoOutput.updatePipAutoEnter();
    }

    @Override public void onSafeAreaChanged(int left, int top, int right, int bottom) {
        onscreenControls.updatePlacement();
        if (modernController != null) modernController.setSafeInsets(left, top, right, bottom);
    }

    @Override
    public boolean onKey(View view, int keyCode, KeyEvent keyEvent) {
        switch (keyEvent.getAction()) {
            case KeyEvent.ACTION_DOWN: return handleKeyDown(keyEvent);
            case KeyEvent.ACTION_UP: return handleKeyUp(keyEvent);
            case KeyEvent.ACTION_MULTIPLE: return keyboardInput.handleKeyMultiple(keyEvent);
            default: return false;
        }
    }
}
