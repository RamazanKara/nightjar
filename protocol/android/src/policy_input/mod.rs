//! JNI bridge for `com.limelight.nvstream.jni.NightjarInputJni`, exposing
//! `nightjar_policy::controller` deadzone, remapping, arrival/capability, Steam
//! Controls, slot reservation, multi-context input fusion, combos/GuideHold/mouse/menu
//! state machines, and rumble/sensor/gyro/battery policies to Android.

mod arrival;
mod below;
mod cursor_mode;
mod deadzone;
mod haptics_sensor;
mod magnifier;
mod mapping;
mod pad_combo;
mod pad_shortcut;
mod players;
mod sc26;
mod slots;
mod state;
mod timed;
mod usb_devices;
mod wheel_slots;

use jni::JNIEnv;
use jni::sys::{jint, jstring};
use nightjar_policy::controller::haptics_sensor::{MotionFilter, RumbleState};
use nightjar_policy::controller::slots::{SlotAllocator, SlotAssignment};
use nightjar_policy::controller::state_machine::UsbInputStates;

use crate::slab::MutexSlab;

pub(super) use crate::policy::jbool;

pub(super) static SLOT_SLAB: MutexSlab<SlotAllocator> = MutexSlab::new();
pub(super) static USB_STATE_SLAB: MutexSlab<UsbInputStates> = MutexSlab::new();
pub(super) static RUMBLE_SLAB: MutexSlab<RumbleState> = MutexSlab::new();
pub(super) static MOTION_FILTER_SLAB: MutexSlab<MotionFilter> = MutexSlab::new();

pub(super) fn write_ints(env: &mut JNIEnv, out: &jni::objects::JIntArray, values: &[i32]) {
    let _ = crate::bridge::write_ints(env, out, values);
}

pub(super) fn write_longs(env: &mut JNIEnv, out: &jni::objects::JLongArray, values: &[i64]) {
    let _ = crate::bridge::write_longs(env, out, values);
}

pub(super) fn write_floats(env: &mut JNIEnv, out: &jni::objects::JFloatArray, values: &[f32]) {
    let _ = crate::bridge::write_floats(env, out, values);
}

pub(super) fn new_jstring(env: &mut JNIEnv, value: &str) -> jstring {
    crate::bridge::clear_err(env, env.new_string(value))
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

pub(super) fn pack_slot_assignment(res: SlotAssignment) -> jint {
    match res {
        SlotAssignment::Fixed(slot) => i32::from(slot) | (1 << 9),
        SlotAssignment::Reserved(slot) => i32::from(slot) | (1 << 8) | (1 << 9),
        SlotAssignment::LookupAssociated => 1 << 10,
        SlotAssignment::Full => 0,
    }
}
