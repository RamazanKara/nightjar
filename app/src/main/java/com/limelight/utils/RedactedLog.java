package com.limelight.utils;

import com.limelight.nvstream.http.ComputerDetails;

import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.time.Instant;
import java.time.temporal.ChronoUnit;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashSet;
import java.util.Set;
import java.util.function.LongSupplier;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Privacy-filtered diagnostic ring buffer scrubbing host names, IP addresses, user paths, and
 * sensitive tokens from app logs and native crash tombstones.
 */
public final class RedactedLog {
    static final int MAX_ENTRIES = 400;
    static final int MAX_TRACE_BYTES = 64 * 1024;
    static final int MAX_TRACE_CHARS = 4096;
    static final Set<String> NATIVE_LIBRARIES = Set.of("libc.so", "libart.so", "libandroid_runtime.so",
            "libmoonlight-core.so", "libnightjar_core.so", "libpyrowave-renderer.so", "libpyrowave-shared.so", "libbinder.so", "libutils.so", "libhwui.so",
            "liblog.so", "libc++.so", "libc++_shared.so", "libbase.so", "libunwindstack.so", "base.apk",
            "libvulkan_renderer.so", "libvulkan.so", "libnativewindow.so", "libgui.so", "libui.so", "libmediandk.so",
            "libstagefright.so", "libaaudio.so", "libaudioclient.so", "libEGL.so", "libGLESv2.so");
    private static final Set<String> EVENTS = Set.of(
            "Stream starting", "Stream connected", "Stream stopping", "Stream failed",
            "Stream disconnected", "Stream activity destroyed", "Stream restored after process death",
            "Pairing started", "Pairing succeeded", "Pairing failed", "Pairing cancelled",
            "USB controller attached", "USB controller detached", "USB permission denied",
            "Bluetooth or Android controller detached", "Connection test started", "Connection test finished");
    private final ArrayDeque<String> entries = new ArrayDeque<>();
    // Stamps each entry in UTC when set. Added after redaction, which must not see it.
    private final LongSupplier clockMs;
    // Names and addresses known to belong to the user's PCs; replaced wherever they appear.
    private static final Set<String> SECRETS = java.util.concurrent.ConcurrentHashMap.newKeySet();
    private static final Object SECRETS_LOCK = new Object();
    private static volatile SecretsSnapshot secretsSnapshot = new SecretsSnapshot(Collections.emptySet(), null);

    private static final class SecretsSnapshot {
        final Set<String> secrets;
        final Pattern pattern;

        SecretsSnapshot(Set<String> secrets, Pattern pattern) {
            this.secrets = secrets;
            this.pattern = pattern;
        }
    }
    static final int MAX_MESSAGE_CHARS = 300;
    private static final java.util.regex.Pattern[] SENSITIVE = {
            // Keys and certificates in PEM, whole or cut off.
            java.util.regex.Pattern.compile("(?s)-----BEGIN [A-Z0-9 ]+-----.*?(?:-----END [A-Z0-9 ]+-----|\\z)"),
            // URLs, e-mail addresses, IPv4/IPv6 and MAC addresses, UUIDs, keys and paths.
            java.util.regex.Pattern.compile("[a-zA-Z][a-zA-Z0-9+.-]*://\\S+"),
            // Any character past ASCII too: Android's \w is Unicode, the JVM's (and Rust's copy) not.
            java.util.regex.Pattern.compile("[\\w\\x{80}-\\x{10FFFF}.+-]+@[\\w\\x{80}-\\x{10FFFF}-]+(?:\\.[\\w\\x{80}-\\x{10FFFF}-]+)+"),
            java.util.regex.Pattern.compile("\\b\\d{1,3}(?:\\.\\d{1,3}){3}(?::\\d+)?\\b"),
            // Groups around a "::", or five to eight without one: 4:4:4 and times stay readable.
            java.util.regex.Pattern.compile("(?:[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){0,6}::[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){0,6}|(?:[0-9a-fA-F]{1,4}:){4,7}[0-9a-fA-F]{1,4})(?:%\\w+)?"),
            // MAC addresses written with dashes, as Windows does. Dates and UUIDs have longer groups.
            java.util.regex.Pattern.compile("\\b[0-9a-fA-F]{2}(?:-[0-9a-fA-F]{2}){5}\\b"),
            java.util.regex.Pattern.compile("\\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\\b"),
            java.util.regex.Pattern.compile("\\b[0-9a-fA-F]{16,}\\b"),
            java.util.regex.Pattern.compile("[A-Za-z0-9+/=_-]{32,}"),
            java.util.regex.Pattern.compile("(?:/storage|/sdcard|/data/user|/data/data|content:)\\S*"),
    };
    private static final String[] MARKS = {
            "[data]", "[url]", "[email]", "[address]", "[address]", "[address]", "[id]", "[hex]", "[data]", "[path]"};
    private static final java.util.regex.Pattern PIN = java.util.regex.Pattern.compile("(?i)\\b(pin|otp|pass|password|passphrase|passcode|secret|token|key)\\b(\\W{0,3})\\S+");
    private static final java.util.regex.Pattern SHORT_NUMBER = java.util.regex.Pattern.compile("\\b\\d{4,8}\\b");
    // A user's home folder in a path, up to the name, which becomes [user]: C:\Users\ (any case,
    // either separator, doubled when escaped), Documents and Settings, /Users/ and /home/. A name
    // with spaces counts up to the separator after it; at the end of the path its first word goes.
    // The lookbehind is Rust's ASCII \b: Android's \b counts letters past ASCII as word characters.
    // An apostrophe belongs to the name before a letter (O'Brien), else it ends a quoted path.
    private static final String PATH_NAME = "[^\\\\/ \\t\\n\\x0B\\f\\r\"'<>|:*?]+"
            + "(?:'[A-Za-z\\x{80}-\\x{10FFFF}][^\\\\/ \\t\\n\\x0B\\f\\r\"'<>|:*?]*)*";
    private static final java.util.regex.Pattern USER_PATH = java.util.regex.Pattern.compile(
            "((?<![A-Za-z0-9_])[A-Za-z]:[\\\\/]+(?i:users|documents and settings)[\\\\/]+|/(?:Users|home)/+)(?:"
                    + PATH_NAME + "(?: +" + PATH_NAME + ")*([\\\\/])|" + PATH_NAME + ")");
    // Informational lines worth keeping; the rest is too frequent and would push out a session.
    private static final String[] INFO_PREFIXES = {
            "Start: ", "Stream request", "Connection terminated", "Selected ", "Decoder", "Reconfigure", "Stream now",
            "Display luminance", "Display modes changed", "Display refresh policy:", "Refresh drop recovery:",
            "Compositor keepalive", "CompositorWatch:", "Dolby Vision decoder ", "Microphone", "PC stream profiles", "Present mode",
            "PyroWave", "Phase lock", "Low latency", "Automatic codec", "Streaming engine", "Device controls bitrate",
            "DualSense USB ", "USB controller announcement ", "USB: ", "Controller rumble:", "Audio output:", "Audio track configuration:",
            "Surround route: ",
            "Video receive buffer", "Stream summary", "System keys capture", "HDR screen brightness override",
            "HDR window color mode", "HDR calibration ", "Vulkan HDR output:", "Work: "};

    public RedactedLog() {
        this(null);
    }

    public RedactedLog(LongSupplier clockMs) {
        this.clockMs = clockMs;
    }

    /** A PC name or address to keep out of problem reports. */
    public static void addSecret(String secret) {
        if (secret != null) {
            String trimmed = secret.trim();
            if (trimmed.length() >= 2 && SECRETS.add(trimmed)) {
                rebuildSecretsPattern();
            }
        }
    }

    private static Pattern secretsPattern() {
        if (SECRETS.isEmpty()) {
            if (!secretsSnapshot.secrets.isEmpty()) {
                rebuildSecretsPattern();
            }
            return null;
        }
        SecretsSnapshot snap = secretsSnapshot;
        if (snap.secrets.size() == SECRETS.size() && snap.secrets.equals(SECRETS)) {
            return snap.pattern;
        }
        return rebuildSecretsPattern();
    }

    private static Pattern rebuildSecretsPattern() {
        synchronized (SECRETS_LOCK) {
            SecretsSnapshot snap = secretsSnapshot;
            if (snap.secrets.size() == SECRETS.size() && snap.secrets.equals(SECRETS)) {
                return snap.pattern;
            }
            if (SECRETS.isEmpty()) {
                secretsSnapshot = new SecretsSnapshot(Collections.emptySet(), null);
                return null;
            }
            ArrayList<String> sorted = new ArrayList<>(SECRETS);
            sorted.sort(Comparator.comparingInt(String::length).reversed().thenComparing(Comparator.naturalOrder()));
            StringBuilder regex = new StringBuilder("(?:");
            for (int i = 0; i < sorted.size(); i++) {
                if (i > 0) regex.append('|');
                regex.append(Pattern.quote(sorted.get(i)));
            }
            regex.append(')');
            Pattern compiled = Pattern.compile(regex.toString(), Pattern.CASE_INSENSITIVE | Pattern.UNICODE_CASE);
            secretsSnapshot = new SecretsSnapshot(Collections.unmodifiableSet(new HashSet<>(sorted)), compiled);
            return compiled;
        }
    }

    public static void addComputerSecrets(ComputerDetails computer) {
        addSecret(computer.name);
        addSecret(computer.uuid);
        addSecret(computer.macAddress);
        for (ComputerDetails.AddressTuple address : new ComputerDetails.AddressTuple[] {
                computer.localAddress, computer.remoteAddress, computer.manualAddress,
                computer.ipv6Address, computer.activeAddress}) {
            if (address != null) addSecret(address.address);
        }
    }

    public void add(String level, String message) {
        // Only fixed event text crosses the export boundary. Host replies can contain arbitrary secrets.
        boolean important = "WARNING".equals(level) || "SEVERE".equals(level);
        if (!important && (message == null || (!EVENTS.contains(message) && !keptInfo(message)))) {
            return;
        }
        String safeMessage = redact(message);
        if (safeMessage == null) {
            safeMessage = "Diagnostic details omitted";
        }
        String severity = "SEVERE".equals(level) ? "ERROR" : "WARNING".equals(level) ? "WARNING" : "INFO";
        synchronized (this) {
            if (entries.size() == MAX_ENTRIES) {
                entries.removeFirst();
            }
            String time = clockMs == null ? "" :
                    Instant.ofEpochMilli(clockMs.getAsLong()).truncatedTo(ChronoUnit.SECONDS) + " ";
            entries.addLast(time + severity + " " + safeMessage);
        }
    }

    static String redact(String message) {
        if (message == null) {
            return null;
        }
        if (EVENTS.contains(message)) {
            return message;
        }
        // Our own log text crosses the boundary with names, addresses, IDs, PINs and keys taken out.
        String text = message.replace('\n', ' ').replace('\r', ' ');
        Pattern secrets = secretsPattern();
        if (secrets != null) {
            text = markPcs(text, secrets);
        }
        text = userPaths(text);
        for (int i = 0; i < SENSITIVE.length; i++) {
            text = SENSITIVE[i].matcher(text).replaceAll(Matcher.quoteReplacement(MARKS[i]));
        }
        text = PIN.matcher(text).replaceAll("$1$2[omitted]");
        if (text.toLowerCase(java.util.Locale.ROOT).contains("pair")) {
            // Pairing messages may carry the PIN as a bare number.
            text = SHORT_NUMBER.matcher(text).replaceAll("[omitted]");
        }
        return text.length() > MAX_MESSAGE_CHARS ? text.substring(0, MAX_MESSAGE_CHARS) + "…" : text;
    }

    private static final class Span {
        final int start, end;
        final boolean pc;

        Span(Matcher match, boolean pc) {
            start = match.start();
            end = match.end();
            this.pc = pc;
        }
    }

    // As in report/redact.rs, match the original text so a saved ::1 cannot split fe80::1.
    // Merge overlapping names and addresses before writing marks, including for a PC named PC.
    private static String markPcs(String text, Pattern secrets) {
        Matcher names = secrets.matcher(text);
        if (!names.find()) return text;
        ArrayList<Span> spans = new ArrayList<>();
        do {
            spans.add(new Span(names, true));
        } while (names.find(names.start() + 1));
        for (int i = 0; i < SENSITIVE.length; i++) {
            if (!MARKS[i].equals("[address]")) continue;
            Matcher addresses = SENSITIVE[i].matcher(text);
            while (addresses.find()) spans.add(new Span(addresses, false));
        }
        spans.sort(Comparator.comparingInt(span -> span.start));
        StringBuilder out = new StringBuilder(text.length());
        int copied = 0;
        for (int i = 0; i < spans.size();) {
            int start = spans.get(i).start;
            int end = spans.get(i).end;
            boolean known = false;
            boolean address = false;
            int knownEnd = 0;
            while (i < spans.size() && spans.get(i).start < end) {
                Span span = spans.get(i++);
                end = Math.max(end, span.end);
                known |= span.pc;
                address |= !span.pc;
                if (span.pc && span.start == start) knownEnd = Math.max(knownEnd, span.end);
            }
            // Unrelated addresses still follow the normal URL, e-mail and address rules.
            if (known) {
                out.append(text, copied, start).append(address && knownEnd < end ? "[address]" : "[PC]");
                copied = end;
            }
        }
        return out.append(text, copied, text.length()).toString();
    }

    // USER_PATH's name becomes [user]. Built by hand: an unmatched group (no separator after the
    // name) must add nothing, and Android's replacement syntax has not always promised that.
    private static String userPaths(String text) {
        java.util.regex.Matcher matcher = USER_PATH.matcher(text);
        StringBuffer out = new StringBuffer();
        while (matcher.find()) {
            String separator = matcher.group(2) == null ? "" : matcher.group(2);
            matcher.appendReplacement(out,
                    java.util.regex.Matcher.quoteReplacement(matcher.group(1) + "[user]" + separator));
        }
        matcher.appendTail(out);
        return out.toString();
    }

    static boolean keptInfo(String message) {
        for (String prefix : INFO_PREFIXES) {
            if (message.startsWith(prefix)) {
                return true;
            }
        }
        return false;
    }

    public synchronized String snapshot() {
        return String.join("\n", entries);
    }

    // The app's and the runtime's own fixed thread names; ANR traces show which of them held the main thread.
    private static final Set<String> FIXED_THREADS = Set.of("Crash history", "Stop stream", "Vulkan stop",
            "Microphone", "Microphone only stop", "Microphone only busy", "ControllerHandler",
            "Stream health", "Host metrics", "Video - clock sync", "Video - Renderer (MediaCodec)", "RenderThread",
            "Signal Catcher", "HeapTaskDaemon", "Jit thread pool");

    static String crashThread(String name) {
        // Networking libraries sometimes put the remote URL in the thread name.
        return name != null && name.length() <= 80 &&
                (name.equals("main") || FIXED_THREADS.contains(name) || name.equals("FinalizerDaemon") ||
                        name.equals("FinalizerWatchdogDaemon") || name.equals("ReferenceQueueDaemon") ||
                        name.matches("(?:Thread-\\d+|pool-\\d+-thread-\\d+|AsyncTask #\\d+|GLThread \\d+)"))
                ? name : "[name omitted]";
    }

    static String nativeTrace(InputStream input) throws IOException {
        byte[] bytes = new byte[MAX_TRACE_BYTES];
        int length = 0;
        int count;
        while (length < bytes.length && (count = input.read(bytes, length, bytes.length - length)) != -1) {
            length += count;
        }
        StringBuilder text = new StringBuilder("Tombstone prefix (redacted; up to 64 KiB input):\n");
        try {
            appendTombstone(ByteBuffer.wrap(bytes, 0, length), 0, text);
        } catch (IOException e) {
            text.append("[trace incomplete]\n");
        }
        text.append("[messages, names, paths, registers, memory and logs omitted]\n");
        return text.substring(0, Math.min(text.length(), MAX_TRACE_CHARS));
    }

    private static void appendTombstone(ByteBuffer data, int section, StringBuilder text) throws IOException {
        // Only structural fields from debuggerd/proto/tombstone.proto cross the export boundary.
        // Sections: Tombstone, Signal, thread map entry, Thread, BacktraceFrame.
        long relativePc = 0;
        String library = "[library omitted]";
        while (data.hasRemaining() && text.length() < MAX_TRACE_CHARS) {
            long tag = readVarint(data);
            int field = (int) (tag >>> 3);
            int wire = (int) (tag & 7);
            if (field == 0) {
                throw new IOException("Invalid tombstone field");
            }
            if (wire == 0) {
                long value = readVarint(data);
                if (section == 0 && field == 6) {
                    text.append("Crashing thread ID: ").append(value).append('\n');
                } else if (section == 1 && (field == 1 || field == 3)) {
                    text.append(field == 1 ? "Signal: " : "Signal code: ").append((int) value).append('\n');
                } else if (section == 3 && field == 1) {
                    text.append("Thread ID: ").append(value).append('\n');
                } else if (section == 4 && field == 1) {
                    relativePc = value;
                }
            } else if (wire == 2) {
                long size = readVarint(data);
                if (size < 0 || size > Integer.MAX_VALUE) {
                    throw new IOException("Invalid tombstone length");
                }
                ByteBuffer child = data.slice();
                child.limit((int) Math.min(size, data.remaining()));
                data.position(data.position() + child.remaining());
                if (section == 0 && field == 10) {
                    appendTombstone(child, 1, text);
                } else if (section == 0 && field == 16) {
                    appendTombstone(child, 2, text);
                } else if (section == 2 && field == 2) {
                    appendTombstone(child, 3, text);
                } else if (section == 3 && field == 4) {
                    appendTombstone(child, 4, text);
                } else if (section == 4 && field == 6 && size == child.remaining() && size <= 512) {
                    String path = StandardCharsets.UTF_8.decode(child).toString();
                    String basename = path.substring(path.lastIndexOf('/') + 1);
                    if (NATIVE_LIBRARIES.contains(basename)) {
                        library = basename;
                    }
                }
            } else if ((wire == 1 && data.remaining() >= 8) || (wire == 5 && data.remaining() >= 4)) {
                data.position(data.position() + (wire == 1 ? 8 : 4));
            } else {
                throw new IOException("Invalid tombstone wire type");
            }
        }
        if (section == 4) {
            text.append("  pc ").append(Long.toHexString(relativePc)).append(' ').append(library).append('\n');
        }
    }

    private static long readVarint(ByteBuffer data) throws IOException {
        long result = 0;
        for (int shift = 0; shift < 64 && data.hasRemaining(); shift += 7) {
            int value = data.get() & 0xff;
            result |= (long) (value & 0x7f) << shift;
            if ((value & 0x80) == 0) {
                return result;
            }
        }
        throw new IOException("Incomplete tombstone varint");
    }
}
