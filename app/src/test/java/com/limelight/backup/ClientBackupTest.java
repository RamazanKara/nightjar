/**
 * Unit and Robolectric tests for AES-256-GCM encrypted backup round-trip, wrong-password
 * rejection, tamper detection, pre-apply diff preview, pairing-key opt-in isolation, and
 * SAF revoked-permission handling.
 */
package com.limelight.backup;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.SharedPreferences;
import android.net.Uri;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.preferences.StreamProfiles;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.ui.PluginStore;
import com.limelight.binding.input.pad.PadCustomButton;
import com.limelight.binding.input.pad.PadLayout;
import com.limelight.binding.input.pad.PadPictures;
import com.limelight.binding.input.GamepadStickCalibration;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONException;
import org.json.JSONObject;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class ClientBackupTest {
    private static final int FAST_TEST_ITERATIONS = BackupCrypto.MIN_ITERATIONS;
    private Context context;
    private ClientBackupManager manager;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        manager = new ClientBackupManager(context);
        clearAllStores();
    }

    @After
    public void tearDown() {
        clearAllStores();
    }

    @Test
    public void gameProfileDoesNotTravelWithGameSettings() throws Exception {
        String id = StreamProfiles.create(context, "Couch", new HostStreamProfile());
        AppStreamSettings.chooseProfile(context, "pc", "game", 7, "Game", id);
        char[] password = "test-backup".toCharArray();
        String backup = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        manager.restoreEncrypted(backup, password, false);
        assertEquals(id, AppStreamSettings.profile(context, "pc", "game", null, 7));
        StreamProfiles.rename(context, id, "Room");
        assertEquals(id, AppStreamSettings.profile(context, "pc", "game", null, 7));
        manager.restoreEncrypted(backup, password, false);
        assertNull(AppStreamSettings.profile(context, "pc", "game", null, 7));
        clearAllStores();
        manager.restoreEncrypted(backup, password, false);
        assertNull(AppStreamSettings.profile(context, "pc", "game", null, 7));
    }

    @Test
    public void pluginChoiceTravelsWithoutTrialOrGuard() throws Exception {
        JSONObject state = new JSONObject().put("saved", new JSONObject().put("id", "ledger"))
                .put("guard", new JSONObject().put("failures", 1)).put("trial", new JSONObject());
        assertTrue(PluginStore.write(context, state));
        SharedPreferences view = context.getSharedPreferences(PluginStore.VIEW_PREFIX + "ledger", 0);
        assertTrue(view.edit().putString("home_view_layout", "rows").putString("home_view_sort", "playtime").commit());
        char[] password = "test-backup".toCharArray();
        String backup = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        clearAllStores();
        assertTrue(context.getSharedPreferences("NightjarView.ledger", 0).edit().clear().commit());
        assertTrue(view.getAll().isEmpty());
        manager.restoreEncrypted(backup, password, false);
        JSONObject restored = PluginStore.read(context);
        assertEquals("ledger", restored.getJSONObject("saved").getString("id"));
        assertEquals("rows", view.getString("home_view_layout", null));
        assertEquals("playtime", view.getString("home_view_sort", null));
        assertEquals(0, restored.getJSONObject("guard").length());
        assertFalse(restored.has("trial"));
    }

    @Test
    public void pluginChoiceStaysLocalOnFolderSync() throws Exception {
        AtomicReference<String> written = new AtomicReference<>();
        ClientBackupManager sync = new ClientBackupManager(context, null, (uri, encrypted) -> {
            written.set(encrypted);
            return uri;
        }, FAST_TEST_ITERATIONS);
        sync.saveBackupFolder(Uri.parse("content://com.android.externalstorage.documents/tree/primary%3ABackup"));
        SharedPreferences view = context.getSharedPreferences(PluginStore.VIEW_PREFIX + "ledger", 0);
        assertTrue(view.edit().putString("home_view_layout", "rows").putString("home_view_sort", "playtime").commit());
        char[] password = "test-sync".toCharArray();
        assertTrue(PluginStore.write(context, new JSONObject().put("saved", new JSONObject().put("id", "ledger"))
                .put("guard", new JSONObject())));
        sync.syncBackupToConfiguredFolder(password, false);
        assertTrue(context.getSharedPreferences(PluginStore.STORE, 0).edit().clear().commit());
        assertTrue(view.edit().putString("home_view_layout", "grid").commit());
        sync.restoreEncrypted(written.get(), password, false);
        assertEquals("grid", view.getString("home_view_layout", null));
        assertEquals(0, PluginStore.read(context).getJSONObject("saved").length());
    }

    private void clearAllStores() {
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        for (String store : ClientBackupManager.PROFILE_STORES) {
            context.getSharedPreferences(store, Context.MODE_PRIVATE).edit().clear().commit();
        }
        for (String store : ClientBackupManager.TOUCH_LAYOUT_STORES) {
            context.getSharedPreferences(store, Context.MODE_PRIVATE).edit().clear().commit();
        }
        context.getSharedPreferences(ClientBackupManager.SYNC_PREFS, Context.MODE_PRIVATE).edit().clear().commit();
        File idFile = new File(context.getFilesDir(), "identity.json");
        if (idFile.exists()) {
            //noinspection ResultOfMethodCallIgnored
            idFile.delete();
        }
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void fullBackupRestoresButtonPictureAlongsideLayout() throws Exception {
        SharedPreferences store = context.getSharedPreferences("osc_modern", Context.MODE_PRIVATE);
        android.graphics.Bitmap image = android.graphics.Bitmap.createBitmap(96, 96, android.graphics.Bitmap.Config.ARGB_8888);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        image.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, bytes);
        String encoded = Base64.getEncoder().encodeToString(bytes.toByteArray());
        PadCustomButton button = new PadCustomButton("fire");
        button.setPicture(PadPictures.id(encoded));
        PadLayout layout = new PadLayout();
        layout.addCustomButton(button);
        String key = PadPictures.PREFIX + button.pictureId();
        store.edit().putString(key, encoded).putString("layout", layout.serialize()).commit();
        char[] password = "test-backup".toCharArray();
        String encrypted = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        store.edit().clear().commit();
        manager.restoreEncrypted(encrypted, password, false);
        String id = PadLayout.parse(store.getString("layout", null)).customButton("fire").pictureId();
        assertNotNull(PadPictures.decode(id, store.getString(key, null)));
    }

    @Test
    public void manualBackupLeavesTheWakeRelaySecretAndOptInOut() throws Exception {
        String secret = "ab".repeat(32);
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean("checkbox_wake_relay", true).commit();
        File relay = new File(context.getFilesDir(), "wake-relay/wake-relay.json");
        Files.createDirectories(relay.getParentFile().toPath());
        Files.write(relay.toPath(),
                ("{\"hosts\":[{\"host\":\"pc\",\"name\":\"Desk\",\"assignment\":{\"secret\":\""
                        + secret + "\"}}]}").getBytes(StandardCharsets.UTF_8));
        try {
            String encrypted = manager.exportEncrypted("backup-pass".toCharArray(), true, FAST_TEST_ITERATIONS);
            String payload = new String(BackupCrypto.decrypt(encrypted,
                    "backup-pass".toCharArray()), StandardCharsets.UTF_8);
            assertFalse("relay opt-in stays on this TV", payload.contains("checkbox_wake_relay"));
            assertFalse("wake-relay.json is never in the manual backup", payload.contains("wake-relay"));
            assertFalse("relay assignment secrets never reach a backup", payload.contains(secret));
        } finally {
            //noinspection ResultOfMethodCallIgnored
            relay.delete();
        }
    }

    @Test
    public void cryptoRoundTripUsesRandomSaltAndIvAndHidesPlaintext() throws Exception {
        byte[] secret = "{\"hello\":\"super-secret-value\"}".getBytes(StandardCharsets.UTF_8);
        String env1 = BackupCrypto.encrypt(secret, "Passphrase123!".toCharArray(), FAST_TEST_ITERATIONS);
        String env2 = BackupCrypto.encrypt(secret, "Passphrase123!".toCharArray(), FAST_TEST_ITERATIONS);

        assertTrue(BackupCrypto.isEncryptedEnvelope(env1));
        assertFalse("Encrypted output must never contain plaintext", env1.contains("super-secret-value"));
        assertFalse("Encrypted output must never contain password", env1.contains("Passphrase123!"));

        JSONObject j1 = new JSONObject(env1);
        JSONObject j2 = new JSONObject(env2);
        assertNotEquals("Random salt must differ per encryption", j1.getString("salt"), j2.getString("salt"));
        assertNotEquals("Random IV must differ per encryption", j1.getString("iv"), j2.getString("iv"));

        byte[] decrypted = BackupCrypto.decrypt(env1, "Passphrase123!".toCharArray());
        assertArrayEquals(secret, decrypted);
    }

    /** The desktop's {@code nightjar_core::backup} opens and writes the same text. */
    @Test
    public void cryptoOpensTheEnvelopeTheDesktopWrites() throws Exception {
        String envelope = "{\"format\":\"nightjar-backup-v1\",\"version\":1,\"kdf\":\"PBKDF2-HMAC-SHA256\",\"iterations\":10000,\"cipher\":\"AES-256-GCM\""
                + ",\"salt\":\"AAECAwQFBgcICQoLDA0ODw==\",\"iv\":\"ZGVmZ2hpamtsbW5v\""
                + ",\"ciphertext\":\"1HknOsYar5Q4eN3HZnQFrktrpATW8WUSC+d5cfGFk7ut7CUPWInqDT/laarkAPzLdQ==\"}";
        assertEquals("{\"schemaVersion\":1,\"sections\":{}}",
                new String(BackupCrypto.decrypt(envelope, "K\u00e4se 7".toCharArray()), StandardCharsets.UTF_8));
    }

    @Test
    public void cryptoRejectsWrongPasswordAndTamperedEnvelope() throws Exception {
        byte[] payload = "sensitive-client-state".getBytes(StandardCharsets.UTF_8);
        String envelope = BackupCrypto.encrypt(payload, "correct-horse".toCharArray(), FAST_TEST_ITERATIONS);

        // Wrong password must throw BackupDecryptionException.
        try {
            BackupCrypto.decrypt(envelope, "wrong-battery".toCharArray());
            fail("Expected BackupDecryptionException for wrong password");
        } catch (BackupCrypto.BackupDecryptionException expected) {
            // Expected
        }

        // Flip a byte in ciphertext -> GCM tag verification must fail.
        JSONObject tamperedCipher = new JSONObject(envelope);
        byte[] ct = Base64.getDecoder().decode(tamperedCipher.getString("ciphertext"));
        ct[0] ^= 0x01;
        tamperedCipher.put("ciphertext", Base64.getEncoder().encodeToString(ct));
        try {
            BackupCrypto.decrypt(tamperedCipher.toString(), "correct-horse".toCharArray());
            fail("Expected BackupDecryptionException for tampered ciphertext");
        } catch (BackupCrypto.BackupDecryptionException expected) {
            // Expected
        }

        // Tamper header iterations (bound via GCM AAD) -> must fail authentication.
        JSONObject tamperedHeader = new JSONObject(envelope);
        tamperedHeader.put("iterations", FAST_TEST_ITERATIONS + 1);
        try {
            BackupCrypto.decrypt(tamperedHeader.toString(), "correct-horse".toCharArray());
            fail("Expected BackupDecryptionException for tampered AAD header");
        } catch (BackupCrypto.BackupDecryptionException expected) {
            // Expected
        }

        // Unsupported version -> InvalidBackupFormatException.
        JSONObject badVersion = new JSONObject(envelope);
        badVersion.put("version", 99);
        try {
            BackupCrypto.decrypt(badVersion.toString(), "correct-horse".toCharArray());
            fail("Expected InvalidBackupFormatException for unknown version");
        } catch (BackupCrypto.InvalidBackupFormatException expected) {
            // Expected
        }
    }

    @Test
    public void controllerCombosStayOnThisDevice() throws Exception {
        String key = com.limelight.binding.input.PadShortcuts.PREF;
        String buttonKey = com.limelight.binding.input.PadCombos.PREF;
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit()
                .putString(key, "theirs")
                .putString(buttonKey, "{\"version\":1,\"data\":[]}")
                .putString("video_format", "av1")
                .commit();
        String encrypted = manager.exportEncrypted("backup-pass".toCharArray(), false, FAST_TEST_ITERATIONS);
        String payload = new String(BackupCrypto.decrypt(encrypted, "backup-pass".toCharArray()), StandardCharsets.UTF_8);
        assertTrue(payload.contains("video_format"));
        assertFalse(payload.contains(key));
        assertFalse(payload.contains(buttonKey));
    }

    @Test
    public void fullClientBackupPreviewAndRestoreRoundTrip() throws Exception {
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        Set<String> stringSet = new HashSet<>(Arrays.asList("alpha", "beta"));
        defaults.edit()
                .putBoolean("checkbox_enable_hdr", true)
                .putInt("seekbar_bitrate_kbps", 55000)
                .putLong("custom_long", 9876543210L)
                .putFloat("custom_float", 1.5f)
                .putString("video_format", "av1")
                .putStringSet("custom_set", stringSet)
                .commit();

        context.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).edit()
                .putString("pc-1", "v2;bitrate=80000")
                .commit();
        context.getSharedPreferences("GameTouchLayouts", Context.MODE_PRIVATE).edit()
                .putString("default", "{\"version\":1,\"buttons\":[{\"id\":1}]}")
                .commit();

        // Write a mock private TLS pairing identity and verify it is NOT exported by default.
        File identityFile = new File(context.getFilesDir(), "identity.json");
        try (FileOutputStream fos = new FileOutputStream(identityFile)) {
            fos.write("{\"private_key\":\"do-not-leak\"}".getBytes(StandardCharsets.UTF_8));
        }

        String encrypted = manager.exportEncrypted("backup-pass".toCharArray(), false, FAST_TEST_ITERATIONS);

        // Mutate local state so preview has added, changed, unchanged, and removed entries.
        defaults.edit()
                .putBoolean("checkbox_enable_hdr", false) // changed
                .putInt("seekbar_bitrate_kbps", 55000)    // unchanged
                .remove("video_format")                   // added by backup
                .putString("local_only_key", "extra")     // removed by backup
                .commit();
        context.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).edit().clear().commit();
        context.getSharedPreferences("GameTouchLayouts", Context.MODE_PRIVATE).edit().clear().commit();

        // Pre-apply preview must NOT mutate local state.
        ClientBackupManager.BackupPreview preview = manager.previewEncrypted(encrypted, "backup-pass".toCharArray());
        assertFalse("Private TLS identity must be excluded by default", preview.includesPairingIdentity);
        assertEquals(6, preview.preferences.incomingCount);
        assertEquals(1, preview.preferences.added);
        assertEquals(1, preview.preferences.changed);
        assertEquals(1, preview.preferences.removed);
        assertEquals(1, preview.profiles.added);
        assertEquals(1, preview.touchLayouts.added);
        assertFalse("Preview must be non-destructive", defaults.getBoolean("checkbox_enable_hdr", false));

        // Now apply restore and verify every typed preference, profile, and touch layout.
        ClientBackupManager.RestoreResult result = manager.restoreEncrypted(encrypted, "backup-pass".toCharArray(), false);
        assertEquals(6, result.preferencesApplied);
        assertEquals(1, result.profilesApplied);
        assertEquals(1, result.touchLayoutsApplied);
        assertFalse(result.pairingIdentityRestored);

        assertTrue(defaults.getBoolean("checkbox_enable_hdr", false));
        assertEquals(55000, defaults.getInt("seekbar_bitrate_kbps", 0));
        assertEquals(9876543210L, defaults.getLong("custom_long", 0L));
        assertEquals(1.5f, defaults.getFloat("custom_float", 0f), 0.0001f);
        assertEquals("av1", defaults.getString("video_format", null));
        assertEquals(stringSet, defaults.getStringSet("custom_set", null));
        assertNull(defaults.getString("local_only_key", null));
        assertEquals("v2;bitrate=80000",
                context.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).getString("pc-1", null));
        assertEquals("{\"version\":1,\"buttons\":[{\"id\":1}]}",
                context.getSharedPreferences("GameTouchLayouts", Context.MODE_PRIVATE).getString("default", null));
    }

    @Test
    public void pairingIdentityRequiresExplicitOptInOnExportAndRestore() throws Exception {
        File identityFile = new File(context.getFilesDir(), "identity.json");
        byte[] original = "{\"uid\":\"abc\",\"key\":\"secret\"}".getBytes(StandardCharsets.UTF_8);
        Files.write(identityFile.toPath(), original);

        String encrypted = manager.exportEncrypted("optin-pass".toCharArray(), true, FAST_TEST_ITERATIONS);
        // Replace local identity to test restore opt-in gate.
        byte[] replacement = "{\"uid\":\"other\",\"key\":\"other\"}".getBytes(StandardCharsets.UTF_8);
        Files.write(identityFile.toPath(), replacement);

        ClientBackupManager.BackupPreview preview = manager.previewEncrypted(encrypted, "optin-pass".toCharArray());
        assertTrue(preview.includesPairingIdentity);
        assertTrue(preview.pairingIdentityChanges);

        // Restoring with applyPairingIdentity=false keeps current local identity intact.
        ClientBackupManager.RestoreResult noKeyRes = manager.restoreEncrypted(encrypted, "optin-pass".toCharArray(), false);
        assertFalse(noKeyRes.pairingIdentityRestored);
        assertArrayEquals(replacement, Files.readAllBytes(identityFile.toPath()));

        // Restoring with applyPairingIdentity=true restores the identity.
        ClientBackupManager.RestoreResult withKeyRes = manager.restoreEncrypted(encrypted, "optin-pass".toCharArray(), true);
        assertTrue(withKeyRes.pairingIdentityRestored);
        assertArrayEquals(original, Files.readAllBytes(identityFile.toPath()));
    }

    @Test
    public void safFolderDetectsRevokedPermissionsGracefully() {
        Uri treeUri = Uri.parse("content://com.android.externalstorage.documents/tree/primary%3ABackups");
        manager.saveBackupFolder(treeUri);

        // Immediately after saving, the persisted grant is active.
        ClientBackupManager.FolderSyncState active = manager.getFolderSyncState();
        assertTrue(active.isConfigured());
        assertFalse(active.isPermissionRevoked());

        // Simulate the user or OS revoking the SAF folder permission.
        context.getContentResolver().releasePersistableUriPermission(
                treeUri,
                android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
                        | android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION);

        ClientBackupManager.FolderSyncState revoked = manager.getFolderSyncState();
        assertTrue(revoked.isConfigured());
        assertTrue(revoked.isPermissionRevoked());

        try {
            manager.syncBackupToConfiguredFolder("pass".toCharArray(), false);
            fail("Expected FolderPermissionRevokedException when SAF grant is missing/revoked");
        } catch (ClientBackupManager.FolderPermissionRevokedException expected) {
            // Expected
        } catch (Exception other) {
            fail("Unexpected exception type: " + other);
        }

        try {
            manager.readBackupFromConfiguredFolder();
            fail("Expected FolderPermissionRevokedException on folder read");
        } catch (ClientBackupManager.FolderPermissionRevokedException expected) {
            // Expected
        } catch (Exception other) {
            fail("Unexpected exception type: " + other);
        }

        manager.clearBackupFolder();
        assertFalse(manager.getFolderSyncState().isConfigured());
    }

    @Test
    public void restoreReportsAStoreThatCouldNotBeSaved() throws Exception {
        char[] password = "correct horse".toCharArray();
        String backup = new ClientBackupManager(context).exportEncrypted(password, false, BackupCrypto.MIN_ITERATIONS);
        Context fullDisk = new ContextWrapper(context) {
            @Override
            public Context getApplicationContext() {
                return this;
            }

            @Override
            public SharedPreferences getSharedPreferences(String name, int mode) {
                SharedPreferences real = super.getSharedPreferences(name, mode);
                if (!"osc_modern".equals(name)) return real;
                return (SharedPreferences) Proxy.newProxyInstance(getClass().getClassLoader(),
                        new Class<?>[]{SharedPreferences.class}, (proxy, method, args) ->
                                method.getName().equals("edit") ? failingEditor() : method.invoke(real, args));
            }
        };
        Exception error = assertThrows(ClientBackupManager.SettingsNotSavedException.class,
                () -> new ClientBackupManager(fullDisk).restoreEncrypted(backup, password, false));
        assertEquals("The file and password were fine", R.string.backup_restore_not_saved,
                BackupSyncActivity.applyError(error));
        assertEquals(R.string.backup_restore_failed_generic, BackupSyncActivity.applyError(new IOException()));
    }

    @Test
    public void restoreReportsPairingKeysThatCouldNotBeSaved() throws Exception {
        char[] password = "correct horse".toCharArray();
        File identityFile = new File(context.getFilesDir(), "identity.json");
        Files.write(identityFile.toPath(), "{\"uid\":\"abc\",\"key\":\"secret\"}".getBytes(StandardCharsets.UTF_8));
        String backup = new ClientBackupManager(context).exportEncrypted(password, true, BackupCrypto.MIN_ITERATIONS);
        Context fullDisk = new ContextWrapper(context) {
            @Override
            public Context getApplicationContext() {
                return this;
            }

            @Override
            public File getFilesDir() {
                return new File(identityFile, "a file is no folder");
            }
        };
        Exception error = assertThrows(ClientBackupManager.SettingsNotSavedException.class,
                () -> new ClientBackupManager(fullDisk).restoreEncrypted(backup, password, true));
        assertEquals(R.string.backup_restore_not_saved, BackupSyncActivity.applyError(error));
    }

    private SharedPreferences.Editor failingEditor() {
        return (SharedPreferences.Editor) Proxy.newProxyInstance(getClass().getClassLoader(),
                new Class<?>[]{SharedPreferences.Editor.class},
                (editor, method, args) -> method.getName().equals("commit") ? false : editor);
    }

    /** The default changed with 8.1.3: what a backup doesn't say is Low latency, also before anything reads it. */
    @Test
    public void aBackupWithoutAFramePacingRestoresLowLatency() throws Exception {
        char[] password = "pass".toCharArray();
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        String[][] storedAndRestored = {{null, "latency"}, {"latency", "latency"}, {"balanced", "balanced"},
                {"smoothness", "smoothness"}, {"ultra", "ultra"}};
        for (String[] pacing : storedAndRestored) {
            SharedPreferences.Editor old = prefs.edit().clear().putString("video_format", "hevc")
                    .putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, PreferenceConfiguration.PROFILE_NATIVE_VERSION);
            if (pacing[0] != null) old.putString("frame_pacing", pacing[0]);
            old.commit();
            String backup = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
            prefs.edit().clear().putString("frame_pacing", "balanced").commit();
            manager.restoreEncrypted(backup, password, false);
            assertEquals(pacing[1], prefs.getString("frame_pacing", null));
            PreferenceManager.setDefaultValues(context, R.xml.preferences, true);
            PreferenceConfiguration.readPreferences(context);
            assertEquals("read by the first screen", pacing[1], prefs.getString("frame_pacing", null));
        }
        // From before the native defaults, whose migration replaced any pacing.
        prefs.edit().clear().putString("video_format", "hevc").putString("frame_pacing", "smoothness").commit();
        String backup = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        manager.restoreEncrypted(backup, password, false);
        PreferenceConfiguration.readPreferences(context);
        assertEquals("latency", prefs.getString("frame_pacing", null));
    }

    /** Low latency from 8.1.2 may be its default, on a new install too; one from 8.1.3 is a choice. */
    @Test
    public void onlyABackupFromBeforeBalancedAsksAboutThePacing() throws Exception {
        char[] password = "pass".toCharArray();
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        SharedPreferences notice = context.getSharedPreferences("balanced_pacing_notice", Context.MODE_PRIVATE);
        prefs.edit().clear().putString("frame_pacing", "latency")
                .putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, PreferenceConfiguration.PROFILE_NATIVE_VERSION).commit();
        JSONObject root = new JSONObject(new String(BackupCrypto.decrypt(
                manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS), password), StandardCharsets.UTF_8));
        for (String version : new String[] {"8.1.2", "8.1.3", "8.2.0"}) {
            root.put("appVersionName", version);
            String backup = BackupCrypto.encrypt(root.toString().getBytes(StandardCharsets.UTF_8), password, FAST_TEST_ITERATIONS);
            notice.edit().putBoolean("done", true).commit();
            manager.restoreEncrypted(backup, password, false);
            assertEquals(version, !"8.1.2".equals(version), notice.getBoolean("done", false));
            assertEquals("latency", prefs.getString("frame_pacing", null));
        }
    }

    @Test
    public void incompleteSectionsCannotClearSettings() throws Exception {
        char[] password = "pass".toCharArray();
        String full = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        JSONObject root = new JSONObject(new String(BackupCrypto.decrypt(full, password), StandardCharsets.UTF_8));
        JSONObject sections = root.getJSONObject("sections");
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putString("video_format", "hevc").commit();
        for (String section : new String[]{"defaultPreferences", "profileStores", "touchLayoutStores"}) {
            Object value = sections.remove(section);
            String file = BackupCrypto.encrypt(root.toString().getBytes(StandardCharsets.UTF_8),
                    password, FAST_TEST_ITERATIONS);
            assertThrows(BackupCrypto.InvalidBackupFormatException.class,
                    () -> manager.restoreEncrypted(file, password, false));
            assertEquals("hevc", defaults.getString("video_format", null));
            sections.put(section, value);
        }
    }

    @Test
    public void aSettingOfDeeplyNestedJsonIsRefusedBeforeItIsStored() throws Exception {
        char[] password = "pass".toCharArray();
        String full = manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS);
        JSONObject root = new JSONObject(new String(BackupCrypto.decrypt(full, password), StandardCharsets.UTF_8));
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putString("video_format", "hevc").commit();
        for (int depth : new int[]{300, 100}) {
            String nested = "[".repeat(depth) + "]".repeat(depth);
            root.getJSONObject("sections").getJSONObject("defaultPreferences")
                    .put("video_format", new JSONObject().put("t", "s").put("v", nested));
            String file = BackupCrypto.encrypt(root.toString().getBytes(StandardCharsets.UTF_8),
                    password, FAST_TEST_ITERATIONS);
            if (depth == 300) {
                assertThrows(BackupCrypto.InvalidBackupFormatException.class,
                        () -> manager.restoreEncrypted(file, password, false));
                assertEquals("hevc", defaults.getString("video_format", null));
            } else {
                manager.restoreEncrypted(file, password, false);
                assertEquals(nested, defaults.getString("video_format", null));
            }
        }
    }

    @Test
    public void oversizedEncryptedBackupCannotReplaceFileOrFolderBackup() throws Exception {
        // The plaintext fits, but the encoded envelope exceeds the restore limit.
        context.getSharedPreferences("osc_modern", 0).edit().putString("layout",
                "x".repeat(ClientBackupManager.MAX_BACKUP_FILE_BYTES * 3 / 4)).commit();
        char[] password = "pass".toCharArray();
        // Refused before a document is picked for it.
        assertThrows(JSONException.class, () -> manager.exportEncrypted(password, false));

        ClientBackupManager sync = new ClientBackupManager(context, null, (uri, encrypted) -> {
            throw new AssertionError("Folder writer must not run");
        }, FAST_TEST_ITERATIONS);
        sync.saveBackupFolder(Uri.parse("content://com.android.externalstorage.documents/tree/primary%3ABackup"));
        assertThrows(JSONException.class, () -> sync.syncBackupToConfiguredFolder(password, false));
        assertNotNull(sync.getFolderSyncState().lastSyncError);
        assertEquals(0, sync.getFolderSyncState().lastSyncAtMs);
    }

    /** Just enough of a document provider: a document is a file in the cache. */
    public static final class Documents extends android.provider.DocumentsProvider {
        private File file(String id) { return new File(getContext().getCacheDir(), id); }
        @Override public boolean onCreate() { return true; }
        @Override public android.database.Cursor queryRoots(String[] projection) { return null; }
        @Override public android.database.Cursor queryChildDocuments(String parent, String[] projection, String order) { return null; }
        @Override public android.database.Cursor queryDocument(String id, String[] projection) {
            android.database.MatrixCursor row = new android.database.MatrixCursor(new String[] {"_size"});
            row.addRow(new Object[] {file(id).length()});
            return row;
        }
        @Override public void deleteDocument(String id) { assertTrue(file(id).delete()); }
        @Override public android.os.ParcelFileDescriptor openDocument(String id, String mode,
                android.os.CancellationSignal signal) throws java.io.FileNotFoundException {
            return android.os.ParcelFileDescriptor.open(file(id), android.os.ParcelFileDescriptor.parseMode(mode));
        }
    }

    /** A value of another type than the app reads it with would crash it, the theme at every start. */
    @Test
    public void aSettingOfTheWrongTypeRefusesTheWholeBackup() throws Exception {
        char[] password = "pass".toCharArray();
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putString("video_format", "hevc").commit();
        JSONObject root = new JSONObject(new String(BackupCrypto.decrypt(
                manager.exportEncrypted(password, false, FAST_TEST_ITERATIONS), password), StandardCharsets.UTF_8));
        // A key this device has no value of, one it has, a store it has nothing in, and a value that is not its type's.
        String[][] wrong = {
                {"defaultPreferences", null, "theme", "i", "3"},
                {"defaultPreferences", null, "video_format", "b", "true"},
                {"profileStores", "HostStreamProfiles", "pc-1", "i", "3"},
                {"profileStores", "ControllerMapLayers", "pc-1", "i", "3"},
                {"defaultPreferences", null, "seekbar_deadzone", "i", "\"seven\""},
        };
        for (String[] bad : wrong) {
            JSONObject copy = new JSONObject(root.toString());
            JSONObject target = copy.getJSONObject("sections").getJSONObject(bad[0]);
            if (bad[1] != null) {
                if (!target.has(bad[1])) target.put(bad[1], new JSONObject());
                target = target.getJSONObject(bad[1]);
            }
            target.put(bad[2], new JSONObject("{\"t\":\"" + bad[3] + "\",\"v\":" + bad[4] + "}"));
            String file = BackupCrypto.encrypt(copy.toString().getBytes(StandardCharsets.UTF_8),
                    password, FAST_TEST_ITERATIONS);
            assertThrows(bad[2], BackupCrypto.InvalidBackupFormatException.class,
                    () -> manager.restoreEncrypted(file, password, false));
            assertEquals("hevc", defaults.getString("video_format", null));
            assertFalse(defaults.contains("theme"));
        }
        // A theme stored with another type by an earlier restore no longer throws.
        defaults.edit().putInt("theme", 3).commit();
        assertEquals("system", com.limelight.ui.AppTheme.theme(defaults));
    }

    /** A folder with just these two files; writing the backup can be made to fail after it has been truncated. */
    public static final class Folder extends android.provider.DocumentsProvider {
        static boolean failing;
        boolean loading;
        File dir() { return new File(getContext().getCacheDir(), "folder"); }
        @Override public boolean onCreate() { return true; }
        @Override public android.database.Cursor queryRoots(String[] projection) { return null; }
        @Override public android.database.Cursor queryDocument(String id, String[] projection) { return null; }
        @Override public boolean isChildDocument(String parent, String id) { return true; }
        @Override public android.database.Cursor queryChildDocuments(String parent, String[] projection, String order) {
            android.database.MatrixCursor rows = new android.database.MatrixCursor(projection);
            if (loading) {
                android.os.Bundle extras = new android.os.Bundle();
                extras.putBoolean(android.provider.DocumentsContract.EXTRA_LOADING, true);
                rows.setExtras(extras);
                return rows;
            }
            for (File file : dir().listFiles()) rows.addRow(new Object[] {file.getName(), file.getName()});
            return rows;
        }
        @Override public String createDocument(String parent, String mime, String name) {
            try {
                new File(dir(), name).createNewFile();
            } catch (java.io.IOException e) {
                throw new AssertionError(e);
            }
            return name;
        }
        @Override public android.os.ParcelFileDescriptor openDocument(String id, String mode,
                android.os.CancellationSignal signal) throws java.io.FileNotFoundException {
            File file = new File(dir(), id);
            if (failing && mode.contains("w") && ClientBackupManager.defaultBackupFilename().equals(id)) {
                try (java.io.FileOutputStream cut = new java.io.FileOutputStream(file)) {
                    cut.write('{');
                } catch (java.io.IOException e) {
                    throw new AssertionError(e);
                }
                throw new java.io.FileNotFoundException("No space left");
            }
            return android.os.ParcelFileDescriptor.open(file, android.os.ParcelFileDescriptor.parseMode(mode));
        }
    }

    @Test
    public void aFailedFolderWriteKeepsTheLastBackupRestorable() throws Exception {
        Folder provider = new Folder();
        android.content.pm.ProviderInfo info = new android.content.pm.ProviderInfo();
        info.authority = "backup.folder";
        info.exported = true;
        info.grantUriPermissions = true;
        info.readPermission = "android.permission.MANAGE_DOCUMENTS";
        info.writePermission = "android.permission.MANAGE_DOCUMENTS";
        provider.attachInfo(context, info);
        org.robolectric.shadows.ShadowContentResolver.registerProviderInternal(info.authority, provider);
        provider.dir().mkdirs();
        // Robolectric does not route createDocument to the provider, so both files are there already.
        new File(provider.dir(), ClientBackupManager.defaultBackupFilename()).createNewFile();
        new File(provider.dir(), ClientBackupManager.previousBackupFilename()).createNewFile();
        Folder.failing = false;

        char[] password = "pass".toCharArray();
        ClientBackupManager sync = new ClientBackupManager(context, null, null, FAST_TEST_ITERATIONS);
        sync.saveBackupFolder(android.provider.DocumentsContract.buildTreeDocumentUri(info.authority, "root"));
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putString("video_format", "hevc").commit();
        sync.syncBackupToConfiguredFolder(password, false);
        String good = sync.readBackupFromConfiguredFolder();

        provider.loading = true;
        assertThrows(java.io.IOException.class, () -> sync.syncBackupToConfiguredFolder(password, false));
        provider.loading = false;
        assertEquals(good, sync.readBackupFromConfiguredFolder());

        Folder.failing = true;
        defaults.edit().putString("video_format", "av1").commit();
        for (int attempt = 0; attempt < 2; attempt++) {
            assertThrows(java.io.IOException.class, () -> sync.syncBackupToConfiguredFolder(password, false));
            assertEquals(good, sync.readBackupFromConfiguredFolder());
        }
        Folder.failing = false;
        sync.syncBackupToConfiguredFolder(password, false);
        assertNotEquals(good, sync.readBackupFromConfiguredFolder());
    }

    @Test
    public void onlyAReadyExportReplacesThePickedDocument() throws Exception {
        Documents provider = new Documents();
        android.content.pm.ProviderInfo info = new android.content.pm.ProviderInfo();
        info.authority = "backup.documents";
        info.exported = true;
        info.grantUriPermissions = true;
        info.readPermission = "android.permission.MANAGE_DOCUMENTS";
        info.writePermission = "android.permission.MANAGE_DOCUMENTS";
        provider.attachInfo(context, info);
        org.robolectric.shadows.ShadowContentResolver.registerProviderInternal(info.authority, provider);
        for (String before : new String[] {"", "older backup"}) {
            File file = new File(context.getCacheDir(), "export.njbackup");
            Files.writeString(file.toPath(), before);
            Uri uri = android.provider.DocumentsContract.buildDocumentUri(info.authority, file.getName());
            // Android cleared the cache while the document was picked.
            assertThrows(java.io.IOException.class, () -> manager.writeExport(uri, PresetDocument.create(context)));
            assertEquals(before, Files.readString(file.toPath()));
            PresetDocument ready = PresetDocument.create(context);
            ready.write("new backup");
            manager.writeExport(uri, ready);
            assertEquals("new backup", Files.readString(file.toPath()));
        }
    }

    @Test
    public void malformedPairingIdentityRejectedWithoutCorruptingExistingIdentityOrPrefs() throws Exception {
        File identityFile = new File(context.getFilesDir(), "identity.json");
        byte[] original = "{\"uid\":\"existing-valid\"}".getBytes(StandardCharsets.UTF_8);
        Files.write(identityFile.toPath(), original);
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        defaults.edit().putString("video_format", "hevc").commit();

        // Build an encrypted backup with malformed Base64 in pairingIdentityB64.
        JSONObject badB64Payload = new JSONObject()
                .put("schemaVersion", ClientBackupManager.PAYLOAD_SCHEMA_VERSION)
                .put("appVersionName", "test")
                .put("exportedAtMs", 1L)
                .put("sections", new JSONObject()
                        .put("profileStores", new JSONObject())
                        .put("touchLayoutStores", new JSONObject())
                        .put("defaultPreferences", new JSONObject()
                                .put("video_format", new JSONObject().put("t", "s").put("v", "av1")))
                        .put("pairingIdentityB64", "!!!not-valid-base64!!!"));
        String badB64Env = BackupCrypto.encrypt(
                badB64Payload.toString().getBytes(StandardCharsets.UTF_8),
                "pass".toCharArray(), FAST_TEST_ITERATIONS);
        try {
            manager.restoreEncrypted(badB64Env, "pass".toCharArray(), true);
            fail("Expected InvalidBackupFormatException for malformed Base64 identity");
        } catch (BackupCrypto.InvalidBackupFormatException expected) {
            // Expected
        }
        assertArrayEquals("Existing identity.json must remain intact", original, Files.readAllBytes(identityFile.toPath()));
        assertEquals("Preferences must not be half-applied on bad identity", "hevc", defaults.getString("video_format", null));

        // Build an encrypted backup with valid Base64 decoding to non-JSON garbage.
        JSONObject nonJsonPayload = new JSONObject()
                .put("schemaVersion", ClientBackupManager.PAYLOAD_SCHEMA_VERSION)
                .put("appVersionName", "test")
                .put("exportedAtMs", 1L)
                .put("sections", new JSONObject()
                        .put("profileStores", new JSONObject())
                        .put("touchLayoutStores", new JSONObject())
                        .put("defaultPreferences", new JSONObject()
                                .put("video_format", new JSONObject().put("t", "s").put("v", "av1")))
                        .put("pairingIdentityB64", Base64.getEncoder().encodeToString("not json".getBytes(StandardCharsets.UTF_8))));
        String nonJsonEnv = BackupCrypto.encrypt(
                nonJsonPayload.toString().getBytes(StandardCharsets.UTF_8),
                "pass".toCharArray(), FAST_TEST_ITERATIONS);
        try {
            manager.restoreEncrypted(nonJsonEnv, "pass".toCharArray(), true);
            fail("Expected InvalidBackupFormatException for non-JSON identity");
        } catch (BackupCrypto.InvalidBackupFormatException expected) {
            // Expected
        }
        assertArrayEquals("Existing identity.json must remain intact", original, Files.readAllBytes(identityFile.toPath()));
        assertEquals("Preferences must not be half-applied on non-JSON identity", "hevc", defaults.getString("video_format", null));
    }

    @Test
    public void autoSyncUsesSealedPassphraseNeverIncludesPairingKeysAndClearsVaultOnDisable() throws Exception {
        File identityFile = new File(context.getFilesDir(), "identity.json");
        Files.write(identityFile.toPath(), "{\"private_key\":\"must-never-auto-sync\"}".getBytes(StandardCharsets.UTF_8));
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_enable_hdr", true).commit();

        AtomicReference<char[]> sealed = new AtomicReference<>("auto-sync-pass".toCharArray());
        AtomicBoolean cleared = new AtomicBoolean(false);
        AtomicReference<String> writtenEnvelope = new AtomicReference<>();

        ClientBackupManager.AutoSyncPassphraseStore fakeVault = new ClientBackupManager.AutoSyncPassphraseStore() {
            @Override
            public boolean hasPassphrase(Context ctx) {
                return sealed.get() != null;
            }

            @Override
            public char[] loadPassphrase(Context ctx) {
                char[] cur = sealed.get();
                return cur == null ? null : cur.clone();
            }

            @Override
            public void clearPassphrase(Context ctx) {
                cleared.set(true);
                char[] prev = sealed.getAndSet(null);
                if (prev != null) {
                    Arrays.fill(prev, '\0');
                }
            }
        };

        Uri treeUri = Uri.parse("content://com.android.externalstorage.documents/tree/primary%3AAutoSync");
        ClientBackupManager autoMgr = new ClientBackupManager(
                context, fakeVault,
                (uri, encrypted) -> {
                    writtenEnvelope.set(encrypted);
                    return uri;
                },
                FAST_TEST_ITERATIONS);

        autoMgr.saveBackupFolder(treeUri);
        autoMgr.setAutoSyncEnabled(true);
        assertTrue(autoMgr.getFolderSyncState().autoSyncEnabled);

        assertTrue(autoMgr.runAutoSyncIfEligible());
        assertNotNull(writtenEnvelope.get());
        assertTrue(BackupCrypto.isEncryptedEnvelope(writtenEnvelope.get()));
        assertFalse(writtenEnvelope.get().contains("must-never-auto-sync"));
        assertTrue(autoMgr.getFolderSyncState().lastSyncAtMs > 0L);

        ClientBackupManager.BackupPreview preview = autoMgr.previewEncrypted(
                writtenEnvelope.get(), "auto-sync-pass".toCharArray());
        assertFalse("Auto-sync must NEVER include private TLS pairing keys", preview.includesPairingIdentity);

        // Revoking SAF grant records error and fails gracefully.
        context.getContentResolver().releasePersistableUriPermission(
                treeUri,
                android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION
                        | android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        assertFalse(autoMgr.runAutoSyncIfEligible());
        assertNotNull(autoMgr.getFolderSyncState().lastSyncError);

        // Disabling auto-sync clears the vault passphrase.
        autoMgr.setAutoSyncEnabled(false);
        assertTrue(cleared.get());
        assertFalse(autoMgr.getFolderSyncState().autoSyncEnabled);
    }

    /** A PC's own display and quality choices and the game to start with travel; a failed start's guard stays here. */
    @Test
    public void aPcsDisplayAndQualityChoicesAndTheStartGameTravel() throws Exception {
        SharedPreferences display = context.getSharedPreferences("HostDisplayChoices", Context.MODE_PRIVATE);
        SharedPreferences quality = context.getSharedPreferences("AdaptiveQuality", Context.MODE_PRIVATE);
        SharedPreferences start = context.getSharedPreferences("open_play", Context.MODE_PRIVATE);
        display.edit().putString("pc-1", "EXCLUSIVE").commit();
        quality.edit().putString("pc-1", "motion").commit();
        start.edit().putString("game", "{\"host\":\"pc-1\",\"app\":7}").putBoolean("armed", true).commit();
        String backup = manager.exportEncrypted("pass".toCharArray(), false, FAST_TEST_ITERATIONS);

        display.edit().putString("pc-1", "PHYSICAL").putString("pc-2", "EXTENDED").commit();
        quality.edit().clear().commit();
        start.edit().clear().putBoolean("armed", false).commit();
        ClientBackupManager.RestoreResult result = manager.restoreEncrypted(backup, "pass".toCharArray(), false);
        assertEquals(3, result.profilesApplied);
        assertEquals(java.util.Collections.singletonMap("pc-1", "EXCLUSIVE"), display.getAll());
        assertEquals("motion", quality.getString("pc-1", null));
        assertEquals("{\"host\":\"pc-1\",\"app\":7}", start.getString("game", null));
        assertFalse("the guard of a failed start is this device's", start.getBoolean("armed", false));
    }

    /** A backup of 8.0.1 names none of the stores added since: this device keeps what they hold. */
    @Test
    public void anOlderBackupLeavesTheStoresItDoesNotKnow() throws Exception {
        SharedPreferences display = context.getSharedPreferences("HostDisplayChoices", Context.MODE_PRIVATE);
        SharedPreferences own = context.getSharedPreferences("LowerBitrate", Context.MODE_PRIVATE);
        String empty = manager.exportEncrypted("pass".toCharArray(), false, FAST_TEST_ITERATIONS);
        JSONObject root = new JSONObject(new String(
                BackupCrypto.decrypt(empty, "pass".toCharArray()), StandardCharsets.UTF_8));
        JSONObject stores = root.getJSONObject("sections").getJSONObject("profileStores");
        display.edit().putString("pc-1", "EXCLUSIVE").commit();
        own.edit().putString("pc-1", "keep").commit();
        SharedPreferences remaps = context.getSharedPreferences("ControllerMapLayers", Context.MODE_PRIVATE);
        remaps.edit().putString("pc-1", "{\"usb:28de:1302\":{\"b96\":97}}").commit();

        // As this version writes it, an empty store says that there is no choice.
        assertTrue(stores.has("HostDisplayChoices"));
        for (String store : new String[] {"HostDisplayChoices", "AdaptiveQuality", "open_play", "ControllerMapLayers"}) {
            assertTrue(store, stores.has(store));
            stores.remove(store);
        }
        String older = BackupCrypto.encrypt(root.toString().getBytes(StandardCharsets.UTF_8),
                "pass".toCharArray(), FAST_TEST_ITERATIONS);
        manager.restoreEncrypted(older, "pass".toCharArray(), false);
        assertEquals("EXCLUSIVE", display.getString("pc-1", null));
        assertTrue(remaps.contains("pc-1"));
        assertFalse(own.contains("pc-1"));

        manager.restoreEncrypted(empty, "pass".toCharArray(), false);
        assertFalse(display.contains("pc-1"));
        assertFalse(remaps.contains("pc-1"));
    }

    @Test
    public void stickCalibrationStoreIsIncludedInBackupAndRestore() throws Exception {
        assertTrue(ClientBackupManager.PROFILE_STORES.contains(GamepadStickCalibration.PREFS_NAME));
        SharedPreferences stickPrefs = context.getSharedPreferences(
                GamepadStickCalibration.PREFS_NAME, Context.MODE_PRIVATE);
        stickPrefs.edit().putString("vid:054c:pid:0ce6", "{\"lx\":0.02}").commit();

        String encrypted = manager.exportEncrypted("stick-pass".toCharArray(), false, FAST_TEST_ITERATIONS);
        stickPrefs.edit().clear().commit();
        assertNull(stickPrefs.getString("vid:054c:pid:0ce6", null));

        ClientBackupManager.RestoreResult res = manager.restoreEncrypted(
                encrypted, "stick-pass".toCharArray(), false);
        assertEquals(1, res.profilesApplied);
        assertEquals("{\"lx\":0.02}", stickPrefs.getString("vid:054c:pid:0ce6", null));
    }

    @Test
    public void readUtf8BoundedEnforcesMaximumBackupSize() throws Exception {
        byte[] ok = new byte[128];
        Arrays.fill(ok, (byte) 'a');
        assertEquals(128, ClientBackupManager.readUtf8Bounded(new ByteArrayInputStream(ok), 128).length());

        byte[] tooBig = new byte[129];
        Arrays.fill(tooBig, (byte) 'b');
        try {
            ClientBackupManager.readUtf8Bounded(new ByteArrayInputStream(tooBig), 128);
            fail("Expected IOException when backup stream exceeds max size");
        } catch (IOException expected) {
            assertTrue(expected.getMessage().contains("128"));
        }
    }
}
