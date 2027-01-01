//! Per-stream navigation and contact capture. No persistent setting changes during a stream.

use super::{Binding, Button, Engine, Gesture, Panel, Pencil, Placement, Press, Tap};
use crate::touch_modes::TouchMode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Button(usize),
    Layout(usize),
    Layouts,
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

#[derive(Debug)]
pub struct Controller {
    pub panel: Panel,
    pub engine: Engine,
    pub folded: bool,
    pub layouts: bool,
    pub popup: Option<[f32; 2]>,
    pub group: Option<usize>,
    pub page: usize,
    pub revision: u64,
    pub touch: TouchMode,
    base: TouchMode,
    normal: TouchMode,
    captured: Vec<(u64, Target)>,
    gesture: Tap,
    pen_down: bool,
    near_until: u64,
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
            revision: 1,
            touch: base,
            base,
            normal: TouchMode::Trackpad,
            captured: vec![],
            gesture: Tap::default(),
            pen_down: false,
            near_until: 0,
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
        self.close_when_done = false;
        self.gesture = Tap::default();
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
        self.captured.clear();
        self.popup = None;
        self.pen_down = false;
        self.near_until = 0;
    }

    pub fn select(&mut self, index: usize) {
        if self.panel.layouts.get(index).is_some_and(|l| l.valid()) {
            self.clear();
            self.panel.selected = index;
            self.apply_touch();
        }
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
        self.revision = self.revision.wrapping_add(1);
    }

    /// Returns true for the existing right-click path. A Pencil action never simulates a finger.
    pub fn pencil(&mut self, squeeze: bool, hover: Option<[f32; 2]>, now: u64) -> bool {
        self.gesture.reject();
        let choice = if squeeze {
            &self.panel.squeeze
        } else {
            &self.panel.double_tap
        };
        match choice {
            Pencil::RightClick => return true,
            Pencil::Popup if self.panel.enabled() => self.open(hover.unwrap_or([0.5, 0.5])),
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
        self.gesture.reject();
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
            if phase == Contact::Up {
                let (_, target) = self.captured.swap_remove(i);
                self.engine.up(id);
                self.revision = self.revision.wrapping_add(1);
                if matches!(target, Button(_)) {
                    let close = self
                        .group
                        .and_then(|index| self.panel.active()?.buttons.get(index))
                        .is_some_and(|b| {
                            matches!(
                                b.binding,
                                Binding::Group {
                                    close_after_press: true
                                }
                            )
                        });
                    if close
                        || self.group.is_none() && self.popup.is_some() && !self.panel.stay_open
                    {
                        if self.engine.playing_macro() {
                            self.close_when_done = true;
                        } else {
                            self.dismiss();
                        }
                    }
                }
            }
            return true;
        }
        if phase == Contact::Down
            && self.visible()
            && (hit != Outside || self.popup.is_some() || self.layouts || self.group.is_some())
        {
            self.captured.push((id, Padding));
            self.gesture.reject();
            self.revision = self.revision.wrapping_add(1);
            if !(0.0..=32.0).contains(&radius) {
                return true;
            }
            match hit {
                Button(index) => {
                    let Some(b) = self.panel.active().and_then(|l| l.buttons.get(index)) else {
                        return true;
                    };
                    if matches!(b.binding, Binding::Group { .. }) {
                        self.clear();
                        self.group = Some(index);
                    } else {
                        self.engine.down(id, b, now);
                        self.captured.last_mut().unwrap().1 = hit;
                    }
                }
                Layout(index) => self.select(index),
                Layouts => {
                    self.clear();
                    self.layouts = true;
                }
                Handle => {
                    self.clear();
                    self.folded = false;
                }
                Move => {
                    self.panel.placement = if self.panel.placement == Placement::Right {
                        Placement::Left
                    } else {
                        Placement::Right
                    }
                }
                PencilOnly => self.toggle_touch(),
                Next => {
                    self.engine.reset();
                    self.page += 1;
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
                Contact::Down => self.gesture.down(id, pos, now, radius, near),
                Contact::Move => self.gesture.motion(id, pos, radius, near),
                Contact::Up => {
                    self.gesture.motion(id, pos, radius, near);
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
        if self.panel.enabled()
            && self.panel.gesture == Gesture::LongPress
            && let Some(at) = self.gesture.long_press(now, self.touch == TouchMode::Off)
        {
            self.open([at[0] / size[0], at[1] / size[1]]);
        }
        let count = self.engine.count();
        self.engine.tick(now);
        if count != self.engine.count() {
            self.revision = self.revision.wrapping_add(1);
        }
        if self.close_when_done && !self.engine.playing_macro() {
            self.dismiss();
        }
    }
}
