//! What the Rubylight native API tells of a PC: its capabilities, library and session, the stream that
//! moved to another device, and the session's actions.

use super::*;

/// Describes a workstation HTTP or transport error in Nightjar's own words so raw OS errors
/// (`os error 11`) or older English host strings (`An active Work Grant is required.`) never
/// reach the player untranslated.
pub(crate) fn workstation_describe(error: &nightjar_core::http::Error) -> String {
    use nightjar_core::http::Error;
    use nightjar_core::http::native_api::error::ErrorCode;
    use nightjar_core::http::native_api::workstation_refusals::code_for;
    match error {
        Error::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            en("The PC did not answer in time.").into()
        }
        Error::Cancelled => String::new(),
        Error::Api { error: api, .. } => {
            let code = code_for(api.message.trim()).or(match api.code {
                ErrorCode::PermissionRequired => Some("not_allowed"),
                ErrorCode::NoSession => Some("not_running"),
                ErrorCode::NotSessionOwner => Some("not_attached"),
                ErrorCode::RevisionConflict => Some("changed"),
                _ => None,
            });
            if let Some(words) =
                code.and_then(crate::workstation::refusal_words::refusal_words)
            {
                return words.to_owned();
            }
            describe(error)
        }
        other => describe(other),
    }
}

/// How long selecting a game waits to learn who plays it, before it starts the stream as it always did.
const SELECT_READ_WAIT: Duration = Duration::from_millis(1500);
/// How often an open "Now playing on ..." asks the PC whether the move failed.
const MOVE_WATCH_EVERY: Duration = Duration::from_secs(3);
/// How many times it asks: past the two minutes the PC keeps its note, even one that never answers.
pub const MOVE_WATCH_READS: u32 = 50;

/// Result returned by a background `/api/native/v1/workstation/agent` GET poll or POST action.
#[derive(Clone, Debug)]
pub struct WorkstationAgentReply {
    pub host_id: u64,
    pub seq: u64,
    pub action: Option<nightjar_core::http::native_api::workstation_agent::WorkstationAgentAction>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub request_id: Option<String>,
    pub result:
        Result<nightjar_core::http::native_api::workstation_agent::WorkstationAgentStatus, String>,
}

/// `work`'s answer, or an error when it takes longer than `wait`. It then ends on its own.
pub(super) fn within<T: Send + 'static>(
    wait: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (sender, answer) = std::sync::mpsc::channel();
    if let Err(err) = std::thread::Builder::new()
        .name("native-timeout".into())
        .spawn(move || {
            let _ = sender.send(work());
        })
    {
        return Err(format!("could not start request: {err}"));
    }
    answer
        .recv_timeout(wait)
        .unwrap_or_else(|_| Err(format!("no answer within {} ms", wait.as_millis())))
}

/// A full refresh waits for both sets of answers before publishing the games. Open Play
/// uses the session as its final check for another player, so always read it after both.
fn read_native_details<T: Send, U, S>(
    parallel: bool,
    wake: impl Fn() -> T + Sync,
    details: impl FnOnce() -> U,
    session: impl FnOnce() -> S,
) -> (T, U, S) {
    let (wake, details) = if parallel {
        std::thread::scope(|scope| {
            let Ok(worker) = std::thread::Builder::new()
                .name("pc-wake".into())
                .spawn_scoped(scope, &wake)
            else {
                return (wake(), details());
            };
            let current = details();
            (worker.join().expect("PC wake worker panicked"), current)
        })
    } else {
        (wake(), details())
    };
    (wake, details, session())
}

impl Hosts {
    /// Reads the monitors a stream of PC `id` may start on, once a game's page or menu asks
    /// ([`Command::ReadLaunchMonitors`](crate::ui::Command)). Nothing reads them on a timer.
    pub fn read_launch_monitors(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id).filter(|h| {
            h.reach == Reach::Online
                && h.paired()
                && !h.native.launch_monitors.loading
                && h.info
                    .as_ref()
                    .is_some_and(|i| i.capabilities.has(Feature::LaunchMonitor))
        }) else {
            return;
        };
        host.native.launch_monitors.asked(Instant::now());
        let epoch = host.native_epoch;
        let record = host.connect_record();
        let started = self.run_on(id, Lane::Asked, move || {
            let result = client_for(&identity, &record, &record.address)
                .and_then(|client| client.launch_monitors().map_err(|e| describe(&e)));
            Some(Event::LaunchMonitors { id, epoch, result })
        });
        if !started && let Some(host) = self.get_mut(id) {
            host.native.launch_monitors.loading = false;
        }
    }

    /// Reads the native API of a paired, online PC that has it: the session every time, the
    /// permissions and library when they are due (or `force`). Does nothing while a read runs.
    pub fn refresh_native(&mut self, id: u64, force: bool) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else {
            return;
        };
        let live = host.reach == Reach::Online
            && host.paired()
            && host
                .info
                .as_ref()
                .is_some_and(|i| i.capabilities.has(Feature::NativeApi));
        if !live || host.native.loading {
            return;
        }
        let full = force
            || host.native.library.is_none()
            || !host.native.library_live
            || host
                .native
                .full_at
                .is_none_or(|t| t.elapsed() >= NATIVE_FULL_INTERVAL);
        let prev_full_at = host.native.full_at;
        host.native.loading = true;
        if full {
            host.native.full_at = Some(Instant::now());
        }
        let approves = host
            .native
            .capabilities
            .as_ref()
            .is_some_and(NativeCapabilities::may_approve_pairing);
        let prev_work_control = host
            .native
            .capabilities
            .as_ref()
            .is_some_and(NativeCapabilities::offers_workstation_control);
        let server_caps = host
            .info
            .as_ref()
            .map_or(nightjar_policy::http::HostCapabilities::UNKNOWN, |i| {
                i.capabilities.clone()
            });
        host.native_seq += 1;
        let (epoch, seq) = (host.native_epoch, host.native_seq);
        let record = host.connect_record();
        let library_job = full.then(|| host.library_jobs.clone());
        if !self.run_on(id, Lane::Asked, move || {
            let _job = library_job;
            let result = client_for(&identity, &record, &record.address).and_then(|client| {
                let (capabilities, library) = if full {
                    let caps = client
                        .native_capabilities_with_files()
                        .map_err(|e| describe(&e))?;
                    record.check_server_id(&caps.capabilities.host.unique_id)?;
                    (
                        Some(caps),
                        Some(client.library().map_err(|e| describe(&e))?),
                    )
                } else {
                    (None, None)
                };
                let reads_wake = capabilities
                    .as_ref()
                    .is_some_and(|c| c.has_feature(feature::WAKE));
                let reads_relay = capabilities
                    .as_ref()
                    .is_some_and(|c| server_caps.with_native(c).has(Feature::AwayWakeRelay));
                let reads_update = capabilities
                    .as_ref()
                    .is_some_and(|c| c.has_feature(feature::UPDATE));
                let reads_pairing = capabilities
                    .as_ref()
                    .map_or(approves, NativeCapabilities::may_approve_pairing);
                let reads_workstation = capabilities.as_ref().map_or(
                    prev_work_control,
                    NativeCapabilities::offers_workstation_control,
                );
                let wake_details = || {
                    if !full {
                        return (None, None);
                    }
                    let wake = if reads_wake {
                        match client.wake() {
                            // Keep the last working adapters if the PC is still
                            // bringing up its network after resume.
                            Ok(wake) => Some(crate::wol::targets(&wake))
                                .filter(|(macs, _)| !macs.is_empty()),
                            Err(e) => {
                                eprintln!("nightjar: wake targets not read: {}", describe(&e));
                                None
                            }
                        }
                    } else {
                        Some((Vec::new(), Vec::new()))
                    };
                    let wake_relay = super::wake_relay::fetch_sync(&client, reads_relay);
                    (wake, wake_relay)
                };
                let details = || {
                    let update = if reads_update {
                        client
                            .host_update()
                            .map_err(|e| {
                                eprintln!("nightjar: host update not read: {}", describe(&e))
                            })
                            .ok()
                    } else {
                        None
                    };
                    let pairing_requests = if reads_pairing {
                        client
                            .pairing_requests()
                            .map(|r| r.requests)
                            .unwrap_or_else(|e| {
                                eprintln!(
                                    "nightjar: devices waiting to pair not read: {}",
                                    describe(&e)
                                );
                                Vec::new()
                            })
                    } else {
                        Vec::new()
                    };
                    let workstation_status = if reads_workstation {
                        Some(client.workstation_status().map_err(|e| describe(&e)))
                    } else {
                        None
                    };
                    (update, pairing_requests, workstation_status)
                };
                let parallel = (reads_wake || reads_relay)
                    && (reads_update || reads_pairing || reads_workstation);
                let ((wake, wake_relay), (update, pairing_requests, workstation_status), session) =
                    read_native_details(parallel, wake_details, details, || {
                        client.session().map_err(|e| describe(&e))
                    });
                // Without a library in this read, a failed session is the whole failure; with
                // one, Home still has the games and shows the session error beside them.
                match (&session, full) {
                    (Err(e), false) => Err(e.clone()),
                    _ => Ok(Box::new(NativeRead {
                        capabilities,
                        library,
                        session,
                        wake,
                        wake_relay,
                        update,
                        pairing_requests,
                        workstation_status,
                    })),
                }
            });
            Some(Event::Native {
                id,
                epoch,
                seq,
                result,
            })
        }) && let Some(host) = self.get_mut(id)
        {
            host.native.loading = false;
            if full {
                host.native.full_at = prev_full_at;
            }
        }
    }

    /// Whether this PC offers moving its game's stream between devices.
    pub fn offers_continue_here(&self, id: u64) -> bool {
        self.get(id)
            .and_then(|host| host.info.as_ref())
            .is_some_and(|info| {
                info.capabilities.availability(Feature::ContinueHere) == Availability::Supported
            })
    }

    /// Whether this PC makes a stream of another device's game a guest of that device
    /// (`session.guests`), as its native capabilities last said.
    pub fn offers_session_guests(&self, id: u64) -> bool {
        self.get(id)
            .and_then(|host| host.native.capabilities.as_ref())
            .is_some_and(nightjar_core::http::NativeCapabilities::offers_session_guests)
    }

    /// Whether this PC currently offers paired Work controller workspace sync: online, paired,
    /// and its latest native capabilities list `workstation.workspaces.v1` with live View
    /// streams. Other gaming grants alone never enable it, and neither does a device without windows
    /// for it.
    pub fn offers_workstation_workspaces(&self, id: u64) -> bool {
        self.get(id).is_some_and(|host| {
            nightjar_desktop_ui::device::HAS_WINDOWS
                && host.reach == Reach::Online
                && host.paired()
                && host.native.work_offered
                && host.native.error.is_none()
                && host
                    .native
                    .capabilities
                    .as_ref()
                    .is_some_and(NativeCapabilities::offers_workstation_workspaces)
                && host
                    .info
                    .as_ref()
                    .is_some_and(|info| info.capabilities.has(Feature::WorkstationWorkspaces))
        })
    }

    /// Calls paired `POST /workstation/workspaces` and returns the host's typed answer. Refuses
    /// offline or unsupported PCs (no fallback), enforces the client's 16 KiB request bound, and
    /// never logs or caches the attachment or body. Blocks on HTTPS: call from a worker thread.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Work remains hidden pending Windows isolation verification"
        )
    )]
    pub fn workstation_workspaces(
        &self,
        id: u64,
        request: &nightjar_core::http::native_api::workstation_workspaces::Request,
    ) -> Result<
        nightjar_core::http::native_api::workstation_workspaces::Response,
        nightjar_core::http::Error,
    > {
        use nightjar_core::http::Error;
        let Some(host) = self.get(id) else {
            return Err(Error::workspace_access_lost());
        };
        if !host.paired() {
            return Err(Error::workspace_access_lost());
        }
        if host.reach != Reach::Online {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                en("The PC is offline").to_string(),
            )));
        }
        if !self.offers_workstation_workspaces(id) {
            return Err(Error::workspace_access_lost());
        }
        let Some(identity) = self.identity.clone() else {
            return Err(Error::InvalidIdentity(
                en("Nightjar is not ready to contact PCs yet.").into(),
            ));
        };
        let record = host.connect_record();
        let client =
            client_for(&identity, &record, &record.address).map_err(Error::InvalidIdentity)?;
        // The PC list can outlive a Work attachment. Recheck before sending its token.
        let caps = client.native_capabilities_with_files()?;
        if record
            .check_server_id(&caps.capabilities.host.unique_id)
            .is_err()
            || !caps.offers_workstation_workspaces()
        {
            return Err(Error::workspace_access_lost());
        }
        client.workstation_workspaces(request)
    }

    /// Whether this PC currently offers paired Work session control: online, paired,
    /// with a fresh post-connect native capability check (`work_offered`), without a
    /// native error, and its current capabilities list `workstation.control.v1`
    /// (`Feature::WorkstationControl`) with live View streams permission.
    pub fn offers_workstation_control(&self, id: u64) -> bool {
        self.get(id).is_some_and(|host| {
            nightjar_desktop_ui::device::HAS_WINDOWS
                && host.reach == Reach::Online
                && host.paired()
                && host.native.work_offered
                && host.native.error.is_none()
                && host
                    .native
                    .capabilities
                    .as_ref()
                    .is_some_and(NativeCapabilities::offers_workstation_control)
                && host
                    .info
                    .as_ref()
                    .is_some_and(|info| info.capabilities.has(Feature::WorkstationControl))
        })
    }

    fn run_workstation_job<F>(&mut self, id: u64, work: F) -> bool
    where
        F: FnOnce(Result<&PooledHostClient, String>) -> WorkstationEvent + Send + 'static,
    {
        if !self.offers_workstation_control(id) {
            return false;
        }
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let epoch = host.native_epoch;
        let record = host.connect_record();
        self.run_on(id, Lane::Asked, move || {
            let reply = match client_for(&identity, &record, &record.address) {
                Ok(client) => work(Ok(&client)),
                Err(err) => work(Err(err)),
            };
            Some(Event::Workstation { id, epoch, reply })
        })
    }

    /// Refreshes `GET /workstation/status` on the PC's worker lane.
    pub fn refresh_workstation_status(&mut self, id: u64) -> bool {
        self.run_workstation_job(id, |client| {
            WorkstationEvent::Status(
                client.and_then(|c| c.workstation_status().map_err(|e| workstation_describe(&e))),
            )
        })
    }

    /// Whether this PC currently advertises Native API v1 Workstation AI agent supervision
    /// (`Feature::WorkstationAgent`).
    pub fn offers_workstation_agent(&self, id: u64) -> bool {
        self.get(id).is_some_and(|host| {
            host.reach == Reach::Online
                && host.paired()
                && host
                    .info
                    .as_ref()
                    .is_some_and(|info| info.capabilities.has(Feature::WorkstationAgent))
        })
    }

    /// Polls `GET /api/native/v1/workstation/agent` on a dedicated background worker and delivers
    /// the reply over `tx`, waking the UI loop when done.
    pub fn fetch_workstation_agent_status(
        &self,
        id: u64,
        seq: u64,
        tx: std::sync::mpsc::Sender<WorkstationAgentReply>,
    ) -> bool {
        if !self.offers_workstation_agent(id) {
            return false;
        }
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let record = host.connect_record();
        let waker = Arc::clone(&self.waker);
        std::thread::Builder::new()
            .name("work-agent-poll".into())
            .spawn(move || {
                let result = client_for(&identity, &record, &record.address)
                    .and_then(|client| client.workstation_agent_status().map_err(|e| describe(&e)));
                let _ = tx.send(WorkstationAgentReply {
                    host_id: id,
                    seq,
                    action: None,
                    request_id: None,
                    result,
                });
                waker();
            })
            .is_ok()
    }

    /// Enqueues a single job onto the dedicated serialized `work-agent-action` FIFO worker.
    /// Guarantees strict submission-order execution on the wire without blocking behind slow
    /// `refresh_native`/library lanes.
    fn enqueue_workstation_agent_action(&self, job: WorkstationAgentJob) -> bool {
        let mut slot = self
            .workstation_agent_action_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut pending = Some(job);
        if let Some(tx) = slot.as_ref() {
            let job = pending.take().expect("pending job present");
            match tx.send(job) {
                Ok(()) => return true,
                Err(err) => {
                    pending = Some(err.0);
                    *slot = None;
                }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel::<WorkstationAgentJob>();
        if std::thread::Builder::new()
            .name("work-agent-action".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .is_err()
        {
            return false;
        }
        let sent = tx
            .send(pending.take().expect("pending job present"))
            .is_ok();
        if sent {
            *slot = Some(tx);
        }
        sent
    }

    /// Sends `POST /api/native/v1/workstation/agent` on a dedicated serialized FIFO worker and
    /// delivers the authoritative host reply over `tx`, waking the UI loop when done.
    pub fn dispatch_workstation_agent_action(
        &self,
        id: u64,
        seq: u64,
        action: nightjar_core::http::native_api::workstation_agent::WorkstationAgentAction,
        request_id: Option<String>,
        tx: std::sync::mpsc::Sender<WorkstationAgentReply>,
    ) -> bool {
        if !self.offers_workstation_agent(id) {
            return false;
        }
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let record = host.connect_record();
        let waker = Arc::clone(&self.waker);
        self.enqueue_workstation_agent_action(Box::new(move || {
            let result = client_for(&identity, &record, &record.address).and_then(|client| {
                client
                    .workstation_agent_action(action, request_id.as_deref())
                    .map_err(|e| describe(&e))
            });
            let _ = tx.send(WorkstationAgentReply {
                host_id: id,
                seq,
                action: Some(action),
                request_id,
                result,
            });
            waker();
        }))
    }

    /// Dispatches `POST /workstation/session` on its own cancellable worker thread with an
    /// unpooled client so a slow start or PC approval never blocks `Lane::Asked` and Cancel
    /// aborts the HTTP socket immediately (telling the host to stop).
    pub fn workstation_session_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::SessionRequest,
    ) -> bool {
        if !self.offers_workstation_control(id) {
            return false;
        }
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let epoch = host.native_epoch;
        let record = host.connect_record();
        let request_id = request.request_id;
        let action = request.action.clone();
        let client = match unpooled_client_for(&identity, &record, &record.address) {
            Ok(client) => client,
            Err(err) => {
                let _ = self.sender.send(Event::Workstation {
                    id,
                    epoch,
                    reply: WorkstationEvent::Session {
                        request_id,
                        action,
                        result: Err(err),
                    },
                });
                (self.waker)();
                return true;
            }
        };
        let cancels = Arc::clone(&self.workstation_session_cancels);
        cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((id, request_id), client.canceller());
        let sender = self.sender.clone();
        let waker = Arc::clone(&self.waker);
        let spawned = std::thread::Builder::new()
            .name("pc-work-session".into())
            .spawn(move || {
                let result = client
                    .workstation_session(&request)
                    .map_err(|e| workstation_describe(&e));
                cancels
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&(id, request_id));
                let _ = sender.send(Event::Workstation {
                    id,
                    epoch,
                    reply: WorkstationEvent::Session {
                        request_id,
                        action,
                        result,
                    },
                });
                waker();
            });
        if spawned.is_err() {
            self.workstation_session_cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(id, request_id));
            return false;
        }
        true
    }

    /// Aborts one in-flight `POST /workstation/session` immediately without waiting for it.
    pub fn cancel_workstation_session(&mut self, host_id: u64, request_id: u64) {
        let canceller = self
            .workstation_session_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(host_id, request_id));
        if let Some(canceller) = canceller {
            canceller.cancel();
        }
    }

    /// Aborts every in-flight `POST /workstation/session` for `host_id`.
    pub fn cancel_workstation_sessions(&mut self, host_id: u64) {
        let cancellers: Vec<_> = {
            let mut map = self
                .workstation_session_cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<_> = map
                .keys()
                .copied()
                .filter(|(id, _)| *id == host_id)
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for canceller in cancellers {
            canceller.cancel();
        }
    }

    /// Aborts every in-flight `POST /workstation/session` across all hosts.
    pub(super) fn cancel_all_workstation_sessions(&mut self) {
        let cancellers: Vec<_> = self
            .workstation_session_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, c)| c)
            .collect();
        for canceller in cancellers {
            canceller.cancel();
        }
    }

    /// Dispatches `POST /workstation/viewers` on the PC's worker lane.
    pub fn workstation_viewers_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::ViewersRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            WorkstationEvent::Viewers(
                client.and_then(|c| c.workstation_viewers(&request).map_err(|e| workstation_describe(&e))),
            )
        })
    }

    /// Dispatches `POST /workstation/displays` on the PC's worker lane.
    pub fn workstation_displays_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::DisplaysRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            WorkstationEvent::Displays(
                client.and_then(|c| c.workstation_displays(&request).map_err(|e| workstation_describe(&e))),
            )
        })
    }

    /// Asks for Work in the size of this screen, which nobody chose here: where the PC refuses, its
    /// size stays and nothing is said.
    pub fn workstation_screen_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::DisplaysRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            let displays = client.and_then(|c| {
                c.workstation_displays(&request)
                    .map_err(|e| workstation_describe(&e))
            });
            WorkstationEvent::ScreenMatched(displays.map_err(|reason| {
                eprintln!("nightjar: Work keeps its size: {reason}");
            }))
        })
    }

    /// Dispatches `POST /workstation/apps` on the PC's worker lane.
    pub fn workstation_apps_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::AppsRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            WorkstationEvent::Apps(
                client.and_then(|c| c.workstation_apps(&request).map_err(|e| workstation_describe(&e))),
            )
        })
    }

    /// Dispatches `POST /workstation/manage` on the PC's worker lane.
    pub fn workstation_manage_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::ManageRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            WorkstationEvent::Manage(
                client.and_then(|c| c.workstation_manage(&request).map_err(|e| workstation_describe(&e))),
            )
        })
    }

    /// Dispatches `POST /workstation/browser` on the PC's worker lane.
    pub fn workstation_browser_async(
        &mut self,
        id: u64,
        request: nightjar_core::http::native_api::workstation::BrowserRequest,
    ) -> bool {
        self.run_workstation_job(id, move |client| {
            WorkstationEvent::Browser {
                request_id: request.request_id,
                // A server error may quote the code. Keep only the matching receipt.
                result: client
                    .ok()
                    .and_then(|c| c.workstation_browser(&request).ok()),
            }
        })
    }

    /// After a stream ended, unless the player left it on purpose: asks the PC whether it moved
    /// to another device.
    pub fn read_stream_move(&mut self, id: u64, app: i32, left_on_purpose: bool) {
        if !nightjar_policy::continue_here::reads_move_after_end(
            self.offers_continue_here(id),
            left_on_purpose,
            false,
        ) {
            return;
        }
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return;
        };
        let record = host.connect_record();
        self.spawn("stream-move", move || {
            let read = client_for(&identity, &record, &record.address)
                .and_then(|client| client.stream_move().map_err(|e| describe(&e)));
            let device = match read {
                Ok(read) => read.moved_to.map(|moved| moved.device),
                Err(e) => {
                    eprintln!("nightjar: could not ask the PC whether the stream moved: {e}");
                    None
                }
            };
            Some(Event::StreamMoved { id, app, device })
        });
    }

    /// While "Now playing on ..." is open: reads the PC once after [`MOVE_WATCH_EVERY`], off the UI
    /// thread, and answers with [`Event::MoveWatched`]. The next read is the answer's to start, so
    /// a closed prompt ends this. False when it cannot ask, and no answer comes.
    pub fn watch_stream_move(&mut self, id: u64, app: i32, token: u64) -> bool {
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let record = host.connect_record();
        self.spawn("stream-move-watch", move || {
            std::thread::sleep(MOVE_WATCH_EVERY);
            let read = client_for(&identity, &record, &record.address)
                .and_then(|client| client.stream_move().map_err(|e| describe(&e)));
            Some(Event::MoveWatched {
                token,
                id,
                app,
                read,
            })
        });
        true
    }

    /// Selecting a game on a PC that offers the move: reads who plays it now, off the UI thread and
    /// for at most [`SELECT_READ_WAIT`], and answers with [`Event::SelectRead`]. False when it cannot
    /// ask, and no answer comes.
    /// `too`: the user pressed Stream here too on "did not move" (`continue_here::joins_after_read`).
    pub fn read_before_start(
        &mut self,
        id: u64,
        app: i32,
        resume: bool,
        too: bool,
        token: u64,
    ) -> bool {
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return false;
        };
        let record = host.connect_record();
        self.spawn("continue-here-read", move || {
            let read = within(SELECT_READ_WAIT, move || {
                client_for(&identity, &record, &record.address)
                    .and_then(|client| client.stream_move().map_err(|e| describe(&e)))
            });
            let read = match read {
                Ok(read) => Some(read),
                Err(e) => {
                    eprintln!(
                        "nightjar: could not read who plays the game; starting the stream: {e}"
                    );
                    None
                }
            };
            Some(Event::SelectRead {
                token,
                id,
                app,
                resume,
                too,
                read,
            })
        })
    }

    /// Continue here: the other device's stream of the running game ends. The launch follows
    /// the PC's answer.
    pub fn continue_here(&mut self, id: u64, app: i32) {
        let (Some(identity), Some(host)) = (self.identity.clone(), self.get(id)) else {
            return;
        };
        let record = host.connect_record();
        self.spawn("continue-here", move || {
            let result = client_for(&identity, &record, &record.address)
                .and_then(|client| client.continue_here().map(|_| ()).map_err(|e| describe(&e)));
            Some(Event::ContinueHere { id, app, result })
        });
    }

    /// Runs Close game (or End, Disconnect) through the native API.
    pub fn session_action(&mut self, id: u64, action: ActionId) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else {
            return;
        };
        if host.native.acting {
            return;
        }
        host.native.acting = true;
        let target = if action == ActionId::CloseGame {
            host.quit_target().and_then(|game| {
                if game.is_some()
                    && !host
                        .info
                        .as_ref()
                        .is_some_and(|info| info.capabilities.has(Feature::TargetedQuit))
                {
                    return Err(nightjar_core::http::Error::InvalidArgument(
                        tr("Not available right now.").into(),
                    ));
                }
                Ok(game)
            })
        } else {
            Ok(None)
        };
        let record = host.connect_record();
        self.spawn("session-action", move || {
            let result = client_for(&identity, &record, &record.address).and_then(|client| {
                target
                    .and_then(|target| client.session_action_for(action, target.as_ref()))
                    .map(Box::new)
                    .map_err(|e| describe(&e))
            });
            Some(Event::Session { id, action, result })
        });
    }

    /// Asks the game's store on the PC to update it. No stream starts.
    pub fn update_game(&self, id: u64, app_id: u32) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get(id) else { return };
        let Some(game) = host
            .native
            .library
            .as_ref()
            .and_then(|library| library.games.iter().find(|game| game.app_id == app_id))
        else {
            return;
        };
        let install_id = game.install_id.clone();
        let title = game.title.clone();
        let store = game
            .store
            .as_ref()
            .map(|store| nightjar_policy::console::store_name(&store.source, &store.name))
            .unwrap_or_default();
        let record = host.connect_record();
        self.spawn("game-update", move || {
            let result = client_for(&identity, &record, &record.address)
                .and_then(|client| client.update_game(&install_id).map_err(|e| describe(&e)))
                .map(|reply| reply.asked);
            Some(Event::GameUpdate {
                id,
                store,
                title,
                result,
            })
        });
    }

    /// Puts back the libraries saved by earlier runs, for PCs not reached yet.
    pub fn load_cached_libraries(&mut self, store: &Store) {
        for host in &mut self.list {
            if host.record.server_certificate.is_some() && !host.record.unique_id.is_empty() {
                let saved = store.library(&host.record.unique_id);
                host.native.last_played = Arc::new(
                    saved
                        .as_ref()
                        .map(|l| l.last_played.clone())
                        .unwrap_or_default(),
                );
                host.native.playtime_minutes = Arc::new(
                    saved
                        .as_ref()
                        .map(|l| l.playtime_minutes.clone())
                        .unwrap_or_default(),
                );
                host.native.collections = Arc::new(
                    saved
                        .as_ref()
                        .map(|l| l.collections.clone())
                        .unwrap_or_default(),
                );
                // A PC without the native library: the app list it sent last.
                let classic = saved
                    .is_none()
                    .then(|| store.classic_apps(&host.record.unique_id))
                    .flatten();
                host.native.library = saved.map(|l| Arc::new(l.library));
                host.set_classic_apps(classic);
            }
        }
    }

    /// The app lists read since the last call, by the PC's `uniqueid`: Some to save, None to
    /// forget (the PC turned out to have the native library).
    pub fn take_classic_saves(&mut self) -> Vec<(String, Option<crate::config::ClassicApps>)> {
        std::mem::take(&mut self.classic_saves)
            .into_iter()
            .filter_map(|id| {
                let host = self.get(id)?;
                // A PC unpaired while its list was in flight must not get it back.
                host.record.server_certificate.as_ref()?;
                Some((
                    host.record.unique_id.clone(),
                    host.classic_apps.as_deref().cloned(),
                ))
            })
            .filter(|(unique_id, _)| !unique_id.is_empty())
            .collect()
    }

    /// The libraries read since the last call, by the PC's `uniqueid`, to be saved.
    pub fn take_library_saves(&mut self) -> Vec<(String, NativeLibrary)> {
        std::mem::take(&mut self.library_saves)
            .into_iter()
            .filter_map(|id| {
                let host = self.get(id)?;
                // A PC unpaired while its read was in flight must not get its library back.
                host.record.server_certificate.as_ref()?;
                let extra = vec![
                    Default::default();
                    host.native.library.as_ref().map_or(0, |l| l.games.len())
                ];
                let library = NativeLibrary {
                    library: host.native.library.as_deref()?.clone(),
                    last_played: (*host.native.last_played).clone(),
                    playtime_minutes: (*host.native.playtime_minutes).clone(),
                    collections: (*host.native.collections).clone(),
                    extra,
                };
                Some((host.record.unique_id.clone(), library))
            })
            .filter(|(unique_id, _)| !unique_id.is_empty())
            .collect()
    }

    pub fn control_action(&mut self, id: u64, app_id: i32) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get(id) else { return };
        let Apps::Loaded(apps) = &host.apps else {
            return;
        };
        let Some(app) = apps
            .iter()
            .find(|app| app.id == app_id && app.is_control_action())
        else {
            return;
        };
        let request = nightjar_core::http::LaunchRequest {
            app_id,
            app_uuid: app.uuid.clone(),
            role: app.role(false),
            ..Default::default()
        };
        let control = app.control;
        let record = host.connect_record();
        let job = host.library_jobs.clone();
        self.spawn("host-action", move || {
            let _job = job;
            let result = client_for(&identity, &record, &record.address).and_then(|client| {
                let info = client.server_info_https().map_err(|e| describe(&e))?;
                record.check_server_id(&info.unique_id)?;
                let apps = client.app_list(&info.capabilities).map_err(|e| describe(&e))?;
                if !apps.iter().any(|app| app.id == request.app_id && app.uuid == request.app_uuid && app.control == control) {
                    return Err(en("The PC action changed. Refresh the library and try again.").into());
                }
                let mut result = client.launch(&request, &info);
                if control == AppControl::Terminate && matches!(&result,
                    Err(nightjar_core::http::Error::Status { code: 410, message })
                    if message == "This will close the active stream but leave Remote Monitor and Remote Input connected. Launch Terminate again within 60 seconds to confirm this was intentional.") {
                    // The launcher already obtained confirmation for this action.
                    result = client.launch(&request, &info);
                }
                match result {
                    Ok(Some(_)) => Ok(()),
                    Ok(None) => Err(en("The PC declined the action.").into()),
                    Err(error) if completed_action(control, &error) => Ok(()),
                    Err(error) => Err(describe(&error)),
                }
            });
            Some(Event::Action { id, result })
        });
    }
}

/// Recognized host-specific 410 messages for control actions that already completed.
pub(super) fn completed_action(control: AppControl, error: &nightjar_core::http::Error) -> bool {
    let nightjar_core::http::Error::Status { code: 410, message } = error else {
        return false;
    };
    let message = message.trim().trim_end_matches('.');
    let known: &[&str] = match control {
        AppControl::DisconnectMonitor => &[
            "Remote monitor disconnected",
            "Remote Monitor disconnected successfully",
        ],
        AppControl::DisconnectInput => &[
            "Remote input disconnected",
            "Remote Input disconnected successfully",
        ],
        AppControl::Terminate => &[
            "Application terminated",
            "Active stream terminated. Remote Monitor and Remote Input remain connected",
            "App terminated",
        ],
        _ => &[],
    };
    known
        .iter()
        .any(|known| message.eq_ignore_ascii_case(known))
}

#[cfg(test)]
mod native_read_tests {
    use super::*;

    #[test]
    fn session_sees_a_player_who_started_during_the_slow_wake_read() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let playing = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        let (started, ready) = channel();
        let (release, wait) = channel();
        let wait = Mutex::new(wait);
        let answers = read_native_details(
            true,
            || {
                started.send(()).unwrap();
                wait.lock().unwrap().recv_timeout(timeout).unwrap();
                playing.store(true, Ordering::SeqCst);
                Err::<(), _>("wake unavailable")
            },
            || {
                ready.recv_timeout(timeout).unwrap();
                release.send(()).unwrap();
                "updated"
            },
            || playing.load(Ordering::SeqCst),
        );
        assert_eq!(answers, (Err("wake unavailable"), "updated", true));
    }

    #[test]
    fn routine_session_poll_stays_on_its_pc_worker() {
        let here = || std::thread::current().id();
        assert_eq!(
            read_native_details(false, here, here, here),
            (here(), here(), here())
        );
    }
}

#[cfg(test)]
mod workstation_agent_queue_tests {
    use super::*;

    #[test]
    fn workstation_agent_action_queue_executes_strictly_fifo() {
        let hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
        let order = Arc::new(Mutex::new(Vec::<u32>::new()));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        for idx in 1..=6u32 {
            let order = Arc::clone(&order);
            let done_tx = done_tx.clone();
            assert!(hosts.enqueue_workstation_agent_action(Box::new(move || {
                if idx == 1 {
                    std::thread::sleep(Duration::from_millis(25));
                }
                order.lock().unwrap().push(idx);
                if idx == 6 {
                    let _ = done_tx.send(());
                }
            })));
        }
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("FIFO workstation agent action worker finished");
        assert_eq!(*order.lock().unwrap(), vec![1, 2, 3, 4, 5, 6]);
    }
}
