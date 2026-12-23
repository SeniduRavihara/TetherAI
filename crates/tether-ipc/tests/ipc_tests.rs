use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tether_ipc::{Client, Event, Handler, RemoteState, Reply, Request, Server};
use tokio::sync::broadcast;

struct Echo;

#[async_trait::async_trait]
impl Handler for Echo {
    async fn handle(&self, request: Request) -> Result<Reply, String> {
        match request {
            Request::Cancel { id } => Ok(Reply::Submitted(id)),
            Request::Selftest => std::future::pending().await,
            _ => Err("no".into()),
        }
    }
}

#[tokio::test]
async fn requests_events_and_disconnects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tether.sock");
    let server = Server::bind(&path).await.unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (events, _) = broadcast::channel(8);
    let task = tokio::spawn(server.serve(Arc::new(Echo), events.clone()));
    assert!(
        Server::bind(&path).await.is_err(),
        "only one daemon may run"
    );

    let (client, mut inbox) = Client::connect(&path).await.unwrap();
    let (a, b) = tokio::join!(
        client.request(Request::Cancel { id: "a".into() }),
        client.request(Request::Snapshot)
    );
    assert!(matches!(a, Ok(Reply::Submitted(id)) if id == "a"));
    assert_eq!(b.unwrap_err(), "no");
    events.send(Event::Remote(RemoteState::Connected)).unwrap();
    assert!(matches!(
        inbox.recv().await,
        Some(Event::Remote(RemoteState::Connected))
    ));

    // Enough events to overflow a slow reader's buffer disconnect it, so it reloads.
    let hanging = client.clone();
    let open = tokio::spawn(async move { hanging.request(Request::Selftest).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    for _ in 0..100 {
        let _ = events.send(Event::Remote(RemoteState::Connected));
    }
    assert!(open.await.unwrap().is_err());
    assert!(client.request(Request::Snapshot).await.is_err());
    task.abort();
}
