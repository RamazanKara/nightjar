package com.limelight;

import android.media.AudioManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.View;
import android.widget.Toast;

import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.StreamDoctorController;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nativeapi.HostErrorText;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeStreamDoctor;
import com.limelight.nativeapi.StreamProblems;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.ControllersChoice;

import java.util.ArrayList;
import java.util.List;

/**
 * The stream's side of Stream Doctor 2.0 ({@link StreamDoctorController}): this stream's facts, the host's doctor on the
 * native menu thread while the host lists {@code stream.doctor_v2}, the classic bitrate trial of {@link GameAdaptation},
 * and the in-place mode change of {@link GameVideoReconfigure} (0x5532). The card opens from the Control Center's
 * "Why did my stream stutter?" ({@link com.limelight.ui.StreamDoctorSheet}). While the Control Center is open, the same
 * read also tells its first page what the PC says is wrong right now ({@link StreamProblems}), with the PC's remedies for
 * the picture's colours, which run from there too.
 */
final class GameStreamDoctor implements StreamDoctorController.Host {
    private final Game game;
    private final GameMenuActions menu;
    private final GameHostActions hostActions;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final StreamDoctorController controller = new StreamDoctorController(this);
    // Whether the stream's host lists the feature, read once per connection.
    private NvConnection offeredFor;
    private boolean offered;
    // How often the Control Center's first page asks the PC what is wrong (stream_problems::READ_EVERY_MS).
    private static final long PROBLEMS_EVERY_MS = 3_000;
    // What the PC says is wrong with the stream, for the Control Center's first page; UI thread.
    private StreamProblems problems = StreamProblems.NONE;
    // Whether the PC's sound counted when they were read.
    private boolean problemsOfSound;
    private final Runnable readProblems = this::readProblems;
    // A button of the first page's is on its way to the PC.
    private boolean pressing;
    // The text the page last got, with this device's own part.
    private String problemsTold;
    // How the stream did when the page was last told.
    private PerformanceOverlay.Health healthTold;

    GameStreamDoctor(Game game, GameMenuActions menu, GameHostActions hostActions) {
        this.game = game;
        this.menu = menu;
        this.hostActions = hostActions;
    }

    /** Opens the card over the stream. */
    void show() {
        if (!game.connected || game.isFinishing() || game.conn == null) return;
        com.limelight.ui.StreamDoctorSheet sheet = new com.limelight.ui.StreamDoctorSheet(game, controller);
        menu.showStreamDialog(sheet.dialog());
        sheet.start();
    }

    /** What this device and the PC say is wrong with the stream right now, a paragraph each; null for nothing. */
    String problemsText() {
        List<String> lines = new ArrayList<>();
        if (game.connected && game.conn != null) {
            boolean input = game.app.getRole() != NvApp.Role.REMOTE_MONITOR && !DualScreen.isSecond(game.getIntent());
            int sound = soundProblem();
            if (sound != 0) lines.add(game.getString(sound));
            // The notice for this at the stream's start is hidden by default.
            if (input && !game.prefConfig.sendControllers && ControllersChoice.leavesConnectedHere(false,
                    Integer.bitCount(ControllerHandler.getAttachedControllerMask(game) & 0xFFFF))) {
                lines.add(game.getString(R.string.stream_controllers_off));
            }
        }
        String pc = pcProblems().text(game.getResources());
        if (pc != null) lines.add(pc);
        problemsTold = lines.isEmpty() ? null : android.text.TextUtils.join("\n\n", lines);
        return problemsTold;
    }

    /** Whether a reconnect helps against what the PC says. */
    boolean reconnectHelps() {
        return pcProblems().reconnect;
    }

    boolean pictureGone() {
        return pcProblems().pictureGone();
    }

    /** How the stream does as the performance overlay measures it, whether that shows or not. */
    PerformanceOverlay.Health health() {
        healthTold = game.decoderRenderer == null ? PerformanceOverlay.Health.UNKNOWN : game.decoderRenderer.health();
        return healthTold;
    }

    /** What the PC says about the picture's colours, each line with its button. */
    List<StreamProblems.Colour> colours() {
        return pcProblems().colours;
    }

    // A call that starts silences the stream itself: what the PC said of its sound before waits for the next answer.
    private StreamProblems pcProblems() {
        return problemsOfSound && game.lifecycle.callSilencesSound() ? StreamProblems.NONE : problems;
    }

    private int soundProblem() {
        AndroidAudioRenderer audio = game.audioRenderer;
        if (audio == null || game.app.getRole() == NvApp.Role.INPUT_ONLY) return 0;
        AudioManager manager = (AudioManager) game.getSystemService(android.content.Context.AUDIO_SERVICE);
        // A receiver that decodes the sound itself, or a device without its own volume, has it elsewhere.
        boolean ownVolume = manager != null && !manager.isVolumeFixed() && audio.supportsLocalGain();
        return soundProblem(game.lifecycle.callSilencesSound(), game.localStreamMuted || game.localStreamVolumePct == 0,
                ownVolume && manager.getStreamVolume(AudioManager.STREAM_MUSIC) == 0);
    }

    /** Why this device plays none of the stream's sound, as a text, or 0: a call that pauses it says so itself. */
    static int soundProblem(boolean inCall, boolean offHere, boolean deviceSilent) {
        if (inCall) return 0;
        if (offHere) return R.string.stream_problem_sound_off;
        return deviceSilent ? R.string.stream_problem_device_volume : 0;
    }

    /** The Control Center opened: looks here and asks the PC what is wrong now, and again while its first page shows. */
    void watchProblems() {
        readProblems();
    }

    /** Before the Control Center opens: what the PC said the last time may be over. */
    void forgetProblems() {
        problems = StreamProblems.NONE;
    }

    private void readProblems() {
        main.removeCallbacks(readProblems);
        if (!menu.streamMenuOpen() || !game.connected || game.isFinishing()) return;
        if (!menu.streamMenuShowsProblems()) {
            // Another page is open: the PC is left alone, and what it said may be over by the return.
            problems = StreamProblems.NONE;
            main.postDelayed(readProblems, PROBLEMS_EVERY_MS);
            return;
        }
        // This device's own part: its volume, a controller or how the stream does may have changed since the page was drawn.
        String told = problemsTold;
        PerformanceOverlay.Health was = healthTold;
        boolean changed = !java.util.Objects.equals(told, problemsText());
        if (health() != was || changed) menu.refreshStreamMenu();
        if (!listed()) {
            // The capabilities may still be on their way.
            main.postDelayed(readProblems, PROBLEMS_EVERY_MS);
            return;
        }
        NvConnection connection = game.conn;
        Uses uses = new Uses(game);
        background(() -> {
            StreamProblems read = StreamProblems.NONE;
            try {
                read = uses.of(client().streamDoctor());
            } catch (NativeApiException | RuntimeException e) {
                LimeLog.warning("The PC's stream problems not read: " + e.getMessage());
            }
            StreamProblems heard = read;
            ui(() -> {
                if (!menu.streamMenuOpen()) return;
                // A reconnect under the open menu: that answer was about the old stream.
                hear(connection == game.conn ? heard : StreamProblems.NONE, uses);
                main.removeCallbacks(readProblems);
                main.postDelayed(readProblems, PROBLEMS_EVERY_MS);
            });
        });
    }

    private void hear(StreamProblems answer, Uses uses) {
        problemsOfSound = uses.sound;
        if (answer.equals(problems)) return;
        problems = answer;
        menu.refreshStreamMenu();
    }

    /**
     * The button at a line about the picture's colours: the PC's answer to it shows at once, before the next read. Both
     * run on the one menu thread, so an older read never comes after it. A refusal is said in the PC's words.
     */
    void press(StreamProblems.Colour line) {
        if (pressing || line.remedy == null || !game.connected || game.isFinishing()) return;
        NvConnection connection = game.conn;
        Uses uses = new Uses(game);
        pressing = background(() -> {
            StreamProblems answered = null;
            String error = null;
            try {
                answered = uses.of(client().streamDoctorApply(line.remedy, line.undo, line.trialId));
            } catch (NativeApiException e) {
                error = describe(e);
            } catch (RuntimeException e) {
                error = String.valueOf(e.getMessage());
            }
            StreamProblems answer = answered;
            String refused = error;
            ui(() -> {
                pressing = false;
                if (connection != game.conn) return;
                if (answer != null) {
                    if (menu.streamMenuOpen()) hear(answer, uses);
                    return;
                }
                LimeLog.warning("The PC refused " + line.remedy + (line.undo ? " undo: " : " apply: ") + refused);
                if (game.foreground && game.connected) game.messages.alert(refused, Toast.LENGTH_LONG);
            });
        });
    }

    /** What this device uses of the stream now: a problem of another part is none of the player's. */
    private static final class Uses {
        final boolean picture, sound, input, controller;

        Uses(Game game) {
            NvApp.Role role = game.app.getRole();
            picture = role != NvApp.Role.INPUT_ONLY;
            sound = picture && game.audioRenderer != null && !game.lifecycle.callSilencesSound();
            input = role != NvApp.Role.REMOTE_MONITOR;
            controller = input && game.prefConfig.sendControllers && (game.onscreenControlsShown()
                    || (game.controllerHandler != null && game.controllerHandler.hasControllers()));
        }

        StreamProblems of(NativeStreamDoctor pc) {
            return StreamProblems.of(pc, picture, sound, input, controller);
        }
    }

    @Override public boolean offered() {
        return game.app.getRole() == NvApp.Role.STREAM && listed();
    }

    // Whether the stream's host lists its doctor.
    private boolean listed() {
        NvConnection connection = game.conn;
        if (connection == null) return false;
        if (connection != offeredFor) {
            offeredFor = connection;
            offered = false;
            ComputerDetails details = connection.getHostDetails();
            String known = KnownCapabilities.of(details.uuid);
            if (known != null) {
                try {
                    offered = details.caps.withNativeCapabilities(known).has(HostCapabilities.Feature.STREAM_DOCTOR_V2);
                } catch (org.json.JSONException e) {
                    LimeLog.warning("Stream doctor: unreadable native capabilities: " + e.getMessage());
                }
            }
        }
        // The capabilities arrive a moment into the stream: until then, ask again on the next look.
        if (!offered && KnownCapabilities.of(connection.getHostDetails().uuid) == null) offeredFor = null;
        return offered;
    }

    private NativeApiClient client() throws NativeApiException {
        NvConnection connection = game.conn;
        NativeApiClient client = connection == null ? null : connection.nativeApiClient();
        if (client == null) throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "no native API for this stream");
        return client;
    }

    @Override public NativeStreamDoctor fetch() throws NativeApiException {
        return client().streamDoctor();
    }

    @Override public NativeStreamDoctor apply(String remedy, boolean undo, String trialId) throws NativeApiException {
        return client().streamDoctorApply(remedy, undo, trialId);
    }

    @Override public boolean background(Runnable task) {
        try {
            hostActions.nativeMenuThread().execute(task);
            return true;
        } catch (java.util.concurrent.RejectedExecutionException e) {
            // The stream is over.
            return false;
        }
    }

    @Override public void ui(Runnable task) {
        game.runOnUiThread(() -> {
            if (!game.isFinishing()) task.run();
        });
    }

    @Override public void later(Runnable task, long delayMs) {
        main.postDelayed(task, delayMs);
    }

    @Override public void cancel(Runnable task) {
        main.removeCallbacks(task);
    }

    @Override public long nowMs() {
        return SystemClock.uptimeMillis();
    }

    @Override public StreamDoctorController.Facts facts() {
        if (!game.connected || game.conn == null || game.decoderRenderer == null || game.isFinishing()) return null;
        StreamDoctorController.Facts f = new StreamDoctorController.Facts();
        f.report = game.streamHealth.report(SystemClock.uptimeMillis());
        f.width = game.streamWidth;
        f.height = game.streamHeight;
        f.fps = game.streamFps;
        android.view.Window videoWindow = game.videoOutput != null ? game.videoOutput.getVideoWindow() : null;
        View window = (videoWindow != null ? videoWindow : game.getWindow()).getDecorView();
        f.screenWidth = window.getWidth();
        f.screenHeight = window.getHeight();
        int format = game.decoderRenderer.getActiveVideoFormat();
        f.hdr = game.streamHdr;
        f.tenBit = !game.streamHdr && (format & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0;
        f.pyrowave = (format & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        UpscalingPolicy.Mode upscaling = game.prefConfig.upscalingMode;
        f.upscaler = upscaling == UpscalingPolicy.Mode.FSR1 ? "fsr1" : upscaling == UpscalingPolicy.Mode.SGSR1 ? "sgsr1" : "off";
        f.receiveBuffer = MoonBridge.getVideoReceiveBufferInfo();
        f.bitrateManual = Game.healthTrialAllowed(game.adaptation.isAdaptiveBitrateEnabled(),
                game.adaptation.isRateChangeBitrateOn(), game.adaptiveQuality != null);
        f.currentKbps = game.currentBitrate == 0 ? game.prefConfig.bitrate : game.currentBitrate;
        f.classicBitrate = game.adaptation.supportsAdaptiveBitrate() && game.currentBitrate > 500 && !game.hostActionInProgress;
        f.classicUndoKbps = game.healthOriginalBitrate > 0 && game.currentBitrate == game.healthTrialBitrate && f.bitrateManual
                ? game.healthOriginalBitrate : 0;
        f.resize = canResize(f.pyrowave);
        f.wireless = game.conn.isWifiRoute();
        f.wifiKeepAwakeActive = MoonBridge.isWifiKeepAwakeActive();
        StringBuilder technical = new StringBuilder(
                Game.healthText(game, f.report, hostActions.wifiText(f.report.stallPeriodMs)).toString());
        if (game.videoOutput != null && game.videoOutput.refresh != null) {
            com.limelight.binding.video.Android15ArrCompat.DisplayPacingSignal signal =
                    game.videoOutput.refresh.displayPacingSignal();
            if (signal != null && signal.hasWarning()) {
                technical.append('\n').append(signal.technicalSummary());
            }
        }
        String layer = game.videoOutput == null ? "" : game.videoOutput.steadyLayerSummary();
        if (!layer.isEmpty()) {
            technical.append('\n').append(layer);
        }
        String decoderSummary = game.decoderRenderer.diagnosticSummary();
        if (!decoderSummary.isEmpty()) {
            technical.append('\n').append(decoderSummary);
        }
        f.technical = technical.toString();
        return f;
    }

    // The mode changes in place only where the stream's own reconfigure would: a host that takes 0x5532, a decoder
    // that changes size without a rebuild, outside picture-in-picture, without automatic quality (which owns the
    // resolution) and not for PyroWave.
    private boolean canResize(boolean pyrowave) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !game.isInPictureInPictureMode() && !pyrowave
                && game.app.getRole() == NvApp.Role.STREAM && game.adaptiveQuality == null
                && MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_RECONFIGURE)
                && game.decoderRenderer.getReconfigureLimits() != null;
    }

    @Override public String diagnose(String request) {
        return NightjarPolicyJni.doctorDiagnose(request);
    }

    @Override public Object stream() {
        return game.conn;
    }

    @Override public void changePackets() {
        game.adaptation.packetOperation(0, true);
    }

    @Override public void classicTrial(boolean undo) {
        game.adaptation.applyHealthBitrate(undo);
    }

    @Override public boolean resize(int width, int height) {
        if (!game.connected || game.decoderRenderer == null) return false;
        if (!canResize((game.decoderRenderer.getActiveVideoFormat() & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0)) return false;
        int fpsMillihz = game.reconfigureRequester.fpsMillihz() > 0 ? game.reconfigureRequester.fpsMillihz()
                : game.streamFps * 1000;
        return game.videoOutput.requestManualStreamReconfigure(new int[] {width, height, fpsMillihz});
    }

    @Override public void hostBitrateApplied(int kbps) {
        game.adaptation.bitrateOverHttp(kbps);
        // The host's trial owns the bitrate now: the classic one is over.
        game.healthOriginalBitrate = game.healthTrialBitrate = 0;
    }

    @Override public void hostWifiKeepAwakeApplied(boolean enabled) {
        MoonBridge.setWifiKeepAwakeUplink(enabled);
    }

    @Override public String describe(NativeApiException error) {
        return HostErrorText.of(game.getResources(), error);
    }
}
