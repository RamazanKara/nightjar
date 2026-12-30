package com.limelight.binding.video;

import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;

import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Parses, validates, and applies user-supplied Android {@link MediaFormat} decoder flags.
 *
 * <p>Syntax (entries separated by newlines, semicolons, or commas outside quotes):
 * <ul>
 *   <li>{@code key=value} &mdash; integer, long ({@code 123L} or out-of-int-range integer),
 *       finite float ({@code 120.0}, {@code 1.5f}, {@code 1e3}), quoted string ({@code "text"}),
 *       or explicit type prefix ({@code int:}, {@code long:}, {@code float:}, {@code str:},
 *       {@code string:}); any other non-empty value is stored as a string.</li>
 *   <li>{@code -key} or {@code key=} &mdash; removes an existing key from the format (requires
 *       Android 10 / API 29 for {@link MediaFormat#removeKey(String)}).</li>
 *   <li>{@code # ...} or {@code // ...} &mdash; comments outside quotes are ignored to end of line.</li>
 * </ul>
 *
 * <p>Structural keys that the decoder pipeline relies on ({@code mime}, {@code width},
 * {@code height}, {@code csd-0}..{@code csd-2}) are protected and skipped with an explanation.
 */
public final class CustomDecoderFlags {
    /** Maximum accepted raw preference length so huge accidental pastes cannot stall setup. */
    public static final int MAX_INPUT_LENGTH = 4096;
    /** Maximum number of distinct parsed entries accepted per configuration. */
    public static final int MAX_ENTRIES = 64;
    /** Maximum length of a single MediaFormat key name. */
    public static final int MAX_KEY_LENGTH = 128;

    private static final Set<String> PROTECTED_KEYS = Collections.unmodifiableSet(new HashSet<>(Arrays.asList(
            MediaFormat.KEY_MIME,
            MediaFormat.KEY_WIDTH,
            MediaFormat.KEY_HEIGHT,
            "csd-0",
            "csd-1",
            "csd-2"
    )));

    /** Value kind for a parsed custom decoder flag entry. */
    public enum Kind {
        INT,
        LONG,
        FLOAT,
        STRING,
        UNSET
    }

    /** A validated key operation (set typed value or unset key). */
    public static final class Entry {
        public final String key;
        public final Kind kind;
        public final int intValue;
        public final long longValue;
        public final float floatValue;
        public final String stringValue;

        private Entry(String key, Kind kind, int intValue, long longValue, float floatValue, String stringValue) {
            this.key = key;
            this.kind = kind;
            this.intValue = intValue;
            this.longValue = longValue;
            this.floatValue = floatValue;
            this.stringValue = stringValue;
        }

        static Entry ofInt(String key, int value) {
            return new Entry(key, Kind.INT, value, 0L, 0f, null);
        }

        static Entry ofLong(String key, long value) {
            return new Entry(key, Kind.LONG, 0, value, 0f, null);
        }

        static Entry ofFloat(String key, float value) {
            return new Entry(key, Kind.FLOAT, 0, 0L, value, null);
        }

        static Entry ofString(String key, String value) {
            return new Entry(key, Kind.STRING, 0, 0L, 0f, value);
        }

        static Entry unset(String key) {
            return new Entry(key, Kind.UNSET, 0, 0L, 0f, null);
        }

        /** Human-readable representation for logs, diagnostics, and summaries. */
        public String describe() {
            switch (kind) {
                case UNSET:
                    return "-" + key;
                case INT:
                    return key + "=" + intValue;
                case LONG:
                    return key + "=" + longValue + "L";
                case FLOAT:
                    return key + "=" + formatFloat(floatValue);
                case STRING:
                    return key + "=\"" + escapeString(stringValue) + "\"";
                default:
                    return key;
            }
        }

        /** Deterministic key=typed-value token for benchmark cache signatures. */
        String signatureToken() {
            switch (kind) {
                case UNSET:
                    return "u:" + key;
                case INT:
                    return "i:" + key + "=" + intValue;
                case LONG:
                    return "l:" + key + "=" + longValue;
                case FLOAT:
                    return "f:" + key + "=" + Float.floatToIntBits(floatValue);
                case STRING:
                    return "s:" + key + "=" + stringValue.length() + ":" + stringValue;
                default:
                    return key;
            }
        }
    }

    /** A raw entry that failed validation and was skipped. */
    public static final class InvalidEntry {
        public final String raw;
        public final String reason;

        InvalidEntry(String raw, String reason) {
            this.raw = raw;
            this.reason = reason;
        }

        public String describe() {
            return raw.isEmpty() ? reason : raw + " (" + reason + ")";
        }
    }

    /** Outcome of applying parsed flags to a {@link MediaFormat}. */
    public static final class ApplyResult {
        public final List<String> applied;
        public final List<String> skipped;

        final boolean operatingRateApplied;
        final boolean frameRateApplied;

        ApplyResult(List<String> applied, List<String> skipped, boolean operatingRateApplied, boolean frameRateApplied) {
            this.frameRateApplied = frameRateApplied;
            this.operatingRateApplied = operatingRateApplied;
            this.applied = Collections.unmodifiableList(applied);
            this.skipped = Collections.unmodifiableList(skipped);
        }

        public boolean hasApplied() {
            return !applied.isEmpty();
        }

        public boolean hasSkipped() {
            return !skipped.isEmpty();
        }
    }

    /** Minimal abstraction over {@link MediaFormat} so application logic is directly unit-testable. */
    public interface FormatTarget {
        void setInteger(String key, int value);
        void setLong(String key, long value);
        void setFloat(String key, float value);
        void setString(String key, String value);
        boolean containsKey(String key);
        void removeKey(String key);
    }

    private static final CustomDecoderFlags EMPTY =
            new CustomDecoderFlags(Collections.emptyList(), Collections.emptyList());

    private final List<Entry> entries;
    private final List<InvalidEntry> invalidEntries;

    final CustomDecoderFlags xringFallback;

    private CustomDecoderFlags(List<Entry> entries, List<InvalidEntry> invalidEntries) {
        this(entries, invalidEntries, null);
    }

    private CustomDecoderFlags(List<Entry> entries, List<InvalidEntry> invalidEntries, CustomDecoderFlags fallback) {
        this.xringFallback = fallback;
        this.entries = Collections.unmodifiableList(entries);
        this.invalidEntries = Collections.unmodifiableList(invalidEntries);
    }

    public static CustomDecoderFlags empty() {
        return EMPTY;
    }

    /** Parses raw user input into validated entries and skipped invalid entries. Never throws. */
    public static CustomDecoderFlags parse(String raw) {
        if (raw == null || raw.isEmpty()) {
            return EMPTY;
        }
        String bounded = raw;
        List<InvalidEntry> invalid = new ArrayList<>();
        if (raw.length() > MAX_INPUT_LENGTH) {
            bounded = raw.substring(0, MAX_INPUT_LENGTH);
            invalid.add(new InvalidEntry("", "truncated after " + MAX_INPUT_LENGTH + " characters"));
        }
        List<String> tokens = splitEntries(bounded);
        if (tokens.isEmpty() && invalid.isEmpty()) {
            return EMPTY;
        }
        Map<String, Entry> effective = new LinkedHashMap<>();
        for (String token : tokens) {
            String trimmed = token.trim();
            if (trimmed.isEmpty()) {
                continue;
            }
            parseSingleToken(trimmed, effective, invalid);
        }
        return new CustomDecoderFlags(new ArrayList<>(effective.values()), invalid);
    }

    private static void parseSingleToken(String token, Map<String, Entry> effective, List<InvalidEntry> invalid) {
        int eq = findUnquotedEquals(token);
        if (eq < 0) {
            if (token.startsWith("-")) {
                String key = token.substring(1).trim();
                String keyError = validateKey(key);
                if (keyError != null) {
                    invalid.add(new InvalidEntry(token, keyError));
                    return;
                }
                putEntry(effective, Entry.unset(key), token, invalid);
                return;
            }
            invalid.add(new InvalidEntry(token, "expected key=value or -key"));
            return;
        }

        String key = token.substring(0, eq).trim();
        String keyError = validateKey(key);
        if (keyError != null) {
            invalid.add(new InvalidEntry(token, keyError));
            return;
        }
        String rawValue = token.substring(eq + 1).trim();
        if (rawValue.isEmpty()) {
            putEntry(effective, Entry.unset(key), token, invalid);
            return;
        }
        Entry parsed = parseValue(key, rawValue, token, invalid);
        if (parsed != null) {
            putEntry(effective, parsed, token, invalid);
        }
    }

    private static void putEntry(Map<String, Entry> effective, Entry entry, String rawToken, List<InvalidEntry> invalid) {
        if (!effective.containsKey(entry.key) && effective.size() >= MAX_ENTRIES) {
            invalid.add(new InvalidEntry(rawToken, "too many flags (max " + MAX_ENTRIES + ")"));
            return;
        }
        effective.put(entry.key, entry);
    }

    private static Entry parseValue(String key, String rawValue, String rawToken, List<InvalidEntry> invalid) {
        String lower = rawValue.toLowerCase(Locale.ROOT);
        if (lower.startsWith("int:")) {
            String arg = rawValue.substring(4).trim();
            try {
                return Entry.ofInt(key, Integer.parseInt(arg));
            } catch (NumberFormatException e) {
                invalid.add(new InvalidEntry(rawToken, "invalid integer value"));
                return null;
            }
        }
        if (lower.startsWith("long:")) {
            String arg = rawValue.substring(5).trim();
            if (arg.endsWith("L") || arg.endsWith("l")) {
                arg = arg.substring(0, arg.length() - 1);
            }
            try {
                return Entry.ofLong(key, Long.parseLong(arg));
            } catch (NumberFormatException e) {
                invalid.add(new InvalidEntry(rawToken, "invalid long value"));
                return null;
            }
        }
        if (lower.startsWith("float:")) {
            String arg = rawValue.substring(6).trim();
            Float parsed = parseFiniteFloat(arg);
            if (parsed == null) {
                invalid.add(new InvalidEntry(rawToken, "invalid float value"));
                return null;
            }
            return Entry.ofFloat(key, parsed);
        }
        if (lower.startsWith("str:")) {
            return parseExplicitString(key, rawValue.substring(4).trim(), rawToken, invalid);
        }
        if (lower.startsWith("string:")) {
            return parseExplicitString(key, rawValue.substring(7).trim(), rawToken, invalid);
        }
        if (rawValue.startsWith("\"")) {
            String unquoted = unquote(rawValue);
            if (unquoted == null) {
                invalid.add(new InvalidEntry(rawToken, "unclosed quote"));
                return null;
            }
            return Entry.ofString(key, unquoted);
        }
        // Explicit long suffix: e.g. 123L or -5l
        if ((rawValue.endsWith("L") || rawValue.endsWith("l")) && rawValue.length() > 1) {
            String digits = rawValue.substring(0, rawValue.length() - 1);
            if (isSignedIntegerDigits(digits)) {
                try {
                    return Entry.ofLong(key, Long.parseLong(digits));
                } catch (NumberFormatException e) {
                    invalid.add(new InvalidEntry(rawToken, "long value out of range"));
                    return null;
                }
            }
        }
        // Bare integer: int if within 32-bit range, long if within 64-bit range
        if (isSignedIntegerDigits(rawValue)) {
            try {
                long asLong = Long.parseLong(rawValue);
                if (asLong >= Integer.MIN_VALUE && asLong <= Integer.MAX_VALUE) {
                    return Entry.ofInt(key, (int) asLong);
                }
                return Entry.ofLong(key, asLong);
            } catch (NumberFormatException e) {
                invalid.add(new InvalidEntry(rawToken, "integer value out of range"));
                return null;
            }
        }
        // Bare float: contains decimal point, exponent, or trailing f/F on a numeric literal
        if (looksLikeFloatLiteral(rawValue)) {
            Float parsed = parseFiniteFloat(rawValue);
            if (parsed == null) {
                invalid.add(new InvalidEntry(rawToken, "invalid float value"));
                return null;
            }
            return Entry.ofFloat(key, parsed);
        }
        return Entry.ofString(key, rawValue);
    }

    private static Entry parseExplicitString(String key, String arg, String rawToken, List<InvalidEntry> invalid) {
        if (arg.startsWith("\"")) {
            String unquoted = unquote(arg);
            if (unquoted == null) {
                invalid.add(new InvalidEntry(rawToken, "unclosed quote"));
                return null;
            }
            return Entry.ofString(key, unquoted);
        }
        return Entry.ofString(key, arg);
    }

    private static boolean isSignedIntegerDigits(String s) {
        int len = s.length();
        if (len == 0) return false;
        int start = (s.charAt(0) == '+' || s.charAt(0) == '-') ? 1 : 0;
        if (start == len) return false;
        for (int i = start; i < len; i++) {
            char c = s.charAt(i);
            if (c < '0' || c > '9') return false;
        }
        return true;
    }

    private static boolean looksLikeFloatLiteral(String s) {
        int len = s.length();
        if (len == 0) return false;
        String core = (s.endsWith("f") || s.endsWith("F")) ? s.substring(0, len - 1) : s;
        if (core.isEmpty()) return false;
        boolean hasDot = false;
        boolean hasExp = false;
        boolean hasDigit = false;
        int i = (core.charAt(0) == '+' || core.charAt(0) == '-') ? 1 : 0;
        if (i == core.length()) return false;
        for (; i < core.length(); i++) {
            char c = core.charAt(i);
            if (c >= '0' && c <= '9') {
                hasDigit = true;
            } else if (c == '.' && !hasDot && !hasExp) {
                hasDot = true;
            } else if ((c == 'e' || c == 'E') && !hasExp && hasDigit) {
                hasExp = true;
                if (i + 1 < core.length() && (core.charAt(i + 1) == '+' || core.charAt(i + 1) == '-')) {
                    i++;
                }
                if (i + 1 >= core.length()) return false;
            } else {
                return false;
            }
        }
        return hasDigit && (hasDot || hasExp || core.length() < len);
    }

    private static Float parseFiniteFloat(String raw) {
        if (raw.isEmpty()) return null;
        String core = (raw.endsWith("f") || raw.endsWith("F")) ? raw.substring(0, raw.length() - 1) : raw;
        if (core.isEmpty()) return null;
        try {
            float value = Float.parseFloat(core);
            return Float.isFinite(value) ? value : null;
        } catch (NumberFormatException e) {
            return null;
        }
    }

    private static String unquote(String s) {
        if (s.length() < 2 || s.charAt(0) != '"' || s.charAt(s.length() - 1) != '"') {
            return null;
        }
        StringBuilder out = new StringBuilder(s.length() - 2);
        boolean escaped = false;
        for (int i = 1; i < s.length() - 1; i++) {
            char c = s.charAt(i);
            if (escaped) {
                out.append(c);
                escaped = false;
            } else if (c == '\\') {
                escaped = true;
            } else if (c == '"') {
                // Unescaped quote before the end of the token.
                return null;
            } else {
                out.append(c);
            }
        }
        return escaped ? null : out.toString();
    }

    private static int findUnquotedEquals(String token) {
        boolean inQuotes = false;
        boolean escaped = false;
        for (int i = 0; i < token.length(); i++) {
            char c = token.charAt(i);
            if (inQuotes) {
                if (escaped) {
                    escaped = false;
                } else if (c == '\\') {
                    escaped = true;
                } else if (c == '"') {
                    inQuotes = false;
                }
            } else if (c == '"') {
                inQuotes = true;
            } else if (c == '=') {
                return i;
            }
        }
        return -1;
    }

    /**
     * Splits raw text into individual entry tokens on newlines, semicolons, or commas outside
     * double quotes, stripping {@code #} and {@code //} comments outside quotes to end of line.
     */
    private static List<String> splitEntries(String raw) {
        List<String> tokens = new ArrayList<>();
        StringBuilder current = new StringBuilder();
        boolean inQuotes = false;
        boolean escaped = false;
        int len = raw.length();
        for (int i = 0; i < len; i++) {
            char c = raw.charAt(i);
            if (inQuotes) {
                if (c == '\n' || c == '\r') {
                    // Unclosed quote terminated at newline so the next line can still parse cleanly.
                    inQuotes = false;
                    escaped = false;
                    flushToken(tokens, current);
                    continue;
                }
                current.append(c);
                if (escaped) {
                    escaped = false;
                } else if (c == '\\') {
                    escaped = true;
                } else if (c == '"') {
                    inQuotes = false;
                }
                continue;
            }
            if (c == '#') {
                i = skipToEndOfLine(raw, i);
                flushToken(tokens, current);
                continue;
            }
            if (c == '/' && i + 1 < len && raw.charAt(i + 1) == '/') {
                i = skipToEndOfLine(raw, i);
                flushToken(tokens, current);
                continue;
            }
            if (c == '"') {
                inQuotes = true;
                current.append(c);
                continue;
            }
            if (c == '\n' || c == '\r' || c == ';' || c == ',') {
                flushToken(tokens, current);
                continue;
            }
            current.append(c);
        }
        flushToken(tokens, current);
        return tokens;
    }

    private static int skipToEndOfLine(String raw, int index) {
        int i = index;
        while (i < raw.length() && raw.charAt(i) != '\n' && raw.charAt(i) != '\r') {
            i++;
        }
        return i;
    }

    private static void flushToken(List<String> tokens, StringBuilder current) {
        if (current.length() > 0) {
            String trimmed = current.toString().trim();
            if (!trimmed.isEmpty()) {
                tokens.add(trimmed);
            }
            current.setLength(0);
        }
    }

    private static String validateKey(String key) {
        if (key.isEmpty()) {
            return "missing key";
        }
        if (key.length() > MAX_KEY_LENGTH) {
            return "key too long";
        }
        for (int i = 0; i < key.length(); i++) {
            char c = key.charAt(i);
            boolean ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')
                    || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-';
            if (!ok) {
                return "invalid key character '" + c + "'";
            }
        }
        if (PROTECTED_KEYS.contains(key)) {
            return "protected format key";
        }
        return null;
    }

    public boolean isEmpty() {
        return entries.isEmpty() && invalidEntries.isEmpty();
    }

    public boolean hasEntries() {
        return !entries.isEmpty();
    }

    public boolean hasInvalid() {
        return !invalidEntries.isEmpty();
    }

    public List<Entry> entries() {
        return entries;
    }

    public List<InvalidEntry> invalidEntries() {
        return invalidEntries;
    }

    /** Set of all keys targeted by valid entries (set or unset). */
    public Set<String> keys() {
        Set<String> result = new HashSet<>(entries.size());
        for (Entry entry : entries) {
            result.add(entry.key);
        }
        return result;
    }

    /** Descriptions of every valid entry (e.g. {@code low-latency=0}, {@code -operating-rate}). */
    public List<String> entryLabels() {
        List<String> labels = new ArrayList<>(entries.size());
        for (Entry entry : entries) {
            labels.add(entry.describe());
        }
        return labels;
    }

    /** Descriptions of every skipped invalid entry. */
    public List<String> invalidLabels() {
        List<String> labels = new ArrayList<>(invalidEntries.size());
        for (InvalidEntry entry : invalidEntries) {
            labels.add(entry.describe());
        }
        return labels;
    }

    public String describeEntries() {
        return entries.isEmpty() ? "none" : String.join(", ", entryLabels());
    }

    public String describeInvalid() {
        return invalidEntries.isEmpty() ? "none" : String.join(", ", invalidLabels());
    }

    /** Deterministic signature of active entries for benchmark cache invalidation. */
    public String canonicalSignature() {
        if (entries.isEmpty()) {
            return "";
        }
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < entries.size(); i++) {
            if (i > 0) sb.append(';');
            sb.append(entries.get(i).signatureToken());
        }
        return sb.toString();
    }

    // The benchmark and the stream expand this opt-in only after selecting the decoder.
    // The shortcut itself must never reach MediaCodec. Explicit overrides still win.
    private static final String XRING = "nightjar.xring-hevc";

    CustomDecoderFlags forDecoder(String decoder, String mime, int fps, boolean vendorAllowed) {
        for (Entry entry : entries) {
            if (XRING.equals(entry.key)) {
                boolean enabled = vendorAllowed && entry.intValue == 1 && "video/hevc".equals(mime)
                        && VendorLowLatencyKeys.isXringHevc(decoder);
                return expandXring(fps, enabled ? VendorLowLatencyKeys.xringHevcKeys(decoder,
                        MediaCodecHelper.getIntegerVendorParameters(decoder)) : Collections.emptyList());
            }
        }
        return this;
    }

    private CustomDecoderFlags expandXring(int fps, List<String> declared) {
        Map<String, Entry> explicit = new LinkedHashMap<>();
        for (Entry entry : entries) {
            if (!XRING.equals(entry.key)) explicit.put(entry.key, entry);
        }
        CustomDecoderFlags regular = new CustomDecoderFlags(new ArrayList<>(explicit.values()), invalidEntries);
        if (declared.isEmpty() || fps <= 0) return regular;

        // Both profiles start on the regular first try (low latency + real-time priority).
        // If the decoder refuses the boost, try the stream rate alone before normal fallback.
        Map<String, Entry> tuned = new LinkedHashMap<>();
        String rate = MediaFormat.KEY_OPERATING_RATE;
        tuned.put(rate, Entry.ofFloat(rate, fps));
        tuned.putAll(explicit);
        CustomDecoderFlags standard = new CustomDecoderFlags(new ArrayList<>(tuned.values()), invalidEntries, regular);
        tuned.put(rate, Entry.ofFloat(rate, Short.MAX_VALUE));
        for (String key : declared) tuned.put(key, Entry.ofInt(key, 1));
        tuned.putAll(explicit);
        return new CustomDecoderFlags(new ArrayList<>(tuned.values()), invalidEntries, standard);
    }

    /** Applies all validated entries onto an Android {@link MediaFormat}. Never throws. */
    public ApplyResult apply(MediaFormat format) {
        if (format == null || entries.isEmpty()) {
            return new ApplyResult(Collections.emptyList(), Collections.emptyList(), false, false);
        }
        boolean supportsRemove = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q;
        return apply(new FormatTarget() {
            @Override
            public void setInteger(String key, int value) {
                format.setInteger(key, value);
            }

            @Override
            public void setLong(String key, long value) {
                format.setLong(key, value);
            }

            @Override
            public void setFloat(String key, float value) {
                format.setFloat(key, value);
            }

            @Override
            public void setString(String key, String value) {
                format.setString(key, value);
            }

            @Override
            public boolean containsKey(String key) {
                return format.containsKey(key);
            }

            @Override
            public void removeKey(String key) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    format.removeKey(key);
                }
            }
        }, supportsRemove);
    }

    /** Applies all validated entries onto {@code target}, catching any unexpected runtime failures. */
    public ApplyResult apply(FormatTarget target, boolean supportsRemoveKey) {
        if (target == null || entries.isEmpty()) {
            return new ApplyResult(Collections.emptyList(), Collections.emptyList(), false, false);
        }
        boolean operatingRateApplied = false;
        boolean frameRateApplied = false;
        List<String> applied = new ArrayList<>(entries.size());
        List<String> skipped = new ArrayList<>();
        for (Entry entry : entries) {
            try {
                switch (entry.kind) {
                    case INT:
                        target.setInteger(entry.key, entry.intValue);
                        break;
                    case LONG:
                        target.setLong(entry.key, entry.longValue);
                        break;
                    case FLOAT:
                        target.setFloat(entry.key, entry.floatValue);
                        break;
                    case STRING:
                        target.setString(entry.key, entry.stringValue);
                        break;
                    case UNSET:
                        if (supportsRemoveKey) {
                            target.removeKey(entry.key);
                        } else if (target.containsKey(entry.key)) {
                            String reason = entry.describe() + " (removing an existing key requires Android 10+)";
                            skipped.add(reason);
                            LimeLog.warning("Custom decoder flag skipped: " + reason);
                            continue;
                        }
                        break;
                }
                applied.add(entry.describe());
                operatingRateApplied |= MediaFormat.KEY_OPERATING_RATE.equals(entry.key);
                frameRateApplied |= MediaFormat.KEY_FRAME_RATE.equals(entry.key);
            } catch (RuntimeException e) {
                String reason = entry.describe() + " (" + e.getClass().getSimpleName() + ": " + e.getMessage() + ")";
                skipped.add(reason);
                LimeLog.warning("Custom decoder flag failed to apply: " + reason);
            }
        }
        return new ApplyResult(applied, skipped, operatingRateApplied, frameRateApplied);
    }

    /**
     * Reads an integer from {@code format} without throwing {@link ClassCastException} or
     * {@link NullPointerException} when the key is missing or holds a non-integer value.
     */
    public static Integer tryGetInteger(MediaFormat format, String key) {
        if (format == null || key == null || !format.containsKey(key)) {
            return null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            if (format.getValueTypeForKey(key) != MediaFormat.TYPE_INTEGER) {
                return null;
            }
        }
        try {
            return format.getInteger(key);
        } catch (ClassCastException | NullPointerException e) {
            return null;
        }
    }

    /**
     * Formats any scalar value (int, long, float, string) stored under {@code key} for
     * diagnostics and requested/confirmed comparisons without throwing on non-integer types.
     */
    public static String formatValue(MediaFormat format, String key) {
        if (format == null || key == null || !format.containsKey(key)) {
            return null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            switch (format.getValueTypeForKey(key)) {
                case MediaFormat.TYPE_INTEGER:
                    return Integer.toString(format.getInteger(key));
                case MediaFormat.TYPE_LONG:
                    return format.getLong(key) + "L";
                case MediaFormat.TYPE_FLOAT:
                    return formatFloat(format.getFloat(key));
                case MediaFormat.TYPE_STRING:
                    return format.getString(key);
                default:
                    return null;
            }
        }
        try {
            return Integer.toString(format.getInteger(key));
        } catch (ClassCastException | NullPointerException ignored) {
            // Fall through to other scalar types.
        }
        try {
            return format.getLong(key) + "L";
        } catch (ClassCastException | NullPointerException ignored) {
            // Fall through.
        }
        try {
            return formatFloat(format.getFloat(key));
        } catch (ClassCastException | NullPointerException ignored) {
            // Fall through.
        }
        try {
            return format.getString(key);
        } catch (ClassCastException | NullPointerException ignored) {
            return null;
        }
    }

    /**
     * Copies a scalar value from {@code format} under {@code formatKey} into {@code params} under
     * {@code paramKey} for {@link android.media.MediaCodec#setParameters(Bundle)} without crashing
     * on non-integer custom flag types.
     */
    static void copyScalarToBundle(Bundle params, String paramKey, MediaFormat format, String formatKey) {
        if (params == null || format == null || !format.containsKey(formatKey)) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            switch (format.getValueTypeForKey(formatKey)) {
                case MediaFormat.TYPE_INTEGER:
                    params.putInt(paramKey, format.getInteger(formatKey));
                    return;
                case MediaFormat.TYPE_LONG:
                    params.putLong(paramKey, format.getLong(formatKey));
                    return;
                case MediaFormat.TYPE_FLOAT:
                    params.putFloat(paramKey, format.getFloat(formatKey));
                    return;
                case MediaFormat.TYPE_STRING:
                    String s = format.getString(formatKey);
                    if (s != null) {
                        params.putString(paramKey, s);
                    }
                    return;
                default:
                    return;
            }
        }
        Integer asInt = tryGetInteger(format, formatKey);
        if (asInt != null) {
            params.putInt(paramKey, asInt);
        }
    }

    private static String formatFloat(float value) {
        if (value == (long) value) {
            return String.format(Locale.US, "%.1f", value);
        }
        return Float.toString(value);
    }

    private static String escapeString(String value) {
        if (value == null) return "";
        return value.replace("\\", "\\\\").replace("\"", "\\\"");
    }
}
