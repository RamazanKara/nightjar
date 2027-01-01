//! Attaching before the launch: there is no control stream yet, so `POST /usb/attach` carries the
//! messages. The stream goes on with the same [`Forwarder`], its devices and their tunnels.

use super::*;

/// How soon the host is asked for what it has to say while a device is on its way, and after that.
const ASK_SOON: Duration = Duration::from_millis(100);
const ASK_LATER: Duration = Duration::from_secs(1);

type AskFn = dyn Fn(Option<&UsbMessage>) -> Result<Vec<UsbMessage>, String> + Send + Sync;

impl Forwarder {
    /// For the devices that should be there when the game starts. Only for a host whose
    /// capabilities have `usb` with at least `ATTACH_VERSION`. `start` is new for every launch,
    /// which names it as well (`LaunchRequest::usb_start`): a device that comes when the stream is
    /// up already belongs to that too. Hand it to the stream with [`Forwarder::join`], or drop it
    /// when none comes: that gives the devices back.
    pub fn ahead<P: 'static>(
        host: Arc<crate::http::Client<P>>,
        start: String,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let cancel = Arc::new(crate::http::transport::Cancel::default());
        let open = opener(host.clone(), &cancel);
        let ask = move |message: Option<&UsbMessage>| {
            host.usb_ahead(&start, message).map_err(|e| e.to_string())
        };
        Self::asking(Arc::new(ask), open, changed, cancel)
    }

    pub(super) fn asking(
        ask: Arc<AskFn>,
        open: impl Fn(&[u8; TOKEN_BYTES]) -> Result<Arc<dyn Tunnel>, String> + Send + Sync + 'static,
        changed: impl Fn() + Send + Sync + 'static,
        cancel: Arc<crate::http::transport::Cancel>,
    ) -> Self {
        let inner = Arc::new_cyclic(|inner: &std::sync::Weak<Inner>| {
            let (inner, ask) = (inner.clone(), ask.clone());
            let send = move |message: ClientMessage| {
                let ClientMessage::Usb(message) = message else {
                    return Err(SendError::Unsupported);
                };
                let answers = ask(Some(&message)).map_err(|e| {
                    crate::usb::warn(&format!("usb: asking the PC before the stream failed: {e}"));
                    SendError::Stopped
                })?;
                if let Some(inner) = inner.upgrade() {
                    answers.into_iter().for_each(|m| inner.on_message(m));
                }
                Ok(())
            };
            Inner::new(Arc::new(send), true, open, changed, cancel)
        });
        let weak = Arc::downgrade(&inner);
        let listen = move || {
            let mut pause = ASK_SOON;
            loop {
                std::thread::sleep(pause);
                let Some(inner) = weak.upgrade() else { return };
                if !inner.ahead.load(Ordering::Acquire) || inner.table().ended {
                    return;
                }
                let active: Vec<bool> = inner
                    .table()
                    .entries
                    .iter()
                    .filter(|e| e.attachment.is_active())
                    .map(|e| e.attachment.phase == Phase::Attached)
                    .collect();
                if active.is_empty() {
                    continue;
                }
                match ask(None) {
                    Ok(messages) => messages.into_iter().for_each(|m| inner.on_message(m)),
                    Err(e) => crate::usb::warn(&format!("usb: the PC did not answer: {e}")),
                }
                let there = active.into_iter().all(|attached| attached);
                pause = if there { ASK_LATER } else { ASK_SOON };
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("usb-ahead".into())
            .spawn(listen)
        {
            crate::usb::warn(&format!(
                "usb: no thread to hear the PC before the stream: {e}"
            ));
        }
        Self { inner }
    }

    /// The stream is up: `send` puts a message on its control stream from now on, which carries
    /// the host's messages too.
    pub fn join(
        &self,
        send: impl Fn(ClientMessage) -> Result<(), SendError> + Send + Sync + 'static,
    ) {
        *self
            .inner
            .send
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(send);
        self.inner.ahead.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::Blocking;
    use crate::usb::fake::FakeDevice;
    use crate::usb::server::tests::{Driver, pipe};
    use std::sync::mpsc;

    /// A PC that hears the messages before the stream and says `answers` one request after the
    /// other.
    struct Pc {
        heard: Mutex<Vec<Option<UsbMessage>>>,
        answers: Mutex<Vec<Vec<UsbMessage>>>,
    }

    fn rig(answers: Vec<Vec<UsbMessage>>) -> (Arc<Pc>, Forwarder, mpsc::Receiver<Driver>) {
        let pc = Arc::new(Pc {
            heard: Mutex::default(),
            answers: Mutex::new(answers),
        });
        let (to_test, drivers) = mpsc::channel();
        let to_test = Mutex::new(to_test);
        let asked = pc.clone();
        let ask = move |message: Option<&UsbMessage>| {
            asked.heard.lock().unwrap().push(message.cloned());
            let mut answers = asked.answers.lock().unwrap();
            Ok(if answers.is_empty() {
                Vec::new()
            } else {
                answers.remove(0)
            })
        };
        let open = move |_: &[u8; TOKEN_BYTES]| {
            let (tunnel, driver) = pipe();
            to_test.lock().unwrap().send(driver).unwrap();
            Ok(tunnel as Arc<dyn Tunnel>)
        };
        let forwarder = Forwarder::asking(Arc::new(ask), open, || {}, Arc::default());
        (pc, forwarder, drivers)
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "waited for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_device_attaches_before_the_stream_and_the_stream_goes_on_with_it() {
        let ready = UsbMessage::TunnelReady {
            request_id: 1,
            token: [7; TOKEN_BYTES],
        };
        let attached = UsbMessage::Status {
            request_id: 1,
            state: UsbState::Attached,
            reason: UsbReason::None,
        };
        let (pc, forwarder, drivers) = rig(vec![vec![ready], Vec::new(), vec![attached]]);
        // Nothing plugged in asks nothing.
        std::thread::sleep(ASK_SOON * 3);
        assert!(pc.heard.lock().unwrap().is_empty());

        let device = FakeDevice::new("1-4");
        let id = forwarder
            .attach(Arc::new(Blocking::new(device.clone())), "Wheel")
            .unwrap();
        let _driver = drivers.recv_timeout(Duration::from_secs(10)).unwrap();
        wait("the device to be on the PC", || {
            forwarder.list()[0].phase == Phase::Attached
        });

        // The stream takes over: its control stream carries what follows, and the tunnel stays.
        let (sent, on_stream) = mpsc::channel();
        let sent = Mutex::new(sent);
        forwarder.join(move |message| {
            let _ = sent.lock().unwrap().send(message);
            Ok(())
        });
        std::thread::sleep(ASK_SOON);
        let asked = pc.heard.lock().unwrap().len();
        assert!(forwarder.list()[0].is_active());
        assert!(forwarder.detach(id));
        assert!(matches!(
            on_stream.recv_timeout(Duration::from_secs(10)),
            Ok(ClientMessage::Usb(UsbMessage::Detach { request_id })) if request_id == id
        ));
        std::thread::sleep(ASK_LATER + ASK_SOON);
        let heard = pc.heard.lock().unwrap();
        assert!(heard.len() <= asked + 1, "the PC is asked no more");
        assert!(matches!(heard[0], Some(UsbMessage::AttachRequest { .. })));
        assert!(heard[1..].iter().all(Option::is_none));
    }

    #[test]
    fn without_a_stream_the_device_comes_back() {
        let ready = UsbMessage::TunnelReady {
            request_id: 1,
            token: [7; TOKEN_BYTES],
        };
        let (_pc, forwarder, drivers) = rig(vec![vec![ready]]);
        let device = FakeDevice::new("1-4");
        forwarder
            .attach(Arc::new(Blocking::new(device.clone())), "Wheel")
            .unwrap();
        let _driver = drivers.recv_timeout(Duration::from_secs(10)).unwrap();
        drop(forwarder);
        wait("the device to be closed", || device.closes() == 1);
    }
}
