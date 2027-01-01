//! A borderless stream can still be full screen to SDL after AppKit has moved it below the
//! menu bar. Only the key window on the active desktop may reclaim the screen (Rubylight #495).

use super::mouse_mode::PointerMap;

/// Relative mode parks the physical pointer in the middle (SDL's Cocoa_SetRelativeMouseMode).
/// Only a confined desktop pointer needs a margin. Keep the two vertical edges one Cocoa
/// point inside the screen and map the PC's whole width onto the remaining points, so even
/// the remote corners are reachable. A free pointer keeps all four local Hot Corners.
pub(super) fn guard_corners(mut map: PointerMap, confined: bool) -> PointerMap {
    if confined
        && map.window.0 >= 4.0
        && map.rect.0 == 0.0
        && map.rect.2 == map.window.0 * map.density
        && (map.rect.1 <= 0.0 || map.rect.1 + map.rect.3 >= map.window.1 * map.density)
    {
        map.rect.0 = map.density;
        map.rect.2 -= 2.0 * map.density;
    }
    map
}

/// Native size or Fill may put both picture edges outside the window. A one-point clip
/// at a corner stays one point wide, as close to that corner as the margin allows.
pub(super) fn guard_clip(
    (x, y, w, h): (i32, i32, i32, i32),
    width: i32,
    height: i32,
) -> (i32, i32, i32, i32) {
    if width < 4 || (y > 0 && y + h < height) {
        return (x, y, w, h);
    }
    let left = x.clamp(1, width - 2);
    let right = (x + w - 1).clamp(1, width - 2);
    (left, y, right - left + 1, h)
}

/// Keep the corner alone, never coordinates or what the player assigned to it.
fn corner(x: f32, y: f32, width: i32, height: i32) -> Option<&'static str> {
    let edge = |at: f32, size: i32| {
        if at < 0.0 || at >= size as f32 {
            None
        } else if at < 2.0 {
            Some(false)
        } else if at >= (size - 2) as f32 {
            Some(true)
        } else {
            None
        }
    };
    Some(match (edge(x, width)?, edge(y, height)?) {
        (false, false) => "TL",
        (true, false) => "TR",
        (false, true) => "BL",
        (true, true) => "BR",
    })
}

/// AppKit points, relative to the screen. No display identifiers or desktop coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Window {
    frame: [i32; 4],
    screen: [i32; 2],
    level: isize,
    fullscreen: bool,
    exclusive: bool,
    spaces: bool,
    space: bool,
    borderless: bool,
    focus: bool,
    stream_focus: bool,
    key: bool,
    active: bool,
    available: bool,
    menu: bool,
    corner: Option<&'static str>,
    confined: bool,
    captured: bool,
    relative: bool,
    grab: bool,
    system_keys: bool,
}

impl Window {
    fn repair(&self, menu_level: isize, topmost: bool) -> bool {
        let [width, height] = self.screen;
        self.front()
            && self.own_borderless()
            && width > 0
            && height > 0
            && (self.frame != [0, 0, width, height] || (topmost && self.level <= menu_level))
    }

    fn own_borderless(&self) -> bool {
        self.fullscreen && self.borderless && !self.exclusive && !self.spaces && !self.space
    }

    fn front(&self) -> bool {
        self.stream_focus && self.has_focus()
    }

    fn has_focus(&self) -> bool {
        self.focus && self.key && self.active && self.available
    }

    /// The AppKit observers can release the shortcuts without SDL dropping its keyboard grab.
    /// A loan to Mission Control leaves system_keys set and must run its course.
    fn change_keys(&self, requested: bool) -> Option<bool> {
        let hold = self.front() && self.captured && self.grab && requested;
        (hold != self.system_keys).then_some(hold)
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub(super) struct Watch {
    last: Option<Window>,
    checked: Option<std::time::Instant>,
    corner: Option<(&'static str, std::time::Instant)>,
}

#[cfg(target_os = "macos")]
mod cocoa {
    use super::{Watch, Window, corner};
    use crate::stream::{Streaming, system_keys};
    use objc2_app_kit::{
        NSApplication, NSMainMenuWindowLevel, NSMenu, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::MainThreadMarker;
    use sdl3_sys::everything::*;
    use std::time::{Duration, Instant};

    impl Watch {
        pub(in crate::stream) fn motion(&mut self, x: f32, y: f32) {
            if let Some(last) = self.last
                && last.fullscreen
                && let Some(name) = corner(x, y, last.frame[2], last.frame[3])
            {
                self.corner = Some((name, Instant::now()));
            }
        }
    }

    impl Streaming {
        /// Check after focus changes and occasionally in case AppKit moved the window
        /// without a corresponding SDL event. Never pump events or toggle full screen here.
        pub(in crate::stream) fn follow_mac_window(
            &mut self,
            window: *mut SDL_Window,
            focus_event: bool,
        ) {
            if !self.direct_motion.is_primary()
                || (!focus_event
                    && self
                        .mac_window
                        .checked
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(250)))
            {
                return;
            }
            self.mac_window.checked = Some(Instant::now());
            // SAFETY: the live stream window on the main thread.
            let flags = unsafe { SDL_GetWindowFlags(window) };
            // Record the exit once. Do not follow a windowed stream around the desktop.
            if flags & SDL_WINDOW_FULLSCREEN == 0
                && self.mac_window.last.is_some_and(|last| !last.fullscreen)
            {
                return;
            }
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            // SAFETY: SDL owns the live stream window and its NSWindow on this main thread.
            let Some(win) = (unsafe {
                SDL_GetPointerProperty(
                    SDL_GetWindowProperties(window),
                    SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                    std::ptr::null_mut(),
                )
                .cast::<NSWindow>()
                .as_ref()
            }) else {
                return;
            };
            let Some(screen) = win.screen() else { return };
            let app = NSApplication::sharedApplication(main);
            let frame = win.frame();
            let bounds = screen.frame();
            let style = win.styleMask();
            // SAFETY: read-only AppKit and SDL queries on the main thread.
            let now = unsafe {
                Window {
                    frame: [
                        (frame.origin.x - bounds.origin.x).round() as i32,
                        (frame.origin.y - bounds.origin.y).round() as i32,
                        frame.size.width.round() as i32,
                        frame.size.height.round() as i32,
                    ],
                    screen: [
                        bounds.size.width.round() as i32,
                        bounds.size.height.round() as i32,
                    ],
                    level: win.level(),
                    fullscreen: flags & SDL_WINDOW_FULLSCREEN != 0,
                    exclusive: !SDL_GetWindowFullscreenMode(window).is_null(),
                    spaces: crate::sdl::fullscreen_spaces_on(),
                    space: style.contains(NSWindowStyleMask::FullScreen),
                    borderless: style == NSWindowStyleMask::Borderless,
                    focus: flags & SDL_WINDOW_INPUT_FOCUS != 0,
                    stream_focus: self.focused,
                    key: win.isKeyWindow(),
                    active: app.isActive(),
                    available: !self.session_locked
                        && win.isVisible()
                        && !win.isMiniaturized()
                        && win.isOnActiveSpace()
                        && !win.inLiveResize()
                        && win.attachedSheet().is_none()
                        && app.modalWindow().is_none(),
                    menu: NSMenu::menuBarVisible(main),
                    corner: self
                        .mac_window
                        .corner
                        .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
                        .map(|(name, _)| name),
                    confined: self.confined_rect.is_some(),
                    captured: self.captured,
                    relative: SDL_GetWindowRelativeMouseMode(window),
                    grab: SDL_GetWindowKeyboardGrab(window),
                    system_keys: system_keys::macos::wanted(),
                }
            };
            // The loss and gain can both arrive in one SDL pump. Never undo a loss in
            // its handler. On a later pass both AppKit and SDL must confirm the return.
            if !focus_event && now.own_borderless() && now.has_focus() && !now.stream_focus {
                // SAFETY: SDL is running and this is its main thread.
                self.focus_returned(window, unsafe { SDL_GetTicksNS() });
                self.mac_window.checked = None;
            }
            if self.mac_window.last.replace(now) == Some(now) {
                return;
            }
            // SAFETY: a static SDL hint, read on the main thread.
            let topmost = unsafe { SDL_GetHintBoolean(SDL_HINT_WINDOW_ALLOW_TOPMOST, true) };
            let repair = now.repair(NSMainMenuWindowLevel, topmost);
            eprintln!(
                "nightjar: Mac window {:?} full={} exclusive={} spaces={} space={} frame={:?}/{:?} level={} focus={}/{} key={} active={} ready={} menu={} corner={} captured={} confined={} relative={} grab={}/{} repair={repair}",
                self.settings.window_mode,
                now.fullscreen,
                now.exclusive,
                now.spaces,
                now.space,
                now.frame,
                now.screen,
                now.level,
                now.focus,
                now.stream_focus,
                now.key,
                now.active,
                now.available,
                now.menu,
                now.corner.unwrap_or("-"),
                now.captured,
                now.confined,
                now.relative,
                now.grab,
                now.system_keys,
            );
            if !now.own_borderless() || !now.stream_focus {
                return;
            }
            let input = !self.overlay_capture.any_open()
                && !self.agent_approval_holds_cursor
                && !self.curtain_down()
                && !self.menu_visible;
            if let Some(hold) = now.change_keys(input && self.system_keys()) {
                self.direct_motion.set_mac_system_keys(window, hold);
            }
            if repair {
                // SDL 3.4.20's Cocoa_SetWindowFullscreen covers the menu with the window.
                // The normal focus path restores its level but leaves a displaced frame alone.
                if topmost && now.level <= NSMainMenuWindowLevel {
                    win.setLevel(NSMainMenuWindowLevel + 1);
                }
                if frame != bounds {
                    win.setFrame_display(bounds, false);
                }
                self.needs_redraw = true;
            }
            if repair && input && now.captured && self.absolute {
                self.clear_pending_warps();
                self.sync_confinement(window);
                // SDL's cached mouse position still refers to the old frame.
                // SAFETY: the live key window on the main thread.
                let at = unsafe { win.mouseLocationOutsideOfEventStream() };
                let (x, y) = (at.x as f32, (win.frame().size.height - at.y) as f32);
                // SAFETY: the renderer, if present, belongs to this window.
                let renderer = unsafe { SDL_GetRenderer(window) };
                if !renderer.is_null() && self.pointer_map(window, renderer).local(x, y).is_some() {
                    self.absolute_position(x, y, window, renderer);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_corner_is_named() {
        assert_eq!(corner(0.0, 0.0, 1440, 900), Some("TL"));
        assert_eq!(corner(1439.0, 0.0, 1440, 900), Some("TR"));
        assert_eq!(corner(0.0, 899.5, 1440, 900), Some("BL"));
        assert_eq!(corner(1439.0, 899.0, 1440, 900), Some("BR"));
        assert_eq!(corner(0.0, 400.0, 1440, 900), None);
        assert_eq!(corner(-1.0, 0.0, 1440, 900), None);
    }

    #[test]
    fn only_a_confined_pointer_stays_clear_of_all_four_hot_corners() {
        for density in [1.0, 2.0] {
            let map = PointerMap {
                rect: (0.0, 0.0, 1440.0 * density, 900.0 * density),
                window: (1440.0, 900.0),
                density,
                picture: (2880, 1800),
                flipped: false,
            };
            assert_eq!(guard_corners(map, false), map);
            let held = guard_corners(map, true);
            assert_eq!(
                held.effective_confinement(true, None, true),
                Some((1, 0, 1438, 900))
            );
            for x in [0, u16::MAX] {
                for y in [0, u16::MAX] {
                    let at = held.window_point((x, y));
                    assert!((1.0..=1438.0).contains(&at.0));
                    let back = held.local(at.0, at.1).unwrap();
                    assert!(back.0.abs_diff(x) < 32 && back.1.abs_diff(y) < 48);
                }
            }
        }
        assert_eq!(guard_clip((0, 0, 1440, 900), 1440, 900), (1, 0, 1438, 900));
        assert_eq!(guard_clip((1439, 899, 1, 1), 1440, 900), (1438, 899, 1, 1));
        assert_eq!(
            guard_clip((0, 40, 1440, 800), 1440, 900),
            (0, 40, 1440, 800)
        );
    }

    fn shifted() -> Window {
        Window {
            frame: [0, -32, 1470, 956],
            screen: [1470, 956],
            level: 25,
            fullscreen: true,
            borderless: true,
            focus: true,
            stream_focus: true,
            key: true,
            active: true,
            available: true,
            menu: true,
            ..Window::default()
        }
    }

    #[test]
    fn focus_returns_to_a_full_size_window_shifted_below_the_menu() {
        let mut w = shifted();
        assert!(w.repair(24, true));
        w.frame[1] = 0;
        // Outside a Space the menu remains enabled behind SDL's window.
        assert!(!w.repair(24, true));
        w.level = 0;
        assert!(w.repair(24, true));
        assert!(!w.repair(24, false));
        w.screen = [1728, 1117];
        assert!(w.repair(24, true));
    }

    #[test]
    fn only_a_focused_stream_still_grabbing_keys_takes_them_back() {
        let mut w = Window {
            captured: true,
            grab: true,
            ..shifted()
        };
        assert_eq!(w.change_keys(true), Some(true));
        assert_eq!(w.change_keys(false), None);
        w.system_keys = true;
        assert_eq!(w.change_keys(true), None);
        w.key = false;
        assert_eq!(w.change_keys(true), Some(false));
        w.system_keys = false;
        assert_eq!(w.change_keys(true), None);
        w.key = true;
        w.grab = false;
        assert_eq!(w.change_keys(true), None);
        w.grab = true;
        w.captured = false;
        assert_eq!(w.change_keys(true), None);
    }

    #[test]
    fn leave_and_other_windows_always_win_even_if_the_frame_is_still_wrong() {
        let w = shifted();
        for other in [
            Window {
                fullscreen: false,
                ..w
            },
            Window { focus: false, ..w },
            Window {
                stream_focus: false,
                ..w
            },
            Window { key: false, ..w },
            Window { active: false, ..w },
            Window {
                available: false,
                ..w
            },
            Window {
                borderless: false,
                ..w
            },
            Window {
                exclusive: true,
                ..w
            },
            Window { spaces: true, ..w },
            Window { space: true, ..w },
            Window {
                screen: [0, 0],
                ..w
            },
        ] {
            assert!(!other.repair(24, true), "{other:?}");
        }
    }
}
