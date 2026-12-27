use super::*;
use std::fs;
use tempfile::tempdir;
use tokio::time::Duration;

#[tokio::test]
async fn idle_worker_unlinks_socket_and_releases_ownership() {
    let dir = tempdir().unwrap();
    let catalog = dir.path().canonicalize().unwrap().join("Demo.xcstrings");
    fs::write(&catalog, []).unwrap();
    let endpoint = Endpoint::new(&catalog).unwrap();
    let owner = endpoint.bind().await.unwrap();
    let address = owner.listener.local_addr().unwrap();
    let path = address.as_pathname().unwrap();
    assert!(path.exists());
    let Err(XcStringsError::Io(error)) = endpoint.bind().await else {
        panic!("second owner was not refused");
    };
    assert_eq!(
        error.to_string(),
        "catalog already has a translation worker"
    );

    serve_until_idle(owner, &catalog, Duration::ZERO)
        .await
        .unwrap();

    assert!(!path.exists());
    let owner = endpoint.bind().await.unwrap();
    assert_eq!(
        owner.listener.local_addr().unwrap().as_pathname(),
        Some(path)
    );
}

#[tokio::test]
async fn lost_reply_after_dispatch_reports_unknown_outcome_without_replaying() {
    let dir = tempdir().unwrap();
    let catalog = dir.path().canonicalize().unwrap().join("Demo.xcstrings");
    fs::write(&catalog, []).unwrap();
    let endpoint = Endpoint::new(&catalog).unwrap();
    let owner = endpoint.bind().await.unwrap();
    let (response, ()) = tokio::join!(
        timeout(
            Duration::from_secs(2),
            exchange(&endpoint, &catalog, b"dispatch")
        ),
        async {
            let (mut client, _) = owner.listener.accept().await.unwrap();
            send(&mut client, VERSION).await.unwrap();
            check_version(&mut client).await.unwrap();
            assert_eq!(
                receive(&mut client, MAX_REQUEST).await.unwrap(),
                b"dispatch"
            );
        }
    );

    assert!(
        response
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("outcome unknown")
    );
    assert!(
        timeout(Duration::from_millis(10), owner.listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn incompatible_version_does_not_receive_a_request() {
    let dir = tempdir().unwrap();
    let catalog = dir.path().canonicalize().unwrap().join("Demo.xcstrings");
    fs::write(&catalog, []).unwrap();
    let endpoint = Endpoint::new(&catalog).unwrap();
    let owner = endpoint.bind().await.unwrap();
    let (response, ()) = tokio::join!(exchange(&endpoint, &catalog, b"must not dispatch"), async {
        let (mut client, _) = owner.listener.accept().await.unwrap();
        send(&mut client, b"xcstrings-jobs/future").await.unwrap();
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    });

    assert_eq!(
        response.unwrap_err().to_string(),
        "incompatible translation worker; wait for idle exit or use --no-shared-worker"
    );
}

#[tokio::test]
async fn rejects_oversized_and_truncated_frames() {
    let (mut sender, mut receiver) = UnixStream::pair().unwrap();
    sender.write_u32(u32::MAX).await.unwrap();
    sender.write_u32(4).await.unwrap();
    sender.write_all(b"abc").await.unwrap();
    drop(sender);

    assert_eq!(
        receive(&mut receiver, MAX_REQUEST)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        receive(&mut receiver, MAX_REQUEST)
            .await
            .unwrap_err()
            .kind(),
        ErrorKind::UnexpectedEof
    );
}

#[tokio::test]
async fn rejects_mismatched_catalog_and_relative_glossary_without_reading_files() {
    let dir = tempdir().unwrap();
    let listener = tokio::net::UnixListener::bind(dir.path().join("test.sock")).unwrap();
    let catalog = Path::new("/expected.xcstrings");
    for (file, glossary) in [
        ("/other.xcstrings", "/terms.json"),
        ("/expected.xcstrings", "terms.json"),
    ] {
        let mut client = UnixStream::connect(dir.path().join("test.sock"))
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let request = jobs::Request {
            catalog: file.into(),
            glossary: glossary.into(),
            max_bytes: 4096,
            action: jobs::Action::Status {
                locales: vec!["fr".into()],
            },
        };
        let (processed, reply) = tokio::join!(process(&mut server, catalog), async {
            check_version(&mut client).await.unwrap();
            send(&mut client, VERSION).await.unwrap();
            send(&mut client, &serde_json::to_vec(&request).unwrap())
                .await
                .unwrap();
            serde_json::from_slice::<Reply>(&receive(&mut client, MAX_RESPONSE).await.unwrap())
                .unwrap()
        });
        processed.unwrap();
        assert_eq!(
            reply,
            Err(
                "translation request must use the worker catalog and an absolute glossary path"
                    .into()
            )
        );
    }
}

#[tokio::test]
async fn shutdown_preserves_a_replaced_socket_entry() {
    let dir = tempdir().unwrap();
    let catalog = dir.path().canonicalize().unwrap().join("Demo.xcstrings");
    fs::write(&catalog, []).unwrap();
    let endpoint = Endpoint::new(&catalog).unwrap();
    let owner = endpoint.bind().await.unwrap();
    let address = owner.listener.local_addr().unwrap();
    let path = address.as_pathname().unwrap();
    fs::remove_file(path).unwrap();
    let replacement = tokio::net::UnixListener::bind(path).unwrap();

    drop(owner);

    let result = UnixStream::connect(path).await;
    drop(replacement);
    fs::remove_file(path).unwrap();
    result.unwrap();
}
