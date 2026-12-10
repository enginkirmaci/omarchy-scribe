use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;

use crate::status::Status;

#[derive(Debug, Error, Clone)]
pub enum CommitError {
    #[error("fcitx5 addon is not loaded: {0}")]
    AddonMissing(String),
    #[error("fcitx5 is not reachable: {0}")]
    FcitxDown(String),
    #[error("fcitx5 addon did not answer within {0:?}")]
    Timeout(Duration),
    #[error("fcitx5 addon rejected the call: {0}")]
    Failed(String),
    #[error("no focused text input")]
    FocusLost,
}

impl CommitError {
    pub fn status(&self) -> Status {
        match self {
            Self::AddonMissing(_) => Status::AddonMissing,
            Self::FcitxDown(_) => Status::FcitxDown,
            Self::FocusLost => Status::FocusLost,
            Self::Timeout(_) | Self::Failed(_) => Status::CommitFailed,
        }
    }
}

/// The injection surface Scribe needs. Tests use a fake implementation; the
/// daemon uses `ZbusCommitClient`.
#[allow(async_fn_in_trait)]
pub trait CommitClient {
    async fn probe(&self) -> Result<bool, CommitError>;
    async fn set_preedit(&self, text: &str) -> Result<bool, CommitError>;
    async fn commit(&self, text: &str) -> Result<bool, CommitError>;
}

#[allow(async_fn_in_trait)]
impl<T: CommitClient + ?Sized> CommitClient for Arc<T> {
    async fn probe(&self) -> Result<bool, CommitError> {
        (**self).probe().await
    }

    async fn set_preedit(&self, text: &str) -> Result<bool, CommitError> {
        (**self).set_preedit(text).await
    }

    async fn commit(&self, text: &str) -> Result<bool, CommitError> {
        (**self).commit(text).await
    }
}

#[zbus::proxy(
    interface = "io.github.omarchy.Scribe1",
    default_service = "org.fcitx.Fcitx5",
    default_path = "/scribe"
)]
trait ScribeCommit {
    #[zbus(name = "CommitString")]
    fn commit_string(&self, text: &str) -> zbus::Result<bool>;

    #[zbus(name = "SetPreedit")]
    fn set_preedit(&self, text: &str) -> zbus::Result<bool>;
}

pub struct ZbusCommitClient {
    connection: zbus::Connection,
    timeout: Duration,
}

impl ZbusCommitClient {
    pub async fn connect(timeout: Duration) -> Result<Self, CommitError> {
        let connection = tokio::time::timeout(timeout, zbus::Connection::session())
            .await
            .map_err(|_| CommitError::Timeout(timeout))?
            .map_err(|error| CommitError::FcitxDown(error.to_string()))?;
        Ok(Self {
            connection,
            timeout,
        })
    }

    /// Build a client over an already-open connection. Integration tests use
    /// this with a peer-to-peer fake `/scribe` service, so they never need the
    /// user's session bus or a real fcitx5.
    pub fn with_connection(connection: zbus::Connection, timeout: Duration) -> Self {
        Self {
            connection,
            timeout,
        }
    }

    async fn proxy(&self) -> Result<ScribeCommitProxy<'_>, CommitError> {
        tokio::time::timeout(self.timeout, ScribeCommitProxy::new(&self.connection))
            .await
            .map_err(|_| CommitError::Timeout(self.timeout))?
            .map_err(|error| CommitError::Failed(error.to_string()))
    }

    async fn commit_string(&self, text: &str) -> Result<bool, CommitError> {
        let proxy = self.proxy().await?;
        tokio::time::timeout(self.timeout, proxy.commit_string(text))
            .await
            .map_err(|_| CommitError::Timeout(self.timeout))?
            .map_err(map_call_error)
    }

    async fn set_preedit(&self, text: &str) -> Result<bool, CommitError> {
        let proxy = self.proxy().await?;
        tokio::time::timeout(self.timeout, proxy.set_preedit(text))
            .await
            .map_err(|_| CommitError::Timeout(self.timeout))?
            .map_err(map_call_error)
    }
}

/// Turn a D-Bus method error into the status the UI and `doctor` can name.
///
/// fcitx5 being absent and the addon not being loaded produce different D-Bus
/// errors; collapsing both into "failed" made `doctor` guess.
fn map_call_error(error: zbus::Error) -> CommitError {
    if let zbus::Error::MethodError(name, _, _) = &error {
        match name.as_str() {
            "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod" => {
                return CommitError::AddonMissing(error.to_string());
            }
            "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.Disconnected"
            | "org.freedesktop.DBus.Error.NoServer" => {
                return CommitError::FcitxDown(error.to_string());
            }
            _ => {}
        }
    }

    if matches!(
        &error,
        zbus::Error::InputOutput(_) | zbus::Error::Handshake(_) | zbus::Error::Address(_)
    ) {
        CommitError::FcitxDown(error.to_string())
    } else {
        CommitError::Failed(error.to_string())
    }
}

impl CommitClient for ZbusCommitClient {
    async fn probe(&self) -> Result<bool, CommitError> {
        self.commit_string("").await
    }

    async fn set_preedit(&self, text: &str) -> Result<bool, CommitError> {
        if self.set_preedit(text).await? {
            Ok(true)
        } else {
            Err(CommitError::FocusLost)
        }
    }

    async fn commit(&self, text: &str) -> Result<bool, CommitError> {
        if self.commit_string(text).await? {
            Ok(true)
        } else {
            Err(CommitError::FocusLost)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_lost_has_a_stable_status() {
        let error = CommitError::FocusLost;
        assert_eq!(error.to_string(), "no focused text input");
        assert_eq!(error.status(), Status::FocusLost);
    }

    #[test]
    fn every_error_maps_to_a_named_status() {
        assert_eq!(
            CommitError::AddonMissing("x".into()).status(),
            Status::AddonMissing
        );
        assert_eq!(
            CommitError::FcitxDown("x".into()).status(),
            Status::FcitxDown
        );
        assert_eq!(
            CommitError::Failed("x".into()).status(),
            Status::CommitFailed
        );
        assert_eq!(
            CommitError::Timeout(Duration::from_millis(500)).status(),
            Status::CommitFailed
        );
    }

    #[test]
    fn timeout_is_displayed() {
        let error = CommitError::Timeout(Duration::from_millis(500));
        assert!(error.to_string().contains("500"));
    }
}
