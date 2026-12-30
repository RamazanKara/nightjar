//! JNI bridge for `HostSoundMemory.java`: what "Sound buffer: Automatic" settled on in a PC's
//! earlier streams (`nightjar_policy::audio_memory`), one object per stream. The audio thread asks
//! and tells; only `soundMemorySave`, on another thread, writes the file.

use std::sync::{Arc, Mutex};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jint, jlong};
use nightjar_core::hosts::HostMetaStore;
use nightjar_policy::audio_memory::{Network, Settled, Sound, Watch};

use crate::hosts_meta::{jstr, meta_store};
use crate::slab::{Slab, lock};

static STREAMS: Slab<Stream> = Slab::new();

struct Stream {
    store: Arc<HostMetaStore>,
    uuid: String,
    now: Mutex<Now>,
}

struct Now {
    sound: Sound,
    watch: Watch,
    /// What `save` has not written yet, and when it was.
    unsaved: Option<(String, Settled, u64)>,
}

impl Stream {
    fn new(store: Arc<HostMetaStore>, uuid: String, network: Network, usual_us: u32) -> Self {
        let sound = Sound::new(store.sound_memory(&uuid), network);
        Self {
            store,
            uuid,
            now: Mutex::new(Now {
                sound,
                watch: Watch::new(usual_us),
                unsaved: None,
            }),
        }
    }

    /// The sound comes out of `output` now: the level to start at there, 0 for none.
    fn level_at(&self, output: &str, now_secs: u64) -> u32 {
        let mut now = lock(&self.now);
        now.watch.restart();
        now.sound.level_at(output, now_secs)
    }

    /// A second ended. True when there is something to save.
    fn second(&self, level_us: u32, long_pause: bool, now_secs: u64) -> bool {
        let now = &mut *lock(&self.now);
        let Some((way, settled)) = now
            .watch
            .second(level_us, long_pause)
            .and_then(|settled| now.sound.settled(settled, now_secs))
        else {
            return false;
        };
        now.unsaved = Some((way, settled, now_secs));
        true
    }

    fn save(&self) -> std::io::Result<bool> {
        let unsaved = lock(&self.now).unsaved.take();
        unsaved.map_or(Ok(false), |(way, settled, at)| {
            self.store.sound_settled(&self.uuid, &way, settled, at)
        })
    }
}

fn us(ms: jint) -> u32 {
    u32::try_from(ms).unwrap_or(0).saturating_mul(1_000)
}

fn secs(now: jlong) -> u64 {
    u64::try_from(now).unwrap_or(0)
}

/// `network`: 1 Wi-Fi, 2 mobile, anything else cable (`HostSoundMemory.NETWORK_*`). 0 without a PC.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_soundMemoryOpen(
    mut env: JNIEnv,
    _: JClass,
    meta_handle: jlong,
    uuid: JString,
    network: jint,
    usual_ms: jint,
) -> jlong {
    let Some(store) = meta_store(meta_handle) else {
        return 0;
    };
    let Some(uuid) = jstr(&mut env, &uuid).filter(|uuid| !uuid.is_empty()) else {
        return 0;
    };
    let network = match network {
        1 => Network::Wifi,
        2 => Network::Mobile,
        _ => Network::Cable,
    };
    STREAMS.insert(Stream::new(store, uuid, network, us(usual_ms)))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_soundMemoryClose(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    STREAMS.remove(handle);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_soundMemoryLevelMs(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    output: JString,
    now_secs: jlong,
) -> jint {
    let Some(stream) = STREAMS.get(handle) else {
        return 0;
    };
    let output = jstr(&mut env, &output).unwrap_or_default();
    (stream.level_at(&output, secs(now_secs)) / 1_000) as jint
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_soundMemorySecond(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    level_ms: jint,
    long_pause: jboolean,
    now_secs: jlong,
) -> jboolean {
    match STREAMS.get(handle) {
        Some(stream) if stream.second(us(level_ms), long_pause != JNI_FALSE, secs(now_secs)) => {
            JNI_TRUE
        }
        _ => JNI_FALSE,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_soundMemorySave(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jboolean {
    match STREAMS.get(handle).map(|stream| stream.save()) {
        Some(Ok(true)) => JNI_TRUE,
        _ => JNI_FALSE,
    }
}
