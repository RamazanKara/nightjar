/**
 * What a PC has set itself: {@link HubProfileSheet} lists it for all games and for each game by name, says what goes before what, and
 * promises no synced profiles, which no Nightjar sends.
 */
package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.HubSyncController;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.Json;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class HubProfileSheetTest {
    private static final String HOST_UUID = "hub-sheet-test-host";
    private static final String GAMES = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\">"
            + "<App><IsHdrSupported>1</IsHdrSupported><AppTitle>Racing Game</AppTitle><ID>1042</ID></App>"
            + "<App><IsHdrSupported>1</IsHdrSupported><AppTitle>Adventure</AppTitle><ID>1043</ID></App></root>";

    @Before
    public void setUp() {
        HubSyncController.forget(RuntimeEnvironment.getApplication(), HOST_UUID);
    }

    @After
    public void tearDown() {
        HubSyncController.forget(RuntimeEnvironment.getApplication(), HOST_UUID);
    }

    /** A PC that answers every sync with {@code snapshot}, or refuses it. */
    public static void sync(String hostUuid, Json.Obj snapshot) {
        HubSyncController.syncOnce(RuntimeEnvironment.getApplication(), hostUuid, new HubSyncController.HubBackend() {
            @Override public Json.Obj fetchSnapshot(String ifNoneMatch, boolean allDevices) throws NativeApiException {
                if (snapshot == null) throw new NativeApiException(NativeApiException.Kind.API, "List apps", 403, "permission_required", null, 0L);
                return Json.obj().put("status", "ok").put("snapshot", snapshot);
            }
            @Override public Json.Obj putProfile(String id, String ifMatch, Json.Obj write) { return Json.obj(); }
            @Override public Json.Obj deleteProfile(String id, String ifMatch) { return Json.obj(); }
            @Override public Json.Obj fetchCoverToFile(int appId, String ifNoneMatch, java.io.File destFile) { return Json.obj(); }
            @Override public Json.Obj mergeThreeWay(Json.Obj base, Json.Obj local, Json.Obj remote) { return Json.obj(); }
            @Override public Json.Arr coversToFetch(Json.Arr remoteCovers, Json.Obj localEtags) { return Json.arr(); }
        }, Collections.emptyMap());
    }

    /** What the PC says it has set, as its {@code host_overrides_summary} has it: an id of 0 stands for every game on this device. */
    public static Json.Obj overrides(Object... idsAndSettings) {
        Json.Arr summary = Json.arr();
        for (int i = 0; i < idsAndSettings.length; i += 2) {
            Json.Arr keys = Json.arr();
            for (String key : ((String) idsAndSettings[i + 1]).split(" ")) keys.add(key);
            summary.add(Json.obj().put("app_id", (int) idsAndSettings[i]).put("source", "app").put("locked_keys", keys));
        }
        return Json.obj().put("snapshot_revision", 7L).put("host_overrides_summary", summary);
    }

    private static ComputerDetails pc() {
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = HOST_UUID;
        pc.name = "Living Room PC";
        pc.caps = TestHosts.rubylight();
        pc.rawAppList = GAMES;
        return pc;
    }

    @Test
    public void listsWhatThePcHasSetForAllGamesAndForEachGame() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            // A game's settings for this device and for every device are two entries. A game the list doesn't have keeps its number, and
            // so does a setting Nightjar doesn't have the PC's name.
            sync(HOST_UUID, overrides(1042, "dd_hdr_option max_bitrate bitrate_adaptation", 1042, "hevc_mode av1_mode", 77, "gamepad", 1043, "capture", 0, "stream_preset"));
            assertTrue(HubProfileSheet.hasContent(activity, HOST_UUID));

            ActionSheet sheet = HubProfileSheet.buildSheet(activity, pc());
            sheet.show();
            ShadowLooper.idleMainLooper();
            assertEquals(activity.getString(R.string.hub_sync_sheet_title), sheet.heading().toString());
            assertEquals("Living Room PC", sheet.subtitle().getText().toString());
            List<String> rows = new ArrayList<>();
            List<MaterialButton> buttons = buttons(sheet.getWindow().getDecorView());
            for (MaterialButton button : buttons) rows.add(button.getText().toString());
            assertEquals(List.of(activity.getString(R.string.console_all_games_title) + "\nPreset", "Adventure\ncapture",
                    activity.getString(R.string.host_details_running_app, 77) + "\nEmulated controller", "Racing Game\nHDR, Bitrate, Video codec"), rows);

            buttons.get(3).performClick();
            ShadowLooper.idleMainLooper();
            TextView message = ShadowDialog.getLatestDialog().findViewById(android.R.id.message);
            assertEquals(activity.getString(R.string.hub_override_explain) + "\n\n• HDR\n• Bitrate\n• Video codec", message.getText().toString());
            sheet.dismiss();
        }
    }

    @Test @Config(qualifiers = "de")
    public void theSettingsHaveNightjarsNamesInTheDevicesLanguage() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            sync(HOST_UUID, overrides(0, "dd_resolution_option dd_manual_resolution dd_refresh_rate_option stream_audio hevc_mode mouse_mode"));
            ActionSheet sheet = HubProfileSheet.buildSheet(controller.get(), pc());
            sheet.show();
            assertEquals("Alle Spiele\nAuflösung, Bildwiederholrate, Audio, Videocodec, mouse_mode",
                    buttons(sheet.getWindow().getDecorView()).get(0).getText().toString());
            sheet.dismiss();
        }
    }

    /** PCs up to 8.1.7 send the force switch, later ones the setting it became. */
    @Test
    public void aVirtualDisplayHasItsNameFromAnOlderAndANewerPc() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            sync(HOST_UUID, overrides(1042, "dd_activate_virtual_display", 1043, "virtual_display_mode"));
            ActionSheet sheet = HubProfileSheet.buildSheet(controller.get(), pc());
            sheet.show();
            List<String> rows = new ArrayList<>();
            for (MaterialButton button : buttons(sheet.getWindow().getDecorView())) rows.add(button.getText().toString());
            assertEquals(List.of("Adventure\nVirtual display", "Racing Game\nVirtual display"), rows);
            sheet.dismiss();
        }
    }

    /** No Nightjar sends a profile. One a PC holds all the same is no reason for the sheet, and is not offered in it. */
    @Test
    public void aPcThatHasSetNothingHasNothingToOpen() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            assertFalse("never synced", HubProfileSheet.hasContent(activity, HOST_UUID));
            Json.Obj profile = Json.obj().put("id", "p1").put("name", "Couch 4K").put("stream", Json.obj().put("width", 3840).put("height", 2160));
            sync(HOST_UUID, overrides().put("profiles", Json.arr().add(profile)));
            assertFalse(HubProfileSheet.hasContent(activity, HOST_UUID));
            sync(HOST_UUID, overrides(0, "max_bitrate").put("profiles", Json.arr().add(profile)));
            assertTrue(HubProfileSheet.hasContent(activity, HOST_UUID));
            ActionSheet sheet = HubProfileSheet.buildSheet(activity, pc());
            sheet.show();
            assertFalse(containsText(sheet.getWindow().getDecorView(), "Couch 4K"));
            sheet.dismiss();
        }
    }

    @Test
    public void aRefusedSyncLeavesWhatWasReadBefore() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            Activity activity = controller.get();
            sync(HOST_UUID, overrides(0, "max_bitrate"));
            sync(HOST_UUID, null);
            assertEquals(HubSyncController.SyncStatus.PERMISSION_DENIED, HubSyncController.stateFor(activity, HOST_UUID).status);
            assertTrue(HubProfileSheet.hasContent(activity, HOST_UUID));
            ActionSheet sheet = HubProfileSheet.buildSheet(activity, pc());
            sheet.show();
            assertTrue(containsText(sheet.getWindow().getDecorView(), "Bitrate"));
            sheet.dismiss();
        }
    }

    private static List<MaterialButton> buttons(View view) {
        List<MaterialButton> out = new ArrayList<>();
        if (view instanceof MaterialButton) {
            out.add((MaterialButton) view);
        } else if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) out.addAll(buttons(group.getChildAt(i)));
        }
        return out;
    }

    private static boolean containsText(View view, String needle) {
        if (view instanceof TextView && ((TextView) view).getText().toString().contains(needle)) return true;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (containsText(group.getChildAt(i), needle)) return true;
            }
        }
        return false;
    }
}
