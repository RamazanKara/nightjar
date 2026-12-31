package com.limelight.binding.input.pad;

import com.limelight.nvstream.input.MouseButtonPacket;

import org.junit.Test;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Pure-JVM tests for {@link PadCustomButtonCodec}, {@link PadTouchZone}, and {@link PadCustomButton}
 * backward compatibility, percent-escaping, caps, JSON Hub Sync round-trip, and old-client safety.
 */
public class PadCustomButtonCodecTest {

    @Test public void emptyLayoutSerializesToExactV1WithoutNewTokens() {
        PadLayout empty = new PadLayout();
        assertEquals("v1", empty.serialize());
        assertTrue(empty.touchZones().isEmpty());
        assertTrue(empty.customButtons().isEmpty());
    }

    @Test public void codecRoundTripsZonesAndCustomButtonsWithEscapedLabels() {
        PadLayout layout = new PadLayout();
        PadTouchZone move = new PadTouchZone("zone_m", PadTouchZone.Kind.MOVE_WASD, 0f, 0.1f, 0.45f, 0.95f);
        move.setOpacity(15);
        move.autoSprint = true;
        move.setSprintThreshold(0.88f);
        move.setDeadzone(0.12f);
        layout.addTouchZone(move);

        PadTouchZone look = new PadTouchZone("zone_l", PadTouchZone.Kind.LOOK_MOUSE, 0.45f, 0f, 1f, 1f);
        look.setOpacity(0);
        look.setSensitivityPercent(185);
        look.invertY = true;
        look.setAccelerationCurve("strong");
        look.tapAction = PadTouchZone.TapAction.RIGHT_CLICK;
        layout.addTouchZone(look);

        PadCustomButton special = PadCustomButton.chord("b1", new int[] {0xA2, 0xA0, 0x43},
                "C=1|2,3%ü", 0.75f, 0.42f);
        special.shape = PadCustomButton.Shape.PILL;
        special.setSize(1.25f, 0.9f);
        special.setOpacity(75);
        special.toggle = true;
        special.dragAim = true;
        layout.addCustomButton(special);

        PadCustomButton wheel = PadCustomButton.scroll("b2", -1, "Dn", 0.85f, 0.72f);
        wheel.shape = PadCustomButton.Shape.RECT;
        layout.addCustomButton(wheel);

        PadCustomButton mouse = PadCustomButton.mouse("b3", MouseButtonPacket.BUTTON_X1, "Side", 0.62f, 0.62f);
        layout.addCustomButton(mouse);

        String wire = layout.serialize();
        assertFalse("Wire format must not emit ambiguous 'B' control token", wire.contains("|B,"));
        assertTrue(wire.contains("|zone="));
        assertTrue(wire.contains("|kbm="));

        PadLayout parsed = PadLayout.parse(wire);
        assertEquals(2, parsed.touchZones().size());
        PadTouchZone pm = parsed.touchZone("zone_m");
        assertEquals(PadTouchZone.Kind.MOVE_WASD, pm.kind);
        assertEquals(15, pm.opacity);
        assertTrue(pm.autoSprint);
        assertEquals(0.88f, pm.sprintThreshold, 0.005f);
        assertEquals(0.12f, pm.deadzone, 0.005f);

        PadTouchZone pl = parsed.touchZone("zone_l");
        assertEquals(PadTouchZone.Kind.LOOK_MOUSE, pl.kind);
        assertEquals(0, pl.opacity);
        assertEquals(185, pl.sensitivityPercent);
        assertTrue(pl.invertY);
        assertEquals("strong", pl.accelerationCurve);
        assertEquals(PadTouchZone.TapAction.RIGHT_CLICK, pl.tapAction);

        assertEquals(3, parsed.customButtons().size());
        PadCustomButton ps = parsed.customButton("b1");
        assertEquals(PadCustomButton.BindingKind.KEY_CHORD, ps.bindingKind);
        assertArrayEquals(new int[] {0xA2, 0xA0, 0x43}, ps.keys());
        assertEquals("C=1|2,3%ü", ps.label);
        assertEquals(PadCustomButton.Shape.PILL, ps.shape);
        assertTrue(ps.toggle);
        assertTrue(ps.dragAim);

        PadCustomButton pw = parsed.customButton("b2");
        assertEquals(PadCustomButton.BindingKind.MOUSE_SCROLL, pw.bindingKind);
        assertEquals(-1, pw.scrollDirection);
        assertEquals(PadCustomButton.Shape.RECT, pw.shape);
    }

    @Test public void olderNightjarDecoderIgnoresZoneAndKbmTokensWhileKeepingControls() {
        PadLayout layout = new PadLayout();
        layout.spec(PadLayout.Control.A).cx = 0.80f;
        layout.spec(PadLayout.Control.A).cy = 0.70f;
        layout.addTouchZone(new PadTouchZone("z1", PadTouchZone.Kind.LOOK_MOUSE, 0.5f, 0f, 1f, 1f));
        layout.addCustomButton(PadCustomButton.key("k1", 0x43, "C", 0.7f, 0.5f));
        String wire = layout.serialize();

        // Simulate an older PadLayoutCodec build that splits on '|' and ignores tokens whose
        // first comma field does not match PadLayout.Control.named(...).
        String[] parts = wire.split("\\|");
        int unknownTokens = 0;
        boolean sawControlA = false;
        for (int i = 1; i < parts.length; i++) {
            String[] fields = parts[i].split(",", -1);
            if (PadLayout.Control.named(fields[0]) != null) {
                if ("A".equals(fields[0])) sawControlA = true;
            } else {
                unknownTokens++;
            }
        }
        assertTrue(sawControlA);
        assertTrue(wire.contains("|aim=relative|"));
        assertEquals(3, unknownTokens); // Camera units, zone and custom button.
        assertFalse(PadLayout.parse(wire).legacyMouseAim);
        assertTrue(PadLayout.parse(wire.replace("|aim=relative", "")).legacyMouseAim);
    }

    @Test public void enforcesMaxCapsOnZonesAndButtonsAndJsonSyncRoundTrip() {
        PadLayout layout = new PadLayout();
        for (int i = 0; i < 10; i++) {
            layout.addTouchZone(new PadTouchZone("z" + i, PadTouchZone.Kind.LOOK_MOUSE, 0.5f, 0f, 1f, 1f));
        }
        for (int i = 0; i < PadCustomButton.MAX_CUSTOM_BUTTONS + 10; i++) {
            layout.addCustomButton(PadCustomButton.key("b" + i, 0x41 + (i % 26), "", 0.5f, 0.5f));
        }
        assertEquals(PadTouchZone.MAX_ZONES, layout.touchZones().size());
        assertEquals(PadCustomButton.MAX_CUSTOM_BUTTONS, layout.customButtons().size());

        String json = PadCustomButtonCodec.toJson(layout);
        PadLayout imported = new PadLayout();
        assertTrue(PadCustomButtonCodec.applyJson(imported, json));
        assertEquals(PadTouchZone.MAX_ZONES, imported.touchZones().size());
        assertEquals(PadCustomButton.MAX_CUSTOM_BUTTONS, imported.customButtons().size());
        assertEquals("b0", imported.customButtons().get(0).id);
        assertFalse(PadCustomButtonCodec.applyJson(imported, "{bad"));
    }

    @Test public void supportsMoreThanTwentyFourCustomButtonsThroughWireAndJson() {
        PadLayout layout = new PadLayout();
        for (int i = 0; i < 40; i++) {
            layout.addCustomButton(PadCustomButton.key("k" + i, 0x41 + (i % 26), "K" + i, 0.5f, 0.5f));
        }
        assertEquals(40, layout.customButtons().size());

        PadLayout fromWire = PadLayout.parse(layout.serialize());
        assertEquals(40, fromWire.customButtons().size());
        assertEquals("K39", fromWire.customButton("k39").effectiveLabel());

        PadLayout fromJson = new PadLayout();
        assertTrue(PadCustomButtonCodec.applyJson(fromJson, PadCustomButtonCodec.toJson(layout)));
        assertEquals(40, fromJson.customButtons().size());
        assertEquals("K39", fromJson.customButton("k39").effectiveLabel());
    }

    @Test public void gamepadButtonsRoundTripThroughWireAndJson() {
        PadLayout layout = new PadLayout();
        PadCustomButton lb = PadCustomButton.gamepad("g1", PadCustomButton.GamepadInput.LB, "L1", 0.25f, 0.20f);
        PadCustomButton rt = PadCustomButton.gamepad("g2", PadCustomButton.GamepadInput.RT, "", 0.75f, 0.20f);
        rt.toggle = true;
        PadCustomButton lbDup = lb.duplicate("g3");
        layout.addCustomButton(lb);
        layout.addCustomButton(rt);
        layout.addCustomButton(lbDup);

        PadLayout fromWire = PadLayout.parse(layout.serialize());
        assertEquals(3, fromWire.customButtons().size());
        assertEquals(PadCustomButton.BindingKind.GAMEPAD_BUTTON, fromWire.customButton("g1").bindingKind);
        assertEquals(PadCustomButton.GamepadInput.LB, fromWire.customButton("g1").gamepadInput);
        assertEquals("L1", fromWire.customButton("g1").effectiveLabel());
        assertEquals(PadCustomButton.GamepadInput.RT, fromWire.customButton("g2").gamepadInput);
        assertEquals("RT", fromWire.customButton("g2").effectiveLabel());
        assertTrue(fromWire.customButton("g2").toggle);
        assertEquals(PadCustomButton.GamepadInput.LB, fromWire.customButton("g3").gamepadInput);

        PadLayout fromJson = new PadLayout();
        assertTrue(PadCustomButtonCodec.applyJson(fromJson, PadCustomButtonCodec.toJson(layout)));
        assertEquals(3, fromJson.customButtons().size());
        assertEquals(PadCustomButton.GamepadInput.LB, fromJson.customButton("g1").gamepadInput);
        assertEquals(PadCustomButton.GamepadInput.RT, fromJson.customButton("g2").gamepadInput);
        assertEquals(PadCustomButton.GamepadInput.LB, fromJson.customButton("g3").gamepadInput);
    }

    @Test public void oldV1WireStringsWithoutTrailingFieldsParseWithDefaults() {
        // Legacy v1 layout with 6-field control, 14-field zone, and 12-field kbm token.
        String legacyWire = "v1"
                + "|WASD,0.200,0.650,1.100,0,0"
                + "|zone=z_old,MOVE_WASD,0.000,0.200,0.450,0.950,25,1,0.85,0.10,100,0,linear,NONE"
                + "|kbm=b_old,ROUND,KEY,46,0.750,0.500,1.000,1.000,80,0,0,F";
        PadLayout parsed = PadLayout.parse(legacyWire);

        PadLayout.Spec wasd = parsed.spec(PadLayout.Control.WASD);
        assertEquals(PadHapticStyle.INHERIT, wasd.haptic);

        PadTouchZone zone = parsed.touchZone("z_old");
        assertEquals(25, zone.opacity);
        assertEquals(PadTouchZone.INDICATOR_OPACITY_INHERIT, zone.indicatorOpacity);
        assertEquals(25, zone.effectiveIndicatorOpacity());

        PadCustomButton btn = parsed.customButton("b_old");
        assertEquals(PadCustomButton.BindingKind.KEY, btn.bindingKind);
        assertEquals(0x46, btn.keys()[0]);
        assertEquals("F", btn.label);
        assertEquals(PadCustomButton.Icon.NONE, btn.icon);
        assertEquals(PadHapticStyle.INHERIT, btn.haptic);
        assertEquals(null, btn.secondary);

        // Default new fields must NOT add extra trailing tokens to standard controls or legacy-compatible items.
        PadLayout clean = new PadLayout();
        clean.spec(PadLayout.Control.A).cx = 0.80f;
        clean.spec(PadLayout.Control.A).cy = 0.70f;
        String cleanWire = clean.serialize();
        assertFalse("Default haptic should not serialize a 10th field", cleanWire.contains("INHERIT"));
    }

    private static PadTouchZone saved(PadTouchZone.Kind kind, float deadzone, int game, boolean json) {
        PadLayout layout = new PadLayout();
        PadTouchZone zone = new PadTouchZone("look", kind, 0, 0, 1, 1);
        zone.setDeadzone(deadzone);
        zone.setGameDeadzonePercent(game);
        layout.addTouchZone(zone);
        PadLayout read = json ? new PadLayout() : PadLayout.parse(layout.serialize());
        if (json) assertTrue(PadCustomButtonCodec.applyJson(read, PadCustomButtonCodec.toJson(layout)));
        assertEquals("a second save changes nothing", layout.serialize(), read.serialize());
        return read.touchZone("look");
    }

    @Test public void everyGameDeadzoneIsKeptInTheFieldOldVersionsHandOn() {
        for (boolean json : new boolean[]{false, true}) {
            for (int game = 0; game <= PadTouchZone.MAX_GAME_DEADZONE; game++) {
                PadTouchZone zone = saved(PadTouchZone.Kind.LOOK_STICK, .08f, game, json);
                assertEquals(game, zone.gameDeadzonePercent);
                assertEquals(.08f, zone.deadzone, 0);
            }
            // A Move zone's own deadzone never becomes one of the game, however large.
            PadTouchZone move = saved(PadTouchZone.Kind.MOVE_STICK, .74f, 24, json);
            assertEquals(.74f, move.deadzone, .001f);
            assertEquals(PadTouchZone.DEFAULT_GAME_DEADZONE, move.gameDeadzonePercent);
        }
        // What 8.3 reads and writes: the same 14 fields, the tenth a number up to 0.90 with two decimals.
        PadLayout layout = new PadLayout();
        PadTouchZone zone = new PadTouchZone("look", PadTouchZone.Kind.LOOK_STICK, 0, 0, 1, 1);
        layout.addTouchZone(zone);
        String before = layout.serialize();
        assertTrue(before, before.contains(",0.08,"));
        zone.setGameDeadzonePercent(40);
        assertEquals(before.replace(",0.08,", ",0.90,"), layout.serialize());
    }

    /** A Look (Stick) zone from 8.3: whatever its unused deadzone says, it reads as before and skips the same 10 %. */
    @Test public void savedLooksWithoutAChoiceStayAsTheyAre() {
        for (boolean json : new boolean[]{false, true}) {
            for (int percent = 0; percent <= 40; percent++) {
                PadTouchZone zone = saved(PadTouchZone.Kind.LOOK_STICK, percent / 100f, PadTouchZone.DEFAULT_GAME_DEADZONE, json);
                assertEquals(percent / 100f, zone.deadzone, .001f);
                assertEquals(10, zone.gameDeadzonePercent);
            }
        }
        PadLayout layout = new PadLayout();
        layout.addTouchZone(new PadTouchZone("look", PadTouchZone.Kind.LOOK_STICK, 0, 0, 1, 1));
        PadTouchZone negative = PadLayout.parse(layout.serialize().replace(",0.08,", ",-0.20,")).touchZone("look");
        assertEquals("8.3 read a negative one as 0 as well", 0, negative.deadzone, 0);
        assertEquals(10, negative.gameDeadzonePercent);
    }

    @Test public void polishFieldsRoundTripThroughWireAndJson() {
        PadLayout layout = new PadLayout();

        // Per-control haptic style on WASD stick & A button (with explicit strength and OFF mode).
        layout.spec(PadLayout.Control.WASD).haptic = PadHapticStyle.of(PadHapticStyle.Mode.HEAVY, 85);
        layout.spec(PadLayout.Control.A).haptic = PadHapticStyle.of(PadHapticStyle.Mode.DOUBLE_CLICK, 0);
        layout.spec(PadLayout.Control.B).haptic = PadHapticStyle.of(PadHapticStyle.Mode.OFF, 0);

        // Zone with 0% box opacity and independent 70% stick opacity.
        PadTouchZone wasdZone = new PadTouchZone("z_wasd", PadTouchZone.Kind.MOVE_WASD, 0f, 0.25f, 0.45f, 0.95f);
        wasdZone.setOpacity(0);
        wasdZone.setIndicatorOpacity(70);
        wasdZone.autoSprint = true;
        layout.addTouchZone(wasdZone);

        PadTouchZone lookZone = new PadTouchZone("z_look", PadTouchZone.Kind.LOOK_MOUSE, 0.45f, 0f, 1f, 1f);
        lookZone.setOpacity(20);
        lookZone.setIndicatorOpacity(PadTouchZone.INDICATOR_OPACITY_INHERIT);
        layout.addTouchZone(lookZone);

        // Dual-action button: Primary KEY(F) + Secondary SWITCH_LAYOUT("driving_1", toggleBack=true) + Icon + Haptic.
        PadCustomButton enterCar = PadCustomButton.key("b_car", 0x46, "Car", 0.72f, 0.44f);
        enterCar.setIcon(PadCustomButton.Icon.VEHICLE);
        enterCar.setHaptic(PadHapticStyle.of(PadHapticStyle.Mode.MEDIUM, 65));
        enterCar.setSecondary(PadButtonAction.switchLayout("driving_1", true));
        layout.addCustomButton(enterCar);

        // Standalone primary SWITCH_LAYOUT button with SWAP_LAYOUT icon.
        PadCustomButton swapBtn = PadCustomButton.switchLayout("b_swap", "fps_preset", false, "FPS", 0.55f, 0.20f);
        swapBtn.setIcon(PadCustomButton.Icon.SWAP_LAYOUT);
        swapBtn.setHaptic(PadHapticStyle.of(PadHapticStyle.Mode.LIGHT, 40));
        layout.addCustomButton(swapBtn);

        // Dual-action button with secondary KEY_CHORD.
        PadCustomButton combo = PadCustomButton.mouse("b_combo", MouseButtonPacket.BUTTON_LEFT, "Fire", 0.85f, 0.65f);
        combo.setIcon(PadCustomButton.Icon.FIRE);
        combo.setSecondary(PadButtonAction.chord(new int[] {0xA0, 0x45}));
        layout.addCustomButton(combo);

        // Dual-action button with secondary GAMEPAD_BUTTON.
        PadCustomButton padCombo = PadCustomButton.gamepad("b_pad", PadCustomButton.GamepadInput.LT, "", 0.20f, 0.30f);
        padCombo.setIcon(PadCustomButton.Icon.SCOPE);
        padCombo.setSecondary(PadButtonAction.gamepad(PadCustomButton.GamepadInput.RT));
        layout.addCustomButton(padCombo);

        // Dual-action button with secondary MOUSE_SCROLL.
        PadCustomButton scrollCombo = PadCustomButton.key("b_scr", 0x52, "R", 0.62f, 0.78f);
        scrollCombo.setIcon(PadCustomButton.Icon.RELOAD);
        scrollCombo.setSecondary(PadButtonAction.scroll(-1));
        layout.addCustomButton(scrollCombo);

        String wire = layout.serialize();
        PadLayout fromWire = PadLayout.parse(wire);

        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.HEAVY, 85), fromWire.spec(PadLayout.Control.WASD).haptic);
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.DOUBLE_CLICK, 0), fromWire.spec(PadLayout.Control.A).haptic);
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.OFF, 0), fromWire.spec(PadLayout.Control.B).haptic);

        PadTouchZone pw = fromWire.touchZone("z_wasd");
        assertEquals(0, pw.opacity);
        assertEquals(70, pw.indicatorOpacity);
        assertEquals(70, pw.effectiveIndicatorOpacity());

        PadTouchZone pl = fromWire.touchZone("z_look");
        assertEquals(20, pl.opacity);
        assertEquals(PadTouchZone.INDICATOR_OPACITY_INHERIT, pl.indicatorOpacity);
        assertEquals(20, pl.effectiveIndicatorOpacity());

        PadCustomButton pCar = fromWire.customButton("b_car");
        assertEquals(PadCustomButton.Icon.VEHICLE, pCar.icon);
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.MEDIUM, 65), pCar.haptic);
        assertTrue(pCar.hasSwitchLayout());
        assertEquals("driving_1", pCar.switchTargetPresetId());
        assertTrue(pCar.isSwitchToggleBack());
        assertEquals(PadCustomButton.BindingKind.SWITCH_LAYOUT, pCar.secondary.bindingKind);

        PadCustomButton pSwap = fromWire.customButton("b_swap");
        assertEquals(PadCustomButton.BindingKind.SWITCH_LAYOUT, pSwap.bindingKind);
        assertEquals("fps_preset", pSwap.switchPresetId);
        assertFalse(pSwap.switchToggleBack);
        assertEquals(PadCustomButton.Icon.SWAP_LAYOUT, pSwap.icon);
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.LIGHT, 40), pSwap.haptic);

        PadCustomButton pCombo = fromWire.customButton("b_combo");
        assertEquals(PadCustomButton.BindingKind.KEY_CHORD, pCombo.secondary.bindingKind);
        assertArrayEquals(new int[] {0xA0, 0x45}, pCombo.secondary.keys());

        PadCustomButton pPad = fromWire.customButton("b_pad");
        assertEquals(PadCustomButton.BindingKind.GAMEPAD_BUTTON, pPad.secondary.bindingKind);
        assertEquals(PadCustomButton.GamepadInput.RT, pPad.secondary.gamepadInput);

        PadCustomButton pScr = fromWire.customButton("b_scr");
        assertEquals(PadCustomButton.BindingKind.MOUSE_SCROLL, pScr.secondary.bindingKind);
        assertEquals(-1, pScr.secondary.scrollDirection);

        // JSON Hub Sync round-trip preserves all new zone and button fields too.
        String json = PadCustomButtonCodec.toJson(layout);
        PadLayout fromJson = new PadLayout();
        assertTrue(PadCustomButtonCodec.applyJson(fromJson, json));
        assertEquals(70, fromJson.touchZone("z_wasd").indicatorOpacity);
        assertEquals(PadTouchZone.INDICATOR_OPACITY_INHERIT, fromJson.touchZone("z_look").indicatorOpacity);
        assertEquals(PadCustomButton.Icon.VEHICLE, fromJson.customButton("b_car").icon);
        assertEquals(PadHapticStyle.of(PadHapticStyle.Mode.MEDIUM, 65), fromJson.customButton("b_car").haptic);
        assertEquals("driving_1", fromJson.customButton("b_car").switchTargetPresetId());
        assertTrue(fromJson.customButton("b_car").isSwitchToggleBack());
        assertEquals(PadCustomButton.BindingKind.SWITCH_LAYOUT, fromJson.customButton("b_swap").bindingKind);
        assertEquals("fps_preset", fromJson.customButton("b_swap").switchPresetId);
        assertArrayEquals(new int[] {0xA0, 0x45}, fromJson.customButton("b_combo").secondary.keys());
        assertEquals(PadCustomButton.GamepadInput.RT, fromJson.customButton("b_pad").secondary.gamepadInput);
        assertEquals(-1, fromJson.customButton("b_scr").secondary.scrollDirection);
    }

    @Test public void allCustomButtonIconsRoundTripAndFpsPresetsHaveIcons() {
        PadLayout layout = new PadLayout();
        PadCustomButton.Icon[] icons = PadCustomButton.Icon.values();
        for (int i = 0; i < icons.length; i++) {
            PadCustomButton b = PadCustomButton.key("ic_" + i, 0x41 + i, "", 0.5f, 0.5f);
            b.setIcon(icons[i]);
            layout.addCustomButton(b);
        }
        PadLayout parsed = PadLayout.parse(layout.serialize());
        for (int i = 0; i < icons.length; i++) {
            assertEquals(icons[i], parsed.customButton("ic_" + i).icon);
        }

        PadLayout fpsKbm = new PadLayout();
        PadFpsPresets.apply(fpsKbm, PadFpsPresets.Preset.FPS_KBM);
        assertEquals(PadCustomButton.Icon.FIRE, fpsKbm.customButton("fire").icon);
        assertEquals(PadCustomButton.Icon.SCOPE, fpsKbm.customButton("scope").icon);
        assertEquals(PadCustomButton.Icon.RELOAD, fpsKbm.customButton("reload").icon);
        assertEquals(PadCustomButton.Icon.JUMP, fpsKbm.customButton("jump").icon);
        assertEquals(PadCustomButton.Icon.CROUCH, fpsKbm.customButton("crouch").icon);
    }
}
