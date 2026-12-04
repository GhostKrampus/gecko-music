//! The one error every fallible Dart call fails with: a [`ErrorKind`] the
//! app can act on and a readable message.

use flutter_rust_bridge::frb;

/// What kind of failure a call had, so the app can react (start the core,
/// show a login, back off) without reading the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Start the core with `start_core` first.
    NotStarted,
    /// No such node, index or package.
    NotFound,
    /// The player can't do that in its current state.
    InvalidState,
    /// An argument couldn't be understood.
    BadInput,
    /// The package needs the person to log in (again).
    LoginNeeded,
    /// The service is limiting requests; try again later.
    RateLimited,
    Failed,
}

/// A failed call: its kind and a readable message.
#[derive(Debug)]
#[frb(dart_code = "
  @override
  String toString() => message;
")]
pub struct BridgeError {
    pub kind: ErrorKind,
    pub message: String,
}

impl BridgeError {
    pub(crate) fn new(kind: ErrorKind, message: impl std::fmt::Display) -> Self {
        BridgeError {
            kind,
            message: message.to_string(),
        }
    }

    pub(crate) fn failed(e: impl std::fmt::Display) -> Self {
        BridgeError::new(ErrorKind::Failed, e)
    }

    pub(crate) fn bad_input(e: impl std::fmt::Display) -> Self {
        BridgeError::new(ErrorKind::BadInput, e)
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BridgeError {}

impl From<gecko_core::PlayerError> for BridgeError {
    fn from(e: gecko_core::PlayerError) -> Self {
        use gecko_core::PlayerError as P;
        let kind = match e {
            P::OutOfRange(_) => ErrorKind::NotFound,
            P::EmptyQueue | P::InvalidTransition { .. } => ErrorKind::InvalidState,
        };
        BridgeError::new(kind, e)
    }
}

impl From<gecko_core::library::LibraryError> for BridgeError {
    fn from(e: gecko_core::library::LibraryError) -> Self {
        let kind = match e {
            gecko_core::library::LibraryError::NoNode(_) => ErrorKind::NotFound,
            gecko_core::library::LibraryError::Sql(_) => ErrorKind::Failed,
        };
        BridgeError::new(kind, e)
    }
}

impl From<gecko_core::CoreError> for BridgeError {
    fn from(e: gecko_core::CoreError) -> Self {
        use gecko_core::CoreError as C;
        match e {
            C::NotStarted => BridgeError::new(ErrorKind::NotStarted, e),
            C::Player(p) => p.into(),
            C::Library(l) => l.into(),
            C::Io(_) => BridgeError::failed(e),
        }
    }
}

impl From<gecko_core::packages::PackageError> for BridgeError {
    fn from(e: gecko_core::packages::PackageError) -> Self {
        use gecko_core::packages::PackageError as P;
        use gko_loader::CallError as C;
        match e {
            P::Call(C::AuthRequired(m)) => BridgeError::new(ErrorKind::LoginNeeded, m),
            P::Call(C::RateLimited(m)) => BridgeError::new(ErrorKind::RateLimited, m),
            P::Call(C::BadInput(m)) => BridgeError::bad_input(m),
            P::Call(C::Failed(m)) => BridgeError::failed(m),
            P::NotRegistered(_) => BridgeError::new(ErrorKind::NotFound, e),
            other => BridgeError::failed(other),
        }
    }
}

impl From<gecko_core::UnknownRepeatMode> for BridgeError {
    fn from(e: gecko_core::UnknownRepeatMode) -> Self {
        BridgeError::bad_input(e)
    }
}

impl From<gecko_audio::UnknownDsdMode> for BridgeError {
    fn from(e: gecko_audio::UnknownDsdMode) -> Self {
        BridgeError::bad_input(e)
    }
}

impl From<gko_loader::SignatureError> for BridgeError {
    fn from(e: gko_loader::SignatureError) -> Self {
        BridgeError::failed(e)
    }
}

impl From<gko_loader::archive::ArchiveError> for BridgeError {
    fn from(e: gko_loader::archive::ArchiveError) -> Self {
        BridgeError::failed(e)
    }
}

impl From<std::io::Error> for BridgeError {
    fn from(e: std::io::Error) -> Self {
        BridgeError::failed(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_domain_error() {
        use gecko_core::packages::PackageError as P;
        use gko_loader::CallError as C;
        let e: BridgeError = P::Call(C::AuthRequired("Wrong password".into())).into();
        assert_eq!(
            (e.kind, e.message.as_str()),
            (ErrorKind::LoginNeeded, "Wrong password")
        );
        let e: BridgeError = P::Call(C::RateLimited("slow down".into())).into();
        assert_eq!(e.kind, ErrorKind::RateLimited);
        let e: BridgeError = P::NotRegistered("x.y".into()).into();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert!(e.message.contains("x.y"));
        let e: BridgeError = gecko_core::CoreError::NotStarted.into();
        assert_eq!(e.kind, ErrorKind::NotStarted);
        let e: BridgeError =
            gecko_core::CoreError::Player(gecko_core::PlayerError::OutOfRange(9)).into();
        assert_eq!(e.kind, ErrorKind::NotFound);
        let e: BridgeError = "sideways"
            .parse::<gecko_core::RepeatMode>()
            .unwrap_err()
            .into();
        assert_eq!(e.kind, ErrorKind::BadInput);
    }
}
