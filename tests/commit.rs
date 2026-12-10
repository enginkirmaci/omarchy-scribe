//! The real `zbus` client against a peer-to-peer fake `/scribe` service.
//!
//! No session bus and no fcitx5: the test owns both ends of a Unix socket
//! pair, so it runs in CI and still exercises the proxy, the object server,
//! the method names and the error mapping.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use scribe::commit::{CommitClient, CommitError, ZbusCommitClient};
use scribe::status::Status;

#[derive(Clone, Default)]
struct FakeScribe {
    calls: Arc<Mutex<Vec<String>>>,
    focused: Arc<AtomicBool>,
}

impl FakeScribe {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[zbus::interface(name = "io.github.omarchy.Scribe1")]
impl FakeScribe {
    #[zbus(name = "CommitString")]
    fn commit_string(&self, text: String) -> bool {
        self.calls.lock().unwrap().push(format!("commit:{text}"));
        self.focused.load(Ordering::SeqCst)
    }

    #[zbus(name = "SetPreedit")]
    fn set_preedit(&self, text: String) -> bool {
        self.calls.lock().unwrap().push(format!("preedit:{text}"));
        self.focused.load(Ordering::SeqCst)
    }
}

struct FakeBus {
    client: ZbusCommitClient,
    fake: FakeScribe,
    // Dropping the server end closes the socket and every later call fails.
    _server: zbus::Connection,
}

/// Build a connected pair. `path` is where the fake exports the interface;
/// `None` exports it elsewhere so `/scribe` is an unknown object.
async fn fake_bus(path: Option<&str>) -> FakeBus {
    let fake = FakeScribe::default();
    let (server, client) = tokio::net::UnixStream::pair().unwrap();

    let mut server_builder = zbus::connection::Builder::unix_stream(server)
        .server(zbus::Guid::generate())
        .unwrap()
        .p2p();
    if let Some(path) = path {
        server_builder = server_builder.serve_at(path, fake.clone()).unwrap();
    }
    let client_builder = zbus::connection::Builder::unix_stream(client).p2p();

    let (server_connection, client_connection) =
        tokio::try_join!(server_builder.build(), client_builder.build()).unwrap();

    FakeBus {
        client: ZbusCommitClient::with_connection(client_connection, Duration::from_millis(500)),
        fake,
        _server: server_connection,
    }
}

#[tokio::test]
async fn probe_preedit_and_commit_reach_the_service_in_order() {
    let bus = fake_bus(Some("/scribe")).await;
    bus.fake.focused.store(true, Ordering::SeqCst);

    assert!(bus.client.probe().await.unwrap());
    assert!(bus.client.set_preedit("hel").await.unwrap());
    assert!(bus.client.commit("hello").await.unwrap());

    assert_eq!(
        bus.fake.calls(),
        vec![
            "commit:".to_string(),
            "preedit:hel".to_string(),
            "commit:hello".to_string(),
        ]
    );
}

#[tokio::test]
async fn a_false_return_is_a_lost_focus() {
    let bus = fake_bus(Some("/scribe")).await;
    bus.fake.focused.store(false, Ordering::SeqCst);

    let error = bus.client.commit("hello").await.unwrap_err();
    assert!(matches!(error, CommitError::FocusLost));
    assert_eq!(error.status(), Status::FocusLost);
}

#[tokio::test]
async fn a_service_without_the_object_is_reported_as_addon_missing() {
    let bus = fake_bus(Some("/other")).await;

    let error = bus.client.probe().await.unwrap_err();
    assert!(
        matches!(error, CommitError::AddonMissing(_)),
        "expected AddonMissing, got {error:?}"
    );
    assert_eq!(error.status(), Status::AddonMissing);
}
