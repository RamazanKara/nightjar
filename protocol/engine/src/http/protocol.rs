//! Pairing and launch operations supplied by the sibling protocol crate.
//! The facade chooses the concrete client type once, without a runtime registry.

use super::{AppRole, ClientIdentity, Error, Client, HostCapabilities, HostStatus,
    LAUNCH_READ_TIMEOUT, PairResult, ServerInfo, pairing::PairingTransport};
use std::time::Duration;

/// Starts an app, or rejoins the one that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchVerb {
    Launch,
    Resume,
}

impl LaunchVerb {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Resume => "resume",
        }
    }

    /// Reads [`Self::as_str`]; anything but a resume is a launch.
    pub fn from_name(name: &str) -> Self {
        if name == "resume" {
            Self::Resume
        } else {
            Self::Launch
        }
    }
}

#[doc(hidden)]
pub trait Protocol: Sized {
    type Request;
    type Reply;

    fn pair(
        transport: &mut impl PairingTransport,
        identity: &ClientIdentity,
        pin: &str,
        passphrase: Option<&str>,
    ) -> Result<PairResult, Error>;

    fn launch_with_capabilities(
        pc: &Client<Self>,
        verb: LaunchVerb,
        request: &Self::Request,
        caps: &HostCapabilities,
        nvidia: bool,
        read_timeout: Duration,
    ) -> Result<Option<Self::Reply>, Error>;

    fn disconnect_role(pc: &Client<Self>, role: AppRole) -> Result<bool, Error>;
}

impl<P: Protocol> Client<P> {
    /// Starts an app. Waits up to [`LAUNCH_READ_TIMEOUT`] while the host prepares the session,
    /// then fails with [`super::LaunchUnanswered`]. None when the host declined without an error status.
    pub fn launch(
        &self,
        request: &P::Request,
        server_info: &ServerInfo,
    ) -> Result<Option<P::Reply>, Error> {
        self.start(LaunchVerb::Launch, request, server_info)
    }

    /// Rejoins the running app.
    pub fn resume(
        &self,
        request: &P::Request,
        server_info: &ServerInfo,
    ) -> Result<Option<P::Reply>, Error> {
        self.start(LaunchVerb::Resume, request, server_info)
    }

    fn start(
        &self,
        verb: LaunchVerb,
        request: &P::Request,
        server_info: &ServerInfo,
    ) -> Result<Option<P::Reply>, Error> {
        self.launch_with_timeout(verb, request, server_info, LAUNCH_READ_TIMEOUT)
    }

    pub fn launch_with_timeout(
        &self,
        verb: LaunchVerb,
        request: &P::Request,
        server_info: &ServerInfo,
        read_timeout: Duration,
    ) -> Result<Option<P::Reply>, Error> {
        self.launch_with_capabilities(
            verb,
            request,
            &server_info.capabilities,
            server_info.nvidia_server(),
            read_timeout,
        )
    }

    pub fn launch_with_capabilities(
        &self,
        verb: LaunchVerb,
        request: &P::Request,
        caps: &HostCapabilities,
        nvidia: bool,
        read_timeout: Duration,
    ) -> Result<Option<P::Reply>, Error> {
        P::launch_with_capabilities(self, verb, request, caps, nvidia, read_timeout)
    }

    pub fn disconnect_role(&self, role: AppRole) -> Result<bool, Error> {
        P::disconnect_role(self, role)
    }
}

impl<P> Client<P> {
    /// Keep a replacement tied to the foreground game shown before launch.
    pub fn quit_app(&self, info: &HostStatus) -> Result<bool, Error> {
        let target = info.capabilities.confirmed_quit(info.current_game as u32)?;
        self.cancel_game(target.as_ref())
    }
}
