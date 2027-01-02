// Minimal bootstrap shell for the first Tizen slice (before UI screens are designed
// and approved). Initializes `tizen-bridge.js`, records remote Back presses and
// visibility changes, and exposes `window.__nightjarTizenState` for automated tests.
(function () {
  'use strict';

  var win = typeof window !== 'undefined' ? window : self;
  var bridge = win.NightjarTizen;
  var statusEl = document.getElementById('status');
  var diagEl = document.getElementById('diag');

  var state = {
    ready: false,
    keys: null,
    capabilities: null,
    backCount: 0,
    visibilityChanges: 0,
    lastError: null,
  };

  function render() {
    if (statusEl) {
      statusEl.textContent = state.ready ? 'Bootstrap ready (shell slice)' : 'Starting…';
    }
    if (diagEl) {
      diagEl.textContent = JSON.stringify(state, null, 2);
    }
  }

  try {
    state.keys = bridge.registerRemoteKeys();
    state.capabilities = bridge.probeCapabilities();
    document.addEventListener('keydown', function (event) {
      if (bridge.isBackKeyEvent(event)) {
        state.backCount += 1;
        event.preventDefault();
        render();
      }
    });
    document.addEventListener('visibilitychange', function () {
      state.visibilityChanges += 1;
      render();
    });
    state.ready = true;
  } catch (err) {
    state.lastError = String(err);
  }

  win.__nightjarTizenState = state;
  render();
})();
