package com.limelight.binding.input.pad;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * Reusable named touch and controller layout presets stored in {@code SharedPreferences("osc_modern")}
 * (Nightjar #302). Keys live under disjoint prefixes ({@code preset:meta:<id>},
 * {@code preset:landscape:<id>}, {@code preset:portrait:<id>}, {@code gamepreset:<gameKey>},
 * {@code padgamepreset:<gameKey>:<model>}) so they never collide with {@link PadLayoutKeys#ours} or
 * {@link PadControllerLayouts}. Deleting a preset automatically clears any dangling game or
 * controller bindings pointing to it.
 */
public final class PadNamedPresets {
    static final String META_PREFIX = "preset:meta:";
    static final String LANDSCAPE_PREFIX = "preset:landscape:";
    static final String PORTRAIT_PREFIX = "preset:portrait:";
    static final String GAME_PRESET_PREFIX = "gamepreset:";
    static final String PAD_GAME_PRESET_PREFIX = "padgamepreset:";
    public static final int MAX_NAME_LENGTH = 48;

    /** Summary metadata for one saved preset. */
    public static final class Entry {
        public final String id;
        public final String name;
        public final long updatedAtMs;
        public final boolean hasLandscape;
        public final boolean hasPortrait;

        Entry(String id, String name, long updatedAtMs, boolean hasLandscape, boolean hasPortrait) {
            this.id = id;
            this.name = name;
            this.updatedAtMs = updatedAtMs;
            this.hasLandscape = hasLandscape;
            this.hasPortrait = hasPortrait;
        }
    }

    private PadNamedPresets() {
    }

    public static String metaKey(String id) {
        return META_PREFIX + sanitizeId(id);
    }

    public static String layoutKey(String id, boolean landscape) {
        return (landscape ? LANDSCAPE_PREFIX : PORTRAIT_PREFIX) + sanitizeId(id);
    }

    public static String gamePresetKey(String gameKey) {
        return GAME_PRESET_PREFIX + gameKey;
    }

    public static String padGamePresetKey(String gameKey, String model) {
        return PAD_GAME_PRESET_PREFIX + gameKey + ':' + model;
    }

    /** Returns true if {@code key} belongs to named preset storage. */
    public static boolean isPresetKey(String key) {
        return key != null && (key.startsWith(META_PREFIX) || key.startsWith(LANDSCAPE_PREFIX)
                || key.startsWith(PORTRAIT_PREFIX) || key.startsWith(GAME_PRESET_PREFIX)
                || key.startsWith(PAD_GAME_PRESET_PREFIX));
    }

    /** Convenience check using the app's {@code osc_modern} store. */
    public static boolean hasAny(Context context) {
        if (context == null) return false;
        SharedPreferences store = context.getSharedPreferences(ModernController.PREFS, Context.MODE_PRIVATE);
        return !list(store).isEmpty();
    }

    /** Creates a new named preset from {@code layout} for the active orientation and returns its {@link Entry}. */
    public static Entry create(SharedPreferences store, String name, boolean landscape, PadLayout layout) {
        return create(store, name, landscape, layout, null);
    }

    /**
     * Creates a new named preset storing {@code primary} for {@code landscape} and optionally
     * {@code otherOrientation} for the opposite orientation.
     */
    public static Entry create(SharedPreferences store, String name, boolean landscape,
                               PadLayout primary, PadLayout otherOrientation) {
        if (store == null || primary == null) return null;
        String cleanName = sanitizeName(name);
        if (cleanName.isEmpty()) return null;
        String id = uniqueId(store, cleanName);
        long now = System.currentTimeMillis();
        SharedPreferences.Editor edit = store.edit();
        edit.putString(metaKey(id), formatMeta(now, cleanName));
        edit.putString(layoutKey(id, landscape), primary.serialize());
        if (otherOrientation != null) {
            edit.putString(layoutKey(id, !landscape), otherOrientation.serialize());
        }
        edit.apply();
        return new Entry(id, cleanName, now,
                landscape || otherOrientation != null,
                !landscape || otherOrientation != null);
    }

    /**
     * Saves or updates {@code id} for {@code landscape} without discarding the opposite orientation
     * if already saved. Creates metadata if absent.
     */
    public static Entry save(SharedPreferences store, String id, String name, boolean landscape, PadLayout layout) {
        if (store == null || layout == null) return null;
        String cleanId = sanitizeId(id);
        if (cleanId.isEmpty()) return create(store, name, landscape, layout);
        Entry existing = meta(store, cleanId);
        String cleanName = sanitizeName(name);
        if (cleanName.isEmpty()) {
            cleanName = existing != null ? existing.name : cleanId;
        }
        long now = System.currentTimeMillis();
        SharedPreferences.Editor edit = store.edit();
        edit.putString(metaKey(cleanId), formatMeta(now, cleanName));
        edit.putString(layoutKey(cleanId, landscape), layout.serialize());
        edit.apply();
        boolean hasLand = landscape || store.contains(layoutKey(cleanId, true));
        boolean hasPort = !landscape || store.contains(layoutKey(cleanId, false));
        return new Entry(cleanId, cleanName, now, hasLand, hasPort);
    }

    /** Saves both landscape and portrait layouts for {@code id}. */
    public static Entry saveBoth(SharedPreferences store, String id, String name,
                                 PadLayout landscapeLayout, PadLayout portraitLayout) {
        if (store == null || (landscapeLayout == null && portraitLayout == null)) return null;
        String cleanName = sanitizeName(name);
        String cleanId = sanitizeId(id);
        if (cleanId.isEmpty()) {
            if (cleanName.isEmpty()) return null;
            cleanId = uniqueId(store, cleanName);
        } else if (cleanName.isEmpty()) {
            Entry existing = meta(store, cleanId);
            cleanName = existing != null ? existing.name : cleanId;
        }
        long now = System.currentTimeMillis();
        SharedPreferences.Editor edit = store.edit();
        edit.putString(metaKey(cleanId), formatMeta(now, cleanName));
        if (landscapeLayout != null) edit.putString(layoutKey(cleanId, true), landscapeLayout.serialize());
        if (portraitLayout != null) edit.putString(layoutKey(cleanId, false), portraitLayout.serialize());
        edit.apply();
        return new Entry(cleanId, cleanName, now,
                landscapeLayout != null || store.contains(layoutKey(cleanId, true)),
                portraitLayout != null || store.contains(layoutKey(cleanId, false)));
    }

    /** Returns all saved presets sorted case-insensitively by name. */
    public static List<Entry> list(SharedPreferences store) {
        if (store == null) return Collections.emptyList();
        List<Entry> entries = new ArrayList<>();
        Map<String, ?> all = store.getAll();
        for (Map.Entry<String, ?> item : all.entrySet()) {
            String key = item.getKey();
            if (key == null || !key.startsWith(META_PREFIX)) continue;
            String id = sanitizeId(key.substring(META_PREFIX.length()));
            if (id.isEmpty()) continue;
            boolean hasLand = all.get(layoutKey(id, true)) instanceof String;
            boolean hasPort = all.get(layoutKey(id, false)) instanceof String;
            if (!hasLand && !hasPort) continue;
            String raw = item.getValue() instanceof String ? (String) item.getValue() : null;
            Entry parsed = parseMeta(id, raw, hasLand, hasPort);
            if (parsed != null) entries.add(parsed);
        }
        entries.sort(Comparator.comparing((Entry e) -> e.name, String.CASE_INSENSITIVE_ORDER)
                .thenComparing(e -> e.id));
        return entries;
    }

    /** Looks up metadata for a single preset id, or null if absent or missing layout data. */
    public static Entry meta(SharedPreferences store, String id) {
        if (store == null) return null;
        String cleanId = sanitizeId(id);
        if (cleanId.isEmpty()) return null;
        String raw = store.getString(metaKey(cleanId), null);
        if (raw == null) return null;
        boolean hasLand = store.contains(layoutKey(cleanId, true));
        boolean hasPort = store.contains(layoutKey(cleanId, false));
        if (!hasLand && !hasPort) return null;
        return parseMeta(cleanId, raw, hasLand, hasPort);
    }

    public static boolean exists(SharedPreferences store, String id) {
        return meta(store, id) != null;
    }

    /**
     * Reads the serialized layout for {@code id} in {@code landscape}, gracefully falling back to
     * the opposite orientation when only one orientation was saved. Returns null if not found.
     */
    public static String read(SharedPreferences store, String id, boolean landscape) {
        if (store == null) return null;
        String cleanId = sanitizeId(id);
        if (cleanId.isEmpty() || !store.contains(metaKey(cleanId))) return null;
        String exact = store.getString(layoutKey(cleanId, landscape), null);
        if (exact != null) return exact;
        return store.getString(layoutKey(cleanId, !landscape), null);
    }

    /** Parses {@link #read(SharedPreferences, String, boolean)} into a {@link PadLayout}, or null if missing. */
    public static PadLayout readLayout(SharedPreferences store, String id, boolean landscape) {
        String text = read(store, id, landscape);
        return text == null ? null : PadLayout.parse(text);
    }

    /** Renames an existing preset while preserving all layouts and game/controller bindings. */
    public static boolean rename(SharedPreferences store, String id, String newName) {
        if (store == null) return false;
        String cleanId = sanitizeId(id);
        String cleanName = sanitizeName(newName);
        if (cleanId.isEmpty() || cleanName.isEmpty() || !exists(store, cleanId)) return false;
        store.edit().putString(metaKey(cleanId), formatMeta(System.currentTimeMillis(), cleanName)).apply();
        return true;
    }

    /**
     * Deletes {@code id} (metadata + landscape/portrait layouts) and removes every dangling
     * {@code gamepreset:*} and {@code padgamepreset:*} binding referencing it.
     */
    public static boolean delete(SharedPreferences store, String id) {
        if (store == null) return false;
        String cleanId = sanitizeId(id);
        if (cleanId.isEmpty()) return false;
        boolean existed = store.contains(metaKey(cleanId))
                || store.contains(layoutKey(cleanId, true))
                || store.contains(layoutKey(cleanId, false));
        SharedPreferences.Editor edit = store.edit();
        edit.remove(metaKey(cleanId))
                .remove(layoutKey(cleanId, true))
                .remove(layoutKey(cleanId, false));
        for (Map.Entry<String, ?> item : store.getAll().entrySet()) {
            String key = item.getKey();
            if (key == null) continue;
            if ((key.startsWith(GAME_PRESET_PREFIX) || key.startsWith(PAD_GAME_PRESET_PREFIX))
                    && cleanId.equals(item.getValue())) {
                edit.remove(key);
            }
        }
        edit.apply();
        return existed;
    }

    /** Binds {@code presetId} as the default preset for {@code gameKey} (returns false if preset does not exist). */
    public static boolean bindToGame(SharedPreferences store, String gameKey, String presetId) {
        if (store == null || gameKey == null || gameKey.isEmpty()) return false;
        String cleanId = sanitizeId(presetId);
        if (!exists(store, cleanId)) return false;
        store.edit().putString(gamePresetKey(gameKey), cleanId).apply();
        return true;
    }

    /** Clears any named preset binding for {@code gameKey}. */
    public static void unbindGame(SharedPreferences store, String gameKey) {
        if (store == null || gameKey == null || gameKey.isEmpty()) return;
        store.edit().remove(gamePresetKey(gameKey)).apply();
    }

    /** Returns the bound preset id for {@code gameKey} if it still exists, or null. */
    public static String boundPresetForGame(SharedPreferences store, String gameKey) {
        if (store == null || gameKey == null || gameKey.isEmpty()) return null;
        String id = store.getString(gamePresetKey(gameKey), null);
        return id != null && exists(store, id) ? id : null;
    }

    /** Binds {@code presetId} for a specific {@code (gameKey, controllerModel)} pair. */
    public static boolean bindToGameController(SharedPreferences store, String gameKey, String model, String presetId) {
        if (store == null || gameKey == null || gameKey.isEmpty() || model == null || model.isEmpty()) return false;
        String cleanId = sanitizeId(presetId);
        if (!exists(store, cleanId)) return false;
        store.edit().putString(padGamePresetKey(gameKey, model), cleanId).apply();
        return true;
    }

    /** Clears any named preset binding for {@code (gameKey, controllerModel)}. */
    public static void unbindGameController(SharedPreferences store, String gameKey, String model) {
        if (store == null || gameKey == null || gameKey.isEmpty() || model == null || model.isEmpty()) return;
        store.edit().remove(padGamePresetKey(gameKey, model)).apply();
    }

    /** Returns the bound preset id for {@code (gameKey, controllerModel)} if it still exists, or null. */
    public static String boundPresetForGameController(SharedPreferences store, String gameKey, String model) {
        if (store == null || gameKey == null || gameKey.isEmpty() || model == null || model.isEmpty()) return null;
        String id = store.getString(padGamePresetKey(gameKey, model), null);
        return id != null && exists(store, id) ? id : null;
    }

    /** Sanitizes a preset id to lowercase ASCII letters, digits, underscores, and hyphens (max 32 chars). */
    public static String sanitizeId(String raw) {
        if (raw == null) return "";
        String trimmed = raw.trim().toLowerCase(Locale.ROOT);
        StringBuilder out = new StringBuilder(Math.min(32, trimmed.length()));
        for (int i = 0; i < trimmed.length() && out.length() < 32; i++) {
            char c = trimmed.charAt(i);
            if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_' || c == '-') {
                out.append(c);
            }
        }
        return out.toString();
    }

    /** Sanitizes a human-readable preset name, trimming control chars and clamping length. */
    public static String sanitizeName(String raw) {
        if (raw == null) return "";
        StringBuilder out = new StringBuilder(Math.min(MAX_NAME_LENGTH, raw.length()));
        for (int i = 0; i < raw.length(); i++) {
            char c = raw.charAt(i);
            if (!Character.isISOControl(c)) out.append(c);
        }
        String trimmed = out.toString().trim();
        return trimmed.length() <= MAX_NAME_LENGTH ? trimmed : trimmed.substring(0, MAX_NAME_LENGTH);
    }

    private static String uniqueId(SharedPreferences store, String name) {
        StringBuilder slug = new StringBuilder(24);
        String lower = name.toLowerCase(Locale.ROOT);
        boolean lastDash = false;
        for (int i = 0; i < lower.length() && slug.length() < 24; i++) {
            char c = lower.charAt(i);
            if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9')) {
                slug.append(c);
                lastDash = false;
            } else if (!lastDash && slug.length() > 0) {
                slug.append('-');
                lastDash = true;
            }
        }
        while (slug.length() > 0 && slug.charAt(slug.length() - 1) == '-') {
            slug.setLength(slug.length() - 1);
        }
        String base = slug.length() > 0 ? slug.toString() : "preset";
        if (!store.contains(metaKey(base))) return base;
        for (int n = 2; n < 10000; n++) {
            String candidate = base + '-' + n;
            if (!store.contains(metaKey(candidate))) return candidate;
        }
        return base + '-' + (System.currentTimeMillis() & 0xFFFF);
    }

    private static String formatMeta(long updatedAtMs, String name) {
        return updatedAtMs + "|" + name;
    }

    private static Entry parseMeta(String id, String raw, boolean hasLand, boolean hasPort) {
        if (raw == null) return null;
        int sep = raw.indexOf('|');
        long updatedAt = 0L;
        String name;
        if (sep > 0) {
            try {
                updatedAt = Long.parseLong(raw.substring(0, sep));
            } catch (NumberFormatException ignored) {
                updatedAt = 0L;
            }
            name = sanitizeName(raw.substring(sep + 1));
        } else {
            name = sanitizeName(raw);
        }
        if (name.isEmpty()) name = id;
        return new Entry(id, name, updatedAt, hasLand, hasPort);
    }
}
