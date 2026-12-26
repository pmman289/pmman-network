use std::{error::Error, fmt};

/// Stable phases used by diagnostics and by UI error mapping.  Platform
/// adapters may attach their native error as `source`, but the core never
/// exposes native error text as user-facing prose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Prepare,
    ControlPlane,
    Probe,
    Tunnel,
    Routes,
    Dns,
    P2p,
    Firewall,
    Credentials,
    Cleanup,
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::ControlPlane => "control_plane",
            Self::Probe => "probe",
            Self::Tunnel => "tunnel",
            Self::Routes => "routes",
            Self::Dns => "dns",
            Self::P2p => "p2p",
            Self::Firewall => "firewall",
            Self::Credentials => "credentials",
            Self::Cleanup => "cleanup",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreError {
    pub code: String,
    pub phase: Phase,
    pub retryable: bool,
    pub user_action: Option<String>,
    pub source: Option<String>,
}

impl CoreError {
    pub fn new(code: impl Into<String>, phase: Phase) -> Self {
        Self {
            code: code.into(),
            phase,
            retryable: false,
            user_action: None,
            source: None,
        }
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    pub fn action(mut self, value: impl Into<String>) -> Self {
        self.user_action = Some(value.into());
        self
    }

    pub fn source(mut self, value: impl Into<String>) -> Self {
        self.source = Some(value.into());
        self
    }

    pub fn cancelled(phase: Phase) -> Self {
        Self::new("operation_cancelled", phase).retryable()
    }

    pub fn timeout(phase: Phase) -> Self {
        Self::new("operation_timeout", phase).retryable()
    }

    pub fn unsupported(phase: Phase) -> Self {
        Self::new("platform_capability_missing", phase).action("unsupported_feature")
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.code, self.phase.as_str())
    }
}

impl Error for CoreError {}
