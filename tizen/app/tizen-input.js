// Gamepad API, rumble/vibration, Samsung TV remote key mapping, keyboard/mouse
// input, and TV visibility pause/resume wiring for Nightjar on Samsung Tizen TVs.
//
// Zero-timestamp phantom gamepad slot filtering ported from brightcraft/moonlight-tizen
// v1.20.0 (GPL-3.0, wasm/gamepad.cpp, PR #192; see NOTICE and rust/THIRD_PARTY.md).
(function (root) {
  'use strict';

  // Moonlight / XInput controller button bitmask (client/protocol/engine/src/input/event.rs).
  var BTN = {
    UP: 0x0001,
    DOWN: 0x0002,
    LEFT: 0x0004,
    RIGHT: 0x0008,
    PLAY: 0x0010,
    BACK: 0x0020,
    LS_CLK: 0x0040,
    RS_CLK: 0x0080,
    LB: 0x0100,
    RB: 0x0200,
    SPECIAL: 0x0400,
    A: 0x1000,
    B: 0x2000,
    X: 0x4000,
    Y: 0x8000,
  };

  // Samsung TV remote keyCode -> Windows Virtual-Key (VK_*) mapping for live stream input.
  var REMOTE_VK_MAP = {
    37: 0x25,    // ArrowLeft -> VK_LEFT
    38: 0x26,    // ArrowUp -> VK_UP
    39: 0x27,    // ArrowRight -> VK_RIGHT
    40: 0x28,    // ArrowDown -> VK_DOWN
    13: 0x0d,    // Enter/OK -> VK_RETURN
    10009: 0x1b, // Samsung Back -> VK_ESCAPE
    10252: 0xb3, // Samsung MediaPlayPause -> VK_MEDIA_PLAY_PAUSE
    415: 0xb3,   // MediaPlay -> VK_MEDIA_PLAY_PAUSE
    19: 0xb3,    // MediaPause -> VK_MEDIA_PLAY_PAUSE
    413: 0xb2,   // MediaStop -> VK_MEDIA_STOP
    412: 0xb1,   // MediaRewind -> VK_MEDIA_PREV_TRACK
    417: 0xb0,   // MediaFastForward -> VK_MEDIA_NEXT_TRACK
    403: 0x70,   // ColorF0Red -> VK_F1
    404: 0x71,   // ColorF1Green -> VK_F2
    405: 0x72,   // ColorF2Yellow -> VK_F3
    406: 0x73,   // ColorF3Blue -> VK_F4
  };

  function axisToI16(value, invert) {
    var v = typeof value === 'number' && isFinite(value) ? value : 0;
    if (invert) v = -v;
    if (Math.abs(v) < 0.08) v = 0; // small analog deadzone
    if (v <= -1) return -32768;
    if (v >= 1) return 32767;
    return Math.round(v * 32767);
  }

  function triggerToU8(btn) {
    if (!btn) return 0;
    var v = typeof btn.value === 'number' ? btn.value : btn.pressed ? 1 : 0;
    return Math.max(0, Math.min(255, Math.round(v * 255)));
  }

  // Filter out Tizen's zero-timestamp phantom gamepad placeholders (brightcraft PR #192).
  function isRealGamepad(pad) {
    if (!pad || !pad.connected) return false;
    if (typeof pad.timestamp === 'number' && pad.timestamp === 0) return false;
    return true;
  }

  function mapStandardGamepad(pad) {
    var b = pad.buttons || [];
    var a = pad.axes || [];
    var flags = 0;
    if (b[0] && b[0].pressed) flags |= BTN.A;
    if (b[1] && b[1].pressed) flags |= BTN.B;
    if (b[2] && b[2].pressed) flags |= BTN.X;
    if (b[3] && b[3].pressed) flags |= BTN.Y;
    if (b[4] && b[4].pressed) flags |= BTN.LB;
    if (b[5] && b[5].pressed) flags |= BTN.RB;
    if (b[8] && b[8].pressed) flags |= BTN.BACK;
    if (b[9] && b[9].pressed) flags |= BTN.PLAY;
    if (b[10] && b[10].pressed) flags |= BTN.LS_CLK;
    if (b[11] && b[11].pressed) flags |= BTN.RS_CLK;
    if (b[12] && b[12].pressed) flags |= BTN.UP;
    if (b[13] && b[13].pressed) flags |= BTN.DOWN;
    if (b[14] && b[14].pressed) flags |= BTN.LEFT;
    if (b[15] && b[15].pressed) flags |= BTN.RIGHT;
    if (b[16] && b[16].pressed) flags |= BTN.SPECIAL;

    return {
      buttons: flags,
      leftTrigger: triggerToU8(b[6]),
      rightTrigger: triggerToU8(b[7]),
      leftX: axisToI16(a[0], false),
      leftY: axisToI16(a[1], true),
      rightX: axisToI16(a[2], false),
      rightY: axisToI16(a[3], true),
    };
  }

  function applyRumbleToGamepad(pad, lowFreq, highFreq, durationMs) {
    if (!pad || !pad.vibrationActuator) return false;
    var act = pad.vibrationActuator;
    var strong = Math.max(0, Math.min(1, (lowFreq || 0) / 65535));
    var weak = Math.max(0, Math.min(1, (highFreq || 0) / 65535));
    if (typeof act.playEffect === 'function') {
      var res = act.playEffect('dual-rumble', {
        startDelay: 0,
        duration: durationMs || 250,
        weakMagnitude: weak,
        strongMagnitude: strong,
      });
      if (res && typeof res.catch === 'function') res.catch(function () {});
      return true;
    }
    return false;
  }

  function createInputController(options) {
    var nav = (options && options.navigator) || root.navigator;
    var sendGamepad = (options && options.sendGamepad) || function () {};
    var sendKey = (options && options.sendKey) || function () {};
    var sendMouseMove = (options && options.sendMouseMove) || function () {};
    var sendMouseButton = (options && options.sendMouseButton) || function () {};
    var onRemoteBack = (options && options.onRemoteBack) || null;
    var paused = false;
    var activePads = [];

    function getRealPads() {
      if (!nav || typeof nav.getGamepads !== 'function') return [];
      var raw = nav.getGamepads() || [];
      var real = [];
      for (var i = 0; i < raw.length && real.length < 4; i++) {
        if (isRealGamepad(raw[i])) real.push(raw[i]);
      }
      return real;
    }

    function pollGamepads() {
      if (paused) return 0;
      var pads = getRealPads();
      activePads = pads;
      var activeMask = 0;
      for (var i = 0; i < pads.length; i++) activeMask |= 1 << i;
      for (var j = 0; j < pads.length; j++) {
        var state = mapStandardGamepad(pads[j]);
        sendGamepad({
          number: j,
          activeMask: activeMask,
          buttons: state.buttons,
          leftTrigger: state.leftTrigger,
          rightTrigger: state.rightTrigger,
          leftX: state.leftX,
          leftY: state.leftY,
          rightX: state.rightX,
          rightY: state.rightY,
        });
      }
      return pads.length;
    }

    function handleRumble(controllerIndex, lowFreq, highFreq) {
      var pads = getRealPads();
      var pad = pads[controllerIndex] || activePads[controllerIndex] || null;
      return applyRumbleToGamepad(pad, lowFreq, highFreq, lowFreq || highFreq ? 300 : 0);
    }

    function stopAllRumble() {
      var pads = getRealPads();
      for (var i = 0; i < pads.length; i++) {
        applyRumbleToGamepad(pads[i], 0, 0, 0);
      }
    }

    function handleKeyEvent(event, down) {
      if (paused || !event) return false;
      var code = event.keyCode;
      if (code === 10009 && onRemoteBack && down) {
        onRemoteBack(event);
        return true;
      }
      var vk = REMOTE_VK_MAP[code];
      if (!vk && code >= 8 && code <= 222) {
        vk = code;
      }
      if (!vk) return false;
      var mods = 0;
      if (event.shiftKey) mods |= 0x01;
      if (event.ctrlKey) mods |= 0x02;
      if (event.altKey) mods |= 0x04;
      sendKey(vk, down, mods);
      return true;
    }

    function setPaused(next) {
      paused = Boolean(next);
      if (paused) stopAllRumble();
    }

    return {
      pollGamepads: pollGamepads,
      handleRumble: handleRumble,
      stopAllRumble: stopAllRumble,
      handleKeyEvent: handleKeyEvent,
      sendMouseMove: sendMouseMove,
      sendMouseButton: sendMouseButton,
      setPaused: setPaused,
    };
  }

  root.NightjarTizenInput = {
    BTN: BTN,
    REMOTE_VK_MAP: REMOTE_VK_MAP,
    isRealGamepad: isRealGamepad,
    mapStandardGamepad: mapStandardGamepad,
    applyRumbleToGamepad: applyRumbleToGamepad,
    createInputController: createInputController,
  };
})(typeof self !== 'undefined' ? self : (typeof window !== 'undefined' ? window : (typeof global !== 'undefined' ? global : this)));
