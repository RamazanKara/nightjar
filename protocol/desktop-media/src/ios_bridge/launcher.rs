//! UIKit on SDL's main thread. All strings are copied before returning and menu results are
//! polled by identity, so UIKit never retains an app pointer or a Rust callback.

use std::ffi::{CString, c_char, c_void};

unsafe extern "C" {
    fn nj_ios_stream_activity(state: i32, token: u64);
    fn nj_ios_set_stream_leave_handler(
        on_leave: Option<unsafe extern "C" fn(u64) -> bool>,
        teardown_busy: Option<unsafe extern "C" fn() -> bool>,
    );
    fn nj_ios_launcher_update(
        window: *mut c_void,
        back: bool,
        keep_menu: bool,
        sizes: *mut f32,
    ) -> bool;
    fn nj_ios_launcher_detach();
    fn nj_ios_share_link(text: *const c_char) -> bool;
    fn nj_ios_poll_menu(menu: u64) -> i32;
    fn nj_ios_open_menu(
        menu: u64,
        title: *const c_char,
        labels: *const *const c_char,
        destructive: *const bool,
        count: i32,
        cancel: *const c_char,
    ) -> bool;
}

pub struct View {
    pub went_back: bool,
    pub body: f32,
    pub width: f32,
    pub height: f32,
}

pub fn update(window: *mut sdl3_sys::video::SDL_Window, back: bool, keep_menu: bool) -> View {
    let mut sizes = [0.0; 3];
    let window = super::uikit_window(window);
    // SAFETY: UIKit sees this window and a three-element output buffer only during this call.
    let went_back = unsafe { nj_ios_launcher_update(window, back, keep_menu, sizes.as_mut_ptr()) };
    let [body, width, height] = sizes;
    View {
        went_back,
        body,
        width,
        height,
    }
}

pub fn detach() {
    // SAFETY: main-thread removal of our own gesture and action sheet only.
    unsafe { nj_ios_launcher_detach() }
}

pub fn stream_activity(state: i32, token: u64) {
    // SAFETY: called only by SDL's UIKit main-thread callbacks, with no borrowed data.
    unsafe { nj_ios_stream_activity(state, token) }
}

pub fn set_stream_leave_handler(
    on_leave: Option<unsafe extern "C" fn(u64) -> bool>,
    teardown_busy: Option<unsafe extern "C" fn() -> bool>,
) {
    // SAFETY: registered on the UIKit main thread in app_init and cleared in app_quit.
    unsafe { nj_ios_set_stream_leave_handler(on_leave, teardown_busy) }
}

pub fn share_link(link: &str) -> bool {
    let Ok(link) = CString::new(link) else {
        return false;
    };
    // SAFETY: the string is copied into an NSString before dispatching.
    unsafe { nj_ios_share_link(link.as_ptr()) }
}

pub enum Menu {
    Open,
    Dismissed,
    Chosen(usize),
}

/// None lets the caller draw its ordinary menu if UIKit cannot present this one.
pub fn game_sheet(id: u64, title: &str, rows: &[(&str, bool)], cancel: &str) -> Option<Menu> {
    // SAFETY: polling does not borrow anything from the calling code.
    match unsafe { nj_ios_poll_menu(id) } {
        -3 => {}
        -1 => return Some(Menu::Open),
        n if n >= 0 && (n as usize) < rows.len() => return Some(Menu::Chosen(n as usize)),
        _ => return Some(Menu::Dismissed),
    }
    let title = CString::new(title).ok()?;
    let cancel = CString::new(cancel).ok()?;
    let strings: Vec<_> = rows
        .iter()
        .map(|(label, _)| CString::new(*label))
        .collect::<Result<_, _>>()
        .ok()?;
    let labels: Vec<_> = strings.iter().map(|value| value.as_ptr()).collect();
    let destructive: Vec<_> = rows.iter().map(|(_, danger)| *danger).collect();
    let count = i32::try_from(rows.len()).ok()?;
    // SAFETY: both arrays have count entries. UIKit copies every string and flag synchronously.
    unsafe {
        nj_ios_open_menu(
            id,
            title.as_ptr(),
            labels.as_ptr(),
            destructive.as_ptr(),
            count,
            cancel.as_ptr(),
        )
    }
    .then_some(Menu::Open)
}
