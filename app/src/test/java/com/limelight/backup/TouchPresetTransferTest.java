/** Android preset file isolation, compatibility, validation, preview and additive import. */
package com.limelight.backup;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.binding.input.pad.PadButtonAction;
import com.limelight.binding.input.pad.PadCustomButton;
import com.limelight.binding.input.pad.PadLayout;
import com.limelight.binding.input.pad.PadLayoutKeys;
import com.limelight.binding.input.pad.PadNamedPresets;
import com.limelight.binding.input.pad.PadTouchZone;
import com.limelight.binding.input.pad.PadPictures;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.io.File;
import java.io.IOException;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class TouchPresetTransferTest {
    private final char[] password = "test passphrase".toCharArray();
    private Context context;
    private SharedPreferences store;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        store = context.getSharedPreferences("osc_modern", Context.MODE_PRIVATE);
        store.edit().clear().commit();
    }

    private String encrypt(String payload) throws Exception {
        return BackupCrypto.encrypt(payload.getBytes(StandardCharsets.UTF_8), password, BackupCrypto.MIN_ITERATIONS);
    }

    private String document(String rows) throws Exception {
        return encrypt("{\"touchPresetsV1\":[" + rows + "]}");
    }

    private static String row(String id, String layout) {
        return new JSONArray().put(id).put("Name").put(42).put(layout).put(JSONObject.NULL).toString();
    }

    private static String picture() {
        android.graphics.Bitmap image = android.graphics.Bitmap.createBitmap(96, 96, android.graphics.Bitmap.Config.ARGB_8888);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        image.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, bytes);
        return android.util.Base64.encodeToString(bytes.toByteArray(), android.util.Base64.NO_WRAP);
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void aSliderCannotExportThePictureFromItsPreviousButton() throws Exception {
        String encoded = picture();
        String id = PadPictures.id(encoded);
        PadCustomButton button = new PadCustomButton("throttle");
        button.setPicture(id);
        button.setSlider(PadCustomButton.Axis.LT, true, false);
        PadLayout layout = new PadLayout();
        layout.addCustomButton(button);
        PadNamedPresets.create(store, "Throttle", true, layout);
        // Another layout on this device still uses the picture.
        store.edit().putString(PadPictures.PREFIX + id, encoded).commit();
        String file = TouchPresetTransfer.export(store, password);
        store.edit().clear().commit();
        TouchPresetTransfer.prepare(store, file, password).apply(store);
        assertFalse(store.contains(PadPictures.PREFIX + id));
        String preset = PadNamedPresets.findByName(store, "Throttle").id;
        assertFalse(PadNamedPresets.readLayout(store, preset, true).serialize().contains(id));
    }

    @Test
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void onlyReferencedThumbnailsTravelWithAPreset() throws Exception {
        String encoded = picture();
        PadCustomButton button = new PadCustomButton("fire");
        button.setPicture(PadPictures.id(encoded));
        PadLayout layout = new PadLayout();
        layout.addCustomButton(button);
        PadNamedPresets.create(store, "Pictures", true, layout);
        String key = PadPictures.PREFIX + button.pictureId();
        store.edit().putString(key, encoded).putString(PadPictures.PREFIX + "other", "private").commit();
        String file = TouchPresetTransfer.export(store, password);
        store.edit().clear().commit();
        TouchPresetTransfer.Preview preview = TouchPresetTransfer.prepare(store, file, password);
        assertTrue(store.getAll().isEmpty());
        preview.apply(store);
        assertEquals(encoded, store.getString(key, null));
        assertFalse(store.contains(PadPictures.PREFIX + "other"));
        String id = PadNamedPresets.findByName(store, "Pictures").id;
        assertEquals(layout.serialize(), PadNamedPresets.readLayout(store, id, true).serialize());
    }

    @Test public void cameraUnitsSurviveTransferWithoutChangingLegacyLayoutText() throws Exception {
        PadLayout fresh = new PadLayout();
        fresh.addTouchZone(new PadTouchZone());
        String old = fresh.serialize().replace("|aim=relative", "");
        for (boolean land : new boolean[]{true, false}) {
            store.edit().clear().commit();
            PadNamedPresets.Entry entry = PadNamedPresets.create(store, "Aim", land, fresh);
            PadNamedPresets.save(store, entry.id, entry.name, !land, PadLayout.parse(old));
            String file = TouchPresetTransfer.export(store, password);
            String payload = new String(BackupCrypto.decrypt(file, password), StandardCharsets.UTF_8);
            JSONArray row = new JSONObject(payload).getJSONArray("touchPresetsV1").getJSONArray(0);
            assertEquals(PadNamedPresets.sanitizeId(row.getString(0)), row.getString(0));
            assertEquals(old, row.getString(3));
            assertEquals(old, row.getString(4));
            TouchPresetTransfer.prepare(store, file, password).apply(store);
            String copy = PadNamedPresets.findByName(store, "Aim (2)").id;
            assertEquals(fresh.serialize(), PadNamedPresets.readLayout(store, copy, land).serialize());
            assertEquals(old, PadNamedPresets.readLayout(store, copy, !land).serialize());
        }
    }

    @Test
    public void gyroHoldKeepsItsButtonAndSensitivityAcrossPresetTransfer() throws Exception {
        PadLayout layout = PadLayout.parse("v1|zone=zone1,look_stick,0.5000,0.0000,1.0000,1.0000,"
                + "0,0,0.85,0.08,100,0,linear,none");
        layout.addCustomButton(new PadCustomButton("aim"));
        String preset = layout.serialize().replace("linear,none", "linear,none,,g1:h:175:1:aim");
        assertTrue(preset.contains("g1:h:175:1:aim"));
        PadNamedPresets.create(store, "Gyro", true, PadLayout.parse(preset));
        String file = TouchPresetTransfer.export(store, password);
        TouchPresetTransfer.prepare(store, file, password).apply(store);
        PadNamedPresets.Entry imported = PadNamedPresets.findByName(store, "Gyro (2)");
        assertTrue(imported.hasLandscape);
        assertFalse(imported.hasPortrait);
        assertEquals(preset, PadNamedPresets.readLayout(store, imported.id, true).serialize());
    }

    @Test
    public void roundTripSelectsOnlyLiveRowsAndPreservesOtherStoresAndUndo() throws Exception {
        List<SharedPreferences> others = new ArrayList<>();
        others.add(PreferenceManager.getDefaultSharedPreferences(context));
        for (String name : ClientBackupManager.PROFILE_STORES) others.add(context.getSharedPreferences(name, 0));
        others.add(context.getSharedPreferences("GameTouchLayouts", 0));
        others.add(context.getSharedPreferences(ClientBackupManager.SYNC_PREFS, 0));
        for (SharedPreferences other : others) other.edit().putString("private", "secret").commit();
        File identity = new File(context.getFilesDir(), "identity.json");
        Files.write(identity.toPath(), "secret".getBytes(StandardCharsets.UTF_8));
        PadNamedPresets.Entry deleted = PadNamedPresets.create(store, "secret-trash", true, new PadLayout());
        PadNamedPresets.delete(store, deleted.id);
        PadNamedPresets.Entry a = PadNamedPresets.create(store, "secret-first", false, new PadLayout());
        PadNamedPresets.Entry b = PadNamedPresets.create(store, "secret-second", true, new PadLayout(), new PadLayout());
        PadNamedPresets.bindToGame(store, "secret-game", a.id);
        PadNamedPresets.bindToGameController(store, "secret-game", "secret-device", b.id);
        store.edit().putString(PadLayoutKeys.key(true, null), "secret-active")
                .putString("preset:portrait:orphan", "secret-orphan")
                .putString(PadNamedPresets.versionKey(a.id, 0), "secret-history").commit();

        PadLayout layout = new PadLayout();
        PadCustomButton button = PadCustomButton.switchLayout("swap", b.id, false, "β", .3f, .4f);
        button.secondary = PadButtonAction.switchLayout(a.id, true);
        layout.addCustomButton(button);
        PadNamedPresets.save(store, a.id, a.name, false, layout);
        assertTrue(PadNamedPresets.rename(store, a.id, "Alpha"));
        assertTrue(PadNamedPresets.rename(store, b.id, "Beta"));
        Map<String, ?> before = store.getAll();
        String encrypted = TouchPresetTransfer.export(store, password);
        String payload = new String(BackupCrypto.decrypt(encrypted, password), StandardCharsets.UTF_8);
        assertFalse(encrypted.contains("Alpha"));
        assertFalse(payload.contains("secret"));
        JSONObject root = new JSONObject(payload);
        assertEquals(1, root.length());
        JSONArray rows = root.getJSONArray("touchPresetsV1");
        assertEquals(2, rows.length());
        assertTrue(rows.getJSONArray(0).isNull(3));
        PadCustomButton exported = PadLayout.parse(rows.getJSONArray(0).getString(4)).customButton("swap");
        assertEquals(rows.getJSONArray(1).getString(0), exported.switchPresetId);
        assertEquals(rows.getJSONArray(0).getString(0), exported.secondary.targetPresetId);

        TouchPresetTransfer.Preview preview = TouchPresetTransfer.prepare(store, encrypted, password);
        assertEquals(before, store.getAll());
        assertEquals("Alpha → Alpha (2)\nBeta → Beta (2)", preview.summary());
        preview.apply(store);
        PadNamedPresets.Entry copy = PadNamedPresets.findByName(store, "Alpha (2)");
        PadNamedPresets.Entry target = PadNamedPresets.findByName(store, "Beta (2)");
        assertNotEquals(a.id, copy.id);
        assertNotEquals(b.id, target.id);
        assertFalse(copy.hasLandscape);
        assertTrue(copy.hasPortrait && target.hasLandscape && target.hasPortrait);
        assertEquals(PadNamedPresets.meta(store, a.id).updatedAtMs, copy.updatedAtMs);
        PadCustomButton imported = PadNamedPresets.readLayout(store, copy.id, false).customButton("swap");
        assertEquals(target.id, imported.switchPresetId);
        assertFalse(imported.switchToggleBack);
        assertEquals(copy.id, imported.secondary.targetPresetId);
        assertTrue(imported.secondary.toggleBack);
        assertEquals(before.size() + 5, store.getAll().size());
        assertTrue(store.getAll().entrySet().containsAll(before.entrySet()));
        for (SharedPreferences other : others) assertEquals("secret", other.getString("private", null));
        assertEquals("secret", new String(Files.readAllBytes(identity.toPath()), StandardCharsets.UTF_8));
        assertEquals(deleted.id, PadNamedPresets.restoreLastDeleted(store).id);
    }

    @Test
    public void fullAndPresetFilesRejectEachOtherAndWrongPasswordDoesNotWrite() throws Exception {
        PadNamedPresets.create(store, "A", true, new PadLayout());
        Map<String, ?> before = store.getAll();
        ClientBackupManager manager = new ClientBackupManager(context);
        String full = manager.exportEncrypted(password, false, BackupCrypto.MIN_ITERATIONS);
        String presets = TouchPresetTransfer.export(store, password);
        assertThrows(BackupCrypto.InvalidBackupFormatException.class,
                () -> manager.restoreEncrypted(presets, password, false));
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, full, password));
        assertThrows(BackupCrypto.BackupDecryptionException.class,
                () -> TouchPresetTransfer.prepare(store, presets, "wrong".toCharArray()));
        assertEquals(before, store.getAll());
        store.edit().clear().commit();
        manager.restoreEncrypted(full, password, false);
        assertEquals(before, store.getAll());
    }

    @Test
    public void mixedDocumentsRejectBothRestorePathsBeforeReplacingSettings() throws Exception {
        ClientBackupManager manager = new ClientBackupManager(context);
        String full = manager.exportEncrypted(password, false, BackupCrypto.MIN_ITERATIONS);
        JSONObject root = new JSONObject(new String(BackupCrypto.decrypt(full, password), StandardCharsets.UTF_8));
        root.put("touchPresetsV1", new JSONArray().put(new JSONArray(row("good", "v1"))));
        PadNamedPresets.create(store, "Local", true, new PadLayout());
        Map<String, ?> before = store.getAll();
        for (JSONObject sections : new JSONObject[]{root.getJSONObject("sections"), new JSONObject()}) {
            String mixed = encrypt(root.put("sections", sections).toString());
            assertThrows(BackupCrypto.InvalidBackupFormatException.class, () -> manager.prepareRestore(mixed, password));
            assertThrows(BackupCrypto.InvalidBackupFormatException.class,
                    () -> manager.restoreEncrypted(mixed, password, false));
            assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, mixed, password));
            assertEquals(before, store.getAll());
        }
    }

    @Test
    public void roundedControlSizesSurviveTransferWithoutAcceptingMalformedTokens() throws Exception {
        PadLayout layout = new PadLayout();
        layout.setSize(PadLayout.Control.LB, 1.2001f, 1.2002f);
        layout.setSize(PadLayout.Control.RB, 1.0001f, 1.0001f);
        layout.setReach(PadLayout.Control.LT, 1.001f);
        String wire = layout.serialize();
        assertTrue(wire.contains("LB,-,-,1.200,100,0,1.200,1.200"));
        PadNamedPresets.create(store, "Rounded", true, layout);
        String exported = TouchPresetTransfer.export(store, password);
        TouchPresetTransfer.prepare(store, exported, password).apply(store);
        PadNamedPresets.Entry copy = PadNamedPresets.findByName(store, "Rounded (2)");
        assertEquals(PadLayout.parse(wire).serialize(), PadNamedPresets.read(store, copy.id, true));
        TouchPresetTransfer.prepare(store, document(row("raw", wire)), password);
        for (String invalid : new String[]{wire.replace("v1", "v3"), wire + "|bogus",
                wire.replace("1.200,100", "1.300,100"), wire.replace("1.200,1.200", "bad,1.200")}) {
            assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store,
                    document(row("bad", invalid)), password));
        }
    }

    @Test
    public void smallestZoneExportsAlthoughItsPrintedEdgesAreNarrowerThanTheMinimum() throws Exception {
        PadLayout layout = new PadLayout();
        assertTrue(layout.addTouchZone(new PadTouchZone("wide", PadTouchZone.Kind.LOOK_MOUSE,
                .01125f, .2f, .11125f, .8f)));
        assertTrue(layout.addTouchZone(new PadTouchZone("tall", PadTouchZone.Kind.MOVE_WASD,
                .2f, .01125f, .8f, .11125f)));
        String wire = layout.serialize();
        assertTrue(wire.contains("0.0113,0.2000,0.1112,0.8000"));
        assertTrue(wire.contains("0.2000,0.0113,0.8000,0.1112"));
        PadNamedPresets.create(store, "Small", true, layout);
        String exported = TouchPresetTransfer.export(store, password);
        TouchPresetTransfer.prepare(store, exported, password).apply(store);
        PadNamedPresets.Entry copy = PadNamedPresets.findByName(store, "Small (2)");
        assertEquals(PadLayout.parse(wire).serialize(), PadNamedPresets.read(store, copy.id, true));
        TouchPresetTransfer.prepare(store, document(row("raw", wire)), password);
        for (String invalid : new String[]{
                wire.replace("0.1112,0.8000", "0.1100,0.8000"), wire.replace("0.1112,0.8000", "0.1111,0.8000"),
                wire.replace("0.8000,0.1112", "0.8000,0.1100"), wire.replace("0.1112,0.8000", "bad,0.8000")}) {
            assertNotEquals(wire, invalid);
            assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store,
                    document(row("bad", invalid)), password));
        }
    }

    @Test
    public void collisionsReserveLiveAndUndoNamesWithoutChangingEitherLayout() throws Exception {
        PadNamedPresets.Entry live = PadNamedPresets.create(store, "NAME", true, new PadLayout());
        PadNamedPresets.Entry trash = PadNamedPresets.create(store, "Name (2)", false, new PadLayout());
        PadNamedPresets.delete(store, trash.id);
        Map<String, ?> before = store.getAll();
        String file = document(row(live.id, "v1") + "," + row(trash.id, "v1"));
        TouchPresetTransfer.Preview preview = TouchPresetTransfer.prepare(store, file, password);
        assertEquals("Name → Name (3)\nName → Name (4)", preview.summary());
        preview.apply(store);
        assertTrue(store.getAll().entrySet().containsAll(before.entrySet()));
        assertEquals(trash.id, PadNamedPresets.restoreLastDeleted(store).id);
        assertEquals(4, PadNamedPresets.list(store).size());
    }

    @Test
    public void malformedOrOverLimitDocumentsNeverWriteEvenAfterAValidRow() throws Exception {
        String good = row("good", "v1");
        for (String bad : new String[]{good, row("../id", "v1"), row("next", "v3"), row("next", "v1|"),
                row("next", "v1|kbm=broken"), row("next", "v1|A,NaN,0,1,100,0"),
                row("next", "v1|LB,-,-,1.000,200,0"), row("next", "v1|glyph=bogus"),
                row("next", "v1" + "x".repeat(TouchPresetTransfer.MAX_LAYOUT)),
                "[\"id\",\"N\",1,null,null]", "[\"id\",42,1,null,\"v1\"]",
                "[\"id\",\"N\",\"1\",null,\"v1\"]", "[\"id\",\"N\",1,null,\"v1\",0]"}) {
            String file = document(good + "," + bad);
            assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, file, password));
        }
        String both = encrypt("{\"touchPresetsV1\":[" + good + "],\"schemaVersion\":1,\"sections\":{}}");
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, both, password));
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, document(""), password));
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store,
                "x".repeat(ClientBackupManager.MAX_BACKUP_FILE_BYTES + 1), password));
        assertTrue(store.getAll().isEmpty());
        assertThrows(IOException.class, () -> TouchPresetTransfer.export(store, password));
        List<String> rows = new ArrayList<>();
        for (int i = 0; i <= TouchPresetTransfer.MAX_PRESETS; i++) {
            rows.add(row("preset" + i, "v1"));
            PadNamedPresets.create(store, "preset" + i, true, new PadLayout());
        }
        String tooMany = document(String.join(",", rows));
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, tooMany, password));
        assertThrows(IOException.class, () -> TouchPresetTransfer.export(store, password));
    }

    @Test
    public void missingSwitchTargetCannotBindToLocalPresetOrLeavePartialImport() throws Exception {
        PadNamedPresets.create(store, "Local", true, new PadLayout());
        PadLayout layout = new PadLayout();
        PadCustomButton button = PadCustomButton.key("key", 65, "A", .5f, .5f);
        button.secondary = PadButtonAction.switchLayout("local", true);
        layout.addCustomButton(button);
        String file = document(row("first", "v1") + "," + row("second", layout.serialize()));
        assertEquals("local", assertThrows(TouchPresetTransfer.MissingTarget.class,
                () -> TouchPresetTransfer.prepare(store, file, password)).getMessage());
        assertEquals(1, PadNamedPresets.list(store).size());
        button.setSwitchLayout("missing", false);
        PadNamedPresets.create(store, "Broken", true, layout);
        assertEquals("missing", assertThrows(TouchPresetTransfer.MissingTarget.class,
                () -> TouchPresetTransfer.export(store, password)).getMessage());
    }

    @Test
    public void strictEncodingAndExportLimits() throws Exception {
        byte[] raw = ("{\"touchPresetsV1\":[" + row("first", "v1") + "]}").getBytes(StandardCharsets.UTF_8);
        raw[new String(raw, StandardCharsets.UTF_8).indexOf("Name")] = (byte) 0xff;
        String invalidUtf8 = BackupCrypto.encrypt(raw, password, BackupCrypto.MIN_ITERATIONS);
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store, invalidUtf8, password));
        PadLayout layout = new PadLayout();
        layout.addCustomButton(PadCustomButton.key("one", 65, "a|b", .3f, .5f));
        String badEscape = layout.serialize().replace("%7C", "%FF");
        assertThrows(IOException.class, () -> TouchPresetTransfer.prepare(store,
                document(row("first", badEscape)), password));
        PadNamedPresets.Entry a = PadNamedPresets.create(store, "Alpha", true, layout);
        store.edit().putString(PadNamedPresets.layoutKey(a.id, true),
                "v1" + "|".repeat(TouchPresetTransfer.MAX_LAYOUT)).commit();
        assertEquals("Alpha", assertThrows(TouchPresetTransfer.InvalidPreset.class,
                () -> TouchPresetTransfer.export(store, password)).getMessage());
        store.edit().putString(PadNamedPresets.layoutKey(a.id, true), layout.serialize())
                .putString(PadNamedPresets.metaKey(a.id), "007|Alpha").commit();
        assertEquals("A fault in the preset's details names it too", "Alpha",
                assertThrows(TouchPresetTransfer.InvalidPreset.class,
                        () -> TouchPresetTransfer.export(store, password)).getMessage());
    }

    @Test
    public void oneEditorAndDiskFailureReported() throws Exception {
        String file = document(row("one", "v1") + "," + row("two", "v1"));
        TouchPresetTransfer.Preview preview = TouchPresetTransfer.prepare(store, file, password);
        List<String> operations = new ArrayList<>();
        SharedPreferences failing = (SharedPreferences) Proxy.newProxyInstance(getClass().getClassLoader(),
                new Class<?>[]{SharedPreferences.class}, (proxy, method, args) -> {
                    if (!method.getName().equals("edit")) return method.invoke(store, args);
                    operations.add("edit");
                    return Proxy.newProxyInstance(getClass().getClassLoader(),
                            new Class<?>[]{SharedPreferences.Editor.class}, (editor, action, values) -> {
                                operations.add(action.getName());
                                return action.getName().equals("commit") ? false : editor;
                            });
                });
        assertThrows(IOException.class, () -> preview.apply(failing));
        assertEquals(List.of("edit", "putString", "putString", "putString", "putString", "commit"), operations);
    }

    @Test
    public void cancellationAndConflictsAfterPreviewLeaveDestinationIntact() throws Exception {
        String file = document(row("new", "v2"));
        TouchPresetTransfer.Preview preview = TouchPresetTransfer.prepare(store, file, password);
        try (var controller = Robolectric.buildActivity(BackupSyncActivity.class).setup()) {
            controller.get().showPresetPreview(preview);
            ShadowDialog.getLatestDialog().cancel();
        }
        assertTrue(store.getAll().isEmpty());
        PadNamedPresets.create(store, "NAME", false, new PadLayout());
        Map<String, ?> before = store.getAll();
        assertThrows(IOException.class, () -> preview.apply(store));
        assertEquals(before, store.getAll());
        TouchPresetTransfer.Preview fresh = TouchPresetTransfer.prepare(store, file, password);
        fresh.apply(store);
        assertThrows(IOException.class, () -> fresh.apply(store));
        assertEquals(2, PadNamedPresets.list(store).size());
    }
}
