//! What the presenting thread never waits for: making a search and letting go of one happen on
//! threads of their own. Opening a driver's session takes as long as the driver likes, and a
//! search that hangs is only let go of once the card gives up on it.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::*;

/// Direct3D 11 objects on their way to another thread.
struct Carried<T>(T);
// SAFETY: Direct3D 11 devices and their children count references with interlocked operations; the
// ones carried are used by one thread at a time, and the immediate context only by the presenter's.
// [`Coming::begin`] refuses a device that is for one thread only.
unsafe impl<T> Send for Carried<T> {}

/// How long the presenting thread goes on asking. The trials take a second or two, and half a minute
/// if every search of a driver runs into its own limits. A driver that never returns from a call would
/// keep them forever.
const ANSWERS: Duration = Duration::from_secs(60);

/// Something that is being made on a thread of its own.
pub struct Coming<T> {
    answer: Receiver<Carried<Result<T, String>>>,
    begun: Instant,
}

impl<T: 'static> Coming<T> {
    /// Begins to `make` it with `device`, the presenter's.
    ///
    /// # Safety
    /// `device` is live, and `make` gives nothing to its immediate context.
    pub unsafe fn begin(
        device: &ID3D11Device,
        make: impl FnOnce(&ID3D11Device) -> Result<T, String> + Send + 'static,
    ) -> Result<Self, String> {
        // SAFETY: a live device.
        let flags = unsafe { device.GetCreationFlags() };
        if flags & D3D11_CREATE_DEVICE_SINGLETHREADED.0 != 0 {
            return Err("the presenter's Direct3D 11 device is for one thread only".into());
        }
        let (tell, waiting) = channel();
        let presenter = Carried(device.clone());
        std::thread::Builder::new()
            .name("FrameGenMake".into())
            .spawn(move || {
                let presenter = presenter;
                let Carried(presenter) = &presenter;
                // Nobody waits any more after a change of the stream: then it goes here.
                let _ = tell.send(Carried(make(presenter)));
            })
            .map_err(|error| format!("no thread for the searches: {error}"))?;
        Ok(Self {
            answer: waiting,
            begun: Instant::now(),
        })
    }

    /// The answer, once it is there or was waited for too long. Never waits.
    pub fn poll(&self) -> Option<Result<T, String>> {
        self.poll_at(Instant::now())
    }

    fn poll_at(&self, now: Instant) -> Option<Result<T, String>> {
        match self.answer.try_recv() {
            Ok(Carried(answer)) => Some(answer),
            Err(TryRecvError::Empty) => {
                let over = now.saturating_duration_since(self.begun) > ANSWERS;
                over.then(|| Err(format!("no answer after {} s", ANSWERS.as_secs())))
            }
            Err(TryRecvError::Disconnected) => {
                Some(Err("the searches' thread ended without an answer".into()))
            }
        }
    }
}

/// Drops `made`, which the presenting thread no longer uses, without waiting for it.
pub fn let_go<T: 'static>(made: T) {
    let made = Carried(made);
    // Without a thread it goes here, with the closure.
    let _ = std::thread::Builder::new()
        .name("FrameGenDrop".into())
        .spawn(move || {
            let made = made;
            drop(made);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_never_answers_is_given_up() {
        let device = crate::stream::frame_gen_d3d11::tests::software();
        let (open, gate) = channel::<()>();
        // SAFETY: a live device, which is given nothing.
        let coming = unsafe {
            Coming::begin(&device, move |_| {
                let _ = gate.recv();
                Ok(())
            })
        }
        .unwrap();
        assert!(coming.poll().is_none());
        let later = Instant::now() + ANSWERS + Duration::from_secs(1);
        assert!(coming.poll_at(later).unwrap().is_err());
        drop(open);
    }
}
