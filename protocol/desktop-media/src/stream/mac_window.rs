//! SDL regains the window level on focus, but AppKit can leave the borderless stream below
//! the menu bar (Rubylight #495). Never activate the app or enter full screen from here.

use std::time::{Duration, Instant};

/// AppKit points relative to the screen. No display identifiers or desktop coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Layout {
    frame: [i32; 4],
    screen: [i32; 2],
    level: isize,
    space: bool,
}

impl Layout {
    fn displaced(self) -> bool {
        let [w, h] = self.screen;
        self.frame != [0, 0, w, h]
    }
}

#[derive(Default)]
pub(super) struct Watch {
    last: Option<Layout>,
    attempts: u8,
    grab_attempts: u8,
    pending: bool,
    lost: bool,
    logged: Option<Instant>,
    lines: u8,
    #[cfg(target_os = "macos")]
    checked: Option<Instant>,
}

/// Action for the periodic macOS system-keys check in `follow_mac_window`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum SystemKeysAction {
    Take,
    Release,
    Leave,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct SystemKeysInput {
    sdl_focus: bool,
    captured: bool,
    system_keys: bool,
    input: bool,
    session_locked: bool,
    shown: bool,
    front: bool,
    grab: bool,
    wanted: bool,
}

/// The periodic check may TAKE system keys back only when everything is ready (`front && grab`),
/// and may RELEASE them only for certain reasons (SDL focus lost, capture or setting off,
/// overlay/menu/curtain open, session locked, or window hidden/minimized). AppKit-only glitches
/// (`isActive`, `isOnActiveSpace`, `inLiveResize`, `attachedSheet`, `modalWindow`, `isKeyWindow`)
/// alone leave the current state untouched; `FOCUS_LOST` still releases unconditionally.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn system_keys_action(s: SystemKeysInput) -> SystemKeysAction {
    let certain_release =
        !s.sdl_focus || !s.captured || !s.system_keys || !s.input || s.session_locked || !s.shown;
    if certain_release {
        return if s.wanted {
            SystemKeysAction::Release
        } else {
            SystemKeysAction::Leave
        };
    }
    if s.front && s.grab && !s.wanted {
        SystemKeysAction::Take
    } else {
        SystemKeysAction::Leave
    }
}

/// Whether a frontmost borderless stream that expects keyboard capture lost its SDL grab.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn needs_grab_restore(
    front: bool,
    input: bool,
    captured: bool,
    system_keys: bool,
    grab: bool,
) -> bool {
    front && input && captured && system_keys && !grab
}

impl Watch {
    pub(super) fn focus_lost(&mut self) {
        self.lost = true;
        self.grab_attempts = 0;
    }

    /// Bounds automatic re-grab attempts per focus cycle so a refused grab never spins.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn take_grab_restore(&mut self, needed: bool) -> bool {
        if !needed {
            self.grab_attempts = 0;
            return false;
        }
        if self.grab_attempts >= 3 {
            return false;
        }
        self.grab_attempts += 1;
        true
    }

    fn observe(&mut self, layout: Layout) {
        let last = self.last.replace(layout);
        self.pending |= last != Some(layout);
        // Losing focus can lower the level again without changing the displacement.
        if last.is_none_or(|old| {
            old.frame != layout.frame
                || old.screen != layout.screen
                || old.space != layout.space
                || (!layout.displaced() && old.level != layout.level)
        }) {
            self.attempts = 0;
        }
    }

    fn log_due(&mut self, now: Instant) -> Option<bool> {
        if self.lines == 40
            || !(self.pending || self.lost)
            || self
                .logged
                .is_some_and(|at| now.duration_since(at) < Duration::from_secs(1))
        {
            return None;
        }
        self.logged = Some(now);
        self.lines += 1;
        self.pending = false;
        Some(std::mem::take(&mut self.lost))
    }
}

trait Window {
    fn raise(&self);
    fn size(&self);
    fn origin(&self);
    fn layout(&self) -> Layout;
}

impl Watch {
    /// The focus event and the periodic check share this ordering. SDL may still have the
    /// old mouse position even after AppKit has finished moving the window.
    fn follow(
        &mut self,
        win: &impl Window,
        eligible: bool,
        menu_level: isize,
        resume: impl FnOnce(bool),
    ) {
        let before = win.layout();
        self.observe(before);
        let mut moved = false;
        if eligible
            && !before.space
            && before.screen.iter().all(|&n| n > 0)
            && (before.displaced() || before.level <= menu_level)
            && self.attempts < 3
        {
            self.attempts += 1;
            if before.level <= menu_level {
                win.raise();
            }
            if before.displaced() {
                // Same order as SDL 3.4.20 Cocoa_SetWindowFullscreen.
                win.size();
                win.origin();
            }
            let after = win.layout();
            moved = before.displaced() && !after.displaced();
            // Count our own changes as part of this attempt, even if AppKit clamps the frame.
            if after.displaced() || after.level <= menu_level {
                self.pending |= before != after;
                self.last = Some(after);
            }
            self.pending |= self.attempts == 3;
        }
        resume(moved);
    }
}

#[cfg(target_os = "macos")]
pub(super) mod cocoa {
    use super::*;
    use crate::stream::{Streaming, system_keys};
    use objc2_app_kit::{
        NSApplication, NSMainMenuWindowLevel, NSMenu, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{MainThreadMarker, NSRect};
    use sdl3_sys::everything::*;

    /// Activates the app and makes `window` key when a mouse press arrives while SDL reports no
    /// input focus, so the normal focus path raises a lowered borderless stream back above the
    /// menu bar. `SDL3Window.canBecomeKeyWindow` already returns `YES` for borderless windows;
    /// `SDL3View.acceptsFirstMouse:` defaults to `NO`, so this handles clickthrough / stale focus.
    pub(in crate::stream) fn activate_window(window: *mut SDL_Window) {
        if window.is_null() {
            return;
        }
        // SAFETY: SDL owns the window on the main thread; check focus before activating.
        let flags = unsafe { SDL_GetWindowFlags(window) };
        if flags & SDL_WINDOW_INPUT_FOCUS != 0 {
            return;
        }
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let win = unsafe {
            SDL_GetPointerProperty(
                SDL_GetWindowProperties(window),
                SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                std::ptr::null_mut(),
            )
            .cast::<NSWindow>()
            .as_ref()
        };
        let Some(win) = win else {
            return;
        };
        let app = NSApplication::sharedApplication(main);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        win.makeKeyAndOrderFront(None);
    }

    struct Cocoa<'a>(&'a NSWindow, NSRect);

    impl Window for Cocoa<'_> {
        fn raise(&self) {
            self.0.setLevel(NSMainMenuWindowLevel + 1);
        }

        fn size(&self) {
            self.0.setContentSize(self.1.size);
        }

        fn origin(&self) {
            // SAFETY: this live, borderless window's own screen, on the main thread.
            unsafe { self.0.setFrameOrigin(self.1.origin) }
        }

        fn layout(&self) -> Layout {
            let frame = self.0.frame();
            let bounds = self.1;
            Layout {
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
                // SAFETY: the live NSWindow on the main thread.
                level: unsafe { self.0.level() },
                space: self.0.styleMask().contains(NSWindowStyleMask::FullScreen),
            }
        }
    }

    impl Streaming {
        /// Returns None when the ordinary focus handler should run on its own.
        pub(in crate::stream) fn follow_mac_window(
            &mut self,
            window: *mut SDL_Window,
            gained: Option<u64>,
        ) -> Option<()> {
            if !self.direct_motion.is_primary()
                || (gained.is_none()
                    && self
                        .mac_window
                        .checked
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(250)))
            {
                return None;
            }
            self.mac_window.checked = Some(Instant::now());
            // SAFETY: SDL owns both windows for the stream's lifetime on this main thread.
            let flags = unsafe { SDL_GetWindowFlags(window) };
            if flags & SDL_WINDOW_FULLSCREEN == 0 {
                self.mac_window.last = None;
                return None;
            }
            let main = MainThreadMarker::new()?;
            let win = unsafe {
                SDL_GetPointerProperty(
                    SDL_GetWindowProperties(window),
                    SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                    std::ptr::null_mut(),
                )
                .cast::<NSWindow>()
                .as_ref()?
            };
            let surface = Cocoa(win, win.screen()?.frame());
            let app = NSApplication::sharedApplication(main);
            let spaces = crate::sdl::fullscreen_spaces_on();
            // SAFETY: read-only SDL and AppKit queries on the main thread.
            let (exclusive, topmost, grab, shown, ready) = unsafe {
                let shown = win.isVisible() && !win.isMiniaturized();
                (
                    !SDL_GetWindowFullscreenMode(window).is_null(),
                    SDL_GetHintBoolean(SDL_HINT_WINDOW_ALLOW_TOPMOST, true),
                    SDL_GetWindowKeyboardGrab(window),
                    shown,
                    app.isActive()
                        && !self.session_locked
                        && shown
                        && win.isOnActiveSpace()
                        && !win.inLiveResize()
                        && win.attachedSheet().is_none()
                        && app.modalWindow().is_none(),
                )
            };
            let borderless =
                !exclusive && !spaces && win.styleMask() == NSWindowStyleMask::Borderless;
            let focus = flags & SDL_WINDOW_INPUT_FOCUS != 0;
            let front = borderless && focus && ready && win.isKeyWindow();
            let input = !self.overlay_capture.any_open()
                && !self.agent_approval_holds_cursor
                && !self.curtain_down()
                && !self.menu_visible;
            let mut watch = std::mem::take(&mut self.mac_window);
            let regrab = gained.is_none()
                && !(front && !self.focused)
                && borderless
                && self.focused
                && watch.take_grab_restore(needs_grab_restore(
                    front,
                    input,
                    self.captured,
                    self.system_keys(),
                    grab,
                ));
            watch.follow(&surface, front && topmost, NSMainMenuWindowLevel, |moved| {
                if moved {
                    self.needs_redraw = true;
                    self.clear_pending_warps();
                }
                if gained.is_some() || (front && !self.focused) {
                    // SAFETY: SDL is running on its main thread.
                    self.focus_returned(
                        window,
                        gained.unwrap_or_else(|| unsafe { SDL_GetTicksNS() }),
                        moved,
                    );
                } else if borderless && self.focused {
                    // An AppKit deactivation can release the grab or shortcuts without SDL
                    // dropping `self.focused`. Restore the grab first (bounded per focus cycle),
                    // then keep macOS system keys aligned. Respect a loan to Mission Control
                    // (wanted stays true).
                    if regrab {
                        self.capture(window, true, false);
                    }
                    // SAFETY: read-only SDL query on the main thread after any re-grab.
                    let grab_now = unsafe { SDL_GetWindowKeyboardGrab(window) };
                    let action = system_keys_action(SystemKeysInput {
                        sdl_focus: focus,
                        captured: self.captured,
                        system_keys: self.system_keys(),
                        input,
                        session_locked: self.session_locked,
                        shown,
                        front,
                        grab: grab_now,
                        wanted: system_keys::macos::wanted(),
                    });
                    match action {
                        SystemKeysAction::Take => {
                            self.direct_motion.set_mac_system_keys(window, true);
                        }
                        SystemKeysAction::Release => {
                            self.direct_motion.set_mac_system_keys(window, false);
                        }
                        SystemKeysAction::Leave => {}
                    }
                }
                if moved && input && self.focused && self.captured && self.absolute {
                    self.sync_confinement(window);
                    // SAFETY: query this live key window after the repair and capture.
                    let at = unsafe { win.mouseLocationOutsideOfEventStream() };
                    let (x, y) = (at.x as f32, (win.frame().size.height - at.y) as f32);
                    let renderer = unsafe { SDL_GetRenderer(window) };
                    if !renderer.is_null()
                        && self.pointer_map(window, renderer).local(x, y).is_some()
                    {
                        self.absolute_position(x, y, window, renderer);
                    }
                }
            });
            if let Some(lost) = watch.log_due(Instant::now()) {
                // SAFETY: AppKit and SDL queries on the main thread, read after repair.
                let (menu, grab_now, active, on_space) = unsafe {
                    (
                        NSMenu::menuBarVisible(main),
                        SDL_GetWindowKeyboardGrab(window),
                        app.isActive(),
                        win.isOnActiveSpace(),
                    )
                };
                let key_win = win.isKeyWindow();
                let style = win.styleMask().bits();
                let wanted = system_keys::macos::wanted();
                let layout = watch.last.unwrap();
                eprintln!(
                    "nightjar: Mac window {:?} exclusive={exclusive} spaces={spaces} {layout:?} lost={lost} focus={focus} self_focus={} key_win={key_win} active={active} space_on={on_space} ready={ready} input={input} cap={} sys_keys={} wanted={wanted} menu={menu} grab={grab_now} style={style:#x} attempts={}/3 grab_attempts={}/3",
                    self.settings.window_mode,
                    self.focused,
                    self.captured,
                    self.system_keys(),
                    watch.attempts,
                    watch.grab_attempts,
                );
            }
            self.mac_window = watch;
            Some(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        state: RefCell<Layout>,
        calls: RefCell<Vec<&'static str>>,
        clamp: bool,
    }

    fn shifted() -> Fake {
        Fake {
            state: RefCell::new(Layout {
                frame: [0, -32, 1470, 956],
                screen: [1470, 956],
                level: 0,
                space: false,
            }),
            ..Fake::default()
        }
    }

    impl Window for Fake {
        fn raise(&self) {
            self.calls.borrow_mut().push("raise");
            self.state.borrow_mut().level = 25;
        }

        fn size(&self) {
            self.calls.borrow_mut().push("size");
        }

        fn origin(&self) {
            self.calls.borrow_mut().push("origin");
            if !self.clamp {
                let [w, h] = self.layout().screen;
                self.state.borrow_mut().frame = [0, 0, w, h];
            }
        }

        fn layout(&self) -> Layout {
            *self.state.borrow()
        }
    }

    #[test]
    fn the_window_covers_the_screen_before_recapture() {
        let win = shifted();
        Watch::default().follow(&win, true, 24, |moved| {
            assert!(!win.layout().displaced());
            assert!(moved);
            win.calls.borrow_mut().push("capture");
        });
        assert_eq!(*win.calls.borrow(), ["raise", "size", "origin", "capture"]);
    }

    #[test]
    fn restoring_the_level_alone_does_not_move_the_pointer() {
        let win = shifted();
        win.state.borrow_mut().frame = [0, 0, 1470, 956];
        Watch::default().follow(&win, true, 24, |moved| assert!(!moved));
        assert_eq!(*win.calls.borrow(), ["raise"]);
    }

    #[test]
    fn three_tries_then_wait_for_a_real_change() {
        let win = Fake {
            clamp: true,
            ..shifted()
        };
        let mut watch = Watch::default();
        for eligible in [true, true, true, false, true, true] {
            if !eligible {
                win.state.borrow_mut().level = 0;
            }
            watch.follow(&win, eligible, 24, |moved| assert!(!moved));
        }
        assert_eq!(
            *win.calls.borrow(),
            [
                "raise", "size", "origin", "size", "origin", "size", "origin"
            ]
        );
        win.state.borrow_mut().screen = [1728, 1117];
        watch.follow(&win, true, 24, |moved| assert!(!moved));
        assert_eq!(watch.attempts, 1);
    }

    #[test]
    fn never_repair_another_space_or_an_ineligible_window() {
        let win = shifted();
        let mut watch = Watch::default();
        watch.follow(&win, false, 24, |moved| assert!(!moved));
        win.state.borrow_mut().space = true;
        watch.follow(&win, true, 24, |moved| assert!(!moved));
        assert!(win.calls.borrow().is_empty());
    }

    #[test]
    fn the_log_coalesces_changes_and_reports_every_focus_loss() {
        let mut watch = Watch::default();
        let mut layout = shifted().layout();
        let mut now = Instant::now();
        watch.observe(layout);
        assert_eq!(watch.log_due(now), Some(false));
        watch.focus_lost();
        assert_eq!(watch.log_due(now + Duration::from_millis(999)), None);
        now += Duration::from_secs(1);
        assert_eq!(watch.log_due(now), Some(true));
        watch.focus_lost();
        watch.observe(layout);
        assert_eq!(watch.log_due(now + Duration::from_secs(1)), Some(true));
        now += Duration::from_secs(1);
        for n in 4..=41 {
            now += Duration::from_secs(1);
            layout.frame[1] -= 1;
            watch.observe(layout);
            assert_eq!(watch.log_due(now), (n <= 40).then_some(false));
        }
    }

    #[test]
    fn a_dropped_grab_is_restored_at_most_three_times_per_focus_cycle() {
        let mut watch = Watch::default();
        assert!(!needs_grab_restore(false, true, true, true, false));
        assert!(!needs_grab_restore(true, false, true, true, false));
        assert!(!needs_grab_restore(true, true, false, true, false));
        assert!(!needs_grab_restore(true, true, true, false, false));
        assert!(!needs_grab_restore(true, true, true, true, true));
        assert!(needs_grab_restore(true, true, true, true, false));

        assert!(watch.take_grab_restore(true));
        assert!(watch.take_grab_restore(true));
        assert!(watch.take_grab_restore(true));
        assert!(!watch.take_grab_restore(true));

        // A focus loss resets the retry budget for the next return to the stream.
        watch.focus_lost();
        assert!(watch.take_grab_restore(true));
        assert!(!watch.take_grab_restore(false));
        assert_eq!(watch.grab_attempts, 0);
    }

    #[test]
    fn periodic_system_keys_only_release_for_certain_reasons() {
        let base = SystemKeysInput {
            sdl_focus: true,
            captured: true,
            system_keys: true,
            input: true,
            session_locked: false,
            shown: true,
            front: true,
            grab: true,
            wanted: true,
        };
        // Reporter's case: SDL focus, grab, capture, system_keys, input and visibility are all
        // on, while an AppKit-only predicate made `front` false. Never release on that alone.
        let appkit_false = SystemKeysInput {
            front: false,
            ..base
        };
        assert_eq!(system_keys_action(appkit_false), SystemKeysAction::Leave);
        // Also never take while `front` is false.
        assert_eq!(
            system_keys_action(SystemKeysInput {
                wanted: false,
                ..appkit_false
            }),
            SystemKeysAction::Leave
        );
        // Take back when fully frontmost and grabbed.
        assert_eq!(
            system_keys_action(SystemKeysInput {
                wanted: false,
                ..base
            }),
            SystemKeysAction::Take
        );
        // Do not take if grab is missing.
        assert_eq!(
            system_keys_action(SystemKeysInput {
                wanted: false,
                grab: false,
                ..base
            }),
            SystemKeysAction::Leave
        );
        // Certain releases drop wanted keys, and leave already-released keys alone.
        let releases = [
            SystemKeysInput {
                sdl_focus: false,
                ..base
            },
            SystemKeysInput {
                captured: false,
                ..base
            },
            SystemKeysInput {
                system_keys: false,
                ..base
            },
            SystemKeysInput {
                input: false,
                ..base
            },
            SystemKeysInput {
                session_locked: true,
                ..base
            },
            SystemKeysInput {
                shown: false,
                ..base
            },
        ];
        for case in releases {
            assert_eq!(system_keys_action(case), SystemKeysAction::Release);
            assert_eq!(
                system_keys_action(SystemKeysInput {
                    wanted: false,
                    ..case
                }),
                SystemKeysAction::Leave
            );
        }
    }
}
