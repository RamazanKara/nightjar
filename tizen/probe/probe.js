// Two-minute Samsung TV hardware probe for Nightjar.
// Produces a strictly redacted capability report with zero personal data
// (no IP addresses, no DUID, no serial numbers, no account or host names).
(function () {
  'use strict';

  var win = typeof window !== 'undefined' ? window : self;
  var statusEl = document.getElementById('status');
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
    var chromeMatch = /Chrom(?:e|ium)\/(\d+)/i.exec(text);
    return {
      tizenVersion: tizenMatch ? tizenMatch[1] : 'unknown',
      chromiumMajor: chromeMatch ? Number(chromeMatch[1]) : null,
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

  function probeEmssModes(tw) {
    var results = {};
    if (!tw || !tw.ElementaryMediaStreamSource) return results;
    var modes = [
      ['ultra_low', ['latency-mode-ultra-low', 'rendering-mode-media-element']],
      ['low', ['latency-mode-low', 'rendering-mode-media-element']],
      ['legacy_low', ['low-latency']],
    ];
    for (var i = 0; i < modes.length; i++) {
      var label = modes[i][0];
      var args = modes[i][1];
      var src = null;
      try {
        src = args.length === 2
          ? new tw.ElementaryMediaStreamSource(args[0], args[1])
          : new tw.ElementaryMediaStreamSource(args[0]);
        results[label] = 'ok';
      } catch (err) {
        results[label] = 'err:' + String(err && err.name ? err.name : 'failed');
      } finally {
        if (src) {
          try { src.close(); } catch (_e) {}
          try { if (typeof src.destroy === 'function') src.destroy(); } catch (_e) {}
        }
      }
    }
    return results;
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

  function probeEmssHandoff(tw) {
    if (!emssHostApi || !tw || !tw.ElementaryMediaStreamSource) {
      return Promise.resolve({ ok: false, reason: 'emss-unavailable' });
    }
    var host = emssHostApi.createEmssHost({ tizentvwasm: tw });
    var videoEl = document.getElementById('probe-video');
    return host
      .openMedia({
        videoElement: videoEl,
        videoFormat: 1,
        width: 1920,
        height: 1080,
        fps: 60,
        latencyMode: 2,
        audioChannels: 2,
        audioSampleRate: 48000,
        timeoutMs: 3000,
      })
      .then(function (handles) {
        host.close();
        return {
          ok: true,
          ctorMode: handles.ctorMode,
          addMode: handles.addMode,
          hasNativeSessionId: handles.hasNativeSessionId,
          emssVersion: handles.emssVersion,
          hasAudioTrack: handles.audioTrackId >= 0,
        };
      })
      .catch(function (err) {
        host.close();
        return { ok: false, error: String(err && err.message ? err.message : err) };
      });
  }

  function runWorkerProbe(wasmBytes, runtimeSource) {
    return new Promise(function (resolve) {
      if (typeof Worker !== 'function') {
        resolve({ workerStarted: false, error: 'Worker API unavailable' });
        return;
      }
      var settled = false;
      var worker = null;
      var timer = setTimeout(function () {
        if (!settled) {
          settled = true;
          if (worker) { try { worker.terminate(); } catch (_e) {} }
          resolve({ workerStarted: false, error: 'Worker probe timed out (5000ms)' });
        }
      }, 5000);
      try {
        worker = new Worker('./probe-worker.js');
        worker.onmessage = function (ev) {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            try { worker.terminate(); } catch (_e) {}
            resolve(ev.data);
          }
        };
        worker.onerror = function (err) {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            try { worker.terminate(); } catch (_e) {}
            resolve({ workerStarted: false, error: String(err && err.message ? err.message : 'worker error') });
          }
        };
        worker.postMessage({ wasmBytes: wasmBytes || null, runtimeSource: runtimeSource || null });
      } catch (err) {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          resolve({ workerStarted: false, error: String(err && err.message ? err.message : err) });
        }
      }
    });
  }

  function saveReportIfPossible(jsonText) {
    try {
      var fsApi = win.tizen && win.tizen.filesystem;
      if (!fsApi || typeof fsApi.resolve !== 'function') return 'memory-only';
      fsApi.resolve(
        'documents',
        function (dir) {
          try {
            var file = dir.createFile('nightjar-tizen-probe-report.json');
            file.openStream('w', function (stream) {
              stream.write(jsonText);
              stream.close();
            });
          } catch (_e) {}
        },
        function () {},
        'rw',
      );
      return 'documents/nightjar-tizen-probe-report.json';
    } catch (_err) {
      return 'memory-only';
    }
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
        if (res && res.ok) {
          wasmBytes = new Uint8Array(await res.arrayBuffer());
        }
      }
    } catch (_e) {
      // Fallback to XMLHttpRequest for Tizen file:// widgets where fetch may be restricted.
    }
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

    var emssHandoff = await probeEmssHandoff(tw);
    var workerProbe = await runWorkerProbe(wasmBytes, null);

    var report = {
      schema: 'nightjar.tizen.probe.v2',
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
        hasLocalIp: Boolean(bridge && typeof bridge.getLocalIp === 'function' && bridge.getLocalIp()),
      },
      availableApis: apis,
      emssModes: probeEmssModes(tw),
      emssHandoff: emssHandoff,
      emssAppendPath: workerProbe && workerProbe.emssAppendPath ? workerProbe.emssAppendPath : 'unknown',
      validators: probeValidators(tw),
      webAudio: probeWebAudio(),
      workerProbe: workerProbe,
    };

    var jsonText = JSON.stringify(report, null, 2);
    report.savedTo = saveReportIfPossible(jsonText);
    win.__nightjarProbeReport = report;

    if (statusEl) {
      var summary = report.hasTizenTvWasm
        ? 'Probe finished: tizentvwasm detected (press Back to exit).'
        : 'Probe finished: tizentvwasm NOT present on this device (press Back to exit).';
      statusEl.textContent = summary;
    }
    if (reportEl) {
      reportEl.textContent = JSON.stringify(report, null, 2);
    }
  }

  document.addEventListener('keydown', function (event) {
    if (bridge && bridge.isBackKeyEvent(event)) {
      event.preventDefault();
      bridge.exitApp();
    }
  });

  run().catch(function (err) {
    if (statusEl) statusEl.textContent = 'Probe error (press Back to exit): ' + String(err);
    if (reportEl) reportEl.textContent = String(err);
    win.__nightjarProbeReport = { schema: 'nightjar.tizen.probe.v2', error: String(err) };
  });
})();
