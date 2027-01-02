/**
 * Password-encrypted full-client configuration backup, pre-apply diff preview, restore, and
 * Storage Access Framework (SAF) folder sync manager for Nightjar Android.
 *
 * 2026-12-30: Include the local plugin choice in manual backups only.
 * 2026-12-21: Share the SAF writer, bound full exports and reject incomplete or mixed restores.
 * Adapted in design from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus,
 * BACKUP_AND_MIGRATION_EN.md, GPL-3.0).
 */
package com.limelight.backup;

import android.annotation.TargetApi;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.preference.PreferenceManager;
import android.provider.DocumentsContract;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.GamepadStickCalibration;
import com.limelight.files.FileShareIntents;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.ui.PluginStore;
import com.limelight.preferences.BalancedPacingNotice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AppTheme;
import com.limelight.ui.Motion;
import com.limelight.update.SemVer;
import com.limelight.utils.ImportedJson;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import android.util.Base64;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.TreeSet;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.function.Predicate;

/**
 * Exports, previews (with per-section diff against current state), and restores Nightjar Android
 * preferences, per-PC/per-game profiles, and custom touch layouts inside an AES-256-GCM encrypted
 * envelope, with optional SAF cloud-folder sync requiring zero storage permissions.
 *
 * Private TLS pairing keys ({@code identity.json}) are NEVER included unless explicitly opted in.
 */
public final class ClientBackupManager {
    public static final int PAYLOAD_SCHEMA_VERSION = 1;
    public static final String BACKUP_FILENAME = "nightjar-backup.njbackup";
    /** The folder backup before the last one, kept so that a failed or unwanted write leaves one to restore. */
    static final String PREVIOUS_BACKUP_FILENAME = "nightjar-backup.previous.njbackup";
    static final String HEADSET_BACKUP_FILENAME = "nightjar-headset-backup.njbackup";
    static final String HEADSET_PREVIOUS_BACKUP_FILENAME = "nightjar-headset-backup.previous.njbackup";

    /** Default backup filename for this build so side-by-side Headset installs do not overwrite ordinary backups. */
    public static String defaultBackupFilename() {
        return com.limelight.update.UpdateFlow.isHeadsetAlphaBuild() ? HEADSET_BACKUP_FILENAME : BACKUP_FILENAME;
    }

    static String previousBackupFilename() {
        return com.limelight.update.UpdateFlow.isHeadsetAlphaBuild()
                ? HEADSET_PREVIOUS_BACKUP_FILENAME : PREVIOUS_BACKUP_FILENAME;
    }
    public static final String BACKUP_MIME_TYPE = "application/octet-stream";
    /** Maximum accepted backup envelope size (8 MiB) to guard against OOM on huge accidental picks. */
    public static final int MAX_BACKUP_FILE_BYTES = 8 * 1024 * 1024;

    static final String SYNC_PREFS = "NightjarBackupSync";
    private static final String KEY_FOLDER_URI = "folder_uri";
    private static final String KEY_AUTO_SYNC = "auto_sync_enabled";
    private static final String KEY_LAST_SYNC_AT = "last_sync_at";
    private static final String KEY_LAST_SYNC_ERROR = "last_sync_error";
    private static final String KEY_LAST_SYNC_DIGEST = "last_sync_digest";

    private static final String IDENTITY_FILE_NAME = "identity.json";

    private static List<String> withLookStores(String... names) {
        List<String> stores = new ArrayList<>(Arrays.asList(names));
        stores.addAll(PluginStore.STORES);
        return Collections.unmodifiableList(stores);
    }

    /** Named SharedPreferences stores grouped into per-PC/per-game profiles. */
    static final List<String> PROFILE_STORES = withLookStores(
            "HostStreamProfiles",
            "StreamProfiles",
            "AppStreamSettings",
            "AppQuitOnLeave",
            "LowerBitrate",
            "AdaptiveQuality",
            "HostDisplayChoices",
            "open_play",
            "ControllerButtonMaps",
            "ControllerAxisMaps",
            "ControllerMapLayers",
            "nightjar_gyro_mapping",
            GamepadStickCalibration.PREFS_NAME
    );

    /** Named SharedPreferences stores holding custom touch and on-screen controller layouts. */
    static final List<String> TOUCH_LAYOUT_STORES = Collections.unmodifiableList(Arrays.asList(
            "GameTouchLayouts",
            "osc_modern"
    ));

    /**
     * Profile stores that older backups left out: up to 8.0.1 a PC's Adaptive quality and display choices
     * and the game chosen for Startup screen, up to 8.1.5 a PC's and a game's controller remaps. They are
     * written even when empty, so that a backup without one is an older one, whose restore leaves this
     * device's values alone.
     */
    private static final Set<String> STORES_NEWER_THAN_801 = Collections.unmodifiableSet(new HashSet<>(withLookStores(
            "AdaptiveQuality",
            "HostDisplayChoices",
            "open_play",
            "ControllerMapLayers"
    )));

    /** Keys excluded from default SharedPreferences export (transient/device-only). */
    private static final Set<String> EXCLUDED_DEFAULT_KEYS = Collections.unmodifiableSet(new HashSet<>(Arrays.asList(
            "settings_last_section",
            com.limelight.preferences.SettingsCatalogGen.WAKE_RELAY_PREF_STRING,
            com.limelight.binding.input.PadShortcuts.PREF,
            com.limelight.binding.input.PadCombos.PREF
    )));

    /** Default settings read before any row of them has stored a value; the other keys' types are those stored here. */
    private static final Map<String, String> TYPES_READ_AT_START = new HashMap<>();
    /** Stores that hold nothing but one type, also on a device that has nothing in them yet. */
    private static final Map<String, String> STORE_TYPES = new HashMap<>();

    static {
        for (String key : new String[] {AppTheme.THEME, AppTheme.UI_SCALE, AppTheme.UI_MODE,
                AppTheme.CONTROL_CENTER_SCALE, Motion.REDUCE_MOTION}) {
            TYPES_READ_AT_START.put(key, "s");
        }
        for (String key : new String[] {AppTheme.HIGH_CONTRAST, AppTheme.HOME_ARTWORK, AppTheme.RETIRED_OLED_BLACK,
                AppTheme.RETIRED_ALWAYS_DARK}) {
            TYPES_READ_AT_START.put(key, "b");
        }
        for (String store : new String[] {"HostStreamProfiles", "AppStreamSettings", "LowerBitrate", "AdaptiveQuality",
                "HostDisplayChoices", "ControllerButtonMaps", "ControllerAxisMaps", "ControllerMapLayers",
                GamepadStickCalibration.PREFS_NAME}) {
            STORE_TYPES.put(store, "s");
        }
        for (String store : PluginStore.STORES) STORE_TYPES.put(store, "s");
        STORE_TYPES.put("AppQuitOnLeave", "ss");
    }

    private static final long AUTO_SYNC_DEBOUNCE_MS = 2000L;

    /** Abstraction over Keystore passphrase storage so unit tests can verify auto-sync flows. */
    interface AutoSyncPassphraseStore {
        boolean hasPassphrase(Context context);
        char[] loadPassphrase(Context context);
        void clearPassphrase(Context context);
    }

    /** Abstraction over SAF folder document write so unit tests can exercise auto-sync cleanly. */
    interface FolderDocumentWriter {
        Uri writeEncrypted(Uri treeUri, String encrypted) throws IOException;
    }

    static final AutoSyncPassphraseStore DEFAULT_PASSPHRASE_STORE = new AutoSyncPassphraseStore() {
        @Override
        public boolean hasPassphrase(Context context) {
            return BackupPasswordVault.hasSealedPassphrase(context);
        }

        @Override
        public char[] loadPassphrase(Context context) {
            return BackupPasswordVault.loadPassphrase(context);
        }

        @Override
        public void clearPassphrase(Context context) {
            BackupPasswordVault.clearPassphrase(context);
        }
    };

    private static final Object AUTO_SYNC_LOCK = new Object();
    private static ScheduledExecutorService autoSyncExecutor;
    private static ScheduledFuture<?> pendingAutoSync;
    private static int autoSyncHolds;
    private static final Object FOLDER_WRITE_LOCK = new Object();

    private final Context context;
    private final AutoSyncPassphraseStore passphraseStore;
    private final FolderDocumentWriter folderWriter;
    private final int syncIterations;

    public ClientBackupManager(Context context) {
        this(context, DEFAULT_PASSPHRASE_STORE, null, BackupCrypto.DEFAULT_ITERATIONS);
    }

    ClientBackupManager(Context context, AutoSyncPassphraseStore passphraseStore,
                        FolderDocumentWriter folderWriter, int syncIterations) {
        this.context = context.getApplicationContext();
        this.passphraseStore = passphraseStore != null ? passphraseStore : DEFAULT_PASSPHRASE_STORE;
        this.folderWriter = folderWriter != null ? folderWriter : this::writeEncryptedToSafTree;
        this.syncIterations = syncIterations;
    }

    /**
     * Schedules a debounced background encrypted backup into the configured SAF folder whenever
     * auto-sync is enabled and a folder URI is configured. Returns immediately with zero background
     * work when auto-sync is disabled. Private TLS pairing keys are NEVER included in auto-sync.
     */
    public static void scheduleAutoSyncIfEnabled(Context context) {
        if (context == null) {
            return;
        }
        Context appContext = context.getApplicationContext();
        SharedPreferences prefs = appContext.getSharedPreferences(SYNC_PREFS, Context.MODE_PRIVATE);
        if (!prefs.getBoolean(KEY_AUTO_SYNC, false)) {
            return;
        }
        String folder = prefs.getString(KEY_FOLDER_URI, null);
        if (folder == null || folder.isEmpty()) {
            return;
        }
        synchronized (AUTO_SYNC_LOCK) {
            if (autoSyncHolds > 0) return;
            if (autoSyncExecutor == null) {
                autoSyncExecutor = Executors.newSingleThreadScheduledExecutor(r -> {
                    Thread t = new Thread(r, "NightjarBackupAutoSync");
                    t.setDaemon(true);
                    return t;
                });
            }
            if (pendingAutoSync != null) {
                pendingAutoSync.cancel(false);
            }
            pendingAutoSync = autoSyncExecutor.schedule(
                    () -> new ClientBackupManager(appContext).runAutoSyncIfEligible(),
                    AUTO_SYNC_DEBOUNCE_MS, TimeUnit.MILLISECONDS);
        }
    }

    /**
     * No automatic backup while the backup screen is there: Settings stops as it opens, and its write would replace
     * the backup the player came to restore. Every hold needs its {@link #releaseAutoSync}.
     */
    static void holdAutoSync() {
        synchronized (AUTO_SYNC_LOCK) {
            autoSyncHolds++;
            if (pendingAutoSync != null) pendingAutoSync.cancel(false);
        }
    }

    static void releaseAutoSync() {
        synchronized (AUTO_SYNC_LOCK) {
            autoSyncHolds--;
        }
    }

    /**
     * Executes a single auto-sync pass if auto-sync is enabled, a folder is configured, the SAF
     * grant is intact, and a sealed passphrase is available. Never includes private TLS keys.
     */
    boolean runAutoSyncIfEligible() {
        FolderSyncState state = getFolderSyncState();
        synchronized (AUTO_SYNC_LOCK) {
            if (autoSyncHolds > 0) return false;
        }
        if (!state.autoSyncEnabled || !state.isConfigured()) {
            return false;
        }
        if (state.isPermissionRevoked()) {
            recordSyncError("Folder permission revoked");
            return false;
        }
        char[] passphrase = passphraseStore.loadPassphrase(context);
        if (passphrase == null || passphrase.length == 0) {
            return false;
        }
        try {
            return syncBackupToConfiguredFolder(passphrase, false, true) != null;
        } catch (Exception e) {
            LimeLog.warning("Auto-sync backup failed: " + e.getMessage());
            return false;
        } finally {
            Arrays.fill(passphrase, '\0');
        }
    }

    /** This device could not write a restored settings file; the ones before it are replaced. */
    public static final class SettingsNotSavedException extends IOException {
        SettingsNotSavedException(IOException cause) {
            super("Could not save restored settings", cause);
        }
    }

    /** Thrown when a previously granted SAF folder URI permission has been revoked or removed. */
    public static final class FolderPermissionRevokedException extends IOException {
        public FolderPermissionRevokedException(String message) {
            super(message);
        }
    }

    /** Per-section diff between incoming backup data and the current device state. */
    public static final class SectionDiff {
        public final int incomingCount;
        public final int added;
        public final int changed;
        public final int unchanged;
        public final int removed;
        public final List<String> changedKeys;

        public SectionDiff(int incomingCount, int added, int changed, int unchanged, int removed,
                           List<String> changedKeys) {
            this.incomingCount = incomingCount;
            this.added = added;
            this.changed = changed;
            this.unchanged = unchanged;
            this.removed = removed;
            this.changedKeys = Collections.unmodifiableList(changedKeys);
        }
    }

    /** Non-destructive summary & diff shown to the user before applying a backup. */
    public static final class BackupPreview {
        public final int schemaVersion;
        public final String appVersionName;
        public final long exportedAtMs;
        public final SectionDiff preferences;
        public final SectionDiff profiles;
        public final SectionDiff touchLayouts;
        public final boolean includesPairingIdentity;
        public final boolean pairingIdentityChanges;

        public BackupPreview(int schemaVersion, String appVersionName, long exportedAtMs,
                             SectionDiff preferences, SectionDiff profiles, SectionDiff touchLayouts,
                             boolean includesPairingIdentity, boolean pairingIdentityChanges) {
            this.schemaVersion = schemaVersion;
            this.appVersionName = appVersionName;
            this.exportedAtMs = exportedAtMs;
            this.preferences = preferences;
            this.profiles = profiles;
            this.touchLayouts = touchLayouts;
            this.includesPairingIdentity = includesPairingIdentity;
            this.pairingIdentityChanges = pairingIdentityChanges;
        }
    }

    /** Result of applying an encrypted backup. */
    public static final class RestoreResult {
        public final int preferencesApplied;
        public final int profilesApplied;
        public final int touchLayoutsApplied;
        public final boolean pairingIdentityRestored;

        public RestoreResult(int preferencesApplied, int profilesApplied, int touchLayoutsApplied,
                             boolean pairingIdentityRestored) {
            this.preferencesApplied = preferencesApplied;
            this.profilesApplied = profilesApplied;
            this.touchLayoutsApplied = touchLayoutsApplied;
            this.pairingIdentityRestored = pairingIdentityRestored;
        }

        public int totalApplied() {
            return preferencesApplied + profilesApplied + touchLayoutsApplied
                    + (pairingIdentityRestored ? 1 : 0);
        }
    }

    /** SAF folder sync configuration status. */
    public static final class FolderSyncState {
        public final Uri folderUri;
        public final boolean hasPersistedGrant;
        public final boolean autoSyncEnabled;
        public final long lastSyncAtMs;
        public final String lastSyncError;

        public FolderSyncState(Uri folderUri, boolean hasPersistedGrant, boolean autoSyncEnabled,
                               long lastSyncAtMs, String lastSyncError) {
            this.folderUri = folderUri;
            this.hasPersistedGrant = hasPersistedGrant;
            this.autoSyncEnabled = autoSyncEnabled;
            this.lastSyncAtMs = lastSyncAtMs;
            this.lastSyncError = lastSyncError;
        }

        public boolean isConfigured() {
            return folderUri != null;
        }

        public boolean isPermissionRevoked() {
            return folderUri != null && !hasPersistedGrant;
        }
    }

    /**
     * Exports the full client backup as an AES-256-GCM encrypted envelope using default iterations.
     * {@code includePairingIdentity} MUST remain false unless the user explicitly opted in after warning.
     */
    public String exportEncrypted(char[] password, boolean includePairingIdentity)
            throws GeneralSecurityException, JSONException {
        return exportEncrypted(password, includePairingIdentity, BackupCrypto.DEFAULT_ITERATIONS);
    }

    /** Package-visible overload allowing faster PBKDF2 iterations in unit tests. */
    String exportEncrypted(char[] password, boolean includePairingIdentity, int iterations)
            throws GeneralSecurityException, JSONException {
        return encryptPayload(password, buildPayload(includePairingIdentity), iterations);
    }

    private String encryptPayload(char[] password, JSONObject payload, int iterations)
            throws GeneralSecurityException, JSONException {
        byte[] plaintext = payload.toString().getBytes(StandardCharsets.UTF_8);
        try {
            // The envelope is ASCII. Check it before either writer can replace a restorable backup.
            String encrypted = BackupCrypto.encrypt(plaintext, password, iterations);
            if (encrypted.length() > MAX_BACKUP_FILE_BYTES) {
                throw new JSONException(context.getString(R.string.backup_file_too_large));
            }
            return encrypted;
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    /** Verified decrypted backup retained in memory between pre-apply preview and final restore. */
    public static final class PreparedRestore {
        public final BackupPreview preview;
        private JSONObject payload;

        private PreparedRestore(BackupPreview preview, JSONObject payload) {
            this.preview = preview;
            this.payload = payload;
        }

        public void clear() {
            payload = null;
        }
    }

    /**
     * Decrypts an encrypted backup once and retains its verified payload alongside the diff preview
     * so applying the restore does not run a second 210,000-round KDF.
     */
    public PreparedRestore prepareRestore(String envelopeJson, char[] password)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException {
        JSONObject payload = decryptPayload(envelopeJson, password);
        return new PreparedRestore(diffPayloadAgainstLocal(payload), payload);
    }

    /** Applies a previously verified {@link PreparedRestore} and clears its in-memory payload. */
    public RestoreResult applyPreparedRestore(PreparedRestore prepared, boolean applyPairingIdentity)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException, IOException {
        if (prepared == null || prepared.payload == null) {
            throw new BackupCrypto.BackupDecryptionException("Prepared backup payload has already been cleared", null);
        }
        try {
            return applyPayload(prepared.payload, applyPairingIdentity);
        } finally {
            prepared.clear();
        }
    }

    /**
     * Decrypts an encrypted backup in memory and computes a non-destructive pre-apply diff preview
     * comparing every section against the device's current local state.
     */
    public BackupPreview previewEncrypted(String envelopeJson, char[] password)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException {
        JSONObject payload = decryptPayload(envelopeJson, password);
        return diffPayloadAgainstLocal(payload);
    }

    /**
     * Decrypts and applies an encrypted backup to the local device.
     *
     * @param applyPairingIdentity if false, any pairing identity present in the backup is skipped
     */
    public RestoreResult restoreEncrypted(String envelopeJson, char[] password, boolean applyPairingIdentity)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException, IOException {
        JSONObject payload = decryptPayload(envelopeJson, password);
        return applyPayload(payload, applyPairingIdentity);
    }

    /** Consume the complete encrypted export before replacing the selected document. */
    void writeExport(Uri documentUri, PresetDocument export) throws IOException {
        writeUtf8ToUri(documentUri, export.consume(0));
    }

    /** Reads an encrypted backup string from a user-selected document URI ({@code ACTION_OPEN_DOCUMENT}). */
    public String readEncryptedFromUri(Uri documentUri) throws IOException {
        return readUtf8FromUri(documentUri);
    }

    /** Persists a SAF folder tree URI selected via {@code ACTION_OPEN_DOCUMENT_TREE}. */
    public void saveBackupFolder(Uri treeUri) {
        if (treeUri == null) {
            return;
        }
        int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
        try {
            context.getContentResolver().takePersistableUriPermission(treeUri, flags);
        } catch (SecurityException e) {
            LimeLog.warning("Could not persist SAF folder URI permission: " + e.getMessage());
        }
        syncPrefs().edit()
                .putString(KEY_FOLDER_URI, treeUri.toString())
                .remove(KEY_LAST_SYNC_DIGEST)
                .remove(KEY_LAST_SYNC_ERROR)
                .apply();
    }

    /** Clears the configured SAF folder and disables auto-sync. */
    public void clearBackupFolder() {
        Uri current = getConfiguredFolderUri();
        if (current != null) {
            int flags = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
            try {
                context.getContentResolver().releasePersistableUriPermission(current, flags);
            } catch (SecurityException ignored) {
                // Already revoked.
            }
        }
        syncPrefs().edit()
                .remove(KEY_FOLDER_URI)
                .putBoolean(KEY_AUTO_SYNC, false)
                .remove(KEY_LAST_SYNC_ERROR)
                .apply();
        passphraseStore.clearPassphrase(context);
    }

    public void setAutoSyncEnabled(boolean enabled) {
        syncPrefs().edit().putBoolean(KEY_AUTO_SYNC, enabled).apply();
        if (!enabled) {
            passphraseStore.clearPassphrase(context);
        }
    }

    /** Inspects the configured SAF folder and verifies whether its URI grant is still valid. */
    public FolderSyncState getFolderSyncState() {
        SharedPreferences prefs = syncPrefs();
        Uri uri = getConfiguredFolderUri();
        boolean granted = uri != null && hasPersistedTreeGrant(uri);
        boolean autoSync = prefs.getBoolean(KEY_AUTO_SYNC, false) && passphraseStore.hasPassphrase(context);
        long lastSyncAt = prefs.getLong(KEY_LAST_SYNC_AT, 0L);
        String lastError = prefs.getString(KEY_LAST_SYNC_ERROR, null);
        return new FolderSyncState(uri, granted, autoSync, lastSyncAt, lastError);
    }

    /** Checks {@link ContentResolver#getPersistedUriPermissions()} for an active read+write grant. */
    public boolean hasPersistedTreeGrant(Uri treeUri) {
        if (treeUri == null) {
            return false;
        }
        List<UriPermission> grants = context.getContentResolver().getPersistedUriPermissions();
        if (grants == null) {
            return false;
        }
        for (UriPermission perm : grants) {
            if (treeUri.equals(perm.getUri()) && perm.isReadPermission() && perm.isWritePermission()) {
                return true;
            }
        }
        return false;
    }

    /**
     * Writes an encrypted backup file ({@value #BACKUP_FILENAME}) into the configured SAF folder,
     * failing gracefully with {@link FolderPermissionRevokedException} if the user revoked access.
     */
    public Uri syncBackupToConfiguredFolder(char[] password, boolean includePairingIdentity)
            throws IOException, GeneralSecurityException, JSONException {
        return syncBackupToConfiguredFolder(password, includePairingIdentity, false);
    }

    private Uri syncBackupToConfiguredFolder(char[] password, boolean includePairingIdentity, boolean automatic)
            throws IOException, GeneralSecurityException, JSONException {
        Uri treeUri = getConfiguredFolderUri();
        if (treeUri == null) {
            throw new FolderPermissionRevokedException("No backup folder configured");
        }
        if (!hasPersistedTreeGrant(treeUri)) {
            recordSyncError("Folder permission revoked");
            throw new FolderPermissionRevokedException("Backup folder permission was revoked");
        }
        try {
            JSONObject payload = buildPayload(includePairingIdentity);
            JSONObject stores = payload.getJSONObject("sections").getJSONObject("profileStores");
            for (String store : PluginStore.STORES) stores.remove(store);
            String digest = includePairingIdentity ? null : settingsDigest(payload);
            // Repeating a backup pushes the previous generation out of the folder.
            if (automatic && digest != null && digest.equals(syncPrefs().getString(KEY_LAST_SYNC_DIGEST, null))) {
                return treeUri;
            }
            String encrypted = encryptPayload(password, payload, syncIterations);
            if (automatic) {
                synchronized (AUTO_SYNC_LOCK) {
                    if (autoSyncHolds > 0) return null;
                }
            }
            syncPrefs().edit().remove(KEY_LAST_SYNC_DIGEST).apply();
            Uri target = folderWriter.writeEncrypted(treeUri, encrypted);
            syncPrefs().edit()
                    .putString(KEY_LAST_SYNC_DIGEST, digest)
                    .putLong(KEY_LAST_SYNC_AT, System.currentTimeMillis())
                    .remove(KEY_LAST_SYNC_ERROR)
                    .apply();
            return target;
        } catch (SecurityException e) {
            recordSyncError("Folder permission revoked");
            throw new FolderPermissionRevokedException("Backup folder access denied: " + e.getMessage());
        } catch (IOException | JSONException e) {
            recordSyncError(e.getMessage());
            throw e;
        }
    }

    /** What a backup made now would hold, without its date and its random encryption. */
    private static String settingsDigest(JSONObject payload) throws JSONException, GeneralSecurityException {
        byte[] sections = payload.getJSONObject("sections")
                .toString().getBytes(StandardCharsets.UTF_8);
        try {
            return Base64.encodeToString(MessageDigest.getInstance("SHA-256").digest(sections), Base64.NO_WRAP);
        } finally {
            Arrays.fill(sections, (byte) 0);
        }
    }

    /**
     * Reads the encrypted backup file ({@value #BACKUP_FILENAME}) from the configured SAF folder.
     */
    public String readBackupFromConfiguredFolder() throws IOException {
        Uri treeUri = getConfiguredFolderUri();
        if (treeUri == null || !hasPersistedTreeGrant(treeUri)) {
            throw new FolderPermissionRevokedException("Backup folder permission was revoked");
        }
        try {
            Uri docUri = findDocument(treeUri, defaultBackupFilename());
            String backup = docUri == null ? null : readUtf8FromUri(docUri);
            if (BackupCrypto.isEncryptedEnvelope(backup)) return backup;
            // A write that was cut off: the one before it is still whole.
            Uri previousUri = findDocument(treeUri, previousBackupFilename());
            if (previousUri != null) {
                String previous = readUtf8FromUri(previousUri);
                if (BackupCrypto.isEncryptedEnvelope(previous)) return previous;
            }
            if (backup == null) {
                throw new IOException(context.getString(R.string.backup_folder_file_missing));
            }
            return backup;
        } catch (SecurityException e) {
            throw new FolderPermissionRevokedException("Backup folder access denied: " + e.getMessage());
        }
    }

    private Uri getConfiguredFolderUri() {
        String raw = syncPrefs().getString(KEY_FOLDER_URI, null);
        return (raw == null || raw.isEmpty()) ? null : Uri.parse(raw);
    }

    private void recordSyncError(String message) {
        syncPrefs().edit()
                .putString(KEY_LAST_SYNC_ERROR, message == null ? "Sync failed" : message)
                .apply();
    }

    private SharedPreferences syncPrefs() {
        return context.getSharedPreferences(SYNC_PREFS, Context.MODE_PRIVATE);
    }

    private Uri writeEncryptedToSafTree(Uri treeUri, String encrypted) throws IOException {
        synchronized (FOLDER_WRITE_LOCK) {
            Uri target = findDocument(treeUri, defaultBackupFilename());
            if (target == null) {
                target = createDocument(treeUri, defaultBackupFilename());
            } else {
                // Writing truncates first, so the last whole backup is kept aside before it.
                String last = readUtf8FromUri(target);
                if (BackupCrypto.isEncryptedEnvelope(last)) {
                    Uri previous = findDocument(treeUri, previousBackupFilename());
                    writeUtf8ToUri(previous != null ? previous : createDocument(treeUri, previousBackupFilename()), last);
                }
            }
            writeUtf8ToUri(target, encrypted);
            return target;
        }
    }

    private Uri findDocument(Uri treeUri, String fileName) throws IOException {
        ContentResolver resolver = context.getContentResolver();
        String treeDocId = DocumentsContract.getTreeDocumentId(treeUri);
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, treeDocId);
        String[] projection = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME
        };
        try (Cursor cursor = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? resolver.query(childrenUri, projection, null, null)
                : resolver.query(childrenUri, projection, null, null, null)) {
            if (cursor == null || cursor.getExtras().getBoolean(DocumentsContract.EXTRA_LOADING)
                    || cursor.getExtras().getString(DocumentsContract.EXTRA_ERROR) != null) {
                throw new IOException(context.getString(R.string.backup_file_open_failed));
            }
            while (cursor.moveToNext()) {
                String docId = cursor.getString(0);
                String name = cursor.getString(1);
                if (fileName.equals(name) && docId != null) {
                    return DocumentsContract.buildDocumentUriUsingTree(treeUri, docId);
                }
            }
        }
        return null;
    }

    private Uri createDocument(Uri treeUri, String fileName) throws IOException {
        String treeDocId = DocumentsContract.getTreeDocumentId(treeUri);
        Uri parentDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, treeDocId);
        Uri created = DocumentsContract.createDocument(
                context.getContentResolver(), parentDocUri, BACKUP_MIME_TYPE, fileName);
        if (created == null) {
            LimeLog.warning("Backup folder: no document created in the selected folder");
            throw new IOException(context.getString(R.string.backup_folder_create_failed));
        }
        return created;
    }

    void writeUtf8ToUri(Uri uri, String content) throws IOException {
        FileShareIntents.writeReady(context.getContentResolver(), uri, content.getBytes(StandardCharsets.UTF_8));
    }

    private String readUtf8FromUri(Uri uri) throws IOException {
        try (InputStream in = context.getContentResolver().openInputStream(uri)) {
            if (in == null) {
                LimeLog.warning("Backup: no input stream for the backup source");
                throw new IOException(context.getString(R.string.backup_file_open_failed));
            }
            try {
                return readUtf8Bounded(in, MAX_BACKUP_FILE_BYTES);
            } catch (IOException e) {
                if (e.getMessage() != null && e.getMessage().contains("exceeds maximum supported size")) {
                    LimeLog.warning("Backup: " + e.getMessage());
                    throw new IOException(context.getString(R.string.backup_file_too_large));
                }
                throw e;
            }
        }
    }

    static String readUtf8Bounded(InputStream in, int maxBytes) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        int total = 0;
        int n;
        while ((n = in.read(buf)) >= 0) {
            total += n;
            if (total > maxBytes) {
                throw new IOException("Backup file exceeds maximum supported size (" + maxBytes + " bytes)");
            }
            out.write(buf, 0, n);
        }
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    /** Per-device choices and launch guards stay here even when a backup is restored. */
    private static Predicate<String> excludedKeys(String storeName) {
        if ("AppStreamSettings".equals(storeName)) return AppStreamSettings::localChoice;
        if (PluginStore.STORE.equals(storeName)) return PluginStore.GUARD::equals;
        return "open_play".equals(storeName) ? "armed"::equals : key -> false;
    }

    /** Whether a backup's stores say nothing about this one, being older than it. */
    private static boolean olderThanStore(JSONObject storesObj, String storeName) {
        return STORES_NEWER_THAN_801.contains(storeName) && (storesObj == null || !storesObj.has(storeName));
    }

    private JSONObject buildPayload(boolean includePairingIdentity) throws JSONException {
        JSONObject root = new JSONObject();
        root.put("schemaVersion", PAYLOAD_SCHEMA_VERSION);
        root.put("appVersionName", BuildConfig.VERSION_NAME);
        root.put("exportedAtMs", System.currentTimeMillis());

        JSONObject sections = new JSONObject();
        sections.put("defaultPreferences", encodePreferences(
                PreferenceManager.getDefaultSharedPreferences(context), EXCLUDED_DEFAULT_KEYS::contains));

        JSONObject profileStores = new JSONObject();
        for (String storeName : PROFILE_STORES) {
            JSONObject encoded = encodePreferences(
                    context.getSharedPreferences(storeName, Context.MODE_PRIVATE), excludedKeys(storeName));
            if (encoded.length() > 0 || STORES_NEWER_THAN_801.contains(storeName)) {
                profileStores.put(storeName, encoded);
            }
        }
        sections.put("profileStores", profileStores);

        JSONObject touchStores = new JSONObject();
        for (String storeName : TOUCH_LAYOUT_STORES) {
            JSONObject encoded = encodePreferences(
                    context.getSharedPreferences(storeName, Context.MODE_PRIVATE), excludedKeys(storeName));
            if (encoded.length() > 0) {
                touchStores.put(storeName, encoded);
            }
        }
        sections.put("touchLayoutStores", touchStores);

        if (includePairingIdentity) {
            byte[] identityBytes = readFileBytes(new File(context.getFilesDir(), IDENTITY_FILE_NAME));
            if (identityBytes != null && identityBytes.length > 0) {
                sections.put("pairingIdentityB64", Base64.encodeToString(identityBytes, Base64.NO_WRAP));
            }
        }
        root.put("sections", sections);
        return root;
    }

    private JSONObject decryptPayload(String envelopeJson, char[] password)
            throws BackupCrypto.InvalidBackupFormatException, BackupCrypto.BackupDecryptionException {
        byte[] plaintext = BackupCrypto.decrypt(envelopeJson, password);
        try {
            String raw = new String(plaintext, StandardCharsets.UTF_8);
            JSONObject root = ImportedJson.object(raw);
            if (!Integer.valueOf(PAYLOAD_SCHEMA_VERSION).equals(root.opt("schemaVersion"))
                    || root.has(TouchPresetTransfer.SCHEMA)) {
                throw new BackupCrypto.InvalidBackupFormatException("Unsupported backup payload schema");
            }
            // Every v1 export includes these objects, even when empty. Absence would clear a store.
            JSONObject sections = root.getJSONObject("sections");
            sections.getJSONObject("defaultPreferences");
            sections.getJSONObject("profileStores");
            sections.getJSONObject("touchLayoutStores");
            checkStoredJson(sections);
            checkTypes(sections);
            return root;
        } catch (JSONException e) {
            throw new BackupCrypto.InvalidBackupFormatException("Decrypted backup payload is malformed", e);
        } finally {
            Arrays.fill(plaintext, (byte) 0);
        }
    }

    /** Many settings hold JSON of their own, which is only read once they are restored. */
    private static void checkStoredJson(Object value) throws JSONException {
        if (value instanceof String) {
            ImportedJson.checked((String) value);
        } else if (value instanceof JSONObject) {
            JSONObject object = (JSONObject) value;
            for (Iterator<String> keys = object.keys(); keys.hasNext(); ) checkStoredJson(object.get(keys.next()));
        } else if (value instanceof JSONArray) {
            JSONArray array = (JSONArray) value;
            for (int i = 0; i < array.length(); i++) checkStoredJson(array.get(i));
        }
    }

    /**
     * A setting restored with another type than the app reads it with throws where it is read, for some at every start.
     * Nothing of such a backup is applied.
     */
    private void checkTypes(JSONObject sections) throws JSONException, BackupCrypto.InvalidBackupFormatException {
        checkTypes(sections.getJSONObject("defaultPreferences"),
                PreferenceManager.getDefaultSharedPreferences(context), TYPES_READ_AT_START, null);
        List<String> stores = new ArrayList<>(PROFILE_STORES);
        stores.addAll(TOUCH_LAYOUT_STORES);
        for (String store : stores) {
            JSONObject entries = sections.getJSONObject(
                    PROFILE_STORES.contains(store) ? "profileStores" : "touchLayoutStores").optJSONObject(store);
            if (entries == null) continue;
            checkTypes(entries, context.getSharedPreferences(store, Context.MODE_PRIVATE),
                    Collections.emptyMap(), STORE_TYPES.get(store));
        }
    }

    private static void checkTypes(JSONObject entries, SharedPreferences local, Map<String, String> byKey,
                                   String ofStore) throws JSONException, BackupCrypto.InvalidBackupFormatException {
        Map<String, ?> stored = local.getAll();
        for (Iterator<String> keys = entries.keys(); keys.hasNext(); ) {
            String key = keys.next();
            JSONObject entry = entries.getJSONObject(key);
            String type = entry.getString("t");
            Object value = entry.opt("v");
            boolean fits;
            switch (type) {
                case "b":
                    fits = value instanceof Boolean;
                    break;
                case "i":
                    fits = value instanceof Integer;
                    break;
                case "l":
                    fits = value instanceof Integer || value instanceof Long;
                    break;
                case "f":
                    fits = value instanceof Number && Float.isFinite(((Number) value).floatValue());
                    break;
                case "s":
                    fits = value instanceof String;
                    break;
                case "ss":
                    fits = value instanceof JSONArray;
                    if (fits) {
                        JSONArray items = (JSONArray) value;
                        for (int i = 0; i < items.length(); i++) fits &= items.get(i) instanceof String;
                    }
                    break;
                default:
                    continue; // A type this version does not know is left out, as it always was.
            }
            String expected = byKey.containsKey(key) ? byKey.get(key) : ofStore;
            if (expected == null) {
                JSONObject here = encodeTypedValue(stored.get(key));
                if (here != null) expected = here.getString("t");
            }
            if (!fits || expected != null && !expected.equals(type)) {
                throw new BackupCrypto.InvalidBackupFormatException("Setting of the wrong type: " + key);
            }
        }
    }

    private BackupPreview diffPayloadAgainstLocal(JSONObject root) {
        int schema = root.optInt("schemaVersion", PAYLOAD_SCHEMA_VERSION);
        String version = root.optString("appVersionName", "");
        long exportedAt = root.optLong("exportedAtMs", 0L);
        JSONObject sections = root.optJSONObject("sections");
        if (sections == null) {
            sections = new JSONObject();
        }

        Map<String, Object> incomingDefaults = decodePreferences(sections.optJSONObject("defaultPreferences"));
        Map<String, Object> localDefaults = readLocalPrefsMap(
                PreferenceManager.getDefaultSharedPreferences(context), EXCLUDED_DEFAULT_KEYS);
        SectionDiff prefDiff = computeFlatDiff(localDefaults, incomingDefaults);

        Map<String, Object> incomingProfiles = flattenNamedStores(sections.optJSONObject("profileStores"), PROFILE_STORES);
        Map<String, Object> localProfiles = readNamedStoresFlat(PROFILE_STORES);
        JSONObject profileStores = sections.optJSONObject("profileStores");
        localProfiles.keySet().removeIf(key -> olderThanStore(profileStores, key.substring(0, key.indexOf('/'))));
        SectionDiff profileDiff = computeFlatDiff(localProfiles, incomingProfiles);

        Map<String, Object> incomingLayouts = flattenNamedStores(sections.optJSONObject("touchLayoutStores"), TOUCH_LAYOUT_STORES);
        Map<String, Object> localLayouts = readNamedStoresFlat(TOUCH_LAYOUT_STORES);
        SectionDiff layoutDiff = computeFlatDiff(localLayouts, incomingLayouts);

        String identityB64 = sections.optString("pairingIdentityB64", "");
        boolean hasIdentity = !identityB64.isEmpty();
        boolean identityChanges = false;
        if (hasIdentity) {
            byte[] localIdentity = readFileBytes(new File(context.getFilesDir(), IDENTITY_FILE_NAME));
            String localB64 = localIdentity == null ? "" : Base64.encodeToString(localIdentity, Base64.NO_WRAP);
            identityChanges = !identityB64.equals(localB64);
        }

        return new BackupPreview(schema, version, exportedAt, prefDiff, profileDiff, layoutDiff,
                hasIdentity, identityChanges);
    }

    private RestoreResult applyPayload(JSONObject root, boolean applyPairingIdentity)
            throws BackupCrypto.InvalidBackupFormatException, IOException {
        JSONObject sections = root.optJSONObject("sections");
        if (sections == null) {
            return new RestoreResult(0, 0, 0, false);
        }

        // Validate any opted-in pairing identity upfront so malformed bytes never half-apply
        // preferences or corrupt an existing identity.json.
        byte[] decodedIdentity = null;
        if (applyPairingIdentity) {
            String identityB64 = sections.optString("pairingIdentityB64", "");
            if (!identityB64.isEmpty()) {
                try {
                    decodedIdentity = Base64.decode(identityB64, Base64.DEFAULT);
                } catch (IllegalArgumentException e) {
                    throw new BackupCrypto.InvalidBackupFormatException("Malformed pairing identity encoding", e);
                }
                try {
                    validateIdentityJson(decodedIdentity);
                } catch (BackupCrypto.InvalidBackupFormatException e) {
                    Arrays.fill(decodedIdentity, (byte) 0);
                    throw e;
                }
            }
        }

        try {
            Map<String, Object> incomingDefaults = decodePreferences(sections.optJSONObject("defaultPreferences"));
            int prefCount = applyPreferenceMap(
                    PreferenceManager.getDefaultSharedPreferences(context), incomingDefaults, EXCLUDED_DEFAULT_KEYS::contains);
            // Its Low latency may be the old default, like that of any install from before 8.1.3.
            if (SemVer.isNewer("8.1.3", root.optString("appVersionName"))) BalancedPacingNotice.askAgain(context);
            PreferenceConfiguration.keepPacingOfSettings(context);

            int profileCount = applyNamedStores(sections.optJSONObject("profileStores"), PROFILE_STORES);
            int layoutCount = applyNamedStores(sections.optJSONObject("touchLayoutStores"), TOUCH_LAYOUT_STORES);

            boolean identityRestored = false;
            if (decodedIdentity != null) {
                try {
                    writeFileBytesAtomic(new File(context.getFilesDir(), IDENTITY_FILE_NAME), decodedIdentity);
                } catch (IOException e) {
                    throw new SettingsNotSavedException(e);
                }
                identityRestored = true;
            }
            return new RestoreResult(prefCount, profileCount, layoutCount, identityRestored);
        } finally {
            if (decodedIdentity != null) {
                Arrays.fill(decodedIdentity, (byte) 0);
            }
        }
    }

    private static void validateIdentityJson(byte[] bytes) throws BackupCrypto.InvalidBackupFormatException {
        if (bytes == null || bytes.length == 0) {
            throw new BackupCrypto.InvalidBackupFormatException("Pairing identity payload is empty");
        }
        try {
            String json = StandardCharsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(bytes))
                    .toString();
            ImportedJson.object(json);
        } catch (CharacterCodingException | JSONException e) {
            throw new BackupCrypto.InvalidBackupFormatException("Pairing identity payload is not valid JSON", e);
        }
    }

    private Map<String, Object> readNamedStoresFlat(List<String> storeNames) {
        Map<String, Object> flat = new LinkedHashMap<>();
        for (String storeName : storeNames) {
            SharedPreferences prefs = context.getSharedPreferences(storeName, Context.MODE_PRIVATE);
            Predicate<String> excluded = excludedKeys(storeName);
            for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
                if (excluded.test(entry.getKey())) {
                    continue;
                }
                flat.put(storeName + "/" + entry.getKey(), normalizePrefValue(entry.getValue()));
            }
        }
        return flat;
    }

    private static Map<String, Object> flattenNamedStores(JSONObject storesObj, List<String> allowedStores) {
        Map<String, Object> flat = new LinkedHashMap<>();
        if (storesObj == null) {
            return flat;
        }
        for (String storeName : allowedStores) {
            JSONObject entries = storesObj.optJSONObject(storeName);
            if (entries == null) {
                continue;
            }
            for (Map.Entry<String, Object> entry : decodePreferences(entries).entrySet()) {
                flat.put(storeName + "/" + entry.getKey(), entry.getValue());
            }
        }
        return flat;
    }

    private int applyNamedStores(JSONObject storesObj, List<String> allowedStores) throws IOException {
        int total = 0;
        for (String storeName : allowedStores) {
            if (olderThanStore(storesObj, storeName)) {
                continue;
            }
            SharedPreferences prefs = context.getSharedPreferences(storeName, Context.MODE_PRIVATE);
            JSONObject entries = storesObj != null ? storesObj.optJSONObject(storeName) : null;
            Map<String, Object> decoded = decodePreferences(entries);
            total += applyPreferenceMap(prefs, decoded, excludedKeys(storeName));
        }
        return total;
    }

    private static Map<String, Object> readLocalPrefsMap(SharedPreferences prefs, Set<String> excluded) {
        Map<String, Object> result = new LinkedHashMap<>();
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            if (!excluded.contains(entry.getKey())) {
                result.put(entry.getKey(), normalizePrefValue(entry.getValue()));
            }
        }
        return result;
    }

    static SectionDiff computeFlatDiff(Map<String, Object> local, Map<String, Object> incoming) {
        int added = 0;
        int changed = 0;
        int unchanged = 0;
        int removed = 0;
        List<String> changedKeys = new ArrayList<>();

        TreeSet<String> allKeys = new TreeSet<>();
        allKeys.addAll(local.keySet());
        allKeys.addAll(incoming.keySet());
        for (String key : allKeys) {
            boolean inLocal = local.containsKey(key);
            boolean inIncoming = incoming.containsKey(key);
            if (!inLocal && inIncoming) {
                added++;
                changedKeys.add("+ " + key);
            } else if (inLocal && !inIncoming) {
                removed++;
                changedKeys.add("- " + key);
            } else if (!Objects.equals(local.get(key), incoming.get(key))) {
                changed++;
                changedKeys.add("~ " + key);
            } else {
                unchanged++;
            }
        }
        return new SectionDiff(incoming.size(), added, changed, unchanged, removed, changedKeys);
    }

    private static JSONObject encodePreferences(SharedPreferences prefs, Predicate<String> excluded) throws JSONException {
        JSONObject out = new JSONObject();
        Map<String, ?> all = prefs.getAll();
        for (String key : new TreeSet<>(all.keySet())) {
            if (excluded.test(key)) {
                continue;
            }
            Object val = all.get(key);
            JSONObject typed = encodeTypedValue(val);
            if (typed != null) {
                out.put(key, typed);
            }
        }
        return out;
    }

    private static JSONObject encodeTypedValue(Object val) throws JSONException {
        if (val == null) {
            return null;
        }
        JSONObject obj = new JSONObject();
        if (val instanceof Boolean) {
            obj.put("t", "b").put("v", val);
        } else if (val instanceof Integer) {
            obj.put("t", "i").put("v", val);
        } else if (val instanceof Long) {
            obj.put("t", "l").put("v", val);
        } else if (val instanceof Float) {
            obj.put("t", "f").put("v", ((Float) val).doubleValue());
        } else if (val instanceof String) {
            obj.put("t", "s").put("v", val);
        } else if (val instanceof Set) {
            JSONArray arr = new JSONArray();
            TreeSet<String> sorted = new TreeSet<>();
            for (Object item : (Set<?>) val) {
                if (item instanceof String) {
                    sorted.add((String) item);
                }
            }
            for (String item : sorted) {
                arr.put(item);
            }
            obj.put("t", "ss").put("v", arr);
        } else {
            return null;
        }
        return obj;
    }

    private static Map<String, Object> decodePreferences(JSONObject obj) {
        Map<String, Object> map = new LinkedHashMap<>();
        if (obj == null) {
            return map;
        }
        Iterator<String> it = obj.keys();
        while (it.hasNext()) {
            String key = it.next();
            JSONObject entry = obj.optJSONObject(key);
            if (entry == null) {
                continue;
            }
            String type = entry.optString("t", "");
            switch (type) {
                case "b":
                    map.put(key, entry.optBoolean("v"));
                    break;
                case "i":
                    map.put(key, entry.optInt("v"));
                    break;
                case "l":
                    map.put(key, entry.optLong("v"));
                    break;
                case "f":
                    map.put(key, (float) entry.optDouble("v"));
                    break;
                case "s":
                    map.put(key, entry.optString("v", ""));
                    break;
                case "ss":
                    JSONArray arr = entry.optJSONArray("v");
                    Set<String> set = new HashSet<>();
                    if (arr != null) {
                        for (int i = 0; i < arr.length(); i++) {
                            set.add(arr.optString(i, ""));
                        }
                    }
                    map.put(key, set);
                    break;
                default:
                    break;
            }
        }
        return map;
    }

    @SuppressWarnings("unchecked")
    private static int applyPreferenceMap(SharedPreferences prefs, Map<String, Object> incoming,
                                          Predicate<String> preservedKeys) throws IOException {
        SharedPreferences.Editor editor = prefs.edit().clear();
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            if (preservedKeys.test(entry.getKey())) putPrefValue(editor, entry.getKey(), entry.getValue());
        }
        int count = 0;
        for (Map.Entry<String, Object> entry : incoming.entrySet()) {
            if (preservedKeys.test(entry.getKey())) {
                continue;
            }
            if (putPrefValue(editor, entry.getKey(), entry.getValue())) {
                count++;
            }
        }
        if (!editor.commit()) throw new SettingsNotSavedException(null);
        return count;
    }

    @SuppressWarnings("unchecked")
    private static boolean putPrefValue(SharedPreferences.Editor editor, String key, Object val) {
        if (val instanceof Boolean) {
            editor.putBoolean(key, (Boolean) val);
            return true;
        } else if (val instanceof Integer) {
            editor.putInt(key, (Integer) val);
            return true;
        } else if (val instanceof Long) {
            editor.putLong(key, (Long) val);
            return true;
        } else if (val instanceof Float) {
            editor.putFloat(key, (Float) val);
            return true;
        } else if (val instanceof String) {
            editor.putString(key, (String) val);
            return true;
        } else if (val instanceof Set) {
            editor.putStringSet(key, new HashSet<>((Set<String>) val));
            return true;
        }
        return false;
    }

    private static Object normalizePrefValue(Object val) {
        if (val instanceof Set) {
            Set<String> copy = new HashSet<>();
            for (Object item : (Set<?>) val) {
                if (item instanceof String) {
                    copy.add((String) item);
                }
            }
            return copy;
        }
        return val;
    }

    private static byte[] readFileBytes(File file) {
        if (file == null || !file.isFile()) {
            return null;
        }
        try (FileInputStream in = new FileInputStream(file);
             ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int n;
            while ((n = in.read(buf)) >= 0) {
                out.write(buf, 0, n);
            }
            return out.toByteArray();
        } catch (IOException e) {
            return null;
        }
    }

    private static void writeFileBytesAtomic(File target, byte[] bytes) throws IOException {
        File parent = target.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
            throw new IOException("Could not create parent directory: " + parent);
        }
        File temp = File.createTempFile(".identity-", ".tmp", parent);
        try {
            try (FileOutputStream out = new FileOutputStream(temp)) {
                out.write(bytes);
                out.flush();
                out.getFD().sync();
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                moveReplacing(temp, target);
            } else if (!temp.renameTo(target)) {
                if (target.exists() && !target.delete()) {
                    throw new IOException("Failed to replace " + target);
                }
                if (!temp.renameTo(target)) {
                    throw new IOException("Failed to rename " + temp + " to " + target);
                }
            }
        } finally {
            if (temp.exists() && !temp.delete()) {
                temp.deleteOnExit();
            }
        }
    }

    @TargetApi(Build.VERSION_CODES.O)
    private static void moveReplacing(File source, File target) throws IOException {
        try {
            java.nio.file.Files.move(source.toPath(), target.toPath(),
                    java.nio.file.StandardCopyOption.REPLACE_EXISTING,
                    java.nio.file.StandardCopyOption.ATOMIC_MOVE);
        } catch (IOException atomicUnsupported) {
            java.nio.file.Files.move(source.toPath(), target.toPath(),
                    java.nio.file.StandardCopyOption.REPLACE_EXISTING);
        }
    }
}
