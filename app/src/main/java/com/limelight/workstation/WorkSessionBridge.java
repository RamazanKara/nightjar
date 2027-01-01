/** Transport boundary between the Work session controller and the native TLS Work channel. */
package com.limelight.workstation;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nativeapi.NativeWorkstation;

import java.util.Collections;
import java.util.List;

/**
 * Abstraction over the native TLS Work session handle. Java owns the typed native-API lifecycle
 * (status, tickets, refusals and explicit operations); this bridge only carries the opaque
 * attachment ticket and input/surface transport that the Rust {@code work_session} layer will
 * expose through JNI. Implementations must never log, persist or include the ticket in
 * {@link #toString()}. The controller is the sole caller and gates every operation on the live
 * host capability and attachment state.
 */
public interface WorkSessionBridge {
    /** The kind of surface the workstation published to this device. */
    enum SurfaceKind {
        /** A full workstation display that may be mapped to an external panel. */
        DISPLAY,
        /** One workstation application window. */
        APPLICATION
    }

    /** How this device currently presents the attached workstation. */
    enum PresentationMode {
        WINDOW,
        FULLSCREEN,
        EXTERNAL
    }

    // Pointer and stylus action codes shared with the native transport. They are stable wire
    // values so the JNI binding can translate them 1:1 without another mapping table.
    int INPUT_DOWN = 0;
    int INPUT_MOVE = 1;
    int INPUT_UP = 2;
    int INPUT_CANCEL = 3;
    int INPUT_HOVER_MOVE = 4;
    int INPUT_BUTTON_PRESS = 5;
    int INPUT_BUTTON_RELEASE = 6;

    /** One surface published by the attached Work session. */
    final class Surface {
        public static final long NO_APP = 0L;
        public static final long NO_DISPLAY = 0L;

        public final long surfaceId;
        public final long incarnation;
        @NonNull public final SurfaceKind kind;
        public final long appId;
        public final long displayId;
        public final int width;
        public final int height;
        public final boolean focused;
        public final boolean presented;

        public Surface(long surfaceId, @NonNull SurfaceKind kind, long appId, long displayId,
                       int width, int height, boolean focused) {
            this(surfaceId, 0L, kind, appId, displayId, width, height, focused, false);
        }

        public Surface(long surfaceId, long incarnation, @NonNull SurfaceKind kind, long appId,
                       long displayId, int width, int height, boolean focused, boolean presented) {
            if (kind == null) throw new IllegalArgumentException("kind");
            this.surfaceId = surfaceId;
            this.incarnation = incarnation;
            this.kind = kind;
            this.appId = appId;
            this.displayId = displayId;
            this.width = Math.max(0, width);
            this.height = Math.max(0, height);
            this.focused = focused;
            this.presented = presented;
        }

        public boolean isApplication() {
            return kind == SurfaceKind.APPLICATION;
        }

        public boolean isDisplay() {
            return kind == SurfaceKind.DISPLAY;
        }

        @Override
        public String toString() {
            return "WorkSessionBridge.Surface{id=" + surfaceId + ",kind=" + kind
                    + ",width=" + width + ",height=" + height + ",focused=" + focused + "}";
        }
    }

    /**
     * Attaches the TLS Work transport with an opaque ticket and the pinned host certificate DER.
     * Returns false when the transport is unavailable or the host refused the attachment.
     */
    boolean attach(@NonNull String ticket, @NonNull byte[] hostCertDer);

    /**
     * Attaches with the full host-issued ticket (token, generation, role, scope and Work TLS
     * port), which the native {@code work_session} handle needs. Bridges that only need the token
     * fall back to {@link #attach(String, byte[])}.
     */
    default boolean attach(@NonNull NativeWorkstation.AttachmentTicket ticket,
                           @NonNull byte[] hostCertDer) {
        if (ticket == null || ticket.token == null || ticket.token.isEmpty()) return false;
        return attach(ticket.token, hostCertDer == null ? new byte[0] : hostCertDer);
    }

    /** Detaches the TLS Work transport and releases all remote input state. */
    void detach();

    /** Polls the surfaces published by the currently attached session without blocking. */
    @NonNull
    List<Surface> pollSurfaces();

    /**
     * Sends one keyboard event. {@code hidCode} carries the USB HID usage page 0x07 in bits
     * 16-23 and the usage id in bits 0-7, or 0 when no HID translation exists.
     */
    void sendKey(int action, int androidKeyCode, int hidCode, int metaState, long eventTimeMs);

    /** Sends one pointer event in surface-scoped client coordinates. */
    void sendPointer(int action, int surfaceId, float x, float y, int buttons, float pressure);

    /** Sends one pointer event preserving full 64-bit window and incarnation identifiers. */
    default void sendPointer(int action, long surfaceId, long incarnation, float x, float y,
                             int buttons, float pressure) {
        sendPointer(action, (int) surfaceId, x, y, buttons, pressure);
    }

    /** Sends one stylus event in surface-scoped client coordinates with tilt and orientation. */
    void sendStylus(int action, int surfaceId, float x, float y, float pressure,
                    float tiltRadians, float orientationRadians, int buttons, boolean eraser);

    /** Sends one stylus event preserving full 64-bit window and incarnation identifiers. */
    default void sendStylus(int action, long surfaceId, long incarnation, float x, float y,
                            float pressure, float tiltRadians, float orientationRadians,
                            int buttons, boolean eraser) {
        sendStylus(action, (int) surfaceId, x, y, pressure, tiltRadians, orientationRadians,
                buttons, eraser);
    }

    /** Sends one native scroll wheel event (`RWIP` kind 7) at surface coordinates. */
    default void sendWheel(int surfaceId, int x, int y, int dx, int dy) {
    }

    /** Sends one native scroll wheel event preserving full 64-bit surface identifiers. */
    default void sendWheel(long surfaceId, long incarnation, int x, int y, int dx, int dy) {
        sendWheel((int) surfaceId, x, y, dx, dy);
    }

    /**
     * Sends one native stylus/pen sample (`RWIP` kind 8): pressure 0..1024, tilt -90..90, pen
     * button and flag masks.
     */
    default void sendPen(int action, int surfaceId, float x, float y, float pressure,
                         int tiltX, int tiltY, int buttons, int flags) {
    }

    /** Sends one native pen sample preserving full 64-bit surface identifiers. */
    default void sendPen(int action, long surfaceId, long incarnation, float x, float y,
                         float pressure, int tiltX, int tiltY, int buttons, int flags) {
        sendPen(action, (int) surfaceId, x, y, pressure, tiltX, tiltY, buttons, flags);
    }

    /** Emits a clean zero-pressure pen lift if pen contact is currently held. */
    default void releasePen() {
    }

    /** Releases every held remote key, button, pointer and stylus state immediately. */
    void releaseInput();

    /** Mirrors host capabilities and this device's live Tablet grant into the native session. */
    default void setCapabilities(boolean securityKey, boolean wheelInput, boolean penInput,
                                 boolean clipboardImage, boolean filesDownload, boolean fileCancel,
                                 boolean multiApp, boolean microphone,
                                 boolean desktopPresentation, boolean windowEnd,
                                 boolean tabletGranted) {
    }

    /**
     * True once when the host stopped a window again right after it came back. The native session
     * keeps asking for it on its own.
     */
    default boolean takeWindowFailing() {
        return false;
    }

    /** True when the native handle survives a transient disconnect for reconnect + file resume. */
    default boolean supportsReconnect() {
        return false;
    }

    /** Reattaches a retained native session handle with a fresh host ticket. */
    default boolean reconnect(@NonNull NativeWorkstation.AttachmentTicket ticket,
                              @NonNull byte[] hostCertDer) {
        return false;
    }

    /**
     * Applies one matched host-confirmed Apps/Desktop switch to the live native session,
     * updating its authoritative scope, rotated resume binding and ticket token in place without
     * replacing the local presentation identity or active transfer bindings. Returns false when
     * the live session cannot accept the exact transition (stale, wrong role or malformed).
     */
    default boolean applyConfirmedPresentationSwitch(
            @NonNull NativeWorkstation.AttachmentTicket previousTicket,
            @NonNull NativeWorkstation.AttachmentTicket ticket) {
        return false;
    }

    /**
     * Performs an explicit host disconnect while keeping the native session handle alive for a
     * later explicit, continuity-checked resume. Returns false when the bridge cannot retain it.
     */
    default boolean suspendForResume() {
        return false;
    }

    /** Selects how the attached session should present its surfaces on this device. */
    void setPresentationMode(@NonNull PresentationMode mode);

    /** True while the TLS Work transport is attached. */
    boolean isConnected();

    /**
     * Placeholder bridge used until the JNI-backed native session is bound. It never claims a
     * connection and never silently falls back to GameStream.
     */
    WorkSessionBridge UNBOUND = new WorkSessionBridge() {
        @Override
        public boolean attach(@NonNull String ticket, @NonNull byte[] hostCertDer) {
            return false;
        }

        @Override
        public void detach() {
        }

        @NonNull
        @Override
        public List<Surface> pollSurfaces() {
            return Collections.emptyList();
        }

        @Override
        public void sendKey(int action, int androidKeyCode, int hidCode, int metaState,
                            long eventTimeMs) {
        }

        @Override
        public void sendPointer(int action, int surfaceId, float x, float y, int buttons,
                                float pressure) {
        }

        @Override
        public void sendStylus(int action, int surfaceId, float x, float y, float pressure,
                               float tiltRadians, float orientationRadians, int buttons,
                               boolean eraser) {
        }

        @Override
        public void releaseInput() {
        }

        @Override
        public void setPresentationMode(@NonNull PresentationMode mode) {
        }

        @Override
        public boolean isConnected() {
            return false;
        }
    };

    /** One granted incoming host clipboard item. Contents are never logged. */
    final class ClipboardText {
        public final long revision;
        @NonNull public final String text;

        public ClipboardText(long revision, @NonNull String text) {
            if (text == null) throw new IllegalArgumentException("text");
            this.revision = revision;
            this.text = text;
        }

        @Override
        public String toString() {
            return "ClipboardText{revision=" + revision + "}";
        }
    }

    /** Drains the next encoded Work video access unit, or null when none is queued. */
    @Nullable
    default WorkVideoDecoder.Frame pollVideoFrame() {
        return null;
    }

    /**
     * One drained 5 ms stereo PCM block and its conservative absolute playout deadline in
     * {@link System#nanoTime()} monotonic nanoseconds, measured from the block's first byte. The
     * deadline is computed before native/JNI/call-scheduling time is added, so using it never
     * extends the original 50 ms playback expiry.
     */
    final class AudioBlock {
        @NonNull public final short[] samples;
        public final long deadlineNanos;

        public AudioBlock(@NonNull short[] samples, long deadlineNanos) {
            if (samples == null) throw new IllegalArgumentException("samples");
            this.samples = samples;
            this.deadlineNanos = deadlineNanos;
        }
    }

    /** Drains the next 5 ms stereo 48 kHz PCM block, or null when none is queued. */
    @Nullable
    default short[] pollAudioBlock() {
        return null;
    }

    /**
     * Drains the next 5 ms stereo 48 kHz PCM block together with its conservative monotonic
     * playout deadline. Legacy/test bridges that only implement {@link #pollAudioBlock()} get a
     * fresh bounded deadline relative to this call.
     */
    @Nullable
    default AudioBlock pollAudioBlockWithDeadline() {
        short[] legacy = pollAudioBlock();
        if (legacy == null) return null;
        return new AudioBlock(legacy,
                System.nanoTime() + WorkAudioPlayer.PENDING_DEADLINE_NANOS);
    }

    /** Polls the latest granted incoming host clipboard text, or null when none is pending. */
    @Nullable
    default ClipboardText pollClipboard() {
        return null;
    }

    /** Sends local clipboard text to the host when the clipboard write grant is live. */
    default boolean copyClipboardText(@NonNull String text) {
        return false;
    }

    /**
     * Records an explicit local clipboard copy that was not exported to the host (such as a
     * one-use browser invitation code). Discards already queued inbound clipboard text/images
     * and returns the advanced local clipboard revision used to reject stale deliveries, or 0
     * when no live native session can fence. Never sends clipboard content or reads the OS.
     */
    default long noteLocalClipboardChange() {
        return 0L;
    }

    /** Sends one typed Work channel control operation (begin/stop audio/clipboard, keyframe). */
    default boolean controlChannel(@NonNull String opJson) {
        return false;
    }

    /** Last non-blocking poll event name reported by the native session, if any. */
    @Nullable
    default String lastPollEvent() {
        return null;
    }

    /** Last channel service associated with {@link #lastPollEvent()}, if any. */
    @Nullable
    default String lastPollService() {
        return null;
    }

    /** True when the last poll indicated the decoder needs a fresh keyframe. */
    default boolean lastRequestKeyframe() {
        return false;
    }

    /** Whether Work goes on without a window. The next one that opens shows by itself. */
    default boolean isNoWindowOpen() {
        return false;
    }

    /**
     * Why Work shows no picture or only an old one that stands still: {@code refused},
     * {@code useless_answer}, {@code not_shown} or {@code none_came}. Null while one goes on or is
     * still on its way, or no window is open.
     */
    @Nullable
    default String noPicture() {
        return null;
    }

    /** True when a negotiated {@code RWBN} kind 5/6 video receiver is active. */
    default boolean isVideoLive() {
        return false;
    }

    /** Does this connection have the workspace registration required by kind 6? */
    default boolean usesWorkspaceVideo() {
        return false;
    }

    /** True only when a verified workspace video receiver ({@code RWBN} kind 6) is active. */
    default boolean isVideoWorkspace() {
        return false;
    }

    /** True when a {@code Service::Input} route is bound for the focused presented surface. */
    default boolean isInputLive() {
        return false;
    }

    /**
     * Whether the PC refused or ended the window's input, and now isn't the time to ask for it again.
     */
    default boolean isInputHeldBack() {
        return false;
    }

    /** The person tapped the window in use or came back to it. That brings its input back. */
    default boolean chooseWindow() {
        return controlChannel("{\"op\":\"choose_window\"}");
    }

    /**
     * What the person has to hear about keys and taps that didn't reach the PC: {@code lost},
     * {@code tap} if none arrives before the window is tapped, or null.
     */
    @Nullable
    default String typingNote() {
        return null;
    }

    /** True when a {@code Service::Clipboard} route is bound with clipboard-file read access. */
    default boolean isClipboardFilesReadLive() {
        return isConnected();
    }

    /** True when a {@code Service::Clipboard} route is bound with clipboard-file write access. */
    default boolean isClipboardFilesWriteLive() {
        return isConnected();
    }

    /** True while a video or file {@code RWBN} reply is currently in flight. */
    default boolean isNegotiationInFlight() {
        return false;
    }

    /** Non-blockingly drains one native transport event and returns its event name. */
    @Nullable
    default String pollTransportEvent() {
        return null;
    }

    /** Initiates authenticated {@code RWBN} kind 5/6 video negotiation. */
    default boolean beginVideo(boolean workspace) {
        return controlChannel("{\"op\":\"begin_video\",\"workspace\":" + workspace + "}");
    }

    enum ChannelResult { STARTED, BUSY, FAILED }

    /** Tags only a switch of presentation. A busy channel can be retried on the next poll. */
    default ChannelResult beginPresentationVideo(boolean workspace, long request) {
        return ChannelResult.FAILED;
    }

    /** Local switch request answered by this poll, or zero for other events and automatic binds. */
    default long lastPresentationRequest() {
        return 0L;
    }

    /** Shows the next open window instead of the one on the screen. */
    default boolean showNextWindow() {
        return controlChannel("{\"op\":\"next_window\"}");
    }

    /** A window opened that the session doesn't know yet. It asks for all of them and shows the new one. */
    default boolean findNewWindow() {
        return controlChannel("{\"op\":\"find_window\"}");
    }

    /** How many windows are open in Work, 0 on the full desktop. */
    default int openWindows() {
        return 0;
    }

    /** Which of them is shown, counted from 1. */
    default int windowShown() {
        return 0;
    }

    /** Acknowledges that a decoded frame actually rendered onto a live surface. */
    default boolean confirmVideoPresented(long surfaceId, long incarnation, long revision) {
        return false;
    }

    /** Notifies native policy that a surface blanked so input is stopped immediately. */
    default boolean videoSurfaceBlanked(long surfaceId, long incarnation) {
        return false;
    }

    /** Routes focus to the exact 64-bit surface key. */
    default boolean focusSurface(long surfaceId, long incarnation) {
        return false;
    }

    /** Establishes {@code Service::Input} for the focused presented surface. */
    default boolean beginInput(long surfaceId, long incarnation) {
        return false;
    }

    /** One authenticated host WebAuthn message: a sanitized CTAP2 request or a host cancel. */
    final class WebAuthnMessage {
        public enum Kind { REQUEST, CANCEL }

        @NonNull public final Kind kind;
        @Nullable public final String rpId;
        public final int timeoutMs;
        @Nullable public final String reason;
        private final byte[] ceremonyId;
        private final byte[] cbor;

        private WebAuthnMessage(@NonNull Kind kind, @NonNull byte[] ceremonyId,
                                @Nullable String rpId, int timeoutMs, @Nullable byte[] cbor,
                                @Nullable String reason) {
            this.kind = kind;
            this.ceremonyId = ceremonyId.clone();
            this.rpId = rpId;
            this.timeoutMs = timeoutMs;
            this.cbor = cbor == null ? new byte[0] : cbor.clone();
            this.reason = reason;
        }

        /** Host -> Nightjar sanitized CTAP2 command bytes (0x01/0x02 plus CBOR map). */
        public static WebAuthnMessage request(@NonNull byte[] ceremonyId, @NonNull String rpId,
                                              int timeoutMs, @NonNull byte[] cbor) {
            return new WebAuthnMessage(Kind.REQUEST, ceremonyId, rpId, timeoutMs, cbor, null);
        }

        /** Host cancel for the exact ceremony id. */
        public static WebAuthnMessage cancel(@NonNull byte[] ceremonyId, @Nullable String reason) {
            return new WebAuthnMessage(Kind.CANCEL, ceremonyId, null, 0, null, reason);
        }

        public byte[] ceremonyId() { return ceremonyId.clone(); }

        public byte[] cbor() { return cbor.clone(); }

        @Override
        public String toString() {
            return "WebAuthnMessage{kind=" + kind + ",rpId=" + rpId
                    + ",timeoutMs=" + timeoutMs + ",cborLen=" + cbor.length + "}";
        }
    }

    /** Polls one pending host WebAuthn request or host cancel, or null when idle. */
    @Nullable
    default WebAuthnMessage pollWebAuthn() {
        return null;
    }

    /** Sends the clean CTAP2 response (status byte plus CBOR) for the exact ceremony id. */
    default boolean respondWebAuthn(@NonNull byte[] ceremonyId, @NonNull byte[] cborResponse) {
        return false;
    }

    /** Sends an explicit {@code RWWA::Cancel} for the exact ceremony id. */
    default boolean cancelWebAuthn(@NonNull byte[] ceremonyId) {
        return false;
    }

    /** One granted incoming host clipboard RGBA image. Bytes are wiped after application. */
    final class ClipboardImage {
        public final long revision;
        public final int width;
        public final int height;
        private final byte[] rgba;

        public ClipboardImage(long revision, int width, int height, @NonNull byte[] rgba) {
            if (rgba == null) throw new IllegalArgumentException("rgba");
            this.revision = revision;
            this.width = width;
            this.height = height;
            this.rgba = rgba.clone();
        }

        @NonNull
        public byte[] rgba() {
            return rgba.clone();
        }

        public int byteCount() {
            return rgba.length;
        }

        public void wipe() {
            java.util.Arrays.fill(rgba, (byte) 0);
        }

        @Override
        public String toString() {
            return "ClipboardImage{revision=" + revision + ",width=" + width
                    + ",height=" + height + "}";
        }
    }

    /** One file-transfer progress or state event drained from the native file pump. */
    final class FileEvent {
        public final long id;
        @NonNull public final String name;
        @NonNull public final String direction;
        @NonNull public final String state;
        public final long bytesDone;
        public final long totalBytes;
        @Nullable public final String message;

        public FileEvent(long id, @Nullable String name, @Nullable String direction,
                         @Nullable String state, long bytesDone, long totalBytes,
                         @Nullable String message) {
            this.id = id;
            this.name = name == null ? "" : name;
            this.direction = direction == null ? "download" : direction;
            this.state = state == null ? "negotiating" : state;
            this.bytesDone = bytesDone;
            this.totalBytes = totalBytes;
            this.message = message;
        }

        @Override
        public String toString() {
            return "FileEvent{id=" + id + ",state=" + state + ",bytesDone=" + bytesDone + "}";
        }
    }

    /** Polls the latest granted incoming host clipboard image, or null when none is pending. */
    @Nullable
    default ClipboardImage pollClipboardImage() {
        return null;
    }

    /** Sends local RGBA clipboard image pixels to the host when image sync is granted. */
    default boolean copyClipboardImage(int width, int height, @NonNull byte[] rgba) {
        return false;
    }

    /** Sends one 5 ms mono 48 kHz microphone PCM block over the active microphone route. */
    default boolean sendMicrophonePcm(@NonNull short[] pcm) {
        return false;
    }

    /** One display-only clipboard file reference offered over {@code RWCB} for {@code RWBN} kind 7. */
    final class ClipboardFileEntry {
        public final long share;
        public final long source;
        public final long version;
        public final long size;
        @NonNull public final String sha256;
        @NonNull public final String name;

        public ClipboardFileEntry(long share, long source, long version, long size,
                                  @NonNull String sha256, @NonNull String name) {
            if (sha256 == null) throw new IllegalArgumentException("sha256");
            if (name == null) throw new IllegalArgumentException("name");
            this.share = share;
            this.source = source;
            this.version = version;
            this.size = Math.max(0L, size);
            this.sha256 = sha256;
            this.name = name;
        }
    }

    /** One inbound clipboard file offer queued until explicitly accepted or ignored. */
    final class ClipboardFileOffer {
        public final long revision;
        @NonNull public final List<ClipboardFileEntry> entries;

        public ClipboardFileOffer(long revision, @NonNull List<ClipboardFileEntry> entries) {
            this.revision = revision;
            this.entries = entries == null
                    ? Collections.emptyList()
                    : Collections.unmodifiableList(new java.util.ArrayList<>(entries));
        }
    }

    /** Polls the next granted incoming host clipboard file offer, or null when idle. */
    @Nullable
    default ClipboardFileOffer pollClipboardFileOffer() {
        return null;
    }

    /** Announces client-selected files over the active clipboard route for {@code RWBN} kind 7 upload. */
    default boolean copyClipboardFiles(@NonNull List<ClipboardFileEntry> entries) {
        return false;
    }

    /** Starts a clipboard-offered file transfer ({@code RWBN} kind 7) with explicit local consent. */
    default boolean beginClipboardFile(long transferId, @NonNull String direction, long share,
                                       long source, long version, long destination, long size,
                                       @NonNull String sha256, @NonNull String stagingPath,
                                       @NonNull String name) {
        return false;
    }

    /**
     * Reserves and verifies a clipboard upload staging file before announcing its
     * {@code RWCB} file offer so cancellation during preparation prevents the offer.
     */
    default boolean prepareClipboardUpload(long transferId, long share, long source, long version,
                                           long destination, long size, @NonNull String sha256,
                                           @NonNull String stagingPath, @NonNull String name) {
        return true;
    }

    /** Starts one direct shared-folder transfer (`RWBN` kind 11) with a staging file path. */
    default boolean beginDirectFile(long transferId, @NonNull String direction, long share,
                                    long source, long version, long destination, long size,
                                    @NonNull String sha256, long policyRevision,
                                    @NonNull String stagingPath, @NonNull String name) {
        return false;
    }

    /** Resumes a paused transfer over `RWBN` kind 8 after reconnect. */
    default boolean beginResumeFile(long transferId) {
        return false;
    }

    /** Cancels a transfer and releases its native binding. */
    default boolean cancelFile(long transferId) {
        return false;
    }

    /** Drains the next native file-transfer progress/state event, or null when idle. */
    @Nullable
    default FileEvent pollFileEvent() {
        return null;
    }

    /**
     * Transfers ownership of a duplicated OS file descriptor for a committed, SHA-256-verified
     * download so Java can adopt it via {@code ParcelFileDescriptor.adoptFd(fd)} without
     * reopening any filesystem path. Returns {@code -1} when unavailable.
     */
    default int takeCommittedDownloadFd(long transferId) {
        return -1;
    }

    /** True when committed downloads must be published via an adopted native file descriptor. */
    default boolean requiresCommittedDownloadFd() {
        return false;
    }
}
