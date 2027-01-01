//! Files dropped onto the stream's window go to the PC it shows, through that PC's Files page
//! (`ui::files`): workers read and send them, this thread only takes the names and the notices.
//! No drop changes what the stream holds: the focus, the mouse and the keys stay as they are.

use super::*;

/// What an event of SDL's brings of a drop.
#[derive(Debug, PartialEq)]
enum Piece {
    Begin,
    File(PathBuf),
    /// Where it was let go, in the window's points.
    Complete(f32, f32),
}

/// The piece of a drop onto `window` in `event`. A file the system opens Nightjar with comes as a
/// drop onto no window.
fn piece(event: &SDL_Event, window: SDL_WindowID) -> Option<Piece> {
    // SAFETY: every SDL event starts with its type.
    let kind = SDL_EventType(unsafe { event.r#type });
    if !matches!(
        kind,
        SDL_EVENT_DROP_BEGIN | SDL_EVENT_DROP_FILE | SDL_EVENT_DROP_COMPLETE
    ) {
        return None;
    }
    // SAFETY: the type says that this member of the union is set.
    let drop = unsafe { event.drop };
    if drop.windowID != window {
        return None;
    }
    match kind {
        SDL_EVENT_DROP_BEGIN => Some(Piece::Begin),
        SDL_EVENT_DROP_COMPLETE => Some(Piece::Complete(drop.x, drop.y)),
        _ if drop.data.is_null() => None,
        // SAFETY: SDL's strings are NUL-terminated and alive until its next pump.
        _ => path_of(unsafe { std::ffi::CStr::from_ptr(drop.data) }).map(Piece::File),
    }
}

/// On Linux a file's name is any bytes, and SDL passes them as they are.
fn path_of(name: &std::ffi::CStr) -> Option<PathBuf> {
    // Linux and macOS paths can have non-UTF-8 bytes.
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()))
    };
    // Unlike Linux and macOS, Windows gets UTF-8 paths from SDL.
    #[cfg(not(unix))]
    let path = PathBuf::from(name.to_str().ok()?);
    (!path.as_os_str().is_empty()).then_some(path)
}

/// Control can switch sides during an upload. Match the destination again at delivery.
fn receiver<T>(host: u64, primary: Option<(u64, T)>, other: Option<(u64, T)>) -> Option<T> {
    [primary, other]
        .into_iter()
        .flatten()
        .find(|(id, _)| *id == host)
        .map(|(_, side)| side)
}

impl App {
    fn drop_receiver(&mut self, host: u64) -> Option<&mut Streaming> {
        receiver(
            host,
            self.streaming.as_mut().map(|(s, _)| (s.host_id, s)),
            self.split
                .as_mut()
                .and_then(SplitScreen::other_mut)
                .map(|s| (s.host_id, s)),
        )
    }

    /// Whether `event` was a piece of a drop onto the stream. With the last one the files are on
    /// their way.
    pub(super) fn take_dropped(&mut self, event: &SDL_Event) -> bool {
        // SAFETY: a live window, read on the main thread.
        let window = unsafe { SDL_GetWindowID(self.window) };
        let Some(piece) = piece(event, window) else {
            return false;
        };
        let dropping = &mut self.launcher.files.dropping;
        match piece {
            Piece::Begin => dropping.clear(),
            Piece::File(path) => dropping.push(path),
            Piece::Complete(x, y) => {
                let paths = std::mem::take(dropping);
                // A drag that left the window, or brought something else, ends without a file.
                if !paths.is_empty() {
                    self.send_dropped(paths, (x, y));
                }
            }
        }
        true
    }

    fn send_dropped(&mut self, paths: Vec<PathBuf>, at: (f32, f32)) {
        // SAFETY: a live window, read on the main thread.
        let density = unsafe { SDL_GetWindowPixelDensity(self.window) };
        // Split screen: the PC of the half the files were dropped on.
        let other = self
            .split
            .as_ref()
            .filter(|split| split.both_play())
            .and_then(SplitScreen::other)
            .filter(|other| {
                let (x, y) = (at.0 * density, at.1 * density);
                other.split_view().is_some_and(|view| {
                    let half = view.area;
                    (half.x..half.x + half.w).contains(&x) && (half.y..half.y + half.h).contains(&y)
                })
            });
        let Some((id, pc)) = other
            .or(self.streaming.as_ref().map(|(s, _)| s))
            .map(|s| (s.host_id, s.facts.host_name.clone()))
        else {
            return;
        };
        let Some(host) = self.hosts.get(id) else {
            return;
        };
        let refused = crate::page_hosts::send_dropped(
            &mut self.launcher,
            self.hosts.identity(),
            host,
            self.waker.clone(),
            paths,
            &pc,
        );
        if let Err(why) = refused {
            self.say_drop(id, why);
        }
    }

    fn say_drop(&mut self, host: u64, text: String) {
        if let Some(s) = self.drop_receiver(host) {
            s.show_toast(text);
            s.toast_is_drop = true;
        }
    }

    /// Says over the stream what became of dropped files. The launcher says it once no stream
    /// plays.
    pub(super) fn follow_dropped(&mut self) {
        self.launcher.files.follow();
        if let Some(host) = self.launcher.files.page.as_ref().map(|p| p.host)
            && self.drop_receiver(host).is_some()
            && let Some(said) = self.launcher.files.take_said()
        {
            self.say_drop(host, said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_refusals_and_results_follow_the_pc_when_sides_switch() {
        let first = Some((7, 0));
        let other = Some((9, 1));
        assert_eq!(receiver(9, first, other), Some(1));
        assert_eq!(receiver(9, Some((9, 0)), Some((7, 1))), Some(0));
        assert_eq!(receiver(9, first, None), None);
    }

    fn event(kind: SDL_EventType, window: u32, data: Option<&std::ffi::CStr>) -> SDL_Event {
        let mut event = SDL_Event::default();
        event.drop.r#type = kind;
        event.drop.windowID = SDL_WindowID(window);
        event.drop.data = data.map_or(std::ptr::null(), std::ffi::CStr::as_ptr);
        (event.drop.x, event.drop.y) = (12.0, 34.0);
        event
    }

    #[test]
    fn only_a_drop_onto_the_stream_s_window_is_taken() {
        let of = |kind, data| piece(&event(kind, 3, data), SDL_WindowID(3));
        assert_eq!(of(SDL_EVENT_DROP_BEGIN, None), Some(Piece::Begin));
        assert_eq!(
            of(SDL_EVENT_DROP_FILE, Some(c"/home/me/a b.txt")),
            Some(Piece::File(PathBuf::from("/home/me/a b.txt")))
        );
        assert_eq!(
            of(SDL_EVENT_DROP_COMPLETE, None),
            Some(Piece::Complete(12.0, 34.0))
        );
        // Dragged text and the moves over the window bring no file.
        assert_eq!(of(SDL_EVENT_DROP_TEXT, Some(c"words")), None);
        assert_eq!(of(SDL_EVENT_DROP_POSITION, None), None);
        assert_eq!(of(SDL_EVENT_DROP_FILE, None), None);
        assert_eq!(of(SDL_EVENT_DROP_FILE, Some(c"")), None);
        // What the system opens Nightjar with has no window, and a window of Work its own way.
        for window in [0, 4] {
            let event = event(SDL_EVENT_DROP_FILE, window, Some(c"/home/me/a.txt"));
            assert_eq!(piece(&event, SDL_WindowID(3)), None);
        }
    }

    // Linux and macOS preserve non-UTF-8 bytes.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_utf_8_stays_the_file_s() {
        use std::os::unix::ffi::OsStrExt;
        let path = path_of(c"/tmp/\xff.bin").unwrap();
        assert_eq!(path.as_os_str().as_bytes(), b"/tmp/\xff.bin");
    }
}
