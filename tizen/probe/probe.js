// Two-minute Samsung TV hardware probe for Nightjar (schema v3).
// Produces a strictly redacted capability report with zero personal data
// (no IP addresses, no DUID, no serial numbers, no account or host names).
// Displays a compact above-the-fold summary for a single 1080p phone photo
// plus arrow-scrollable full JSON below, and overwrites any previous report file.
(function () {
  'use strict';

  var win = typeof window !== 'undefined' ? window : self;
  var statusEl = document.getElementById('status');
  var summaryEl = document.getElementById('summary');
  var reportEl = document.getElementById('report');
  var bridge = win.NightjarTizen;
  var emssHostApi = win.NightjarTizenEmssHost;
  var wasmRuntime = win.NightjarTizenWasm;

  var VIDEO_PROBES = [
    { id: 'h264_1080p60', mimeType: 'video/mp4; codecs="avc1.64002A"', width: 1920, height: 1080, fps: 60 },
    { id: 'h264_4k60', mimeType: 'video/mp4; codecs="avc1.640034"', width: 3840, height: 2160, fps: 60 },
    { id: 'hevc_4k60_8bit', mimeType: 'video/mp4; codecs="hev1.1.6.L153.B0"', width: 3840, height: 2160, fps: 60 },
    { id: 'hevc_4k60_hdr10', mimeType: 'video/mp4; codecs="hev1.2.4.L153.B0"', width: 3840, height: 2160, fps: 60 },
    { id: 'hevc_4k120_hdr10', mimeType: 'video/mp4; codecs="hev1.2.4.L156.B0"', width: 3840, height: 2160, fps: 120 },
    { id: 'av1_4k60_8bit', mimeType: 'video/mp4; codecs="av01.0.13M.08"', width: 3840, height: 2160, fps: 60 },
    { id: 'av1_4k60_hdr10', mimeType: 'video/mp4; codecs="av01.0.13M.10"', width: 3840, height: 2160, fps: 60 },
    { id: 'av1_4k120_hdr10', mimeType: 'video/mp4; codecs="av01.0.14M.10"', width: 3840, height: 2160, fps: 120 },
  ];

  var AUDIO_PROBES = [
    { id: 'pcm_stereo_48k', channelLayout: 'ChannelLayoutStereo' },
    { id: 'pcm_5_1_48k', channelLayout: 'ChannelLayout5_1' },
    { id: 'pcm_7_1_48k', channelLayout: 'ChannelLayout7_1' },
  ];

  function parseVersions(ua) {
    var text = typeof ua === 'string' ? ua : '';
    var tizenMatch = /Tizen\s+(\d+(?:\.\d+)?)/i.exec(text);
    var chromeMajor =
      bridge && typeof bridge.extractChromiumMajor === 'function'
        ? bridge.extractChromiumMajor(text)
        : null;
    if (chromeMajor == null) {
      var chromeMatch =
        /Chrom(?:e|ium)\/(\d+)/i.exec(text) ||
        /(?:Gecko\)| )\s*(\d+)\.\d+\.\d+\.\d+\/\d+(?:\.\d+)?\s+TV\b/i.exec(text);
      chromeMajor = chromeMatch ? Number(chromeMatch[1]) : null;
    }
    return {
      tizenVersion: tizenMatch ? tizenMatch[1] : 'unknown',
      chromiumMajor: chromeMajor,
    };
  }

  function sanitizeApis(apis) {
    return (apis || []).map(function (a) {
      return {
        name: String(a.name || ''),
        version: String(a.version || ''),
        apiLevels: Array.isArray(a.apiLevels) ? a.apiLevels.map(Number) : [],
        features: Array.isArray(a.features) ? a.features.map(String) : [],
      };
    });
  }

  function probeValidators(tw) {
    var video = {};
    var audio = {};
    var Track = tw && tw.ElementaryMediaTrack;
    if (Track && typeof Track.ValidateVideoConfig === 'function') {
      for (var i = 0; i < VIDEO_PROBES.length; i++) {
        var p = VIDEO_PROBES[i];
        try {
          video[p.id] = String(
            Track.ValidateVideoConfig(
              {
                mimeType: p.mimeType,
                extradata: new Uint8Array(0),
                decodingMode: 'hardware',
                width: p.width,
                height: p.height,
                framerateNum: p.fps,
                framerateDen: 1,
              },
              'latency-mode-ultra-low',
              'rendering-mode-media-element',
            ),
          );
        } catch (err) {
          video[p.id] = 'throw:' + String(err && err.name ? err.name : 'error');
        }
      }
    }
    if (Track && typeof Track.ValidateAudioConfig === 'function') {
      for (var j = 0; j < AUDIO_PROBES.length; j++) {
        var ap = AUDIO_PROBES[j];
        try {
          audio[ap.id] = String(
            Track.ValidateAudioConfig({
              mimeType: 'audio/webm; codecs="pcm"',
              extradata: new Uint8Array(0),
              decodingMode: 'hardware',
              sampleFormat: 'SampleFormatS16',
              channelLayout: ap.channelLayout,
              samplesPerSecond: 48000,
            }),
          );
        } catch (err) {
          audio[ap.id] = 'throw:' + String(err && err.name ? err.name : 'error');
        }
      }
    }
    return { video: video, audio: audio };
  }

  function probeScreenSaver() {
    try {
      var appcommon = win.webapis && win.webapis.appcommon;
      if (!appcommon || typeof appcommon.setScreenSaver !== 'function') {
        return { available: false, toggleOk: false };
      }
      var state = appcommon.AppCommonScreenSaverState || { SCREEN_SAVER_OFF: 0, SCREEN_SAVER_ON: 1 };
      appcommon.setScreenSaver(state.SCREEN_SAVER_OFF, function () {}, function () {});
      appcommon.setScreenSaver(state.SCREEN_SAVER_ON, function () {}, function () {});
      return { available: true, toggleOk: true };
    } catch (err) {
      return { available: true, toggleOk: false, error: String(err && err.name ? err.name : err) };
    }
  }

  function probeWebAudio() {
    try {
      var Ctx = win.AudioContext || win.webkitAudioContext;
      if (!Ctx) return { available: false, sampleRate: null };
      var ctx = new Ctx();
      var rate = ctx.sampleRate || null;
      if (typeof ctx.close === 'function') ctx.close().catch(function () {});
      return { available: true, sampleRate: rate };
    } catch (_err) {
      return { available: false, sampleRate: null };
    }
  }

  function createProbeWorker() {
    if (typeof win.__nightjarCreateProbeWorker === 'function') {
      return win.__nightjarCreateProbeWorker();
    }
    if (typeof Worker !== 'function') return null;
    try {
      return new Worker('./probe-worker.js');
    } catch (_e) {
      return null;
    }
  }

  function runWorkerInitialProbe(worker, wasmBytes) {
    return new Promise(function (resolve) {
      if (!worker) {
        resolve({ workerStarted: false, error: 'Worker API unavailable' });
        return;
      }
      var settled = false;
      var timer = setTimeout(function () {
        if (!settled) {
          settled = true;
          resolve({ workerStarted: false, error: 'Worker probe timed out (5000ms)' });
        }
      }, 5000);
      var onMsg = function (ev) {
        var d = ev && ev.data ? ev.data : {};
        if (d.type === 'probe_result' && !settled) {
          settled = true;
          clearTimeout(timer);
          worker.removeEventListener('message', onMsg);
          resolve(d.result);
        }
      };
      worker.addEventListener('message', onMsg);
      worker.addEventListener('error', function (err) {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          resolve({ workerStarted: false, error: String(err && err.message ? err.message : 'worker error') });
        }
      });
      worker.postMessage({ wasmBytes: wasmBytes || null });
    });
  }

  function askWorkerAppend(worker, trackId, sessionId, mode) {
    return new Promise(function (resolve) {
      if (!worker) {
        resolve({ ok: false, error: 'Worker unavailable' });
        return;
      }
      var id = mode + '-' + Date.now();
      var settled = false;
      var timer = setTimeout(function () {
        if (!settled) {
          settled = true;
          resolve({ ok: false, error: 'appendPacketSync timed out (3000ms)' });
        }
      }, 3000);
      var onMsg = function (ev) {
        var d = ev && ev.data ? ev.data : {};
        if (d.type === 'append_result' && d.id === id && !settled) {
          settled = true;
          clearTimeout(timer);
          worker.removeEventListener('message', onMsg);
          resolve(d.result);
        }
      };
      worker.addEventListener('message', onMsg);
      worker.postMessage({ op: 'test_append', id: id, trackId: trackId, sessionId: sessionId, mode: mode });
    });
  }

  async function probeEmssLiveMode(tw, worker, latencyIndex, modeLabel) {
    if (!emssHostApi || !tw || !tw.ElementaryMediaStreamSource) {
      return { ok: false, reason: 'emss-unavailable' };
    }
    var host = emssHostApi.createEmssHost({ tizentvwasm: tw });
    var videoEl = document.getElementById('probe-video');
    try {
      var handles = await host.openMedia({
        videoElement: videoEl,
        mimeType: 'video/mp4; codecs="avc1.64002A"',
        width: 1920,
        height: 1080,
        fps: 60,
        latencyMode: latencyIndex,
        audioChannels: 2,
        audioSampleRate: 48000,
        timeoutMs: 4000,
      });
      var appendResult = await askWorkerAppend(worker, handles.videoTrackId, handles.videoSessionId, modeLabel);
      await host.close();
      return {
        ok: true,
        ctorMode: handles.ctorMode,
        latencyUsed: handles.latencyUsed,
        addMode: handles.addMode,
        hasNativeSessionId: handles.hasNativeSessionId,
        emssVersion: handles.emssVersion,
        hasAudioTrack: handles.audioTrackId >= 0,
        transitions: handles.transitions,
        workerAppend: appendResult,
      };
    } catch (err) {
      await host.close();
      return { ok: false, error: String(err && err.message ? err.message : err) };
    }
  }

  function saveReportIfPossible(reportObj) {
    return new Promise(function (resolve) {
      var fsApi = win.tizen && win.tizen.filesystem;
      if (!fsApi || typeof fsApi.resolve !== 'function') {
        resolve('memory-only');
        return;
      }
      var fileName = 'nightjar-tizen-probe-report.json';
      var settled = false;
      function finish(val) {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(val);
      }
      var timer = setTimeout(function () { finish('memory-only (save timed out)'); }, 1500);
      try {
        fsApi.resolve(
          'documents',
          function (dir) {
            function writeFile(file) {
              try {
                var target = 'documents/' + fileName;
                reportObj.savedTo = target;
                var jsonText = JSON.stringify(reportObj, null, 2);
                file.openStream(
                  'w',
                  function (stream) {
                    try {
                      stream.write(jsonText);
                      stream.close();
                      finish(target);
                    } catch (wErr) {
                      finish('memory-only (' + String(wErr && wErr.name ? wErr.name : wErr) + ')');
                    }
                  },
                  function (sErr) {
                    finish('memory-only (' + String(sErr && sErr.name ? sErr.name : sErr) + ')');
                  },
                  'UTF-8',
                );
              } catch (e) {
                finish('memory-only (' + String(e && e.name ? e.name : e) + ')');
              }
            }
            try {
              // Overwrite existing report file cleanly on repeat probe runs.
              var existing = dir.resolve(fileName);
              writeFile(existing);
            } catch (_notFound) {
              try {
                writeFile(dir.createFile(fileName));
              } catch (cErr) {
                finish('memory-only (' + String(cErr && cErr.name ? cErr.name : cErr) + ')');
              }
            }
          },
          function (rErr) {
            finish('memory-only (' + String(rErr && rErr.name ? rErr.name : rErr) + ')');
          },
          'rw',
        );
      } catch (err) {
        finish('memory-only (' + String(err && err.name ? err.name : err) + ')');
      }
    });
  }

  function formatCompactSummary(report) {
    var wp = report.workerProbe || {};
    var v = (report.validators && report.validators.video) || {};
    var a = (report.validators && report.validators.audio) || {};
    var ul = report.emssLive && report.emssLive.ultraLow ? report.emssLive.ultraLow : {};
    var lo = report.emssLive && report.emssLive.low ? report.emssLive.low : {};
    return [
      'TV: Tizen ' + report.tizenVersion + ' | Chromium ' + report.chromiumMajor + ' | Screen ' +
        (report.screen.width || '?') + 'x' + (report.screen.height || '?'),
      'WASM: pureMVP=' + Boolean(wp.pureMvpWasmOk) + ' | engine=' + Boolean(wp.engineWasmInstantiated) +
        ' | clock+rand=' + Boolean(wp.wasiClockAndRandom && wp.wasiClockAndRandom.ok) +
        (wp.engineWasmError ? ' (' + wp.engineWasmError + ')' : ''),
      'Worker: started=' + Boolean(wp.workerStarted) + ' | sockets=' + Boolean(wp.hasSocketsManager) +
        ' | sideEMSS=' + Boolean(wp.hasSideThreadEmss) + ' | path=' + report.emssAppendPath,
      'Net: localIP=' + Boolean(report.networkInfo.hasLocalIp) + ' | bind5353=' + Boolean(wp.bind5353Ok) +
        ' | mcast=' + Boolean(wp.multicastJoinOk) + ' | ephMcast=' + Boolean(wp.ephemeralMulticastOk),
      'EMSS ultra-low: open=' + Boolean(ul.ok) + ' (' + (ul.ctorMode || ul.error || '-') + '/' + (ul.addMode || '-') +
        ') | append=' + Boolean(ul.workerAppend && ul.workerAppend.ok),
      'EMSS low: open=' + Boolean(lo.ok) + ' | append=' + Boolean(lo.workerAppend && lo.workerAppend.ok) +
        ' | screenSaver=' + Boolean(report.screenSaver && report.screenSaver.toggleOk),
      'Codecs: H264=' + (v.h264_1080p60 || '-') + ' | HEVC4K60=' + (v.hevc_4k60_hdr10 || '-') +
        ' | HEVC4K120=' + (v.hevc_4k120_hdr10 || '-') + ' | AV1=' + (v.av1_4k60_hdr10 || '-'),
      'Audio: Stereo=' + (a.pcm_stereo_48k || '-') + ' | 5.1=' + (a.pcm_5_1_48k || '-') + ' | 7.1=' + (a.pcm_7_1_48k || '-'),
    ].join('\n');
  }

  async function run() {
    var tw = win.tizentvwasm;
    var nav = win.navigator || {};
    var versions = parseVersions(nav.userAgent);
    var apis = wasmRuntime ? sanitizeApis(wasmRuntime.getAvailableApis(tw)) : [];

    var wasmBytes = null;
    try {
      if (typeof fetch === 'function') {
        var res = await fetch('./nightjar_tizen_wasm.wasm');
        if (res && res.ok) wasmBytes = new Uint8Array(await res.arrayBuffer());
      }
    } catch (_e) {}
    if (!wasmBytes && typeof XMLHttpRequest === 'function') {
      wasmBytes = await new Promise(function (resolve) {
        try {
          var xhr = new XMLHttpRequest();
          xhr.open('GET', './nightjar_tizen_wasm.wasm', true);
          xhr.responseType = 'arraybuffer';
          xhr.onload = function () {
            if ((xhr.status === 0 || (xhr.status >= 200 && xhr.status < 300)) && xhr.response) {
              resolve(new Uint8Array(xhr.response));
            } else {
              resolve(null);
            }
          };
          xhr.onerror = function () { resolve(null); };
          xhr.send();
        } catch (_e) {
          resolve(null);
        }
      });
    }

    var worker = createProbeWorker();
    var workerProbe = await runWorkerInitialProbe(worker, wasmBytes);
    var emssUltraLow = await probeEmssLiveMode(tw, worker, 2, 'ultra-low');
    var emssLow = await probeEmssLiveMode(tw, worker, 1, 'low');
    if (worker) {
      try { worker.terminate(); } catch (_e) {}
    }

    var localIp =
      bridge && typeof bridge.getLocalIpAsync === 'function'
        ? await bridge.getLocalIpAsync()
        : bridge && typeof bridge.getLocalIp === 'function'
          ? bridge.getLocalIp()
          : null;
    var report = {
      schema: 'nightjar.tizen.probe.v3',
      personalDataIncluded: false,
      tizenVersion: versions.tizenVersion,
      chromiumMajor: versions.chromiumMajor,
      screen: {
        width: win.screen ? Number(win.screen.width) : null,
        height: win.screen ? Number(win.screen.height) : null,
      },
      hasTizenTvWasm: typeof tw !== 'undefined',
      hasWebAssembly: typeof WebAssembly === 'object',
      hasSharedArrayBuffer: typeof SharedArrayBuffer === 'function',
      hasGamepadApi: typeof nav.getGamepads === 'function',
      networkInfo: {
        hasWebApisNetwork: Boolean(win.webapis && win.webapis.network),
        hasLocalIp: Boolean(localIp),
      },
      screenSaver: probeScreenSaver(),
      availableApis: apis,
      emssLive: {
        ultraLow: emssUltraLow,
        low: emssLow,
      },
      emssAppendPath: workerProbe && workerProbe.emssAppendPath ? workerProbe.emssAppendPath : 'unknown',
      validators: probeValidators(tw),
      webAudio: probeWebAudio(),
      workerProbe: workerProbe,
    };

    report.savedTo = await saveReportIfPossible(report);
    win.__nightjarProbeReport = report;

    if (statusEl) {
      statusEl.textContent = report.hasTizenTvWasm
        ? 'Probe finished: tizentvwasm detected (Up/Down scrolls JSON, Back exits).'
        : 'Probe finished: tizentvwasm NOT present on this device (Up/Down scrolls, Back exits).';
    }
    if (summaryEl) {
      summaryEl.textContent = formatCompactSummary(report);
    }
    if (reportEl) {
      reportEl.textContent = JSON.stringify(report, null, 2);
    }
  }

  document.addEventListener('keydown', function (event) {
    if (bridge && bridge.isBackKeyEvent(event)) {
      event.preventDefault();
      bridge.exitApp();
    } else if (event.key === 'ArrowDown' && reportEl) {
      event.preventDefault();
      reportEl.scrollTop += 180;
    } else if (event.key === 'ArrowUp' && reportEl) {
      event.preventDefault();
      reportEl.scrollTop = Math.max(0, reportEl.scrollTop - 180);
    }
  });

  run().catch(function (err) {
    if (statusEl) statusEl.textContent = 'Probe error (press Back to exit): ' + String(err);
    if (summaryEl) summaryEl.textContent = 'ERROR: ' + String(err);
    if (reportEl) reportEl.textContent = String(err);
    win.__nightjarProbeReport = { schema: 'nightjar.tizen.probe.v3', error: String(err) };
  });
})();
