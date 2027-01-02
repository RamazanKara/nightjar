//! The TV's SDL2, opened at run time. LG ships its own SDL2 (with the webOS video driver that
//! registers the window with the compositor and delivers the remote's keys), so the app links
//! nothing at build time: each function it calls is looked up in `libSDL2-2.0.so.0` here, and the
//! few structures it reads are SDL 2.0's stable ABI.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use libloading::Library;

pub const INIT_VIDEO: u32 = 0x20;
pub const INIT_JOYSTICK: u32 = 0x200;
pub const INIT_GAMECONTROLLER: u32 = 0x2000;
pub const INIT_EVENTS: u32 = 0x4000;

pub const WINDOW_FULLSCREEN_DESKTOP: u32 = 0x1001;
pub const WINDOW_OPENGL: u32 = 0x2;
pub const WINDOW_SHOWN: u32 = 0x4;

pub const GL_RED_SIZE: c_int = 0;
pub const GL_GREEN_SIZE: c_int = 1;
pub const GL_BLUE_SIZE: c_int = 2;
pub const GL_ALPHA_SIZE: c_int = 3;
pub const GL_DOUBLEBUFFER: c_int = 5;
pub const GL_CONTEXT_MAJOR_VERSION: c_int = 17;
pub const GL_CONTEXT_MINOR_VERSION: c_int = 18;
pub const GL_CONTEXT_PROFILE_MASK: c_int = 21;
pub const GL_CONTEXT_PROFILE_ES: c_int = 0x4;

// Event types.
pub const QUIT: u32 = 0x100;
pub const APP_TERMINATING: u32 = 0x101;
pub const APP_WILL_ENTER_BACKGROUND: u32 = 0x103;
pub const APP_DID_ENTER_BACKGROUND: u32 = 0x104;
pub const APP_DID_ENTER_FOREGROUND: u32 = 0x106;
pub const WINDOWEVENT: u32 = 0x200;
pub const KEYDOWN: u32 = 0x300;
pub const KEYUP: u32 = 0x301;
pub const TEXTINPUT: u32 = 0x303;
pub const MOUSEMOTION: u32 = 0x400;
pub const MOUSEBUTTONDOWN: u32 = 0x401;
pub const MOUSEBUTTONUP: u32 = 0x402;
pub const MOUSEWHEEL: u32 = 0x403;
pub const CONTROLLERAXISMOTION: u32 = 0x650;
pub const CONTROLLERBUTTONDOWN: u32 = 0x651;
pub const CONTROLLERBUTTONUP: u32 = 0x652;
pub const CONTROLLERDEVICEADDED: u32 = 0x653;
pub const CONTROLLERDEVICEREMOVED: u32 = 0x654;
pub const CONTROLLERTOUCHPADDOWN: u32 = 0x656;
pub const CONTROLLERTOUCHPADMOTION: u32 = 0x657;
pub const CONTROLLERTOUCHPADUP: u32 = 0x658;
pub const CONTROLLERSENSORUPDATE: u32 = 0x659;
pub const USEREVENT: u32 = 0x8000;

/// webOS lists its Magic Remote as a game controller too (found by moonlight-tv): its vendor and
/// product, as SDL's hint for the controllers to ignore takes them.
pub const SMART_REMOTE: &str = "0x9998/0x9998";

// SDL_SensorType.
pub const SENSOR_ACCEL: i32 = 1;
pub const SENSOR_GYRO: i32 = 2;

// Window event ids.
pub const WINDOWEVENT_SHOWN: u8 = 1;
pub const WINDOWEVENT_HIDDEN: u8 = 2;
pub const WINDOWEVENT_SIZE_CHANGED: u8 = 6;
pub const WINDOWEVENT_MINIMIZED: u8 = 7;
pub const WINDOWEVENT_RESTORED: u8 = 9;
pub const WINDOWEVENT_ENTER: u8 = 10;
pub const WINDOWEVENT_FOCUS_GAINED: u8 = 12;
pub const WINDOWEVENT_FOCUS_LOST: u8 = 13;
pub const WINDOWEVENT_CLOSE: u8 = 14;

// Game controller buttons and axes (SDL_GameControllerButton, SDL_GameControllerAxis).
pub mod pad {
    pub const A: u8 = 0;
    pub const B: u8 = 1;
    pub const X: u8 = 2;
    pub const Y: u8 = 3;
    pub const BACK: u8 = 4;
    pub const GUIDE: u8 = 5;
    pub const START: u8 = 6;
    pub const LEFTSHOULDER: u8 = 9;
    pub const RIGHTSHOULDER: u8 = 10;
    pub const DPAD_UP: u8 = 11;
    pub const DPAD_DOWN: u8 = 12;
    pub const DPAD_LEFT: u8 = 13;
    pub const DPAD_RIGHT: u8 = 14;
    pub const TOUCHPAD: u8 = 20;

    pub const AXIS_LEFTX: u8 = 0;
    pub const AXIS_LEFTY: u8 = 1;
    #[cfg(test)]
    pub const AXIS_RIGHTX: u8 = 2;
    pub const AXIS_TRIGGERLEFT: u8 = 4;
    pub const AXIS_TRIGGERRIGHT: u8 = 5;

    // SDL_GameControllerType (SDL 2.0.12+).
    pub const TYPE_XBOX360: i32 = 1;
    pub const TYPE_XBOXONE: i32 = 2;
    pub const TYPE_PS3: i32 = 3;
    pub const TYPE_PS4: i32 = 4;
    pub const TYPE_NINTENDO_SWITCH_PRO: i32 = 5;
    pub const TYPE_PS5: i32 = 7;
}

/// The upper half of the `which` in the mouse events [`crate::usb_mouse`] sends, above the id of
/// the sender: no pointer of SDL's has it.
const TAKEN_MOUSE: u32 = 0x4E4A_0000;

/// `SDL_Event`: 56 bytes, read through the typed views below.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct Event {
    pub bytes: [u8; 56],
}

impl Default for Event {
    fn default() -> Self {
        Self { bytes: [0; 56] }
    }
}

impl Event {
    fn u32_at(&self, at: usize) -> u32 {
        u32::from_ne_bytes(self.bytes[at..at + 4].try_into().unwrap_or([0; 4]))
    }

    fn i32_at(&self, at: usize) -> i32 {
        self.u32_at(at) as i32
    }

    fn i16_at(&self, at: usize) -> i16 {
        i16::from_ne_bytes(self.bytes[at..at + 2].try_into().unwrap_or([0; 2]))
    }

    pub fn kind(&self) -> u32 {
        self.u32_at(0)
    }

    /// `SDL_KeyboardEvent`: scancode, keycode and modifiers.
    pub fn key(&self) -> Key {
        Key {
            scancode: self.i32_at(16),
            keycode: self.i32_at(20),
            modifiers: u16::from_ne_bytes([self.bytes[24], self.bytes[25]]),
            repeat: self.bytes[13] != 0,
        }
    }

    /// `SDL_TextInputEvent`'s text: up to 31 bytes of UTF-8, NUL-terminated.
    pub fn text(&self) -> String {
        let text = &self.bytes[12..44];
        let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
        String::from_utf8_lossy(&text[..end]).into_owned()
    }

    /// `SDL_WindowEvent`'s event id.
    pub fn window_event(&self) -> u8 {
        self.bytes[12]
    }

    /// `SDL_MouseMotionEvent`: (x, y, xrel, yrel).
    pub fn motion(&self) -> (i32, i32, i32, i32) {
        (
            self.i32_at(20),
            self.i32_at(24),
            self.i32_at(28),
            self.i32_at(32),
        )
    }

    /// `SDL_MouseButtonEvent`: (button, x, y).
    pub fn mouse_button(&self) -> (u8, i32, i32) {
        (self.bytes[16], self.i32_at(20), self.i32_at(24))
    }

    /// `SDL_MouseWheelEvent`: (x, y).
    pub fn wheel(&self) -> (i32, i32) {
        (self.i32_at(16), self.i32_at(20))
    }

    fn of_taken(kind: u32, id: u16) -> Self {
        let mut event = Self::default();
        event.bytes[..4].copy_from_slice(&kind.to_ne_bytes());
        event.bytes[12..16].copy_from_slice(&(TAKEN_MOUSE | u32::from(id)).to_ne_bytes());
        event
    }

    fn with_i32(mut self, at: usize, value: i32) -> Self {
        self.bytes[at..at + 4].copy_from_slice(&value.to_ne_bytes());
        self
    }

    pub fn of_taken_motion(id: u16, xrel: i32, yrel: i32) -> Self {
        Self::of_taken(MOUSEMOTION, id)
            .with_i32(28, xrel)
            .with_i32(32, yrel)
    }

    pub fn of_taken_button(id: u16, button: u8, down: bool) -> Self {
        let mut event = Self::of_taken(if down { MOUSEBUTTONDOWN } else { MOUSEBUTTONUP }, id);
        event.bytes[16] = button;
        event.bytes[17] = u8::from(down);
        event
    }

    pub fn of_taken_wheel(id: u16, x: i32, y: i32) -> Self {
        Self::of_taken(MOUSEWHEEL, id)
            .with_i32(16, x)
            .with_i32(20, y)
    }

    /// Which [`crate::usb_mouse::UsbMouse`] sent this mouse event, if one did.
    pub fn taken_mouse(&self) -> Option<u16> {
        let which = self.u32_at(12);
        (matches!(
            self.kind(),
            MOUSEMOTION | MOUSEBUTTONDOWN | MOUSEBUTTONUP | MOUSEWHEEL
        ) && which & 0xFFFF_0000 == TAKEN_MOUSE)
            .then_some(which as u16)
    }

    /// The `which` of a controller event: the device index for an added controller, the
    /// joystick instance id otherwise.
    pub fn controller_which(&self) -> i32 {
        self.i32_at(8)
    }

    /// `SDL_ControllerButtonEvent`'s button.
    pub fn controller_button(&self) -> u8 {
        self.bytes[12]
    }

    /// `SDL_ControllerAxisEvent`: (axis, value).
    pub fn controller_axis(&self) -> (u8, i16) {
        (self.bytes[12], self.i16_at(16))
    }

    fn f32_at(&self, at: usize) -> f32 {
        f32::from_bits(self.i32_at(at) as u32)
    }

    /// `SDL_ControllerTouchpadEvent`: (touchpad, finger, x, y, pressure).
    pub fn controller_touchpad(&self) -> (i32, i32, f32, f32, f32) {
        (
            self.i32_at(12),
            self.i32_at(16),
            self.f32_at(20),
            self.f32_at(24),
            self.f32_at(28),
        )
    }

    #[cfg(test)]
    pub fn of_touchpad(kind: u32, which: i32, x: f32, y: f32) -> Self {
        let mut event = Self::default();
        event.bytes[..4].copy_from_slice(&kind.to_ne_bytes());
        event.bytes[8..12].copy_from_slice(&which.to_ne_bytes());
        event.bytes[20..24].copy_from_slice(&x.to_ne_bytes());
        event.bytes[24..28].copy_from_slice(&y.to_ne_bytes());
        event
    }

    /// `SDL_ControllerSensorEvent`: (sensor, data).
    pub fn controller_sensor(&self) -> (i32, [f32; 3]) {
        (
            self.i32_at(12),
            [self.f32_at(16), self.f32_at(20), self.f32_at(24)],
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub scancode: i32,
    pub keycode: i32,
    pub modifiers: u16,
    /// A key held down, repeating.
    pub repeat: bool,
}

pub const KMOD_SHIFT: u16 = 0x0003;
pub const KMOD_CTRL: u16 = 0x00C0;
pub const KMOD_ALT: u16 = 0x0300;
pub const KMOD_GUI: u16 = 0x0C00;

pub enum Window {}
pub enum GlContext {}
pub enum GameController {}
pub enum Joystick {}

macro_rules! sdl_api {
    (
        required { $( $name:ident = $sym:literal : fn($($arg:ty),*) $(-> $ret:ty)?; )* }
        optional { $( $oname:ident = $osym:literal : fn($($oarg:ty),*) $(-> $oret:ty)?; )* }
    ) => {
        /// The SDL2 functions Nightjar calls.
        #[allow(non_snake_case)]
        pub struct Sdl {
            lib: Arc<Library>,
            $( pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
            $( pub $oname: Option<unsafe extern "C" fn($($oarg),*) $(-> $oret)?>, )*
        }

        impl Sdl {
            fn bind(lib: Library) -> Result<Self, String> {
                // SAFETY: each symbol is SDL2's exported C function with this exact signature
                // (SDL 2.0's ABI); the library stays loaded in `lib` for as long as `Sdl` or any
                // cloned `Arc<Library>` (such as `panel_probe`) lives.
                unsafe {
                    $(
                        let $name = *lib
                            .get::<unsafe extern "C" fn($($arg),*) $(-> $ret)?>($sym)
                            .map_err(|e| format!("SDL2 lacks {}: {e}", stringify!($name)))?;
                    )*
                    $(
                        let $oname = lib
                            .get::<unsafe extern "C" fn($($oarg),*) $(-> $oret)?>($osym)
                            .ok()
                            .map(|f| *f);
                    )*
                    Ok(Self { lib: Arc::new(lib), $( $name, )* $( $oname, )* })
                }
            }
        }
    };
}

sdl_api! {
    required {
        init = b"SDL_Init\0": fn(u32) -> c_int;
        quit = b"SDL_Quit\0": fn();
        get_error = b"SDL_GetError\0": fn() -> *const c_char;
        set_hint = b"SDL_SetHint\0": fn(*const c_char, *const c_char) -> c_int;
        create_window = b"SDL_CreateWindow\0": fn(*const c_char, c_int, c_int, c_int, c_int, u32) -> *mut Window;
        destroy_window = b"SDL_DestroyWindow\0": fn(*mut Window);
        gl_get_drawable_size = b"SDL_GL_GetDrawableSize\0": fn(*mut Window, *mut c_int, *mut c_int);
        gl_set_attribute = b"SDL_GL_SetAttribute\0": fn(c_int, c_int) -> c_int;
        gl_create_context = b"SDL_GL_CreateContext\0": fn(*mut Window) -> *mut GlContext;
        gl_delete_context = b"SDL_GL_DeleteContext\0": fn(*mut GlContext);
        gl_make_current = b"SDL_GL_MakeCurrent\0": fn(*mut Window, *mut GlContext) -> c_int;
        gl_set_swap_interval = b"SDL_GL_SetSwapInterval\0": fn(c_int) -> c_int;
        gl_swap_window = b"SDL_GL_SwapWindow\0": fn(*mut Window);
        gl_get_proc_address = b"SDL_GL_GetProcAddress\0": fn(*const c_char) -> *mut c_void;
        poll_event = b"SDL_PollEvent\0": fn(*mut Event) -> c_int;
        wait_event_timeout = b"SDL_WaitEventTimeout\0": fn(*mut Event, c_int) -> c_int;
        is_game_controller = b"SDL_IsGameController\0": fn(c_int) -> c_int;
        game_controller_open = b"SDL_GameControllerOpen\0": fn(c_int) -> *mut GameController;
        game_controller_close = b"SDL_GameControllerClose\0": fn(*mut GameController);
        game_controller_get_joystick = b"SDL_GameControllerGetJoystick\0": fn(*mut GameController) -> *mut Joystick;
        game_controller_name = b"SDL_GameControllerName\0": fn(*mut GameController) -> *const c_char;
        joystick_instance_id = b"SDL_JoystickInstanceID\0": fn(*mut Joystick) -> i32;
    }
    optional {
        game_controller_get_vendor = b"SDL_GameControllerGetVendor\0": fn(*mut GameController) -> u16;
        game_controller_get_product = b"SDL_GameControllerGetProduct\0": fn(*mut GameController) -> u16;
        game_controller_get_type = b"SDL_GameControllerGetType\0": fn(*mut GameController) -> c_int;
        game_controller_rumble = b"SDL_GameControllerRumble\0": fn(*mut GameController, u16, u16, u32) -> c_int;
        game_controller_has_rumble = b"SDL_GameControllerHasRumble\0": fn(*mut GameController) -> c_int;
        game_controller_has_button = b"SDL_GameControllerHasButton\0": fn(*mut GameController, c_int) -> c_int;
        game_controller_has_axis = b"SDL_GameControllerHasAxis\0": fn(*mut GameController, c_int) -> c_int;
        game_controller_has_sensor = b"SDL_GameControllerHasSensor\0": fn(*mut GameController, c_int) -> c_int;
        game_controller_set_sensor_enabled = b"SDL_GameControllerSetSensorEnabled\0": fn(*mut GameController, c_int, c_int) -> c_int;
        game_controller_get_num_touchpads = b"SDL_GameControllerGetNumTouchpads\0": fn(*mut GameController) -> c_int;
        game_controller_rumble_triggers = b"SDL_GameControllerRumbleTriggers\0": fn(*mut GameController, u16, u16, u32) -> c_int;
        game_controller_has_rumble_triggers = b"SDL_GameControllerHasRumbleTriggers\0": fn(*mut GameController) -> c_int;
        game_controller_has_led = b"SDL_GameControllerHasLED\0": fn(*mut GameController) -> c_int;
        game_controller_set_led = b"SDL_GameControllerSetLED\0": fn(*mut GameController, u8, u8, u8) -> c_int;
        game_controller_get_player_index = b"SDL_GameControllerGetPlayerIndex\0": fn(*mut GameController) -> c_int;
        game_controller_set_player_index = b"SDL_GameControllerSetPlayerIndex\0": fn(*mut GameController, c_int) -> ();
        game_controller_get_serial = b"SDL_GameControllerGetSerial\0": fn(*mut GameController) -> *const c_char;
        game_controller_path = b"SDL_GameControllerPath\0": fn(*mut GameController) -> *const c_char;
        webos_cursor_visibility = b"SDL_webOSCursorVisibility\0": fn(c_int) -> c_int;
        get_relative_mouse_mode = b"SDL_GetRelativeMouseMode\0": fn() -> c_int;
        set_relative_mouse_mode = b"SDL_SetRelativeMouseMode\0": fn(c_int) -> c_int;
        show_cursor = b"SDL_ShowCursor\0": fn(c_int) -> c_int;
        webos_get_refresh_rate = b"SDL_webOSGetRefreshRate\0": fn(*mut c_int) -> c_int;
        webos_get_panel_resolution = b"SDL_webOSGetPanelResolution\0": fn(*mut c_int, *mut c_int) -> c_int;
        has_screen_keyboard_support = b"SDL_HasScreenKeyboardSupport\0": fn() -> c_int;
        start_text_input = b"SDL_StartTextInput\0": fn();
        stop_text_input = b"SDL_StopTextInput\0": fn();
        is_text_input_active = b"SDL_IsTextInputActive\0": fn() -> c_int;
        enable_screen_saver = b"SDL_EnableScreenSaver\0": fn();
        disable_screen_saver = b"SDL_DisableScreenSaver\0": fn();
        is_screen_saver_enabled = b"SDL_IsScreenSaverEnabled\0": fn() -> c_int;
        push_event = b"SDL_PushEvent\0": fn(*mut Event) -> c_int;
    }
}

/// Active `SDL_PushEvent` hook used by background worker threads to wake `SDL_WaitEventTimeout`.
/// Guarded by a mutex so [`disable_wake`] synchronises with any in-flight push before `SDL_Quit`.
static WAKE_PUSH: Mutex<Option<unsafe extern "C" fn(*mut Event) -> c_int>> = Mutex::new(None);

#[cfg(test)]
pub static AUDIO_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Gates legacy SDL audio FFI calls against process-wide `SDL_Quit` teardown. Audio workers hold
/// a read guard across each non-blocking SDL audio call; [`disable_audio`] takes the write lock
/// before `SDL_Quit`, so even a detached worker after shutdown timeout can never race teardown.
static SDL_AUDIO_ACTIVE: std::sync::RwLock<bool> = std::sync::RwLock::new(true);

/// Acquires a shared lifetime guard while SDL is still initialized for legacy audio FFI calls.
pub fn audio_guard() -> Option<std::sync::RwLockReadGuard<'static, bool>> {
    let guard = SDL_AUDIO_ACTIVE.read().unwrap_or_else(|p| p.into_inner());
    (*guard).then_some(guard)
}

/// Marks SDL audio inactive and waits for any in-flight legacy SDL audio FFI call before `SDL_Quit`.
/// Keep the guard until SDL_Quit has joined the callback so a detached
/// producer cannot release its callback data during shutdown.
pub fn disable_audio() -> std::sync::RwLockWriteGuard<'static, bool> {
    let mut active = SDL_AUDIO_ACTIVE.write().unwrap_or_else(|p| p.into_inner());
    *active = false;
    active
}

/// Re-enables SDL audio lifetime tracking (used when initialising SDL and in unit tests).
pub fn enable_audio() {
    let mut active = SDL_AUDIO_ACTIVE.write().unwrap_or_else(|p| p.into_inner());
    *active = true;
}

/// Wakes the main thread's `SDL_WaitEventTimeout` from any thread, if SDL is active.
pub fn wake() {
    let mut event = Event::default();
    event.bytes[0..4].copy_from_slice(&USEREVENT.to_ne_bytes());
    push(event);
}

/// Puts `event` into SDL's queue from any thread, if SDL is active. False when the queue is full.
pub fn push(mut event: Event) -> bool {
    let guard = WAKE_PUSH.lock().unwrap_or_else(|p| p.into_inner());
    let Some(push) = *guard else {
        return true;
    };
    // SAFETY: `SDL_PushEvent` is thread-safe while SDL is initialised, and `WAKE_PUSH` is cleared
    // under this mutex before `SDL_Quit`.
    unsafe { push(&mut event) >= 0 }
}

/// Whether [`wake`] can wake `SDL_WaitEventTimeout` immediately on worker events.
pub fn has_waker() -> bool {
    WAKE_PUSH
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_some()
}

/// Opens the SDL2 library itself, for callers that bind their own symbols from it (the legacy
/// audio output). The package ships it in `lib/backports/` (webosbrew's SDL-webOS, as
/// moonlight-tv carries: LG's own SDL 2.0.14 does not deliver the remote's arrow keys), else
/// the TV's own. Opening it again is a reference count, not a second SDL.
pub fn load_library() -> Result<Library, String> {
    let mut candidates = Vec::new();
    if let Some(dir) = crate::paths::app_dir() {
        let bundled = dir.join("lib/backports/libSDL2-2.0.so.0");
        if bundled.exists() {
            candidates.push(bundled);
        }
    }
    candidates.extend(
        ["libSDL2-2.0.so.0", "libSDL2-2.0.so", "libSDL2.so"]
            .into_iter()
            .map(std::path::PathBuf::from),
    );
    let mut last = String::new();
    for name in candidates {
        // Global, as a linked SDL would be: LG's NDL links libSDL2-2.0.so.0 and must find
        // this same SDL (and its window) when it loads.
        // SAFETY: loading SDL2 runs only its own initialisers.
        let opened = unsafe {
            libloading::os::unix::Library::open(
                Some(&name),
                libloading::os::unix::RTLD_LAZY | libloading::os::unix::RTLD_GLOBAL,
            )
        };
        match opened {
            Ok(lib) => {
                crate::logf!("SDL2 from {}", name.display());
                return Ok(lib.into());
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("SDL2 could not be opened: {last}"))
}

impl Sdl {
    /// Opens the SDL2 the package ships, else the TV's own; see [`load_library`].
    pub fn load() -> Result<Self, String> {
        Self::bind(load_library()?)
    }

    pub fn error(&self) -> String {
        // SAFETY: SDL_GetError returns a valid, NUL-terminated string owned by SDL.
        unsafe {
            let text = (self.get_error)();
            if text.is_null() {
                String::new()
            } else {
                CStr::from_ptr(text).to_string_lossy().into_owned()
            }
        }
    }

    pub fn hint(&self, name: &str, value: &str) {
        let (Ok(name), Ok(value)) = (CString::new(name), CString::new(value)) else {
            return;
        };
        // SAFETY: both are valid C strings; SDL copies them.
        unsafe { (self.set_hint)(name.as_ptr(), value.as_ptr()) };
    }

    /// Hides the Magic Remote's pointer (LG's SDL extension), as arrow keys and streams should.
    pub fn hide_pointer(&self) -> Option<i32> {
        let visibility = self.webos_cursor_visibility?;
        // SAFETY: SDL_webOSCursorVisibility(SDL_bool) on the main thread.
        // SDL_TRUE means the request was sent. The compositor does not acknowledge the result.
        Some(unsafe { visibility(0) })
    }

    pub fn relative_mouse_active(&self) -> Option<bool> {
        // SAFETY: SDL_GetRelativeMouseMode() on the main thread after SDL_Init.
        self.get_relative_mouse_mode
            .map(|get| unsafe { get() != 0 })
    }

    /// Switches SDL relative mouse mode (locks/warps pointer and reports `xrel`/`yrel` deltas).
    /// Returns `true` when SDL accepted the mode change.
    pub fn set_relative_mouse_mode(&self, enabled: bool) -> bool {
        // SAFETY: SDL_SetRelativeMouseMode(SDL_bool) on the main thread after SDL_Init.
        self.set_relative_mouse_mode
            .is_some_and(|f| unsafe { f(c_int::from(enabled)) } == 0)
    }

    /// Shows (`true`) or hides (`false`) the SDL pointer cursor (SDL-webOS attaches a 1×1
    /// transparent Wayland cursor surface when hidden and restores the default cursor when shown).
    pub fn show_cursor(&self, show: bool) {
        if let Some(f) = self.show_cursor {
            // SAFETY: SDL_ShowCursor(int) on the main thread after SDL_Init.
            unsafe { f(c_int::from(show)) };
        }
    }

    /// The panel's size in pixels and refresh rate in Hz, each where the TV tells: SDL-webOS asks
    /// the panel controller and the SoC's output rate. Each is a Luna call that waits, with no
    /// timeout, for the TV's answer (6 s once), so the probe runs on a thread of its own.
    pub fn panel_probe(
        &self,
    ) -> impl FnOnce() -> (Option<(u32, u32)>, Option<u32>) + Send + 'static {
        // Keep `libSDL2` mapped until the background Luna probe thread finishes even if `Sdl` drops.
        let keep_lib = Arc::clone(&self.lib);
        let (resolution, refresh) = (self.webos_get_panel_resolution, self.webos_get_refresh_rate);
        move || {
            let _keep_lib = keep_lib;
            let panel = resolution.and_then(|f| {
                let (mut width, mut height): (c_int, c_int) = (0, 0);
                // SAFETY: SDL_webOSGetPanelResolution(int *, int *) writes two ints; its Luna
                // call waits on its own mutex and condition, from any thread.
                let ok = unsafe { f(&mut width, &mut height) } != 0;
                (ok && width > 0 && height > 0).then_some((width as u32, height as u32))
            });
            let rate = refresh.and_then(|f| {
                let mut rate: c_int = 0;
                // SAFETY: SDL_webOSGetRefreshRate(int *) writes one int; as above.
                let ok = unsafe { f(&mut rate) } != 0;
                (ok && rate > 0).then_some(rate as u32)
            });
            (panel, rate)
        }
    }

    /// Whether the TV can show its on-screen keyboard (SDL-webOS's webOS text model).
    pub fn has_screen_keyboard(&self) -> bool {
        // SAFETY: SDL_HasScreenKeyboardSupport() on the main thread after SDL_Init.
        self.has_screen_keyboard_support
            .is_some_and(|f| unsafe { f() } != 0)
            && self.start_text_input.is_some()
            && self.stop_text_input.is_some()
            && self.is_text_input_active.is_some()
    }

    /// Shows the TV's keyboard: SDL_StartTextInput activates the webOS text model, whose typing
    /// arrives as SDL_TEXTINPUT.
    pub fn start_text(&self) {
        if let Some(f) = self.start_text_input {
            // SAFETY: SDL_StartTextInput() on the main thread.
            unsafe { f() };
        }
    }

    /// Hides the TV's keyboard and stops SDL_TEXTINPUT.
    pub fn stop_text(&self) {
        if let Some(f) = self.stop_text_input {
            // SAFETY: SDL_StopTextInput() on the main thread; SDL-webOS checks its text model.
            unsafe { f() };
        }
    }

    /// False once the TV's keyboard was closed on the TV (its panel turns text input off).
    pub fn text_active(&self) -> bool {
        // SAFETY: SDL_IsTextInputActive() on the main thread.
        self.is_text_input_active
            .is_some_and(|f| unsafe { f() } != 0)
    }

    /// Keeps the TV screen awake while streaming or right after controller input, and lets webOS
    /// start its screensaver once Nightjar sits idle on the launcher (`nightjar#295`).
    pub fn keep_screen_awake(&self, awake: bool) {
        if let Some(check) = self.is_screen_saver_enabled {
            // SAFETY: SDL_IsScreenSaverEnabled() on the main thread after SDL_Init.
            let enabled = unsafe { check() } != 0;
            if awake != enabled {
                return;
            }
        }
        if awake {
            if let Some(disable) = self.disable_screen_saver {
                // SAFETY: SDL_DisableScreenSaver() on the main thread after SDL_Init.
                unsafe { disable() };
            }
        } else if let Some(enable) = self.enable_screen_saver {
            // SAFETY: SDL_EnableScreenSaver() on the main thread after SDL_Init.
            unsafe { enable() };
        }
    }

    pub fn poll(&self) -> Option<Event> {
        let mut event = Event::default();
        // SAFETY: `event` is a writable SDL_Event-sized buffer.
        (unsafe { (self.poll_event)(&mut event) } != 0).then_some(event)
    }

    pub fn wait(&self, timeout_ms: i32) -> Option<Event> {
        let mut event = Event::default();
        // SAFETY: as in `poll`.
        (unsafe { (self.wait_event_timeout)(&mut event, timeout_ms) } != 0).then_some(event)
    }

    /// Registers `SDL_PushEvent` for [`wake`] after `SDL_Init`.
    pub fn enable_wake(&self) {
        *WAKE_PUSH.lock().unwrap_or_else(|p| p.into_inner()) = self.push_event;
    }

    /// Clears the [`wake`] hook before `SDL_Quit` so no worker pushes after SDL tears down.
    pub fn disable_wake(&self) {
        *WAKE_PUSH.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl Drop for Sdl {
    fn drop(&mut self) {
        self.disable_wake();
    }
}

/// How long the motors run on after one request, should Nightjar stop asking.
pub const RUMBLE_MS: u32 = 5_000;

/// How long a request to run at these levels lasts: stopping is at once.
fn rumble_ms(a: u16, b: u16) -> u32 {
    if a == 0 && b == 0 { 0 } else { RUMBLE_MS }
}

/// An opened game controller and what the host is told about it.
pub struct Controller {
    pub handle: NonNull<GameController>,
    pub instance_id: i32,
    pub name: String,
    /// Tells two of one model apart; empty when it doesn't say. Never logged.
    pub serial: String,
    /// OS device path SDL opened (`/dev/hidrawN` or `/dev/input/eventN`), when SDL exposes it.
    pub path: Option<String>,
    pub vendor: u16,
    pub product: u16,
    pub kind: i32,
    pub rumble: bool,
    /// Motors in its triggers (an Xbox One controller's).
    pub trigger_rumble: bool,
    /// A light a game can colour (a PlayStation controller's light bar).
    pub led: bool,
    /// The buttons it has, as bits of `1 << SDL_GameControllerButton`.
    pub buttons: u32,
    pub triggers: bool,
    pub accel: bool,
    pub gyro: bool,
    pub touchpads: i32,
}

impl Controller {
    pub fn open(sdl: &Sdl, device_index: i32) -> Option<Self> {
        // SAFETY: plain SDL calls on a device index SDL reported; the handle is checked.
        unsafe {
            if (sdl.is_game_controller)(device_index) == 0 {
                return None;
            }
            let handle = NonNull::new((sdl.game_controller_open)(device_index))?;
            let joystick = (sdl.game_controller_get_joystick)(handle.as_ptr());
            if joystick.is_null() {
                (sdl.game_controller_close)(handle.as_ptr());
                return None;
            }
            let instance_id = (sdl.joystick_instance_id)(joystick);
            if instance_id < 0 {
                (sdl.game_controller_close)(handle.as_ptr());
                return None;
            }
            let name_ptr = (sdl.game_controller_name)(handle.as_ptr());
            let name = if name_ptr.is_null() {
                "Controller".to_owned()
            } else {
                CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
            };
            let vendor = sdl
                .game_controller_get_vendor
                .map_or(0, |f| f(handle.as_ptr()));
            let product = sdl
                .game_controller_get_product
                .map_or(0, |f| f(handle.as_ptr()));
            let kind = sdl
                .game_controller_get_type
                .map_or(0, |f| f(handle.as_ptr()));
            let rumble = match sdl.game_controller_has_rumble {
                Some(f) => f(handle.as_ptr()) != 0,
                None => sdl.game_controller_rumble.is_some(),
            };
            let gc = handle.as_ptr();
            let trigger_rumble = sdl
                .game_controller_has_rumble_triggers
                .is_some_and(|f| f(gc) != 0);
            let led = sdl.game_controller_has_led.is_some_and(|f| f(gc) != 0);
            let buttons = match sdl.game_controller_has_button {
                Some(f) => (0..21)
                    .filter(|&b| f(gc, b) != 0)
                    .fold(0u32, |m, b| m | 1 << b),
                // An SDL without the query: the buttons every controller has.
                None => 0x7fff,
            };
            let triggers = sdl.game_controller_has_axis.is_none_or(|f| f(gc, 4) != 0);
            let has_sensor = |sensor| {
                sdl.game_controller_has_sensor
                    .is_some_and(|f| f(gc, sensor) != 0)
            };
            let (accel, gyro) = (has_sensor(SENSOR_ACCEL), has_sensor(SENSOR_GYRO));
            let serial = match sdl.game_controller_get_serial.map(|f| f(gc)) {
                Some(serial) if !serial.is_null() => {
                    CStr::from_ptr(serial).to_string_lossy().into_owned()
                }
                _ => String::new(),
            };
            let path = match sdl.game_controller_path.map(|f| f(gc)) {
                Some(path) if !path.is_null() => {
                    let s = CStr::from_ptr(path).to_string_lossy().into_owned();
                    (!s.is_empty()).then_some(s)
                }
                _ => None,
            };
            let touchpads = sdl.game_controller_get_num_touchpads.map_or(0, |f| f(gc));
            Some(Self {
                handle,
                instance_id,
                name,
                serial,
                path,
                vendor,
                product,
                kind,
                rumble,
                trigger_rumble,
                led,
                buttons,
                triggers,
                accel,
                gyro,
                touchpads,
            })
        }
    }

    pub fn close(&self, sdl: &Sdl) {
        // SAFETY: the handle came from SDL_GameControllerOpen and is closed once.
        unsafe { (sdl.game_controller_close)(self.handle.as_ptr()) };
    }

    /// Turns a motion sensor's reports on or off.
    pub fn set_sensor(&self, sdl: &Sdl, sensor: i32, on: bool) -> bool {
        sdl.game_controller_set_sensor_enabled.is_some_and(|f| {
            // SAFETY: an open controller handle.
            unsafe { f(self.handle.as_ptr(), sensor, c_int::from(on)) == 0 }
        })
    }

    /// Runs the motors for [`RUMBLE_MS`], or stops them; `pads.rs` asks again while they should run.
    pub fn rumble(&self, sdl: &Sdl, low: u16, high: u16) {
        self.rumble_for(sdl, low, high, rumble_ms(low, high));
    }

    /// Runs the motors for `ms`; false when the controller did not take it.
    pub fn rumble_for(&self, sdl: &Sdl, low: u16, high: u16, ms: u32) -> bool {
        sdl.game_controller_rumble.is_some_and(|f| {
            // SAFETY: an open controller handle; SDL stops the effect after `ms` (0 stops now).
            unsafe { f(self.handle.as_ptr(), low, high, ms) == 0 }
        })
    }

    /// [`Self::rumble`] for the motors in the triggers.
    pub fn rumble_triggers(&self, sdl: &Sdl, left: u16, right: u16) {
        if let Some(f) = sdl.game_controller_rumble_triggers {
            // SAFETY: as above.
            unsafe { f(self.handle.as_ptr(), left, right, rumble_ms(left, right)) };
        }
    }

    pub fn set_led(&self, sdl: &Sdl, [r, g, b]: [u8; 3]) {
        if let Some(f) = sdl.game_controller_set_led {
            // SAFETY: an open controller handle.
            unsafe { f(self.handle.as_ptr(), r, g, b) };
        }
    }

    /// SDL's player number for it, from 0; below 0 when it has none.
    pub fn player(&self, sdl: &Sdl) -> i32 {
        // SAFETY: an open controller handle.
        sdl.game_controller_get_player_index
            .map_or(-1, |f| unsafe { f(self.handle.as_ptr()) })
    }

    /// Gives it SDL's player number, from 0, which its lights show.
    pub fn set_player(&self, sdl: &Sdl, number: i32) {
        if let Some(f) = sdl.game_controller_set_player_index {
            // SAFETY: an open controller handle.
            unsafe { f(self.handle.as_ptr(), number) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_guard_blocks_disable_audio_until_dropped_and_refuses_after() {
        let _guard = AUDIO_TEST.lock().unwrap_or_else(|p| p.into_inner());
        enable_audio();
        let guard = audio_guard().expect("audio active");
        let disabled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&disabled);
        let handle = std::thread::spawn(move || {
            drop(disable_audio());
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(15));
        assert!(
            !disabled.load(std::sync::atomic::Ordering::SeqCst),
            "disable_audio must wait for active audio FFI guards before SDL_Quit"
        );
        drop(guard);
        handle.join().unwrap();
        assert!(disabled.load(std::sync::atomic::Ordering::SeqCst));
        assert!(audio_guard().is_none());
        enable_audio();
    }
}
