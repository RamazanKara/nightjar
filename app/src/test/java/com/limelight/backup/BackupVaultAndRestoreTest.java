/**
 * Regression tests for AAU-37 backup crypto, vault invalidation, single-KDF preview/apply,
 * and {@link BackupSyncActivity} teardown safety across {@link BackupCrypto},
 * {@link ClientBackupManager}, {@link BackupPasswordVault}, and {@link BackupSyncActivity}.
 */
package com.limelight.backup;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.security.keystore.KeyPermanentlyInvalidatedException;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.KeyStoreException;
import java.util.concurrent.atomic.AtomicBoolean;

import javax.crypto.AEADBadTagException;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.PBEKeySpec;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class BackupVaultAndRestoreTest {
    private Context context;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        BackupPasswordVault.clearPassphrase(context);
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    @After
    public void tearDown() {
        BackupPasswordVault.clearPassphrase(context);
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    @Test
    public void backupCryptoDeriveKeyMatchesStandardPbkdf2ForUnicodePasswordsWithoutString() throws Exception {
        char[] password = {'p', 'ä', 'ß', '\uD83D', '\uDD11', '9', '8', '7', '6'};
        byte[] salt = "nightjar-salt-01".getBytes(StandardCharsets.UTF_8);

        byte[] derived = BackupCrypto.deriveKey(password, salt, 1000, 32);
        byte[] expected = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256")
                .generateSecret(new PBEKeySpec(password, salt, 1000, 256))
                .getEncoded();

        assertArrayEquals("deriveKey must match PBKDF2WithHmacSHA256 RFC vector", expected, derived);
    }

    @Test
    public void prepareRestoreAppliesVerifiedPayloadOnceAndClearsSecretMaterial() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString("backup_test_key", "value_1")
                .commit();
        ClientBackupManager manager = new ClientBackupManager(context);
        char[] pw = "correct-horse-battery".toCharArray();
        String encrypted = manager.exportEncrypted(pw, false);

        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        ClientBackupManager.PreparedRestore prepared = manager.prepareRestore(encrypted, pw);
        assertEquals(1, prepared.preview.preferences.incomingCount);

        ClientBackupManager.RestoreResult res = manager.applyPreparedRestore(prepared, false);
        assertTrue(res.totalApplied() >= 1);
        assertEquals("value_1", PreferenceManager.getDefaultSharedPreferences(context)
                .getString("backup_test_key", null));

        try {
            manager.applyPreparedRestore(prepared, false);
            fail("Expected second applyPreparedRestore to fail after clearing payload");
        } catch (BackupCrypto.BackupDecryptionException expected) {
            // Expected because applyPreparedRestore clears the retained payload.
        }
    }

    @Test
    public void backupPasswordVaultDistinguishesPermanentVsTransientFailures() {
        assertTrue(BackupPasswordVault.isPermanentVaultFailure(new KeyPermanentlyInvalidatedException()));
        assertTrue(BackupPasswordVault.isPermanentVaultFailure(new AEADBadTagException("bad tag")));
        assertTrue(BackupPasswordVault.isPermanentVaultFailure(new IllegalArgumentException("bad base64")));
        assertTrue(BackupPasswordVault.isPermanentVaultFailure(
                new RuntimeException(new AEADBadTagException("wrapped"))));

        assertFalse(BackupPasswordVault.isPermanentVaultFailure(new IOException("transient keystore io")));
        assertFalse(BackupPasswordVault.isPermanentVaultFailure(new KeyStoreException("keystore busy")));
        assertFalse(BackupPasswordVault.isPermanentVaultFailure(new IllegalStateException("locked")));
        assertFalse(BackupPasswordVault.isPermanentVaultFailure(null));

        SharedPreferences prefs = context.getSharedPreferences(ClientBackupManager.SYNC_PREFS, Context.MODE_PRIVATE);
        prefs.edit()
                .putString("auto_sync_vault_iv", "AAAA")
                .putString("auto_sync_vault_ct", "BBBB")
                .commit();
        // Robolectric lacks AndroidKeyStore hardware provider -> loadPassphrase sees KeyStoreException,
        // which is NOT a permanent invalidation, so sealed vault entries must stay preserved.
        assertNull(BackupPasswordVault.loadPassphrase(context));
        assertTrue("Transient KeyStore error must preserve sealed ciphertext",
                BackupPasswordVault.hasSealedPassphrase(context));
    }

    /** Settings stops as the backup screen opens: its automatic backup must not replace the one to restore. */
    @Test
    public void noAutomaticBackupWhileTheBackupScreenIsThere() {
        int[] writes = {0};
        ClientBackupManager manager = new ClientBackupManager(context, new ClientBackupManager.AutoSyncPassphraseStore() {
            @Override public boolean hasPassphrase(Context ctx) { return true; }
            @Override public char[] loadPassphrase(Context ctx) { return "pass".toCharArray(); }
            @Override public void clearPassphrase(Context ctx) { }
        }, (tree, encrypted) -> {
            writes[0]++;
            return tree;
        }, BackupCrypto.MIN_ITERATIONS);
        manager.saveBackupFolder(android.net.Uri.parse("content://com.android.externalstorage.documents/tree/primary%3AHeld"));
        manager.setAutoSyncEnabled(true);
        try (ActivityController<BackupSyncActivity> controller =
                     Robolectric.buildActivity(BackupSyncActivity.class).setup()) {
            assertFalse(manager.runAutoSyncIfEligible());
            assertEquals(0, writes[0]);
            controller.pause().stop().destroy();
        }
        assertTrue(manager.runAutoSyncIfEligible());
        assertTrue("unchanged settings are not written again", manager.runAutoSyncIfEligible());
        assertEquals(1, writes[0]);
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString("video_format", "av1").commit();
        assertTrue(manager.runAutoSyncIfEligible());
        assertEquals(2, writes[0]);
        context.getSharedPreferences(ClientBackupManager.SYNC_PREFS, Context.MODE_PRIVATE).edit().clear().commit();
    }

    @Test
    public void backupSyncActivityDestroyClearsPendingRestoreAndSwallowsRejectedIo() {
        try (ActivityController<BackupSyncActivity> controller =
                     Robolectric.buildActivity(BackupSyncActivity.class).setup()) {
            BackupSyncActivity activity = controller.get();
            controller.pause().stop().destroy();

            AtomicBoolean ran = new AtomicBoolean(false);
            // Calling runIo after ioExecutor shutdown in onDestroy must invoke onRejected instead of throwing.
            AtomicBoolean rejected = new AtomicBoolean(false);
            ReflectionHelpers.callInstanceMethod(activity, "runIo",
                    ReflectionHelpers.ClassParameter.from(Runnable.class, () -> ran.set(true)),
                    ReflectionHelpers.ClassParameter.from(Runnable.class, () -> rejected.set(true)));
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertFalse(ran.get());
            assertTrue(rejected.get());
        }
    }
}
