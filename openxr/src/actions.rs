//! Real OpenXR 1.0 action sets, interaction profile bindings (Quest Touch, Steam Frame
//! controller, and KHR Simple controller fallback), and controller pose/state polling (C6).

use crate::abi::*;
use crate::input::{
    ControllerHand, PROFILE_KHR_SIMPLE, PROFILE_OCULUS_TOUCH, PROFILE_VALVE_STEAM_FRAME,
};
use crate::runtime::{OpenXrError, OpenXrRuntime};
use crate::screen::Vec3;

const SUBACTION_LEFT: &str = "/user/hand/left";
const SUBACTION_RIGHT: &str = "/user/hand/right";

/// Owns the attached OpenXR action set, per-hand actions, and aim action spaces for both
/// controllers. Dropped cleanly before `xrDestroySession`.
pub struct HeadsetActions {
    action_set: XrActionSet,
    hand_paths: [XrPath; 2],
    trigger: XrAction,
    grip: XrAction,
    stick: XrAction,
    stick_click: XrAction,
    lower: XrAction,
    upper: XrAction,
    menu: XrAction,
    aim_pose: XrAction,
    aim_spaces: [XrSpace; 2],
    attached: bool,
}

impl HeadsetActions {
    /// Creates the action set, suggests bindings for Quest Touch, Steam Frame controller, and
    /// KHR Simple controller, attaches the action set to `session`, and creates left/right aim
    /// spaces. Returns `None` only if the runtime rejects action creation altogether.
    pub fn create_and_attach<R: OpenXrRuntime>(
        runtime: &mut R,
        instance: XrInstance,
        session: XrSession,
    ) -> Result<Self, OpenXrError> {
        let left_path = runtime.string_to_path(instance, SUBACTION_LEFT)?;
        let right_path = runtime.string_to_path(instance, SUBACTION_RIGHT)?;
        let hand_paths = [left_path, right_path];

        let action_set = runtime.create_action_set(instance, "nightjar_input", "Nightjar Input")?;

        let trigger = runtime.create_action(
            action_set,
            "trigger",
            "Trigger",
            XR_ACTION_TYPE_FLOAT_INPUT,
            &hand_paths,
        )?;
        let grip = runtime.create_action(
            action_set,
            "grip",
            "Grip",
            XR_ACTION_TYPE_FLOAT_INPUT,
            &hand_paths,
        )?;
        let stick = runtime.create_action(
            action_set,
            "thumbstick",
            "Thumbstick",
            XR_ACTION_TYPE_VECTOR2F_INPUT,
            &hand_paths,
        )?;
        let stick_click = runtime.create_action(
            action_set,
            "thumbstick_click",
            "Thumbstick Click",
            XR_ACTION_TYPE_BOOLEAN_INPUT,
            &hand_paths,
        )?;
        let lower = runtime.create_action(
            action_set,
            "lower_button",
            "X or A",
            XR_ACTION_TYPE_BOOLEAN_INPUT,
            &hand_paths,
        )?;
        let upper = runtime.create_action(
            action_set,
            "upper_button",
            "Y or B",
            XR_ACTION_TYPE_BOOLEAN_INPUT,
            &hand_paths,
        )?;
        let menu = runtime.create_action(
            action_set,
            "menu",
            "Menu",
            XR_ACTION_TYPE_BOOLEAN_INPUT,
            &[left_path],
        )?;
        let aim_pose = runtime.create_action(
            action_set,
            "aim_pose",
            "Aim Pose",
            XR_ACTION_TYPE_POSE_INPUT,
            &hand_paths,
        )?;

        let actions = Self {
            action_set,
            hand_paths,
            trigger,
            grip,
            stick,
            stick_click,
            lower,
            upper,
            menu,
            aim_pose,
            aim_spaces: [XR_NULL_HANDLE; 2],
            attached: false,
        };

        // Suggest Oculus Touch (Quest 3/3S), Valve Steam Frame, and KHR Simple fallback bindings.
        // Runtimes legitimately reject unknown vendor profiles with XR_ERROR_PATH_UNSUPPORTED;
        // ignore unsupported profiles as long as at least one profile succeeds.
        actions.suggest_touch_like(runtime, instance, PROFILE_OCULUS_TOUCH);
        actions.suggest_touch_like(runtime, instance, PROFILE_VALVE_STEAM_FRAME);
        actions.suggest_simple(runtime, instance);

        let mut actions = actions;
        actions.aim_spaces[0] = runtime.create_action_space(session, aim_pose, left_path)?;
        actions.aim_spaces[1] = runtime.create_action_space(session, aim_pose, right_path)?;
        runtime.attach_session_action_sets(session, &[action_set])?;
        actions.attached = true;
        Ok(actions)
    }

    fn suggest_touch_like<R: OpenXrRuntime>(
        &self,
        runtime: &mut R,
        instance: XrInstance,
        profile_name: &str,
    ) {
        let Ok(profile) = runtime.string_to_path(instance, profile_name) else {
            return;
        };
        let pairs: &[(XrAction, &str)] = &[
            (self.trigger, "/user/hand/left/input/trigger/value"),
            (self.trigger, "/user/hand/right/input/trigger/value"),
            (self.grip, "/user/hand/left/input/squeeze/value"),
            (self.grip, "/user/hand/right/input/squeeze/value"),
            (self.stick, "/user/hand/left/input/thumbstick"),
            (self.stick, "/user/hand/right/input/thumbstick"),
            (self.stick_click, "/user/hand/left/input/thumbstick/click"),
            (self.stick_click, "/user/hand/right/input/thumbstick/click"),
            (self.lower, "/user/hand/left/input/x/click"),
            (self.lower, "/user/hand/right/input/a/click"),
            (self.upper, "/user/hand/left/input/y/click"),
            (self.upper, "/user/hand/right/input/b/click"),
            (self.menu, "/user/hand/left/input/menu/click"),
            (self.aim_pose, "/user/hand/left/input/aim/pose"),
            (self.aim_pose, "/user/hand/right/input/aim/pose"),
        ];
        let mut suggested = Vec::with_capacity(pairs.len());
        for &(action, path_str) in pairs {
            let Ok(binding) = runtime.string_to_path(instance, path_str) else {
                return;
            };
            suggested.push(XrActionSuggestedBinding { action, binding });
        }
        let _ = runtime.suggest_interaction_profile_bindings(instance, profile, &suggested);
    }

    fn suggest_simple<R: OpenXrRuntime>(&self, runtime: &mut R, instance: XrInstance) {
        let Ok(profile) = runtime.string_to_path(instance, PROFILE_KHR_SIMPLE) else {
            return;
        };
        let pairs: &[(XrAction, &str)] = &[
            (self.menu, "/user/hand/left/input/menu/click"),
            (self.aim_pose, "/user/hand/left/input/aim/pose"),
            (self.aim_pose, "/user/hand/right/input/aim/pose"),
        ];
        let mut suggested = Vec::with_capacity(pairs.len());
        for &(action, path_str) in pairs {
            let Ok(binding) = runtime.string_to_path(instance, path_str) else {
                return;
            };
            suggested.push(XrActionSuggestedBinding { action, binding });
        }
        let _ = runtime.suggest_interaction_profile_bindings(instance, profile, &suggested);
    }

    /// Calls `xrSyncActions` and samples both left and right controllers + aim rays in `base_space`.
    pub fn poll_hands<R: OpenXrRuntime>(
        &self,
        runtime: &mut R,
        session: XrSession,
        base_space: XrSpace,
        display_time: XrTime,
    ) -> Result<(ControllerHand, ControllerHand), OpenXrError> {
        if !self.attached {
            return Ok((ControllerHand::default(), ControllerHand::default()));
        }
        runtime.sync_actions(session, self.action_set)?;
        let left = self.sample_hand(runtime, session, base_space, display_time, 0, true);
        let right = self.sample_hand(runtime, session, base_space, display_time, 1, false);
        Ok((left, right))
    }

    fn sample_hand<R: OpenXrRuntime>(
        &self,
        runtime: &R,
        session: XrSession,
        base_space: XrSpace,
        display_time: XrTime,
        idx: usize,
        has_menu: bool,
    ) -> ControllerHand {
        let path = self.hand_paths[idx];
        let trigger = runtime
            .get_action_state_float(session, self.trigger, path)
            .unwrap_or(0.0);
        let grip = runtime
            .get_action_state_float(session, self.grip, path)
            .unwrap_or(0.0);
        let (stick_x, stick_y) = runtime
            .get_action_state_vector2f(session, self.stick, path)
            .unwrap_or((0.0, 0.0));
        let stick_click = runtime
            .get_action_state_boolean(session, self.stick_click, path)
            .unwrap_or(false);
        let lower = runtime
            .get_action_state_boolean(session, self.lower, path)
            .unwrap_or(false);
        let upper = runtime
            .get_action_state_boolean(session, self.upper, path)
            .unwrap_or(false);
        let menu = has_menu
            && runtime
                .get_action_state_boolean(session, self.menu, path)
                .unwrap_or(false);

        let (aim_origin, aim_direction, aim_valid) = if display_time > 0 {
            match runtime.locate_space(self.aim_spaces[idx], base_space, display_time) {
                Ok(Some(pose)) => (
                    Vec3::new(pose.position.x, pose.position.y, pose.position.z),
                    rotate_forward(pose.orientation),
                    true,
                ),
                _ => (Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), false),
            }
        } else {
            (Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), false)
        };

        ControllerHand {
            trigger,
            grip,
            stick_x,
            stick_y,
            stick_click,
            lower,
            upper,
            menu,
            aim_origin,
            aim_direction,
            aim_valid,
        }
    }

    pub fn destroy<R: OpenXrRuntime>(self, runtime: &mut R) {
        for space in self.aim_spaces {
            if space != XR_NULL_HANDLE {
                runtime.destroy_space(space);
            }
        }
        for action in [
            self.trigger,
            self.grip,
            self.stick,
            self.stick_click,
            self.lower,
            self.upper,
            self.menu,
            self.aim_pose,
        ] {
            runtime.destroy_action(action);
        }
        runtime.destroy_action_set(self.action_set);
    }
}

/// Rotates OpenXR forward `(0, 0, -1)` by unit quaternion `q`.
pub fn rotate_forward(q: XrQuaternionf) -> Vec3 {
    let x = -2.0 * (q.x * q.z + q.w * q.y);
    let y = -2.0 * (q.y * q.z - q.w * q.x);
    let z = -(1.0 - 2.0 * (q.x * q.x + q.y * q.y));
    Vec3::new(x, y, z)
}

/// Extracts yaw angle (radians around +Y, where 0 looks along -Z) from an OpenXR pose orientation.
pub fn yaw_from_quaternion(q: XrQuaternionf) -> f32 {
    let fwd = rotate_forward(q);
    (-fwd.x).atan2(-fwd.z)
}
