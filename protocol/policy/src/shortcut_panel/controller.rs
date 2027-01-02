//! Per-stream navigation and contact capture. No persistent setting changes during a stream.

use super::{Binding, Button, Engine, Gesture, KeepOpen, Panel, Pencil, Placement, Press, Tap};
use crate::touch_modes::TouchMode;

const LAST_PEN_TOUCH_MS: u64 = 60_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Button(usize),
    Layout(usize),
    Layouts,
    Edit,
    Handle,
    Close,
    Move,
    PencilOnly,
    Next,
    Outside,
    Padding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contact {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Default, Debug)]
struct GestureWatch {
    start: u64,
    fingers: Vec<(u64, [f32; 2])>,
    count: usize,
    invalid: bool,
}

impl GestureWatch {
    fn down(&mut self, id: u64, pos: [f32; 2], ms: u64, radius: f32, pencil_near: bool) {
        if self.fingers.is_empty() {
            *self = Self {
                start: ms,
                ..Self::default()
            };
        }
        self.invalid |= self.count != self.fingers.len()
            || ms.saturating_sub(self.start) > 85
            || self.fingers.iter().any(|(i, _)| *i == id);
        self.count += 1;
        self.fingers.push((id, pos));
        self.motion(id, pos, radius, pencil_near);
    }

    fn motion(&mut self, id: u64, pos: [f32; 2], radius: f32, pencil_near: bool) {
        self.invalid |= pencil_near
            || !(0.0..=32.0).contains(&radius)
            || !self
                .fingers
                .iter()
                .any(|(i, p)| *i == id && (pos[0] - p[0]).hypot(pos[1] - p[1]) <= 10.);
    }

    fn up(&mut self, id: u64) {
        if let Some(index) = self.fingers.iter().position(|(i, _)| *i == id) {
            self.fingers.swap_remove(index);
        }
    }

    fn reject(&mut self) {
        self.invalid = true;
    }

    fn single_finger(&self) -> Option<u64> {
        (self.fingers.len() == 1).then(|| self.fingers[0].0)
    }

    fn pending(&self, ms: u64, gesture: Gesture, pencil_only: bool) -> bool {
        if self.invalid || self.fingers.is_empty() {
            return false;
        }
        match gesture {
            Gesture::Off => false,
            Gesture::Two | Gesture::Three => {
                let wanted = if gesture == Gesture::Two { 2 } else { 3 };
                if self.count > wanted {
                    false
                } else if self.count < wanted {
                    self.count == self.fingers.len() && ms.saturating_sub(self.start) <= 85
                } else {
                    ms.saturating_sub(self.start) <= 235
                }
            }
            Gesture::LongPress => !pencil_only && self.count == 1 && self.fingers.len() == 1,
        }
    }
}

#[derive(Debug)]
pub struct Controller {
    pub panel: Panel,
    pub engine: Engine,
    pub folded: bool,
    pub layouts: bool,
    pub popup: Option<[f32; 2]>,
    pub group: Option<usize>,
    pub page: usize,
    pub pinned_y: f32,
    pub edit: Option<Option<usize>>,
    pub revision: u64,
    pub touch: TouchMode,
    base: TouchMode,
    normal: TouchMode,
    captured: Vec<(u64, Target)>,
    grip: Option<(u64, [f32; 2], bool)>,
    waiting: Vec<(u64, usize, u64)>,
    gesture: Tap,
    watch: GestureWatch,
    pen_down: bool,
    near_until: u64,
    last_pen_touch: Option<([f32; 2], u64)>,
    close_when_done: bool,
}

impl Controller {
    pub fn new(panel: Panel, base: TouchMode) -> Self {
        let panel = if panel.layouts.len() <= super::MAX_LAYOUTS
            && panel.layouts.iter().all(super::Layout::valid)
        {
            panel
        } else {
            Panel::default()
        };
        let mut this = Self {
            panel,
            engine: Engine::default(),
            folded: false,
            layouts: false,
            popup: None,
            group: None,
            page: 0,
            pinned_y: 0.5,
            edit: None,
            grip: None,
            waiting: vec![],
            revision: 1,
            touch: base,
            base,
            normal: TouchMode::Trackpad,
            captured: vec![],
            gesture: Tap::default(),
            watch: GestureWatch::default(),
            pen_down: false,
            near_until: 0,
            last_pen_touch: None,
            close_when_done: false,
        };
        if base != TouchMode::Off {
            this.normal = base;
        }
        this.apply_touch();
        this
    }

    fn apply_touch(&mut self) {
        self.touch = if self.panel.enabled() {
            self.panel
                .active()
                .and_then(|l| l.touch_mode)
                .unwrap_or(self.base)
        } else {
            self.base
        };
        if self.touch != TouchMode::Off {
            self.normal = self.touch;
        }
    }

    pub fn visible(&self) -> bool {
        self.panel.enabled() && (self.popup.is_some() || self.panel.placement != Placement::Popup)
    }

    fn clear(&mut self) {
        self.engine.reset();
        self.grip = None;
        self.waiting.clear();
        self.close_when_done = false;
        self.gesture = Tap::default();
        self.watch = GestureWatch::default();
        self.page = 0;
        self.layouts = false;
        self.group = None;
        self.revision = self.revision.wrapping_add(1);
        // Keep swallowing the tails of fingers that began inside the old panel.
        for (_, t) in &mut self.captured {
            *t = Target::Padding;
        }
    }

    pub fn cancel(&mut self) {
        self.clear();
        self.edit = None;
        self.captured.clear();
        self.popup = None;
        self.pen_down = false;
        self.near_until = 0;
        self.last_pen_touch = None;
    }

    pub fn select(&mut self, index: usize) {
        if self.panel.layouts.get(index).is_some_and(|l| l.valid()) {
            self.clear();
            self.panel.selected = index;
            self.apply_touch();
        }
    }

    pub fn edited(&mut self, panel: Panel) {
        self.cancel();
        self.panel = panel;
        self.folded = false;
        self.apply_touch();
    }

    fn edit(&mut self, button: Option<usize>) {
        self.clear();
        self.popup = None;
        self.edit = Some(button);
    }

    fn open(&mut self, point: [f32; 2]) {
        self.clear();
        self.popup = Some(point);
    }

    fn toggle_touch(&mut self) {
        if self.touch == TouchMode::Off {
            self.touch = self.normal;
        } else {
            self.normal = self.touch;
            self.touch = TouchMode::Off;
        }
        self.gesture = Tap::default();
        self.watch = GestureWatch::default();
        self.revision = self.revision.wrapping_add(1);
    }

    /// Returns true for the existing right-click path. A Pencil action never simulates a finger.
    pub fn pencil(&mut self, squeeze: bool, hover: Option<[f32; 2]>, now: u64) -> bool {
        self.reject_gesture();
        let choice = if squeeze {
            &self.panel.squeeze
        } else {
            &self.panel.double_tap
        };
        match choice {
            Pencil::RightClick => return true,
            Pencil::Popup if self.panel.enabled() && !self.pen_down => {
                let origin = if self.panel.center_popup {
                    [0.5, 0.5]
                } else {
                    hover
                        .or_else(|| {
                            self.last_pen_touch
                                .filter(|&(_, at)| now.saturating_sub(at) < LAST_PEN_TOUCH_MS)
                                .map(|(pos, _)| pos)
                        })
                        .unwrap_or([0.5, 0.5])
                };
                self.open(origin);
            }
            Pencil::PencilOnly => self.toggle_touch(),
            Pencil::Shortcut(shortcut) => {
                let mut b = Button::new(0, shortcut.name.clone(), "", Press::Tap);
                b.id = if squeeze {
                    "pencil_squeeze"
                } else {
                    "pencil_tap"
                }
                .into();
                b.binding = Binding::Saved(shortcut.clone());
                self.engine.down(u64::MAX, &b, now);
                self.engine.up(u64::MAX);
            }
            _ => {}
        }
        false
    }

    pub fn pen(&mut self, down: Option<bool>, now: u64) {
        if let Some(value) = down {
            self.pen_down = value;
        }
        self.near_until = now.saturating_add(220);
        self.reject_gesture();
    }

    pub fn holding_button(&self) -> bool {
        self.engine.holding()
    }

    pub fn pen_touch(&mut self, pos: [f32; 2], now: u64) {
        if pos[0].is_finite() && pos[1].is_finite() {
            self.last_pen_touch = Some(([pos[0].clamp(0.0, 1.0), pos[1].clamp(0.0, 1.0)], now));
        }
    }

    pub fn clear_pen_touch(&mut self) {
        self.last_pen_touch = None;
    }

    /// Returns whether a Pencil touch outside the panel should be consumed by the panel.
    /// While a finger holds a button, the Pencil draws straight through and the pop-up stays.
    /// After release, the first Pencil touch outside closes the pop-up and still passes
    /// through so the whole stroke reaches the PC from its first point.
    pub fn pen_outside(&mut self) -> bool {
        if !self.visible() {
            return false;
        }
        if self.layouts {
            return true;
        }
        if self.engine.holding() {
            return false;
        }
        if self.popup.is_some() {
            self.clear();
            self.popup = None;
            return false;
        }
        self.group.is_some()
    }

    /// Keep a normal mode the player chose in the Control Center for the next Pencil-only toggle.
    pub fn set_touch(&mut self, mode: TouchMode) {
        self.touch = mode;
        self.base = mode;
        if mode != TouchMode::Off {
            self.normal = mode;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// The position and size are in points. Popup origins are normalized across rotation.
    pub fn finger(
        &mut self,
        id: u64,
        phase: Contact,
        hit: Target,
        point: ([f32; 2], [f32; 2]),
        radius: f32,
        now: u64,
    ) -> bool {
        use Target::*;
        let (pos, size) = point;
        let captured = self.captured.iter().position(|(fid, _)| *fid == id);
        if phase == Contact::Cancel {
            self.clear();
            self.popup = None;
            self.captured.retain(|(fid, _)| *fid != id);
            return captured.is_some() || self.touch == TouchMode::Off;
        }
        if let Some(i) = captured {
            if let Some((finger, start, dragged)) = self.grip
                && finger == id
            {
                let moved = dragged || (start[0] - pos[0]).hypot(start[1] - pos[1]) > 7.;
                if moved {
                    self.grip = Some((id, start, true));
                    if self.popup.is_some() {
                        self.popup = Some([pos[0] / size[0], pos[1] / size[1]]);
                    } else {
                        self.panel.placement = if pos[0] > size[0] / 2. {
                            Placement::Right
                        } else {
                            Placement::Left
                        };
                        self.pinned_y = (pos[1] / size[1]).clamp(0., 1.);
                    }
                    self.revision = self.revision.wrapping_add(1);
                } else if phase == Contact::Up && self.popup.is_none() {
                    self.panel.placement = if self.panel.placement == Placement::Right {
                        Placement::Left
                    } else {
                        Placement::Right
                    };
                }
                if phase == Contact::Up {
                    self.grip = None;
                }
            }
            if phase == Contact::Up {
                let (_, target) = self.captured.swap_remove(i);
                let mut deferred = false;
                if let Some(i) = self.waiting.iter().position(|(fid, _, _)| *fid == id) {
                    let (_, index, start) = self.waiting.swap_remove(i);
                    if now.saturating_sub(start) >= 650 {
                        self.edit(Some(index));
                        return true;
                    }
                    if let Some(b) = self.panel.active().and_then(|l| l.buttons.get(index)) {
                        self.engine.down(id, b, now);
                        deferred = true;
                    }
                }
                self.engine.up(id);
                self.revision = self.revision.wrapping_add(1);
                if let Button(index) = target {
                    let keep_open = self
                        .panel
                        .active()
                        .and_then(|l| l.buttons.get(index))
                        .map_or(KeepOpen::Panel, |b| b.keep_open);
                    let panel_closes = if let Some(group_index) = self.group {
                        self.panel
                            .active()
                            .and_then(|l| l.buttons.get(group_index))
                            .is_some_and(|b| {
                                matches!(
                                    b.binding,
                                    Binding::Group {
                                        close_after_press: true
                                    }
                                )
                            })
                    } else {
                        !self.panel.stay_open
                    };
                    let close = (self.group.is_some() || self.popup.is_some())
                        && match keep_open {
                            KeepOpen::Panel => panel_closes,
                            KeepOpen::Close => true,
                            KeepOpen::Stay => false,
                        };
                    if close {
                        if deferred || self.engine.playing_tap() {
                            self.close_when_done = true;
                        } else {
                            self.dismiss();
                        }
                    }
                }
            }
            return true;
        }
        if phase == Contact::Down && self.panel.enabled() && !(0.0..=32.0).contains(&radius) {
            self.captured.push((id, Padding));
            self.reject_gesture();
            return true;
        }
        if phase == Contact::Down
            && self.visible()
            && (hit != Outside || self.popup.is_some() || self.layouts || self.group.is_some())
        {
            self.captured.push((id, Padding));
            self.reject_gesture();
            self.revision = self.revision.wrapping_add(1);
            match hit {
                Button(index) => {
                    let Some(b) = self.panel.active().and_then(|l| l.buttons.get(index)) else {
                        return true;
                    };
                    if matches!(b.binding, Binding::Group { .. }) {
                        self.clear();
                        self.group = Some(index);
                    } else {
                        // Hold and repeat start immediately, including while drawing.
                        // A sustained tap or toggle opens Edit without sending a command.
                        if matches!(b.press, Press::Tap | Press::Toggle) {
                            self.waiting.push((id, index, now));
                        } else {
                            self.engine.down(id, b, now);
                        }
                        self.captured.last_mut().unwrap().1 = hit;
                    }
                }
                Layout(index) => self.select(index),
                Edit => self.edit(None),
                Layouts => {
                    self.clear();
                    self.layouts = true;
                }
                Handle => {
                    self.clear();
                    self.folded = false;
                }
                Move => self.grip = Some((id, pos, false)),
                PencilOnly => self.toggle_touch(),
                Next => {
                    let (page, group, layouts) = (self.page, self.group, self.layouts);
                    self.clear();
                    self.group = group;
                    self.layouts = layouts;
                    self.page = page + 1;
                }
                Close | Outside => {
                    let sub = self.layouts || self.group.is_some();
                    self.clear();
                    if !sub && self.popup.take().is_none() {
                        self.folded = true;
                    }
                }
                Padding => {}
            }
            return true;
        }
        if self.panel.enabled() && self.panel.gesture != Gesture::Off {
            let near = self.pen_down || now < self.near_until || !self.captured.is_empty();
            match phase {
                Contact::Down => {
                    self.gesture.down(id, pos, now, radius, near);
                    self.watch.down(id, pos, now, radius, near);
                }
                Contact::Move => {
                    self.gesture.motion(id, pos, radius, near);
                    self.watch.motion(id, pos, radius, near);
                }
                Contact::Up => {
                    self.gesture.motion(id, pos, radius, near);
                    self.watch.motion(id, pos, radius, near);
                    self.watch.up(id);
                    if let Some(at) = self.gesture.up(id, now, self.panel.gesture) {
                        self.open([at[0] / size[0], at[1] / size[1]]);
                    }
                }
                Contact::Cancel => {}
            }
        }
        self.touch == TouchMode::Off && (self.panel.enabled() || self.base != TouchMode::Off)
    }

    fn dismiss(&mut self) {
        if self.group.is_none() {
            self.popup = None;
        }
        self.clear();
    }

    pub fn tick(&mut self, now: u64, size: [f32; 2]) {
        if let Some(&(_, index, _)) = self
            .waiting
            .iter()
            .find(|(_, _, start)| now.saturating_sub(*start) >= 650)
        {
            self.edit(Some(index));
        }
        let long_finger = self.watch.single_finger();
        if self.panel.enabled()
            && self.panel.gesture == Gesture::LongPress
            && let Some(at) = self.gesture.long_press(now, self.touch == TouchMode::Off)
        {
            self.open([at[0] / size[0], at[1] / size[1]]);
            if let Some(fid) = long_finger {
                self.captured.push((fid, Target::Padding));
            }
        }
        let count = self.engine.count();
        self.engine.tick(now);
        if count != self.engine.count() {
            self.revision = self.revision.wrapping_add(1);
        }
        if self.close_when_done && !self.engine.playing_tap() {
            self.dismiss();
        }
    }

    pub fn gesture_pending(&self, now: u64) -> bool {
        self.panel.enabled()
            && self.popup.is_none()
            && self
                .watch
                .pending(now, self.panel.gesture, self.touch == TouchMode::Off)
    }

    pub fn reject_gesture(&mut self) {
        self.gesture.reject();
        self.watch.reject();
    }
}

#[cfg(test)]
mod controller_fix_tests {
    use super::*;
    use crate::shortcut_panel::Layout;

    fn panel_controller(touch: TouchMode, gesture: Gesture) -> Controller {
        let mut panel = Panel {
            layouts: Layout::examples(|s| s),
            placement: Placement::Left,
            gesture,
            squeeze: Pencil::Popup,
            double_tap: Pencil::Popup,
            ..Panel::default()
        };
        panel.layouts[0].touch_mode = None;
        Controller::new(panel, touch)
    }

    #[test]
    fn gesture_pending_holds_only_until_clear_and_clears_on_popup_or_stroke_or_single_tap() {
        let size = [1194., 834.];
        // Gesture::Off never holds anything back.
        let mut off = panel_controller(TouchMode::Direct, Gesture::Off);
        assert!(!off.finger(
            1,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            0
        ));
        assert!(!off.gesture_pending(0));

        // Gesture::Two: plain single tap clears immediately on Up.
        let mut two = panel_controller(TouchMode::Direct, Gesture::Two);
        assert!(!two.finger(
            1,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            0
        ));
        assert!(two.gesture_pending(0), "1st finger may become 2-finger tap");
        assert!(two.gesture_pending(85));
        assert!(
            !two.gesture_pending(86),
            "past 85ms window, 2nd finger too late"
        );
        assert!(!two.finger(
            1,
            Contact::Up,
            Target::Outside,
            ([400., 400.], size),
            10.,
            40
        ));
        assert!(
            !two.gesture_pending(40),
            "single tap clears immediately on Up"
        );

        // Gesture::Two: stroke (>10pt) clears immediately on Move.
        let mut stroke = panel_controller(TouchMode::Direct, Gesture::Two);
        assert!(!stroke.finger(
            1,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            0
        ));
        assert!(stroke.gesture_pending(0));
        assert!(!stroke.finger(
            1,
            Contact::Move,
            Target::Outside,
            ([415., 400.], size),
            10.,
            16
        ));
        assert!(
            !stroke.gesture_pending(16),
            "stroke >10pt clears immediately"
        );

        // Gesture::Two: 3rd finger clears immediately; 2 fingers stationary clear past 235ms.
        let mut three_on_two = panel_controller(TouchMode::Direct, Gesture::Two);
        assert!(!three_on_two.finger(
            1,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            0
        ));
        assert!(!three_on_two.finger(
            2,
            Contact::Down,
            Target::Outside,
            ([450., 400.], size),
            10.,
            20
        ));
        assert!(three_on_two.gesture_pending(235));
        assert!(
            !three_on_two.gesture_pending(236),
            "2 fingers held >235ms cannot be a tap"
        );
        assert!(!three_on_two.finger(
            3,
            Contact::Down,
            Target::Outside,
            ([500., 400.], size),
            10.,
            30
        ));
        assert!(
            !three_on_two.gesture_pending(30),
            "3rd finger rules out Gesture::Two immediately"
        );

        // Gesture::Three: 2-finger tap clears immediately when 1st finger lifts.
        let mut three = panel_controller(TouchMode::Direct, Gesture::Three);
        assert!(!three.finger(
            1,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            0
        ));
        assert!(!three.finger(
            2,
            Contact::Down,
            Target::Outside,
            ([450., 400.], size),
            10.,
            15
        ));
        assert!(three.gesture_pending(30));
        assert!(!three.finger(
            1,
            Contact::Up,
            Target::Outside,
            ([400., 400.], size),
            10.,
            45
        ));
        assert!(
            !three.gesture_pending(45),
            "lift before 3rd finger rules out Gesture::Three"
        );

        // Gesture::LongPress: pending until 500ms, clears on stroke/2nd finger/tap;
        // opening popup captures the active finger's tail.
        let mut lp = panel_controller(TouchMode::Direct, Gesture::LongPress);
        assert!(!lp.finger(
            7,
            Contact::Down,
            Target::Outside,
            ([400., 400.], size),
            10.,
            100
        ));
        assert!(lp.gesture_pending(100));
        assert!(lp.gesture_pending(599));
        lp.tick(600, size);
        assert!(lp.popup.is_some());
        assert!(!lp.gesture_pending(600));
        assert!(
            lp.finger(
                7,
                Contact::Up,
                Target::Outside,
                ([400., 400.], size),
                10.,
                650
            ),
            "long-pressing finger tail must be swallowed after popup opens"
        );
    }

    #[test]
    fn palm_beside_panel_is_swallowed_in_direct_mode_including_tail() {
        let mut c = panel_controller(TouchMode::Direct, Gesture::Off);
        for (id, radius) in [(10, 35.0), (11, -1.0), (12, f32::NAN)] {
            assert!(
                c.finger(
                    id,
                    Contact::Down,
                    Target::Outside,
                    ([300., 300.], [1194., 834.]),
                    radius,
                    10
                ),
                "palm down (radius={radius:?}) must be swallowed"
            );
            assert!(
                c.finger(
                    id,
                    Contact::Move,
                    Target::Outside,
                    ([310., 305.], [1194., 834.]),
                    10.0,
                    20
                ),
                "palm move tail must be swallowed"
            );
            assert!(
                c.finger(
                    id,
                    Contact::Up,
                    Target::Outside,
                    ([310., 305.], [1194., 834.]),
                    10.0,
                    30
                ),
                "palm up tail must be swallowed"
            );
        }
        assert!(
            !c.finger(
                20,
                Contact::Down,
                Target::Outside,
                ([300., 300.], [1194., 834.]),
                10.0,
                40
            ),
            "normal finger beside panel still reaches PC"
        );
    }

    #[test]
    fn pencil_popup_is_ignored_while_pen_is_down() {
        let mut c = panel_controller(TouchMode::Direct, Gesture::Off);
        c.pen(Some(true), 10);
        assert!(!c.pencil(true, Some([0.3, 0.4]), 20));
        assert!(c.popup.is_none(), "squeeze must not open popup mid-stroke");
        assert!(!c.pencil(false, Some([0.3, 0.4]), 25));
        assert!(
            c.popup.is_none(),
            "double-tap must not open popup mid-stroke"
        );
        c.pen(Some(false), 30);
        assert!(!c.pencil(true, Some([0.3, 0.4]), 40));
        assert_eq!(c.popup, Some([0.3, 0.4]));
    }
}
