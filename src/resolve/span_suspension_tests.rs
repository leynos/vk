//! Exercise the real resolve operation while it is suspended on GraphQL I/O.

use super::{CommentRef, ResolveOptions, resolve_comment};
use crate::ref_parser::RepoInfo;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tracing::Span;

const TEST_BUDGET: Duration = Duration::from_secs(15);

/// A nested test process keeps the endpoint setting out of the parent process.
#[tokio::test(flavor = "current_thread")]
async fn real_resolve_suspension_child() {
    if ortho_config::EnvSource::get(&crate::child_environment(), "VK_RESOLVE_SPAN_CHILD").is_none()
    {
        return;
    }
    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry());
    let gate = ortho_config::EnvSource::get(&crate::child_environment(), "VK_RESOLVE_SPAN_GATE")
        .and_then(|value| value.into_string().ok())
        .expect("parent supplies a loopback gate");
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let reference = CommentRef {
        repo: &repo,
        pull_number: 83,
        comment_id: 1,
    };
    let url = ortho_config::EnvSource::get(&crate::child_environment(), "VK_RESOLVE_SPAN_URL")
        .and_then(|value| value.into_string().ok())
        .expect("parent supplies the API URL");
    let endpoint = crate::api::Endpoint::new(&url).expect("trusted loopback endpoint");
    let resolution = resolve_comment(
        "dummy",
        &endpoint,
        reference,
        ResolveOptions {
            transcript: None,
            #[cfg(feature = "unstable-rest-resolve")]
            rest_endpoint: None,
            #[cfg(feature = "unstable-rest-resolve")]
            message: None,
            #[cfg(feature = "unstable-rest-resolve")]
            timeout: TEST_BUDGET,
            #[cfg(feature = "unstable-rest-resolve")]
            connect_timeout: TEST_BUDGET,
        },
    );
    let sibling = async {
        let mut gate = TcpStream::connect(gate)
            .await
            .expect("connect to parent gate");
        let mut release = [0];
        gate.read_exact(&mut release)
            .await
            .expect("parent observed GraphQL request");
        assert!(
            Span::current().is_none(),
            "sibling inherited the suspended resolve_comment span"
        );
        gate.write_all(&[1])
            .await
            .expect("acknowledge clean sibling span");
    };
    let (result, ()) = tokio::join!(biased; resolution, sibling);
    assert!(
        result.is_err(),
        "silent GraphQL endpoint must not resolve a thread"
    );
}

/// Suspend the real lookup before allowing sibling work to inspect its span.
#[tokio::test]
async fn pending_resolve_does_not_scope_sibling_work() {
    let api = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind GraphQL stub");
    let gate = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind coordination gate");
    let sandbox = tempfile::tempdir().expect("create child environment sandbox");
    let child = spawn_isolated_child(&api, &gate, sandbox.path());
    let mut request = accept_graphql_request(&api).await;
    let child = release_sibling_and_check_span(&gate, child).await;
    finish_graphql_request(&mut request).await;
    let output = timeout(TEST_BUDGET, child.wait_with_output())
        .await
        .expect("isolated child must finish within the test budget")
        .expect("collect isolated child output");
    assert!(
        output.status.success(),
        "isolated resolution test failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Keep the child free of ambient credentials and point it only at loopback.
fn spawn_isolated_child(
    api: &TcpListener,
    gate: &TcpListener,
    sandbox: &Path,
) -> tokio::process::Child {
    let executable = crate::test_process_paths().executable.expect("test binary");
    let mut child = tokio::process::Command::new(executable);
    child
        .args([
            "--exact",
            "resolve::span_suspension_tests::real_resolve_suspension_child",
            "--nocapture",
        ])
        .env_clear()
        .env("VK_RESOLVE_SPAN_CHILD", "1")
        .env(
            "VK_RESOLVE_SPAN_GATE",
            gate.local_addr().expect("gate address").to_string(),
        )
        .env(
            "VK_RESOLVE_SPAN_URL",
            format!("http://{}/graphql", api.local_addr().expect("API address")),
        )
        .env("HOME", sandbox)
        .env("XDG_CONFIG_HOME", sandbox)
        .current_dir(sandbox)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    child.spawn().expect("spawn isolated test process")
}

/// Confirm that the suspended operation sent its lookup request.
async fn accept_graphql_request(api: &TcpListener) -> TcpStream {
    const PREFIX: &[u8] = b"POST /graphql ";
    let (mut request, _) = timeout(TEST_BUDGET, api.accept())
        .await
        .expect("real resolution must reach GraphQL stub")
        .expect("accept GraphQL request");
    let mut received = [0; PREFIX.len()];
    timeout(TEST_BUDGET, request.read_exact(&mut received))
        .await
        .expect("real resolution must send the complete request prefix")
        .expect("read GraphQL request prefix before EOF");
    assert_eq!(&received, PREFIX, "expected a GraphQL POST");
    request
}

/// Release the sibling only after the real request is awaiting a response.
async fn release_sibling_and_check_span(
    gate: &TcpListener,
    child: tokio::process::Child,
) -> tokio::process::Child {
    let (mut signal, _) = timeout(TEST_BUDGET, gate.accept())
        .await
        .expect("sibling must reach coordination gate")
        .expect("accept sibling connection");
    signal
        .write_all(&[1])
        .await
        .expect("release sibling after request arrives");
    let mut acknowledgement = [0];
    let acknowledged = timeout(TEST_BUDGET, signal.read_exact(&mut acknowledgement))
        .await
        .expect("sibling must report its span");
    if let Err(error) = acknowledged {
        let output = timeout(TEST_BUDGET, child.wait_with_output())
            .await
            .expect("failed child must exit within the test budget")
            .expect("collect failed child output");
        panic!(
            "sibling did not acknowledge its span ({error}): {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(acknowledgement, [1], "sibling observed no inherited span");
    child
}

/// Return a non-retryable GraphQL error so the child completes promptly.
async fn finish_graphql_request(request: &mut TcpStream) {
    let body = br#"{"errors":[{"message":"invalid"}]}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    request
        .write_all(response.as_bytes())
        .await
        .expect("send response headers");
    request.write_all(body).await.expect("send GraphQL error");
}
