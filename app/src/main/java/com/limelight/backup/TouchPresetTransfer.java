/** Manual, additive transfer of saved Android touch presets. Never invokes full restore. */
package com.limelight.backup;

import android.content.SharedPreferences;
import android.util.JsonReader;
import android.util.JsonToken;

import com.limelight.binding.input.pad.PadCustomButton;
import com.limelight.binding.input.pad.PadLayout;
import com.limelight.binding.input.pad.PadNamedPresets;
import com.limelight.binding.input.pad.PadTouchZone;
import com.limelight.binding.input.pad.PadPictures;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.io.StringReader;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.UUID;

import static com.limelight.backup.ClientBackupManager.MAX_BACKUP_FILE_BYTES;
import static com.limelight.binding.input.pad.PadCustomButton.BindingKind.SWITCH_LAYOUT;
import static com.limelight.binding.input.pad.PadNamedPresets.layoutKey;
import static com.limelight.binding.input.pad.PadNamedPresets.metaKey;

final class TouchPresetTransfer {
    static final String FILENAME = "nightjar-touch.njpresets";
    static final String MIME_TYPE = "application/vnd.nightjar.touch-presets";
    static final String SCHEMA = "touchPresetsV1";
    static final int MAX_PRESETS = 128;
    static final int MAX_LAYOUT = 128 * 1024;

    private TouchPresetTransfer() {}

    // 8.1 and 8.2 require layout text to round-trip exactly. Their importer discards the
    // file-local row IDs after remapping links, so carry the two orientation flags there.
    private static final String RELATIVE = "|aim=relative|";

    private static String cameraSuffix(Map<String, ?> snapshot, String id) {
        Object land = snapshot.get(layoutKey(id, true)), port = snapshot.get(layoutKey(id, false));
        boolean l = land instanceof String && ((String) land).contains(RELATIVE);
        boolean p = port instanceof String && ((String) port).contains(RELATIVE);
        return l ? (p ? "_both" : "_land") : (p ? "_port" : "");
    }

    private static String exportLayout(String wire, Map<String, String> ids, Set<String> referenced) throws IOException {
        return wire == null ? null : checkedLayout(wire, ids, referenced).replace(RELATIVE, "|");
    }

    private static String restoreUnits(String wire, boolean relative) throws IOException {
        if (!relative || wire == null) return wire;
        String result = PadLayout.parse(wire + "|aim=relative").serialize();
        require(result.length() <= MAX_LAYOUT);
        return result;
    }

    static final class MissingTarget extends IOException {
        MissingTarget(String id) {
            super(id);
        }
    }

    /** A saved preset that export cannot write; the message is its name. */
    static final class InvalidPreset extends IOException {
        InvalidPreset(String name, IOException cause) {
            super(name, cause);
        }
    }

    private static void require(boolean valid) throws IOException {
        if (!valid) throw new IOException("Invalid touch preset data");
    }

    static String export(SharedPreferences store, char[] password)
            throws IOException, JSONException, GeneralSecurityException {
        Map<String, ?> snapshot = store.getAll();
        List<PadNamedPresets.Entry> entries = PadNamedPresets.listSnapshot(snapshot);
        require(!entries.isEmpty() && entries.size() <= MAX_PRESETS);
        Map<String, String> ids = new HashMap<>();
        for (PadNamedPresets.Entry entry : entries) {
            // Local IDs can retain an earlier name after rename. Only share row references.
            require(ids.put(entry.id, "_" + ids.size() + cameraSuffix(snapshot, entry.id)) == null);
        }
        JSONArray rows = new JSONArray();
        Set<String> referenced = new TreeSet<>();
        int remaining = MAX_BACKUP_FILE_BYTES;
        for (PadNamedPresets.Entry entry : entries) {
            try {
                require(entry.updatedAtMs >= 0 && StandardCharsets.UTF_8.newEncoder().canEncode(entry.name)
                        && PadNamedPresets.formatMeta(entry.updatedAtMs, entry.name).equals(snapshot.get(metaKey(entry.id))));
                // read() falls back to the other orientation. Preserve an absent orientation as null.
                String land = (String) snapshot.get(layoutKey(entry.id, true));
                String port = (String) snapshot.get(layoutKey(entry.id, false));
                require(land != null || port != null);
                remaining -= (land == null ? 0 : land.length()) + (port == null ? 0 : port.length());
                require(remaining >= 0);
                rows.put(new JSONArray().put(ids.get(entry.id)).put(entry.name).put(entry.updatedAtMs)
                        .put(exportLayout(land, ids, referenced)).put(exportLayout(port, ids, referenced)));
            } catch (MissingTarget e) {
                throw e;
            } catch (IOException e) {
                throw new InvalidPreset(entry.name, e);
            }
        }
        JSONObject document = new JSONObject().put(SCHEMA, rows);
        JSONArray pictures = new JSONArray();
        for (String id : referenced) {
            Object value = snapshot.get(PadPictures.PREFIX + id);
            if (value instanceof String && PadPictures.decode(id, (String) value) != null) pictures.put(value);
        }
        if (pictures.length() > 0) document.put("pictures", pictures);
        byte[] raw = document.toString().getBytes(StandardCharsets.UTF_8);
        try {
            // Even before the envelope header, base64 expands the payload by at least 4/3.
            require(raw.length <= MAX_BACKUP_FILE_BYTES * 3 / 4);
            String encrypted = BackupCrypto.encrypt(raw, password);
            require(encrypted.getBytes(StandardCharsets.UTF_8).length <= MAX_BACKUP_FILE_BYTES);
            return encrypted;
        } finally {
            Arrays.fill(raw, (byte) 0);
        }
    }

    static Preview prepare(SharedPreferences store, String encrypted, char[] password)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException, IOException {
        // BackupCrypto emits a flat ASCII envelope. Bound nesting before its JSONObject parser.
        require(encrypted.length() <= MAX_BACKUP_FILE_BYTES && encrypted.startsWith("{") && encrypted.endsWith("}"));
        for (int i = 1; i < encrypted.length() - 1; i++) {
            char c = encrypted.charAt(i);
            require(c >= ' ' && c <= '~' && c != '{' && c != '}' && c != '[' && c != ']');
        }
        byte[] raw = BackupCrypto.decrypt(encrypted, password);
        try {
            String json = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(raw)).toString();
            return read(store, json);
        } finally {
            Arrays.fill(raw, (byte) 0);
        }
    }

    // Read a fixed-depth schema. Reject extra fields, duplicate IDs, type coercion and trailing data.
    private static Preview read(SharedPreferences store, String json) throws IOException {
        List<Addition> additions = new ArrayList<>();
        Map<String, String> pictures = new HashMap<>();
        Set<String> names = existingNames(store);
        Map<String, String> ids = new HashMap<>();
        try (JsonReader in = new JsonReader(new StringReader(json))) {
            in.beginObject();
            require(SCHEMA.equals(in.nextName()));
            in.beginArray();
            while (in.hasNext()) {
                require(additions.size() < MAX_PRESETS);
                in.beginArray();
                String source = string(in);
                require(!source.isEmpty() && source.length() <= 32
                        && source.equals(PadNamedPresets.sanitizeId(source)) && !ids.containsKey(source));
                String name = string(in);
                require(!name.isEmpty() && name.length() <= PadNamedPresets.MAX_NAME_LENGTH
                        && name.equals(PadNamedPresets.sanitizeName(name))
                        && StandardCharsets.UTF_8.newEncoder().canEncode(name));
                require(in.peek() == JsonToken.NUMBER);
                long updated = Long.parseLong(in.nextString());
                String land = orientation(in);
                String port = orientation(in);
                require(updated >= 0 && (land != null || port != null));
                in.endArray();
                String id;
                do {
                    id = UUID.randomUUID().toString().replace("-", "");
                } while (id.equals(source) || ids.containsValue(id) || !available(store, id));
                ids.put(source, id);
                additions.add(new Addition(source, id, name, uniqueName(names, name), updated, land, port));
            }
            in.endArray();
            if (in.hasNext()) {
                require("pictures".equals(in.nextName()));
                in.beginArray();
                while (in.hasNext()) {
                    String encoded = string(in);
                    String id = PadPictures.id(encoded);
                    require(pictures.put(id, encoded) == null && PadPictures.decode(id, encoded) != null);
                }
                in.endArray();
            }
            in.endObject();
            require(!additions.isEmpty() && in.peek() == JsonToken.END_DOCUMENT);
        } catch (IllegalStateException | NumberFormatException e) {
            throw new IOException("Invalid touch preset data", e);
        }
        Set<String> referenced = new TreeSet<>();
        // All IDs must be allocated before resolving forward references and cycles.
        for (Addition addition : additions) {
            boolean both = addition.source.endsWith("_both");
            addition.land = restoreUnits(checkedLayout(addition.land, ids, referenced),
                    both || addition.source.endsWith("_land"));
            addition.port = restoreUnits(checkedLayout(addition.port, ids, referenced),
                    both || addition.source.endsWith("_port"));
        }
        require(referenced.containsAll(pictures.keySet()));
        return new Preview(additions, pictures);
    }

    private static String string(JsonReader in) throws IOException {
        require(in.peek() == JsonToken.STRING);
        return in.nextString();
    }

    private static String orientation(JsonReader in) throws IOException {
        if (in.peek() != JsonToken.NULL) return string(in);
        in.nextNull();
        return null;
    }

    private static String checkedLayout(String wire, Map<String, String> ids, Set<String> referenced) throws IOException {
        if (wire == null) return null;
        require(wire.length() <= MAX_LAYOUT && (wire.startsWith("v1") || wire.startsWith("v2")));
        PadLayout layout = PadLayout.parse(wire);
        // The normal parser skips bad tokens and clamps values. Only accept lossless round trips,
        // including the short-lived v2 prefix, which uses the same body as v1.
        String canonical = layout.serialize();
        String v1 = wire.startsWith("v2") ? "v1" + wire.substring(2) : wire;
        require(canonical.equals(v1) || matchesRoundedControls(layout, v1));
        for (PadCustomButton button : layout.customButtons()) {
            if (!button.pictureId().isEmpty()) referenced.add(button.pictureId());
            if (button.bindingKind == SWITCH_LAYOUT) {
                button.switchPresetId = target(ids, button.switchPresetId);
            }
            if (button.secondary != null && button.secondary.bindingKind == SWITCH_LAYOUT) {
                button.secondary.targetPresetId = target(ids, button.secondary.targetPresetId);
            }
        }
        String result = layout.customButtons().isEmpty() ? canonical : layout.serialize();
        require(result.length() <= MAX_LAYOUT);
        return result;
    }

    // The writer chooses optional fields before rounding. Reproduce that choice on a copy
    // using adjacent floats that print identically, then still require an exact serialization.
    private static boolean matchesRoundedControls(PadLayout layout, String wire) {
        PadLayout copy = layout.copy();
        for (String token : wire.split("\\|")) {
            if (token.startsWith("zone=")) {
                // A smallest box can print one step under MIN_SIZE. Parsing widens it again.
                String[] box = token.split(",", -1);
                PadTouchZone zone = box.length < 6 ? null : copy.touchZone(box[0].substring("zone=".length()));
                if (zone == null) return false;
                zone.right = beforeWidening(zone.right, box[4]);
                zone.bottom = beforeWidening(zone.bottom, box[5]);
                continue;
            }
            if (token.indexOf(',') < 0 || token.indexOf('=') >= 0) continue;
            String[] fields = token.split(",", -1);
            PadLayout.Control control;
            try {
                control = PadLayout.Control.valueOf(fields[0]);
            } catch (IllegalArgumentException e) {
                return false;
            }
            PadLayout.Spec spec = copy.spec(control);
            if (fields.length == 8 && spec.widthScale == spec.heightScale) {
                spec.widthScale = Math.nextAfter(spec.widthScale,
                        spec.widthScale == PadLayout.MAX_SCALE ? 0 : PadLayout.MAX_SCALE);
            } else if (fields.length == 6 && spec.scale() == 1) {
                spec.widthScale = spec.heightScale = Math.nextUp(1f);
            } else if (fields.length == 9 && spec.reach == PadLayout.MIN_REACH) {
                spec.reach = Math.nextUp(spec.reach);
            }
        }
        return copy.serialize().equals(wire);
    }

    // Only undo a widening of one printed step. Any other edit still changes the serialization.
    private static float beforeWidening(float parsed, String field) {
        try {
            float printed = Float.parseFloat(field);
            return parsed > printed && parsed - printed < 1.5e-4f ? printed : parsed;
        } catch (NumberFormatException e) {
            return parsed;
        }
    }

    private static String target(Map<String, String> ids, String id) throws IOException {
        String target = ids.get(id);
        if (target == null) throw new MissingTarget(id);
        return target;
    }

    private static boolean available(SharedPreferences store, String id) {
        PadNamedPresets.DeletedEntry trash = PadNamedPresets.lastDeleted(store);
        if ((trash != null && id.equals(trash.id)) || store.contains(metaKey(id))
                || store.contains(layoutKey(id, true)) || store.contains(layoutKey(id, false))) return false;
        for (int i = 0; i < PadNamedPresets.MAX_HISTORY_VERSIONS; i++) {
            if (store.contains(PadNamedPresets.versionKey(id, i))) return false;
        }
        return true;
    }

    private static Set<String> existingNames(SharedPreferences store) {
        Set<String> names = new TreeSet<>(String.CASE_INSENSITIVE_ORDER);
        for (PadNamedPresets.Entry entry : PadNamedPresets.list(store)) names.add(entry.name);
        PadNamedPresets.DeletedEntry trash = PadNamedPresets.lastDeleted(store);
        if (trash != null) names.add(trash.name);
        return names;
    }

    private static String uniqueName(Set<String> names, String name) {
        String candidate = name;
        for (int n = 2; !names.add(candidate); n++) {
            String suffix = " (" + n + ")";
            int length = Math.min(name.length(), PadNamedPresets.MAX_NAME_LENGTH - suffix.length());
            if (Character.isHighSurrogate(name.charAt(length - 1))) length--;
            candidate = name.substring(0, length).trim() + suffix;
        }
        return candidate;
    }

    private static final class Addition {
        final String source, id, original, name;
        final long updated;
        String land, port;

        Addition(String source, String id, String original, String name, long updated, String land, String port) {
            this.id = id;
            this.source = source;
            this.original = original;
            this.name = name;
            this.updated = updated;
            this.land = land;
            this.port = port;
        }
    }

    static final class Preview {
        private final List<Addition> additions;

        private final Map<String, String> pictures;

        private Preview(List<Addition> additions, Map<String, String> pictures) {
            this.pictures = pictures;
            this.additions = additions;
        }

        int count() {
            return additions.size();
        }

        String summary() {
            StringBuilder text = new StringBuilder();
            for (Addition a : additions) {
                if (text.length() > 0) text.append('\n');
                if (!a.name.equals(a.original)) text.append(a.original).append(" → ");
                text.append(a.name);
            }
            return text.toString();
        }

        void apply(SharedPreferences store) throws IOException {
            synchronized (TouchPresetTransfer.class) {
                Set<String> names = existingNames(store);
                for (Addition a : additions) require(available(store, a.id) && names.add(a.name));
                SharedPreferences.Editor edit = store.edit();
                if (!pictures.isEmpty()) {
                    require(PadPictures.fits(store.getAll(), pictures));
                    for (Map.Entry<String, String> p : pictures.entrySet()) {
                        edit.putString(PadPictures.PREFIX + p.getKey(), p.getValue());
                    }
                }
                for (Addition a : additions) {
                    edit.putString(metaKey(a.id), PadNamedPresets.formatMeta(a.updated, a.name));
                    if (a.land != null) edit.putString(layoutKey(a.id, true), a.land);
                    if (a.port != null) edit.putString(layoutKey(a.id, false), a.port);
                }
                if (!edit.commit()) throw new IOException("Could not save touch presets");
            }
        }
    }
}
