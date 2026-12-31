package com.limelight;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.limelight.binding.video.LatencyProbe;
import com.limelight.nativeapi.NativePrivacyCurtain;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ClipboardImageException;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.ClipboardImages;
import com.limelight.utils.ServerHelper;

import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.util.Locale;

/**
 * Host-side remote actions and diagnostics invoked from {@link GameMenuActions}: host audio
 * toggles, native couch menu, host web UI and file transfer prompts, microphone notices, stream
 * health and latency tests, host status, USB forwarding, and text/image clipboard transfers.
 */
final class GameHostActions {
    private final Game game;
    private final GameMenuActions menu;

    // Night mode and headphone surround as the host last answered, for the stream menu; null until it does. UI thread.
    private com.limelight.nativeapi.NativeAudio hostAudio;
    // The host offers the switches but its answer didn't come: the menu says so instead of leaving them out silently.
    private boolean hostAudioUnread;
    private boolean hostAudioBusy;
    private Runnable spatialSoundWatch;
    private com.limelight.console.NativeMenuController nativeMenuController;
    private final com.limelight.binding.audio.MicNotice.Once microphoneNotice = new com.limelight.binding.audio.MicNotice.Once();
    private boolean latencyTestRunning;
    // Suspend game and Resume game in the stream menu, on a host that offers Quick Suspend.
    final com.limelight.ui.StreamMenuSuspendSection quickSuspend;
    // Generated frames on Picture, on a PC with Lossless Scaling.
    final com.limelight.ui.StreamMenuFrameGeneration frameGeneration;
    // Open Couch Party Audio sheet while shown over the stream; UI thread.
    private com.limelight.ui.PartyAudioSheet partyAudioSheet;
    private com.limelight.nativeapi.NativePartyAudio.State lastPartyAudioState;
    // Live physical monitor privacy curtain state (Feature.PRIVACY_CURTAIN); UI thread.
    private NativePrivacyCurtain.Status privacyCurtainStatus;
    private boolean privacyCurtainUnread;
    private boolean privacyCurtainBusy;
    // Live mid-stream monitor switcher snapshot (Feature.MONITOR_SWITCH); UI thread.
    private com.limelight.nativeapi.NativeDisplays.Response sessionDisplays;
    private boolean switchingDisplay;

    GameHostActions(Game game, GameMenuActions menu) {
        this.game = game;
        this.menu = menu;
        this.quickSuspend = new com.limelight.ui.StreamMenuSuspendSection(game, new QuickSuspendHost());
        this.frameGeneration = new com.limelight.ui.StreamMenuFrameGeneration(game, new FrameGenerationHost());
    }

    private final class FrameGenerationHost implements com.limelight.ui.StreamMenuFrameGeneration.Host {
        @Override public boolean offered() {
            return game.conn != null && game.app.getRole() == NvApp.Role.STREAM
                    && com.limelight.nativeapi.NativeFrameGeneration.hostOffers(game.conn.getHostDetails());
        }

        @Override public com.limelight.nativeapi.NativeApiClient client() {
            return game.conn == null ? null : game.conn.nativeApiClient();
        }

        @Override public boolean background(Runnable task, long delayMs) {
            try {
                nativeMenuThread().schedule(task, delayMs, java.util.concurrent.TimeUnit.MILLISECONDS);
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

        @Override public void say(CharSequence text) {
            if (game.foreground && game.connected && !game.isFinishing()) game.messages.alert(text, Toast.LENGTH_LONG);
        }

        @Override public void refreshMenu() {
            menu.refreshStreamMenu();
        }

        @Override public void pick(CharSequence title, CharSequence[] names, int current, java.util.function.IntConsumer picked) {
            if (!game.connected) return;
            menu.showStreamDialog(new NavigationDialogBuilder(game)
                    .setTitle(title)
                    .setSingleChoiceItems(names, current, (dialog, which) -> {
                        dialog.dismiss();
                        picked.accept(which);
                    })
                    .setNegativeButton(android.R.string.cancel, null)
                    .create());
        }
    }

    // Quick Suspend's reads and requests share the native menu thread with the audio switches and the Radeon panel.
    private final class QuickSuspendHost implements com.limelight.ui.StreamMenuSuspendSection.Host {
        @Override public boolean offered() {
            return game.conn != null && game.app.getRole() == NvApp.Role.STREAM && game.conn.offersQuickSuspend();
        }

        @Override public com.limelight.nativeapi.NativeApiClient client() {
            return game.conn == null ? null : game.conn.nativeApiClient();
        }

        @Override public boolean background(Runnable task) {
            try {
                nativeMenuThread().execute(task);
                return true;
            } catch (java.util.concurrent.RejectedExecutionException e) {
                // The stream is over.
                return false;
            }
        }

        // say() checks that the stream still shows; the state an answer brings stays right whatever happened meanwhile.
        @Override public void ui(Runnable task) {
            game.runOnUiThread(() -> {
                if (!game.isFinishing()) task.run();
            });
        }

        @Override public void say(CharSequence text) {
            if (game.foreground && game.connected && !game.isFinishing()) game.messages.alert(text, Toast.LENGTH_LONG);
        }

        @Override public void refreshMenu() {
            menu.refreshStreamMenu();
        }

        @Override public void onSuspended() {
            if (game.controllerHandler != null) game.controllerHandler.stopAllRumble();
        }

        @Override public void onNotPausedForSleep(com.limelight.nativeapi.NativeQuickSuspend refusal) {
            NotPausedForSleep.keep(game, refusal.reason, refusal.antiCheat);
        }

        @Override public void onPausedChanged(boolean paused) {
            if (game.messages.status("quick_suspend",
                    paused ? game.getString(R.string.quick_suspend_paused) : null)
                    && game.performanceOverlayView != null) {
                game.overlays.updatePerformanceOverlay();
            }
        }
    }

    void resetHostAudio() {
        hostAudio = null;
        hostAudioUnread = false;
    }

    com.limelight.nativeapi.NativeAudio hostAudio() {
        return hostAudio;
    }

    boolean hostAudioUnread() {
        return hostAudioUnread;
    }

    boolean offersPrivacyCurtain() {
        return game.conn != null && game.app.getRole() == NvApp.Role.STREAM
                && NativePrivacyCurtain.hostOffers(game.conn.getHostDetails());
    }

    NativePrivacyCurtain.Status privacyCurtainStatus() {
        return privacyCurtainStatus;
    }

    boolean privacyCurtainUnread() {
        return privacyCurtainUnread;
    }

    boolean privacyCurtainBusy() {
        return privacyCurtainBusy;
    }

    void resetPrivacyCurtain() {
        privacyCurtainStatus = null;
        privacyCurtainUnread = false;
        privacyCurtainBusy = false;
    }

    /** Fetches current physical monitor privacy curtain state asynchronously when Control Center opens. */
    void refreshPrivacyCurtain() {
        if (!offersPrivacyCurtain() || game.conn == null) return;
        com.limelight.nativeapi.NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        privacyCurtainUnread = false;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                NativePrivacyCurtain.Status fetched = null;
                try {
                    fetched = client.privacyCurtain();
                } catch (com.limelight.nativeapi.NativeApiException | RuntimeException e) {
                    LimeLog.warning("Privacy curtain not read: " + e.getMessage());
                }
                NativePrivacyCurtain.Status answer = fetched;
                game.runOnUiThread(() -> {
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (answer != null) {
                        privacyCurtainStatus = answer;
                        privacyCurtainUnread = false;
                    } else {
                        privacyCurtainStatus = null;
                        privacyCurtainUnread = true;
                    }
                    menu.refreshStreamMenu();
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // Stream ended.
        }
    }

    /** Cycles the host's physical monitor privacy curtain ({@code Off -> Blank -> Poster -> Off}). */
    void cyclePrivacyCurtain() {
        if (!offersPrivacyCurtain() || privacyCurtainBusy || game.conn == null) return;
        if (privacyCurtainStatus == null) {
            // Never guess Off when the current host state is unknown; allow retrying a failed read.
            if (privacyCurtainUnread) {
                privacyCurtainUnread = false;
                menu.refreshStreamMenu();
                refreshPrivacyCurtain();
            }
            return;
        }
        if (!privacyCurtainStatus.canToggle) {
            game.messages.alert(R.string.stream_privacy_curtain_unavailable, Toast.LENGTH_SHORT);
            return;
        }
        com.limelight.nativeapi.NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        NativePrivacyCurtain.Mode next = nextPrivacyCurtainMode(privacyCurtainStatus);
        if (next == null) return;
        int generation = game.foregroundGeneration;
        privacyCurtainBusy = true;
        menu.refreshStreamMenu();
        try {
            nativeMenuThread().execute(() -> {
                NativePrivacyCurtain.Status updated = null;
                Throwable failure = null;
                try {
                    updated = client.setPrivacyCurtain(next);
                } catch (com.limelight.nativeapi.NativeApiException | RuntimeException e) {
                    failure = e;
                }
                NativePrivacyCurtain.Status answer = updated;
                Throwable error = failure;
                game.runOnUiThread(() -> {
                    privacyCurtainBusy = false;
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (error != null || answer == null) {
                        String msg = error != null && error.getMessage() != null ? error.getMessage() : "";
                        LimeLog.warning("Privacy curtain update failed: " + msg);
                        privacyCurtainStatus = null;
                        privacyCurtainUnread = true;
                        menu.refreshStreamMenu();
                        if (game.foreground && game.connected) {
                            game.messages.alert(game.getString(R.string.stream_privacy_curtain_failed, msg),
                                    Toast.LENGTH_LONG);
                        }
                        refreshPrivacyCurtain();
                        return;
                    }
                    privacyCurtainStatus = answer;
                    privacyCurtainUnread = false;
                    menu.refreshStreamMenu();
                    if (game.foreground && game.connected) {
                        boolean confirmed = curtainConfirmed(next, answer);
                        game.messages.alert(game.getString(confirmed ? R.string.stream_privacy_curtain_changed
                                        : R.string.stream_privacy_curtain_failed,
                                answer != null && answer.monitorsTotal > 0
                                        ? game.getString(R.string.stream_privacy_curtain_count,
                                                answer.monitorsCovered, answer.monitorsTotal)
                                        : privacyCurtainLabel(next)),
                                confirmed ? Toast.LENGTH_SHORT : Toast.LENGTH_LONG);
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            privacyCurtainBusy = false;
        }
    }

    /**
     * Computes the next mode sent by {@link #cyclePrivacyCurtain()} so displayed tile state and
     * next action stay consistent: confirmed {@code Off} advances to {@code Blank}, confirmed or
     * unconfirmed {@code Blank} advances to {@code Poster}, confirmed or unconfirmed {@code Poster}
     * explicitly clears the host override back to {@code Off}, and inconsistent active {@code Off}
     * or {@code Unknown} states reset safely to {@code Off}.
     */
    static NativePrivacyCurtain.Mode nextPrivacyCurtainMode(NativePrivacyCurtain.Status status) {
        if (status == null) return null;
        if (status.mode == NativePrivacyCurtain.Mode.OFF) {
            return (status.active || status.monitorsCovered > 0)
                    ? NativePrivacyCurtain.Mode.OFF
                    : NativePrivacyCurtain.Mode.BLANK;
        }
        return status.mode.next();
    }

    static boolean curtainConfirmed(NativePrivacyCurtain.Mode requested, NativePrivacyCurtain.Status answer) {
        if (answer == null) return false;
        if (requested == NativePrivacyCurtain.Mode.OFF) {
            return answer.mode == NativePrivacyCurtain.Mode.OFF
                    && !answer.active && answer.monitorsCovered == 0;
        }
        return answer.mode == requested && answer.acknowledged();
    }

    private String privacyCurtainLabel(NativePrivacyCurtain.Mode mode) {
        if (mode == NativePrivacyCurtain.Mode.BLANK) {
            return game.getString(R.string.stream_privacy_curtain_blank);
        }
        if (mode == NativePrivacyCurtain.Mode.POSTER) {
            return game.getString(R.string.stream_privacy_curtain_poster);
        }
        return game.getString(R.string.stream_privacy_curtain_off);
    }

    boolean offersMonitorSwitch() {
        return game.conn != null && game.app.getRole() == NvApp.Role.STREAM
                && com.limelight.nativeapi.NativeDisplays.hostOffers(game.conn.getHostDetails());
    }

    com.limelight.nativeapi.NativeDisplays.Response sessionDisplays() {
        return sessionDisplays;
    }

    void resetSessionDisplays() {
        sessionDisplays = null;
        switchingDisplay = false;
    }

    /** Fetches active host displays asynchronously when Control Center opens. */
    void refreshSessionDisplays() {
        if (!offersMonitorSwitch() || game.conn == null) return;
        com.limelight.nativeapi.NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativeDisplays.Response fetched = null;
                try {
                    fetched = client.sessionDisplays();
                } catch (com.limelight.nativeapi.NativeApiException | RuntimeException e) {
                    LimeLog.warning("Session displays not read: " + e.getMessage());
                }
                com.limelight.nativeapi.NativeDisplays.Response answer = fetched;
                game.runOnUiThread(() -> {
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (answer != null) {
                        sessionDisplays = answer;
                        menu.refreshStreamMenu();
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // Stream ended.
        }
    }

    /** Shows the live monitor picker when the host reports {@code canSwitch() && displays.size() >= 2}. */
    void showSwitchDisplayPicker() {
        com.limelight.nativeapi.NativeDisplays.Response snapshot = sessionDisplays;
        if (!offersMonitorSwitch() || snapshot == null || !snapshot.canSwitch() || !game.connected) return;
        java.util.List<com.limelight.nativeapi.NativeDisplays.DisplayInfo> displays = snapshot.displays;
        CharSequence[] labels = new CharSequence[displays.size()];
        int currentIndex = -1;
        for (int i = 0; i < displays.size(); i++) {
            com.limelight.nativeapi.NativeDisplays.DisplayInfo d = displays.get(i);
            labels[i] = d.pickerLabel(game);
            if (d.current || (snapshot.currentDisplay != null && d.name.equalsIgnoreCase(snapshot.currentDisplay))) {
                currentIndex = i;
            }
        }
        menu.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.stream_switch_display)
                .setSingleChoiceItems(labels, currentIndex, (dialog, which) -> {
                    dialog.dismiss();
                    if (which >= 0 && which < displays.size()) {
                        com.limelight.nativeapi.NativeDisplays.DisplayInfo picked = displays.get(which);
                        if (!picked.current) {
                            switchDisplay(picked);
                        }
                    }
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    private void switchDisplay(com.limelight.nativeapi.NativeDisplays.DisplayInfo target) {
        if (switchingDisplay || game.conn == null || !game.connected) return;
        com.limelight.nativeapi.NativeApiClient client = game.conn.nativeApiClient();
        if (client == null) return;
        int generation = game.foregroundGeneration;
        switchingDisplay = true;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativeDisplays.Response updated = null;
                Throwable failure = null;
                try {
                    updated = client.switchSessionDisplay(target.name);
                } catch (com.limelight.nativeapi.NativeApiException | RuntimeException e) {
                    failure = e;
                }
                com.limelight.nativeapi.NativeDisplays.Response answer = updated;
                Throwable error = failure;
                game.runOnUiThread(() -> {
                    switchingDisplay = false;
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (error != null || answer == null) {
                        String msg = error != null && error.getMessage() != null ? error.getMessage() : "";
                        LimeLog.warning("Switch display failed: " + msg);
                        if (game.foreground && game.connected) {
                            game.messages.alert(game.getString(R.string.stream_switch_display_failed, msg),
                                    Toast.LENGTH_LONG);
                        }
                        return;
                    }
                    sessionDisplays = answer;
                    menu.refreshStreamMenu();
                    if (game.foreground && game.connected) {
                        game.messages.alert(game.getString(R.string.stream_switch_display_done,
                                target.shortLabel(game)), Toast.LENGTH_SHORT);
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            switchingDisplay = false;
        }
    }

    private boolean offersHostAudio() {
        return game.conn != null && game.app.getRole() == NvApp.Role.STREAM &&
                (game.conn.offersHostAudio(com.limelight.nativeapi.NativeCapabilities.NIGHT_MODE) ||
                        game.conn.offersHostAudio(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND));
    }

    // Reads the host's audio switches on the native menu thread; the open menu shows them once it answers.
    void refreshHostAudio() {
        boolean offered = offersHostAudio();
        com.limelight.binding.audio.SpatialSound spatial = game.conn == null ? null : game.conn.spatialSound();
        if (!offered && spatial == null) return;
        NvConnection connection = game.conn;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                if (spatial != null) spatial.refresh();
                if (!offered) {
                    game.runOnUiThread(menu::refreshStreamMenu);
                    return;
                }
                com.limelight.nativeapi.NativeAudio audio = null;
                try {
                    audio = connection.hostAudio();
                } catch (IOException e) {
                    LimeLog.warning("Host audio not read: " + e.getMessage());
                }
                com.limelight.nativeapi.NativeAudio answer = audio;
                game.runOnUiThread(() -> showHostAudio(answer, generation));
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // The stream is over.
        }
    }

    /** Follows the output while a stream with Spatial sound runs. */
    void watchSpatialSound() {
        stopSpatialSound();
        if (game.conn == null || game.conn.spatialSound() == null) return;
        spatialSoundWatch = com.limelight.binding.audio.SpatialSound.watch(game, game.bitrateHandler, this::followSpatialSound);
    }

    void stopSpatialSound() {
        if (spatialSoundWatch != null) spatialSoundWatch.run();
        spatialSoundWatch = null;
    }

    // Headphones came or went: the PC's rendering for headphones goes off on speakers and on again on headphones.
    private void followSpatialSound() {
        NvConnection connection = game.conn;
        com.limelight.binding.audio.SpatialSound spatial = connection == null ? null : connection.spatialSound();
        if (spatial == null) return;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativeAudio audio = followOutput(spatial, connection::hostAudio,
                        on -> connection.writeHostAudio(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND, on));
                game.runOnUiThread(() -> {
                    if (audio != null) showHostAudio(audio, generation);
                    else menu.refreshStreamMenu();
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // The stream is over.
        }
    }

    interface HostAudioRead {
        com.limelight.nativeapi.NativeAudio read() throws IOException;
    }

    interface HostSurroundWrite {
        com.limelight.nativeapi.NativeAudio write(boolean on) throws IOException;
    }

    /** Returns what the PC said last; null when it wasn't asked or didn't answer, and the sound stays as it is. */
    static com.limelight.nativeapi.NativeAudio followOutput(com.limelight.binding.audio.SpatialSound spatial,
                                                            HostAudioRead read, HostSurroundWrite write) {
        spatial.refresh();
        if (spatial.by() != com.limelight.binding.audio.SpatialSound.BY_PC) return null;
        com.limelight.nativeapi.NativeAudio audio = null;
        try {
            audio = read.read();
            com.limelight.nativeapi.NativeAudio.Setting surround =
                    audio.get(com.limelight.nativeapi.NativeCapabilities.HEADPHONE_SURROUND);
            Boolean wanted = surround == null || !surround.switchable() ? null
                    : spatial.follow(surround.value, audio.changesEndWithStream);
            if (wanted != null) {
                LimeLog.info("Spatial sound: the output changed, the PC's headphone surround goes " + (wanted ? "on" : "off"));
                audio = write.write(wanted);
            }
            spatial.followed();
            return audio;
        } catch (IOException e) {
            LimeLog.warning("Spatial sound: the PC's headphone surround stays as it is: " + e.getMessage());
            return audio;
        }
    }

    private void showHostAudio(com.limelight.nativeapi.NativeAudio audio, int generation) {
        if (generation != game.foregroundGeneration || game.isFinishing()) return;
        hostAudio = audio;
        hostAudioUnread = audio == null;
        menu.refreshStreamMenu();
    }

    /**
     * A quick toggle for one of the host's audio switches: the host applies it to this stream from its next audio
     * packet, and the menu shows the host's answer rather than guessing. A refusal is shown with the host's message.
     */
    void toggleHostAudio(String id) {
        com.limelight.nativeapi.NativeAudio audio = hostAudio;
        com.limelight.nativeapi.NativeAudio.Setting setting = audio == null ? null : audio.get(id);
        if (setting == null || !setting.switchable() || hostAudioBusy || game.conn == null) return;
        boolean on = !setting.value;
        NvConnection connection = game.conn;
        int generation = game.foregroundGeneration;
        hostAudioBusy = true;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativeAudio answer = null;
                Throwable failure = null;
                try {
                    answer = connection.writeHostAudio(id, on);
                } catch (IOException | RuntimeException e) {
                    failure = e;
                }
                com.limelight.nativeapi.NativeAudio changed = answer;
                Throwable refused = failure;
                game.runOnUiThread(() -> {
                    hostAudioBusy = false;
                    if (refused != null || changed == null) {
                        LimeLog.warning("Host audio not changed: " + (refused != null ? refused.getMessage() : "no reply"));
                        if (game.foreground && generation == game.foregroundGeneration && game.connected && !game.isFinishing()) {
                            String msg = refused != null && refused.getMessage() != null ? refused.getMessage() : "";
                            game.messages.alert(game.getString(R.string.stream_audio_failed, msg), Toast.LENGTH_LONG);
                        }
                        // Show what the host has instead of the switch's old state.
                        refreshHostAudio();
                        return;
                    }
                    showHostAudio(changed, generation);
                    com.limelight.nativeapi.NativeAudio.Setting now = changed.get(id);
                    // Why the stream doesn't apply it yet, in the host's words unless it is just the next stream.
                    String note = now == null || now.reason == null ? null :
                            com.limelight.nativeapi.NativeAudio.NEXT_STREAM.equals(now.reason) ?
                                    game.getString(R.string.stream_audio_next_stream) : now.message;
                    if (on && note != null && game.foreground && generation == game.foregroundGeneration) {
                        game.messages.alert(note, Toast.LENGTH_LONG);
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // The stream is over.
            hostAudioBusy = false;
        }
    }

    /** Opens the Couch Party Audio sheet over the stream with zero backdrop blur. */
    void showPartyAudio() {
        if (!game.connected || game.isFinishing() || game.conn == null) return;
        com.limelight.binding.audio.MicRoute micRoute = game.conn.createMicrophoneRouteSnapshot();
        boolean btA2dpGuard = micRoute.isClassicA2dpVoiceGuardActive();
        com.limelight.ui.PartyAudioSheet sheet = new com.limelight.ui.PartyAudioSheet(game,
                new com.limelight.ui.PartyAudioSheet.Callbacks() {
                    @Override public void onOwnMixChanged(com.limelight.nativeapi.NativePartyAudio.OwnMix mix, boolean continuous) {
                        sendPartyAudioOwnMix(mix, continuous);
                    }

                    @Override public void onSlotChanged(com.limelight.nativeapi.NativePartyAudio.SlotMix slot, boolean continuous) {
                        sendPartyAudioSlot(slot, continuous);
                    }

                    @Override public void onHostOutputChanged(boolean couchMirror) {
                        sendPartyAudioHostOutput(couchMirror);
                    }

                    @Override public void onClosed() {
                        com.limelight.nvstream.jni.MoonBridge.flushPartyAudioThrottle();
                        partyAudioSheet = null;
                    }
                }, btA2dpGuard);
        partyAudioSheet = sheet;
        if (lastPartyAudioState != null) sheet.showState(lastPartyAudioState);
        menu.showStreamDialog(sheet.dialog());
        refreshPartyAudio(sheet);
    }

    /** Applies an incoming 0x554C StateSync frame on the UI thread. */
    void onPartyAudioWire(byte[] payload) {
        com.limelight.nativeapi.NativePartyAudio.State merged =
                com.limelight.nativeapi.NativePartyAudio.applyWireStateSync(lastPartyAudioState, payload);
        if (merged == null) return;
        lastPartyAudioState = merged;
        if (partyAudioSheet != null) partyAudioSheet.showState(merged);
    }

    private void refreshPartyAudio(com.limelight.ui.PartyAudioSheet sheet) {
        com.limelight.nativeapi.NativeApiClient client = game.conn == null ? null : game.conn.nativeApiClient();
        if (client == null) return;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativePartyAudio.State fetched = null;
                String failure = null;
                try {
                    fetched = client.partyAudio();
                } catch (com.limelight.nativeapi.NativeApiException e) {
                    failure = e.getMessage();
                }
                com.limelight.nativeapi.NativePartyAudio.State answer = fetched;
                String err = failure;
                game.runOnUiThread(() -> {
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (answer != null) {
                        com.limelight.nativeapi.NativePartyAudio.State merged =
                                com.limelight.nativeapi.NativePartyAudio.mergeHttpRefresh(lastPartyAudioState, answer);
                        lastPartyAudioState = merged;
                        if (partyAudioSheet == sheet) sheet.showState(merged);
                    } else if (partyAudioSheet == sheet) {
                        sheet.showError(err != null ? err : game.getString(R.string.party_audio_waiting));
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // Stream ended.
        }
    }

    private void sendPartyAudioOwnMix(com.limelight.nativeapi.NativePartyAudio.OwnMix mix, boolean continuous) {
        int rev = lastPartyAudioState == null ? 0 : (int) lastPartyAudioState.revision;
        if (com.limelight.nvstream.jni.MoonBridge.hostSupportsControlMessage(
                com.limelight.nvstream.jni.MoonBridge.CONTROL_MESSAGE_PARTY_AUDIO)
                && com.limelight.nvstream.jni.MoonBridge.sendPartyAudioOwnMix(
                        rev, mix.gameVolumePct, mix.voiceVolumePct, mix.ducking.code, mix.muted, continuous)) {
            return;
        }
        if (!continuous) {
            writePartyAudioHttp(com.limelight.nativeapi.NativePartyAudio.Write.ownMix(mix));
        }
    }

    private void sendPartyAudioSlot(com.limelight.nativeapi.NativePartyAudio.SlotMix slot, boolean continuous) {
        int rev = lastPartyAudioState == null ? 0 : (int) lastPartyAudioState.revision;
        if (com.limelight.nvstream.jni.MoonBridge.hostSupportsControlMessage(
                com.limelight.nvstream.jni.MoonBridge.CONTROL_MESSAGE_PARTY_AUDIO)
                && com.limelight.nvstream.jni.MoonBridge.sendPartyAudioGuestSlot(
                        rev, slot.slotId, slot.mutedForMe, slot.volumePct, slot.pan, continuous)) {
            return;
        }
        if (!continuous) {
            writePartyAudioHttp(com.limelight.nativeapi.NativePartyAudio.Write.slot(slot));
        }
    }

    private void sendPartyAudioHostOutput(boolean couchMirror) {
        int rev = lastPartyAudioState == null ? 0 : (int) lastPartyAudioState.revision;
        if (com.limelight.nvstream.jni.MoonBridge.hostSupportsControlMessage(
                com.limelight.nvstream.jni.MoonBridge.CONTROL_MESSAGE_PARTY_AUDIO)
                && com.limelight.nvstream.jni.MoonBridge.sendPartyAudioHostOutput(rev, couchMirror)) {
            return;
        }
        writePartyAudioHttp(com.limelight.nativeapi.NativePartyAudio.Write.hostOutput(
                couchMirror ? com.limelight.nativeapi.NativePartyAudio.HostOutputMode.COUCH_MIRROR
                        : com.limelight.nativeapi.NativePartyAudio.HostOutputMode.REMOTE_ONLY));
    }

    private void writePartyAudioHttp(com.limelight.nativeapi.NativePartyAudio.Write write) {
        com.limelight.nativeapi.NativeApiClient client = game.conn == null ? null : game.conn.nativeApiClient();
        if (client == null) return;
        int generation = game.foregroundGeneration;
        com.limelight.ui.PartyAudioSheet sheet = partyAudioSheet;
        try {
            nativeMenuThread().execute(() -> {
                com.limelight.nativeapi.NativePartyAudio.State updated = null;
                String err = null;
                try {
                    updated = client.writePartyAudio(write);
                } catch (com.limelight.nativeapi.NativeApiException e) {
                    err = e.getMessage();
                }
                com.limelight.nativeapi.NativePartyAudio.State answer = updated;
                String failure = err;
                game.runOnUiThread(() -> {
                    if (generation != game.foregroundGeneration || game.isFinishing()) return;
                    if (answer != null) {
                        com.limelight.nativeapi.NativePartyAudio.State merged =
                                com.limelight.nativeapi.NativePartyAudio.mergeHttpRefresh(lastPartyAudioState, answer);
                        lastPartyAudioState = merged;
                        if (partyAudioSheet == sheet && sheet != null) sheet.showState(merged);
                    } else if (partyAudioSheet == sheet && sheet != null && failure != null) {
                        sheet.showError(failure);
                    }
                });
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // Stream ended.
        }
    }

    // The Radeon panel's reads and writes: one background thread, never the render, decode or input threads.
    com.limelight.console.NativeMenuController nativeMenuController() {
        if (game.conn == null || !game.conn.hasNativeSessionActions() || game.app.getRole() != NvApp.Role.STREAM) {
            return null;
        }
        if (nativeMenuController == null) {
            java.util.concurrent.ScheduledExecutorService thread = nativeMenuThread();
            Handler main = new Handler(Looper.getMainLooper());
            nativeMenuController = new com.limelight.console.NativeMenuController(game.conn::nativeApiClient,
                    (task, delayMs) -> {
                        try {
                            thread.schedule(task, delayMs, java.util.concurrent.TimeUnit.MILLISECONDS);
                        } catch (java.util.concurrent.RejectedExecutionException ignored) {
                            // The stream is over.
                        }
                    }, main::post);
        }
        return nativeMenuController;
    }

    java.util.concurrent.ScheduledExecutorService nativeMenuThread() {
        if (game.nativeMenuThread == null) {
            game.nativeMenuThread = java.util.concurrent.Executors.newSingleThreadScheduledExecutor(task -> {
                Thread thread = new Thread(task, "Native menu");
                thread.setDaemon(true);
                return thread;
            });
        }
        return game.nativeMenuThread;
    }

    /**
     * Opens the menu the host draws into the stream. Like every menu action it runs once Nightjar's own sheet has
     * closed, so input reaches the stream (and the host's menu) again; the request runs on the native menu thread and
     * a refusal is shown with the host's message.
     */
    void openHostMenu() {
        if (game.conn == null || !game.connected) return;
        NvConnection connection = game.conn;
        int generation = game.foregroundGeneration;
        try {
            nativeMenuThread().execute(() -> {
                try {
                    connection.openHostMenu();
                } catch (IOException e) {
                    LimeLog.warning("Host menu not opened: " + e.getMessage());
                    game.adaptation.showHostActionError(e, generation);
                }
            });
        } catch (java.util.concurrent.RejectedExecutionException ignored) {
            // The stream is over.
        }
    }

    // The host web UI's address for this stream: the address and HTTPS port the stream connected to.
    String hostWebUiUrl() {
        ComputerDetails details = game.conn.getHostDetails();
        String address = game.getIntent().getStringExtra(Game.EXTRA_HOST);
        if (details == null || address == null) return null;
        ComputerDetails target = new ComputerDetails();
        target.state = ComputerDetails.State.ONLINE;
        target.caps = details.caps;
        target.activeAddress = new ComputerDetails.AddressTuple(address,
                game.getIntent().getIntExtra(Game.EXTRA_PORT, NvHTTP.DEFAULT_HTTP_PORT));
        target.httpsPort = details.httpsPort != 0 ? details.httpsPort : game.getIntent().getIntExtra(Game.EXTRA_HTTPS_PORT, 0);
        return ServerHelper.getHostSettingsUrl(target);
    }

    void showHostWebUi() {
        String url = hostWebUiUrl();
        if (url == null) return;
        ComputerDetails details = game.conn != null ? game.conn.getHostDetails() : null;
        java.security.cert.X509Certificate cert = details != null ? details.serverCert : null;
        String hostName = details != null ? details.displayName() : game.getIntent().getStringExtra(Game.EXTRA_PC_NAME);
        String hostUuid = details != null && details.uuid != null
                ? details.uuid : game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        String consoleCertSha256 = com.limelight.nativeapi.NativeCapabilities.consoleCertSha256(
                com.limelight.nativeapi.KnownCapabilities.of(hostUuid));
        AlertDialog dialog = new NavigationDialogBuilder(game).setTitle(R.string.host_administration_menu)
                .setMessage(game.getString(R.string.host_administration_help, url) + "\n\n" +
                        game.getString(R.string.stream_web_ui_leaves))
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.host_administration_open, (prompt, which) -> game.streamMenuAction = () -> {
                    if (cert != null || consoleCertSha256 != null) {
                        Intent webUi = HostWebUiActivity.createIntent(game, url, hostName, cert, consoleCertSha256);
                        if (hostUuid != null && !hostUuid.isEmpty()) {
                            webUi.putExtra(HostWebUiActivity.EXTRA_HOST_UUID, hostUuid);
                        }
                        game.startActivity(webUi);
                    } else {
                        try {
                            game.startActivity(new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)));
                        } catch (android.content.ActivityNotFoundException | SecurityException e) {
                            game.messages.alert(R.string.host_administration_no_browser, Toast.LENGTH_LONG);
                        }
                    }
                }).create();
        menu.showStreamDialog(dialog);
        TextView message = dialog.findViewById(android.R.id.message);
        if (message != null) message.setTextIsSelectable(true);
    }

    /** The PC's file transfer screen; it opens over the stream, so the menu says it leaves it first. */
    void showFiles() {
        String uuid = game.getIntent().getStringExtra(Game.EXTRA_PC_UUID);
        if (uuid == null) return;
        menu.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.files_menu)
                .setMessage(R.string.files_stream_leaves)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.files_open, (prompt, which) -> game.streamMenuAction = () ->
                        game.startActivity(com.limelight.files.FileTransferActivity.forPc(game, uuid)))
                .create());
    }

    /** The controller editor is Settings' Controller section: it opens over the launcher and leaves the stream. */
    void showControllerSettings() {
        menu.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.controller_settings_menu)
                .setMessage(R.string.controller_settings_stream_leaves)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.files_open, (prompt, which) -> game.streamMenuAction = () ->
                        com.limelight.preferences.StreamSettings.open(game,
                                com.limelight.preferences.StreamSettings.CONTROLLER_SECTION, null))
                .create());
    }

    // The microphone settings ask for processing this device lacks: say so in the stream, once per difference.
    // A microphone that failed and was muted is said every time, since each unmute tries again.
    void showMicrophoneNotice() {
        if (game.conn == null || game.isFinishing() || game.isDestroyed()) return;
        if (game.micButton != null) game.micButton.refresh();
        if (game.conn.takeMicrophoneFailure()) {
            game.messages.alert(game.getString(R.string.mic_failed), Toast.LENGTH_LONG);
        }
        String text = microphoneNotice.next(com.limelight.binding.audio.MicNotice.text(game, game.conn.takeMicrophoneNotice()));
        if (text != null) game.messages.alert(text, Toast.LENGTH_LONG);
    }

    void toggleMicrophoneMute() {
        if (game.conn == null) return;
        game.conn.setMicrophoneMuted(!game.conn.isMicrophoneMuted());
        if (game.micButton != null) game.micButton.refresh();
    }

    String wifiText(long stallPeriodMs) {
        com.limelight.utils.WifiDiagnostics.Lock lock = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q ?
                com.limelight.utils.WifiDiagnostics.Lock.UNSUPPORTED :
                game.lowLatencyWifiLock != null && game.lowLatencyWifiLock.isHeld() ?
                        com.limelight.utils.WifiDiagnostics.Lock.HELD : com.limelight.utils.WifiDiagnostics.Lock.NOT_HELD;
        return com.limelight.utils.WifiDiagnostics.describe(game,
                game.wifiDiagnostics != null ? game.wifiDiagnostics.latest() : null, lock, stallPeriodMs);
    }

    // Nudges the host mouse back and forth on a still screen and times each nudge until its frame is shown.
    void runLatencyTest() {
        if (latencyTestRunning || !game.connected) return;
        latencyTestRunning = true;
        game.messages.alert(R.string.latency_test_running, Toast.LENGTH_LONG);
        LatencyProbe probe = game.decoderRenderer.getLatencyProbe();
        NvConnection connection = game.conn;
        new Thread(() -> {
            final int probes = 15;
            long[] samples = new long[probes];
            int count = 0;
            short step = 8;
            long giveUpNs = System.nanoTime() + 20_000_000_000L;
            try {
                while (count < probes && game.connected && System.nanoTime() < giveUpNs) {
                    if (!probe.isIdle(System.nanoTime())) {
                        Thread.sleep(10);
                        continue;
                    }
                    probe.arm(System.nanoTime());
                    connection.sendMouseMove(step, (short) 0);
                    step = (short) -step;
                    long ns = probe.await(500);
                    if (ns > 0) samples[count++] = ns;
                }
            } catch (InterruptedException ignored) {
            }
            int measured = count;
            float[] result = LatencyProbe.summarize(samples, measured);
            game.runOnUiThread(() -> {
                latencyTestRunning = false;
                if (!game.foreground || !game.connected || game.isFinishing() || game.streamMenu != null) return;
                String message = result == null || measured < 5 ? game.getString(R.string.latency_test_failed) :
                        game.getString(R.string.latency_test_result, result[1], result[0], result[2], measured);
                LimeLog.info("Latency test: " + message);
                menu.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.latency_test)
                        .setMessage(message).setPositiveButton(android.R.string.ok, null).create());
            });
        }, "Latency test").start();
    }

    void refreshHostStatus() {
        if (game.hostActionInProgress) {
            return;
        }
        final int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        new Thread(() -> {
            try {
                ComputerDetails details = game.conn.refreshHostDetails();
                game.runOnUiThread(() -> {
                    if (!game.foreground || generation != game.foregroundGeneration || !game.connected || game.isFinishing() || game.streamMenu != null) {
                        return;
                    }
                    showHostStatus(details);
                });
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.adaptation.showHostActionError(e, generation);
            } finally {
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, "Host status").start();
    }

    /** Whether the Control Center has "USB devices": the PC takes them, or it says what is missing. */
    boolean showsUsbDevices() {
        return (game.conn.offersUsbForwarding() || game.conn.usbMissing() != 0) && game.getPackageManager()
                .hasSystemFeature(android.content.pm.PackageManager.FEATURE_USB_HOST);
    }

    // The devices plugged into this one that may go to the PC; picking a forwarded one detaches it.
    void showUsbDevices() {
        if (!game.connected) return;
        if (!game.conn.offersUsbForwarding() && game.conn.usbMissing() != 0) {
            menu.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.stream_usb_devices)
                    .setMessage(game.conn.usbMissing()).setPositiveButton(android.R.string.ok, null).create());
            return;
        }
        com.limelight.binding.usb.UsbForwarding forwarding = usbForwarding();
        java.util.List<android.hardware.usb.UsbDevice> allDevices = forwarding.allCandidates();
        java.util.List<android.hardware.usb.UsbDevice> devices = forwarding.candidates();
        com.google.android.material.dialog.MaterialAlertDialogBuilder builder = new NavigationDialogBuilder(game)
                .setTitle(R.string.usb_forwarding_pick_title);
        if (allDevices.isEmpty()) {
            builder.setMessage(R.string.usb_forwarding_none).setPositiveButton(android.R.string.ok, null);
        } else if (devices.isEmpty()) {
            builder.setMessage(R.string.usb_forwarding_all_hidden)
                    .setPositiveButton(R.string.usb_forwarding_hidden_button, (dialog, which) -> showUsbIgnored(allDevices))
                    .setNegativeButton(android.R.string.cancel, null);
        } else {
            CharSequence[] labels = new CharSequence[devices.size()];
            for (int i = 0; i < labels.length; i++) labels[i] = forwarding.label(devices.get(i));
            builder.setItems(labels, (dialog, which) -> forwarding.choose(devices.get(which)))
                    .setPositiveButton(R.string.usb_forwarding_hidden_button, (dialog, which) -> showUsbIgnored(allDevices))
                    .setNegativeButton(android.R.string.cancel, null);
            if (game.prefConfig.usbAutoForwarding) {
                builder.setNeutralButton(R.string.usb_forwarding_auto_button, (dialog, which) -> showUsbAuto(devices));
            }
        }
        menu.showStreamDialog(builder.create());
    }

    // Ticks the devices that go to the PC whenever they are plugged in during a stream.
    private void showUsbAuto(java.util.List<android.hardware.usb.UsbDevice> devices) {
        if (!game.connected) return;
        com.limelight.binding.usb.UsbForwarding forwarding = usbForwarding();
        java.util.List<android.hardware.usb.UsbDevice> models = forwarding.models(devices);
        CharSequence[] labels = new CharSequence[models.size()];
        boolean[] ticked = new boolean[models.size()];
        for (int i = 0; i < labels.length; i++) {
            labels[i] = forwarding.modelLabel(models.get(i));
            ticked[i] = forwarding.isAuto(models.get(i));
        }
        menu.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.usb_forwarding_auto_title)
                .setMultiChoiceItems(labels, ticked, (dialog, which, on) -> ticked[which] = on)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> forwarding.setAuto(models, ticked))
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    // Ticks built-in or unwanted USB devices to hide from forwarding (deduplicated per vendor:product model).
    private void showUsbIgnored(java.util.List<android.hardware.usb.UsbDevice> devices) {
        if (!game.connected) return;
        com.limelight.binding.usb.UsbForwarding forwarding = usbForwarding();
        java.util.List<android.hardware.usb.UsbDevice> models = forwarding.models(devices);
        CharSequence[] labels = new CharSequence[models.size()];
        boolean[] ticked = new boolean[models.size()];
        for (int i = 0; i < labels.length; i++) {
            labels[i] = forwarding.modelLabel(models.get(i));
            ticked[i] = forwarding.isIgnored(models.get(i));
        }
        menu.showStreamDialog(new NavigationDialogBuilder(game)
                .setTitle(R.string.usb_forwarding_hidden_title)
                .setMultiChoiceItems(labels, ticked, (dialog, which, on) -> ticked[which] = on)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> forwarding.setIgnored(models, ticked))
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    /** This stream's USB forwarding, made the first time it is needed. */
    com.limelight.binding.usb.UsbForwarding usbForwarding() {
        if (game.usbForwarding == null) {
            game.usbForwarding = new com.limelight.binding.usb.UsbForwarding(game, game.prefConfig, game.conn,
                    text -> game.messages.alert(text, Toast.LENGTH_LONG));
            game.usbForwarding.setOnInputTaken(game.screenHold::noteInput);
            game.usbForwarding.setHeldInputReleaser(() -> game.keyboardInput.releaseKeyboardInput());
        }
        return game.usbForwarding;
    }

    /** Once the PC is known to take this device's USB devices: forwards the ones ticked to go automatically. */
    void startUsbAutoForwarding() {
        if (!game.connected || game.isFinishing() || !game.conn.offersUsbForwarding()) {
            return;
        }
        usbForwarding().startAuto();
    }

    /**
     * Unified clipboard transfer: a copy that holds text goes as its text, as spreadsheet cells come with a picture
     * of themselves. An image goes when the host offers {@link HostCapabilities.Feature#IMAGE_CLIPBOARD} and the
     * text is empty or only the image's link.
     */
    void transferClipboard(boolean send) {
        if (game.hostActionInProgress || !game.foreground || !game.connected) {
            return;
        }
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        final boolean imageSupported = game.conn != null && game.conn.hasImageClipboard();
        ClipData current = null;
        String text = null;
        if (send) {
            try {
                current = clipboard.getPrimaryClip();
            } catch (RuntimeException e) {
                game.adaptation.showHostActionError(e, game.foregroundGeneration);
                return;
            }
            if (current == null || current.getItemCount() == 0) {
                game.messages.alert(R.string.stream_clipboard_empty, Toast.LENGTH_SHORT);
                return;
            }
            CharSequence seq = current.getItemAt(0).getText();
            text = seq == null ? null : seq.toString();
            if (!imageSupported && text == null) {
                game.messages.alert(R.string.stream_clipboard_empty, Toast.LENGTH_SHORT);
                return;
            }
        }
        final ClipData outgoingClip = current;
        final String outgoingText = text;
        final int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        new Thread(() -> {
            java.io.File staged = null;
            String hostText = null;
            Exception textFailure = null;
            try {
                if (send) {
                    if (imageSupported && !NightjarPolicyJni.clipboardGoesAsText(outgoingText)) {
                        android.net.Uri image = ClipboardImages.imageUri(outgoingClip, game.getContentResolver());
                        if (image != null) {
                            staged = ClipboardImages.readPng(game, image);
                            game.conn.sendClipboardImage(staged);
                            showClipboardImageResult(R.string.stream_clipboard_image_sent, generation);
                            return;
                        }
                    }
                    if (outgoingText == null) {
                        game.runOnUiThread(() -> game.messages.alert(R.string.stream_clipboard_empty, Toast.LENGTH_SHORT));
                        return;
                    }
                    game.conn.sendClipboard(outgoingText);
                } else {
                    try {
                        hostText = game.conn.getClipboard();
                    } catch (IOException | XmlPullParserException | RuntimeException e) {
                        // A picture on the host's clipboard may still come; without one this is what went wrong.
                        if (!imageSupported) {
                            throw e;
                        }
                        textFailure = e;
                    }
                    if (imageSupported && !NightjarPolicyJni.clipboardGoesAsText(hostText)) {
                        staged = ClipboardImages.newIncoming(game);
                        boolean found = false;
                        try (java.io.OutputStream out = new java.io.FileOutputStream(staged)) {
                            found = game.conn.getClipboardImage(out);
                        } catch (IOException | XmlPullParserException | RuntimeException e) {
                            if (hostText == null || hostText.isEmpty()) {
                                throw e;
                            }
                            LimeLog.warning("Clipboard image not fetched, using its text: " + e.getMessage());
                        }
                        if (found) {
                            java.io.File incomingImage = staged;
                            staged = null;
                            game.runOnUiThread(() -> placeClipboardImage(clipboard, incomingImage, generation));
                            return;
                        }
                        ClipboardImages.discard(staged);
                        staged = null;
                    }
                    if (textFailure != null) {
                        game.adaptation.showHostActionError(textFailure, generation);
                        return;
                    }
                }
                final String incoming = hostText;
                game.runOnUiThread(() -> {
                    // Window focus is not asked: a toast or the stream menu's dialog holds it while the stream stays.
                    if (!game.foreground || generation != game.foregroundGeneration || !game.connected || game.isFinishing()) {
                        if (!send) {
                            game.messages.alert(R.string.stream_clipboard_not_copied, Toast.LENGTH_LONG);
                        }
                        return;
                    }
                    if (!send) {
                        ClipData clip = ClipData.newPlainText(BuildConfig.BRAND_NAME, incoming);
                        com.limelight.utils.PcClips.mark(clip);
                        try {
                            clipboard.setPrimaryClip(clip);
                        } catch (RuntimeException e) {
                            game.adaptation.showHostActionError(e, generation);
                            return;
                        }
                    }
                    game.messages.alert(send ? R.string.stream_clipboard_sent : R.string.stream_clipboard_received, Toast.LENGTH_SHORT);
                });
            } catch (ClipboardImageException e) {
                LimeLog.warning("Clipboard image refused: " + e.getMessage());
                showClipboardImageResult(ClipboardImages.message(e.reason, send), generation);
            } catch (OutOfMemoryError e) {
                LimeLog.warning("Clipboard image out of memory: " + e);
                showClipboardImageResult(ClipboardImages.message(ClipboardImageException.Reason.TOO_LARGE, send),
                        generation);
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.adaptation.showHostActionError(e, generation);
            } finally {
                if (staged != null) {
                    ClipboardImages.discard(staged);
                }
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, "Clipboard transfer").start();
    }

    /**
     * Sends the image on this device's clipboard to the host as a PNG, or puts the host's PNG on this device's
     * clipboard as a content URI. Android 13 and later confirm a copy themselves, so only older ones get a toast.
     */
    void transferClipboardImage(boolean send) {
        if (game.hostActionInProgress || !game.foreground || !game.connected) {
            return;
        }
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        ClipData current = null;
        if (send) {
            try {
                current = clipboard.getPrimaryClip();
            } catch (RuntimeException e) {
                game.adaptation.showHostActionError(e, game.foregroundGeneration);
                return;
            }
            if (current == null || current.getItemCount() == 0) {
                game.messages.alert(R.string.stream_clipboard_image_empty, Toast.LENGTH_SHORT);
                return;
            }
        }
        final ClipData outgoing = current;
        final int generation = game.foregroundGeneration;
        final Object actionToken = GameAdaptation.beginHostAction(game);
        new Thread(() -> {
            java.io.File staged = null;
            try {
                if (send) {
                    // The image's type comes from its provider, which may block: never asked on the main thread.
                    android.net.Uri image = ClipboardImages.imageUri(outgoing, game.getContentResolver());
                    if (image == null) {
                        showClipboardImageResult(R.string.stream_clipboard_image_empty, generation);
                        return;
                    }
                    staged = ClipboardImages.readPng(game, image);
                    game.conn.sendClipboardImage(staged);
                    showClipboardImageResult(R.string.stream_clipboard_image_sent, generation);
                    return;
                }
                staged = ClipboardImages.newIncoming(game);
                boolean found;
                try (java.io.OutputStream out = new java.io.FileOutputStream(staged)) {
                    found = game.conn.getClipboardImage(out);
                }
                if (!found) {
                    showClipboardImageResult(R.string.stream_clipboard_image_none, generation);
                    return;
                }
                java.io.File incoming = staged;
                staged = null;
                game.runOnUiThread(() -> placeClipboardImage(clipboard, incoming, generation));
            } catch (ClipboardImageException e) {
                LimeLog.warning("Clipboard image refused: " + e.getMessage());
                showClipboardImageResult(ClipboardImages.message(e.reason, send), generation);
            } catch (OutOfMemoryError e) {
                LimeLog.warning("Clipboard image out of memory: " + e);
                showClipboardImageResult(ClipboardImages.message(ClipboardImageException.Reason.TOO_LARGE, send),
                        generation);
            } catch (IOException | XmlPullParserException | RuntimeException e) {
                game.adaptation.showHostActionError(e, generation);
            } finally {
                if (staged != null) {
                    ClipboardImages.discard(staged);
                }
                GameAdaptation.endHostAction(game, actionToken);
            }
        }, "Clipboard image transfer").start();
    }

    /**
     * Puts the host's image, streamed to {@code image}, on this device's clipboard; the images before it go only once
     * it is there. A stream that closed meanwhile gets it said, not a silent drop.
     */
    private void placeClipboardImage(ClipboardManager clipboard, java.io.File image, int generation) {
        // Window focus is not asked: a toast or the stream menu's dialog holds it while the stream stays.
        if (!game.foreground || generation != game.foregroundGeneration || !game.connected || game.isFinishing()) {
            ClipboardImages.discard(image);
            game.messages.alert(R.string.stream_clipboard_image_not_copied, Toast.LENGTH_LONG);
            return;
        }
        try {
            ClipData clip = ClipData.newUri(game.getContentResolver(), BuildConfig.BRAND_NAME, ClipboardImages.share(game, image));
            com.limelight.utils.PcClips.mark(clip);
            clipboard.setPrimaryClip(clip);
        } catch (RuntimeException e) {
            ClipboardImages.discard(image);
            game.adaptation.showHostActionError(e, generation);
            return;
        }
        ClipboardImages.keepOnly(game, image);
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            game.messages.alert(R.string.stream_clipboard_image_received, Toast.LENGTH_SHORT);
        }
    }

    private void showClipboardImageResult(int message, int generation) {
        game.runOnUiThread(() -> {
            if (game.foreground && generation == game.foregroundGeneration && game.connected && !game.isFinishing()) {
                game.messages.alert(message, Toast.LENGTH_LONG);
            }
        });
    }

    private void showHostStatus(ComputerDetails details) {
        StringBuilder status = new StringBuilder();
        if (details.permission == -1) {
            status.append(game.getString(R.string.stream_permissions_unknown));
        } else {
            String[] names = game.getResources().getStringArray(R.array.host_permission_names);
            int[] masks = ComputerDetails.PERMISSION_DISPLAY_MASKS;
            for (int i = 0; i < names.length; i++) {
                status.append(names[i]).append(": ").append(game.getString(details.hasPermission(masks[i]) ?
                        R.string.stream_permission_allowed : R.string.stream_permission_denied)).append('\n');
            }
        }
        if (details.permission != -1) {
            status.append("\n\n").append(game.getString(R.string.stream_permissions_help));
        }
        if (details.caps.has(HostCapabilities.Feature.FRAME_LIMITER_STATUS)) {
            status.append("\n\n").append(game.getString(R.string.stream_limiter_status,
                    game.getString(details.frameLimiterEnabled ? R.string.stream_enabled : R.string.stream_disabled),
                    game.getString(details.virtualDisplayFrameLimiterEnabled ? R.string.stream_enabled : R.string.stream_disabled),
                    details.frameLimiterFpsLimitMilliHz == 0 ? game.getString(R.string.stream_limiter_stream_rate) :
                            String.format(Locale.getDefault(), "%.3f fps", details.frameLimiterFpsLimitMilliHz / 1000.0)));
        }
        status.append("\n\n").append(game.getString(!game.prefConfig.vrr ? R.string.stream_android_pacing :
                game.useArr ? R.string.stream_android_arr : R.string.stream_android_max_refresh));
        menu.showStreamDialog(new NavigationDialogBuilder(game).setTitle(R.string.stream_host_status)
                .setMessage(status).setPositiveButton(android.R.string.ok, null).create());
    }

    /** Opens the live Client-Side Audio-to-Haptics sheet from the Control Center Audio drawer. */
    void showAudioHaptics() {
        if (!game.connected || game.isFinishing() || game.audioHapticsEngine == null) return;
        com.limelight.binding.audio.AudioHapticsEngine engine = game.audioHapticsEngine;
        boolean hasPad = game.controllerHandler != null && game.controllerHandler.hasRumbleCapableController();
        com.limelight.ui.AudioHapticsSheet sheet = new com.limelight.ui.AudioHapticsSheet(
                game,
                engine.getConfig(),
                engine.getDetectedScene(),
                hasPad,
                new com.limelight.ui.AudioHapticsSheet.Callbacks() {
                    @Override
                    public void onConfigChanged(com.limelight.binding.audio.AudioHapticsEngine.Config next) {
                        game.prefConfig.audioHaptics = next.enabled;
                        game.prefConfig.audioHapticsScene = next.scene;
                        game.prefConfig.audioHapticsTarget = next.target;
                        game.prefConfig.audioHapticsIntensity = next.intensityPct;
                        game.prefConfig.audioHapticsNoiseGate = next.noiseGatePct;
                        DualScreen.saveSettings(
                                android.preference.PreferenceManager.getDefaultSharedPreferences(game),
                                game.getIntent(),
                                editor -> editor
                                        .putBoolean(com.limelight.preferences.PreferenceConfiguration.AUDIO_HAPTICS_PREF_STRING, next.enabled)
                                        .putString(com.limelight.preferences.PreferenceConfiguration.AUDIO_HAPTICS_SCENE_PREF_STRING, next.scene)
                                        .putString(com.limelight.preferences.PreferenceConfiguration.AUDIO_HAPTICS_TARGET_PREF_STRING, next.target)
                                        .putInt(com.limelight.preferences.PreferenceConfiguration.AUDIO_HAPTICS_INTENSITY_PREF_STRING, next.intensityPct)
                                        .putInt(com.limelight.preferences.PreferenceConfiguration.AUDIO_HAPTICS_NOISE_GATE_PREF_STRING, next.noiseGatePct));
                        engine.updateConfig(next);
                    }

                    @Override
                    public void onClosed() {
                        engine.setOnDetectedSceneChanged(null);
                    }
                });
        engine.setOnDetectedSceneChanged(scene -> game.runOnUiThread(() -> {
            if (!game.isFinishing()) {
                sheet.updateDetectedScene(scene);
            }
        }));
        menu.showStreamDialog(sheet.dialog(), () -> engine.setOnDetectedSceneChanged(null));
    }

    /** Opens the in-stream Android microphone input switcher sheet with opt-in Bluetooth capture. */
    void showMicInput() {
        if (!game.connected || game.isFinishing() || game.conn == null) return;
        com.limelight.binding.audio.MicRoute snapshot = game.conn.createMicrophoneRouteSnapshot();
        com.limelight.ui.MicInputSheet sheet = new com.limelight.ui.MicInputSheet(
                game,
                snapshot,
                new com.limelight.ui.MicInputSheet.Callbacks() {
                    @Override
                    public void onSelectionChanged(com.limelight.binding.audio.MicRoute.InputMode mode, boolean allowBluetoothMic) {
                        game.prefConfig.micInputDevice = mode.key;
                        game.prefConfig.micAllowBluetooth = allowBluetoothMic;
                        // A split screen side writes no settings: its microphone goes with it to its next stream.
                        if (SplitScreen.isSide(game.getIntent())) game.getIntent().putExtra(SplitScreen.EXTRA_MICROPHONE, mode.key);
                        DualScreen.saveSettings(
                                android.preference.PreferenceManager.getDefaultSharedPreferences(game),
                                game.getIntent(),
                                editor -> editor
                                        .putString(com.limelight.preferences.PreferenceConfiguration.MIC_INPUT_DEVICE_PREF_STRING, mode.key)
                                        .putBoolean(com.limelight.preferences.PreferenceConfiguration.MIC_ALLOW_BLUETOOTH_PREF_STRING, allowBluetoothMic));
                        if (game.conn != null) {
                            game.conn.setMicrophoneInputSelection(mode.key, allowBluetoothMic);
                        }
                    }

                    @Override
                    public void onClosed() {
                    }
                });
        menu.showStreamDialog(sheet.dialog());
    }

    /** Opens the USB Waveform Haptics (DualSense & Razer Kishi Sensa HD) and rumble fallback sheet. */
    void showWaveformHaptics() {
        if (!game.connected || game.isFinishing() || game.usbWaveformCompanion == null) return;
        com.limelight.binding.input.haptics.UsbWaveformCompanion companion = game.usbWaveformCompanion;
        companion.refresh();
        if (game.usbRumbleCompanion != null) game.usbRumbleCompanion.askForAccess();
        final com.limelight.ui.WaveformHapticsSheet[] holder = new com.limelight.ui.WaveformHapticsSheet[1];
        com.limelight.ui.WaveformHapticsSheet sheet = new com.limelight.ui.WaveformHapticsSheet(
                game,
                companion.getRoutes(),
                game.prefConfig.waveformRumbleFallback,
                new com.limelight.ui.WaveformHapticsSheet.Callbacks() {
                    @Override
                    public void onRequestPermission(String deviceKey) {
                        companion.requestPermission(deviceKey);
                    }

                    @Override
                    public void onToggleTestPulse(String deviceKey) {
                        companion.toggleTestPulse(deviceKey);
                    }

                    @Override
                    public void onFallbackToggled(boolean enabled) {
                        game.prefConfig.waveformRumbleFallback = enabled;
                        DualScreen.saveSettings(
                                android.preference.PreferenceManager.getDefaultSharedPreferences(game),
                                game.getIntent(),
                                editor -> editor.putBoolean(
                                        com.limelight.preferences.PreferenceConfiguration.WAVEFORM_RUMBLE_FALLBACK_PREF_STRING,
                                        enabled));
                        if (game.controllerHandler != null) {
                            if (!enabled) {
                                game.controllerHandler.resetWaveformFallback();
                            }
                            game.controllerHandler.resendControllerArrivals();
                        }
                    }

                    @Override
                    public void onClosed() {
                        companion.setOnRoutesChanged(null);
                        companion.cancelAllTests();
                    }
                });
        holder[0] = sheet;
        companion.setOnRoutesChanged(() -> {
            if (!game.isFinishing() && holder[0] != null) {
                holder[0].update(companion.getRoutes(), game.prefConfig.waveformRumbleFallback);
            }
        });
        menu.showStreamDialog(sheet.dialog(), () -> {
            companion.setOnRoutesChanged(null);
            companion.cancelAllTests();
        });
    }
}
