//! Phase 3 mock-server integration tests covering:
//! - streaming command execution as soon as a line completes
//! - partial lines split across TCP chunk boundaries
//! - bad/malformed output lines and invalid SSE chunks
//! - HTTP 429 rate limit backoff (with Retry-After)
//! - opt-in failover (hosted -> hosted)
//! - local -> hosted failover refused without explicit consent
//! - first-screenshot disclosure (hosted once, local never)

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use aries::{
    grammar::{CommandKind, CoordinateSpace, Parsed},
    models::{
        registry::{ModelRegistry, ProviderHosting},
        resilience::{BackoffPolicy, FailoverPolicy, FailoverTarget, ScreenshotConsent},
        stream_exec::stream_commands_with_resilience,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

async fn read_http_request(stream: &mut tokio::net::TcpStream) {
    let mut buf = vec![0u8; 4096];
    let mut total = Vec::new();
    loop {
        let n = stream.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        total.extend_from_slice(&buf[..n]);
        if let Some(pos) = total.windows(4).position(|w| w == b"\r\n\r\n") {
            let header_text = String::from_utf8_lossy(&total[..pos]);
            let content_len = header_text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let body_have = total.len() - (pos + 4);
            if body_have >= content_len {
                break;
            }
        }
    }
}

fn sse_chunk(delta: &str) -> String {
    let escaped = serde_json::json!({
        "choices": [{ "delta": { "content": delta } }]
    });
    format!("data: {escaped}\n\n")
}

#[tokio::test]
async fn streams_command_immediately_before_second_chunk_arrives() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gate = Arc::new(Notify::new());
    let gate_server = Arc::clone(&gate);

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        read_http_request(&mut sock).await;
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        // Send first complete command line and pause until the client has ALREADY executed it.
        sock.write_all(sse_chunk("click 100 200\n").as_bytes())
            .await
            .unwrap();
        sock.flush().await.unwrap();

        tokio::time::timeout(Duration::from_secs(2), gate_server.notified())
            .await
            .expect("client must emit first command before stream ends");

        sock.write_all(sse_chunk("type hello\n").as_bytes())
            .await
            .unwrap();
        sock.write_all(b"data: [DONE]\n\n").await.unwrap();
        sock.flush().await.unwrap();
    });

    let client = reqwest::Client::new();
    let policy = FailoverPolicy::new(FailoverTarget {
        name: "mock".into(),
        base_url: format!("http://{addr}/v1"),
        model: "mock-model".into(),
        hosting: ProviderHosting::Local,
    });
    let mut cmds = Vec::new();
    let gate_client = Arc::clone(&gate);

    let summary = stream_commands_with_resilience(
        &client,
        &policy,
        &BackoffPolicy::default(),
        None,
        "test",
        (Some(1000), Some(1000)),
        CoordinateSpace::Pixels,
        |parsed| {
            if let Parsed::Command(cmd) = parsed {
                cmds.push(cmd.kind);
                if cmds.len() == 1 {
                    // Release the server only after command 1 has already been emitted!
                    gate_client.notify_one();
                }
            }
        },
    )
    .await
    .unwrap();

    server.await.unwrap();
    assert_eq!(summary.commands_emitted, 2);
    assert!(matches!(cmds[0], CommandKind::Click { x: 100, y: 200, .. }));
    assert!(matches!(&cmds[1], CommandKind::Type { text } if text == "hello"));
}

#[tokio::test]
async fn handles_partial_lines_and_malformed_chunks() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        read_http_request(&mut sock).await;
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();

        let chunks = [
            "not-an-sse-line\n",
            "data: {bad json}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"cli",
            "ck 42 ",
            "99\\n\"}}]}\n\n",
            &sse_chunk("nonsense_unknown_command\n"),
            &sse_chunk("minimize"),
            "\n",
            "data: [DONE]\n\n",
        ];
        for piece in chunks {
            sock.write_all(piece.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
        }
    });

    let client = reqwest::Client::new();
    let policy = FailoverPolicy::new(FailoverTarget {
        name: "mock".into(),
        base_url: format!("http://{addr}/v1"),
        model: "mock-model".into(),
        hosting: ProviderHosting::Local,
    });
    let mut cmds = Vec::new();

    let summary = stream_commands_with_resilience(
        &client,
        &policy,
        &BackoffPolicy::default(),
        None,
        "test",
        (Some(1000), Some(1000)),
        CoordinateSpace::Pixels,
        |parsed| {
            if let Parsed::Command(cmd) = parsed {
                cmds.push(cmd.kind);
            }
        },
    )
    .await
    .unwrap();

    server.await.unwrap();
    assert!(summary.malformed_chunks >= 2);
    assert_eq!(cmds.len(), 2);
    assert!(matches!(cmds[0], CommandKind::Click { x: 42, y: 99, .. }));
    assert!(matches!(cmds[1], CommandKind::Minimize));
}

#[tokio::test]
async fn retries_on_429_rate_limit_with_backoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_server = Arc::clone(&hits);

    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            read_http_request(&mut sock).await;
            let n = hits_server.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                sock.write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            } else {
                let body = format!("{}\ndata: [DONE]\n\n", sse_chunk("click 5 5\n"));
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        }
    });

    let client = reqwest::Client::new();
    let policy = FailoverPolicy::new(FailoverTarget {
        name: "mock-429".into(),
        base_url: format!("http://{addr}/v1"),
        model: "m".into(),
        hosting: ProviderHosting::Hosted,
    });
    let backoff = BackoffPolicy {
        max_retries: 2,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(100),
        ..Default::default()
    };

    let mut emitted = 0usize;
    let summary = stream_commands_with_resilience(
        &client,
        &policy,
        &backoff,
        None,
        "test",
        (Some(1000), Some(1000)),
        CoordinateSpace::Pixels,
        |_| emitted += 1,
    )
    .await
    .unwrap();

    server.await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(summary.retries, 1);
    assert!(!summary.failed_over);
    assert_eq!(emitted, 1);
}

#[tokio::test]
async fn failover_hosted_to_hosted_works_and_local_to_hosted_is_blocked_without_consent() {
    // Primary always returns 500.
    let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let primary_task = tokio::spawn(async move {
        for _ in 0..3 {
            if let Ok((mut sock, _)) = primary_listener.accept().await {
                read_http_request(&mut sock).await;
                sock.write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            }
        }
    });

    // Secondary returns a valid SSE command.
    let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secondary_addr = secondary_listener.local_addr().unwrap();
    let secondary_hits = Arc::new(AtomicUsize::new(0));
    let sec_hits_srv = Arc::clone(&secondary_hits);
    let secondary_task = tokio::spawn(async move {
        for _ in 0..2 {
            if let Ok((mut sock, _)) = secondary_listener.accept().await {
                read_http_request(&mut sock).await;
                sec_hits_srv.fetch_add(1, Ordering::SeqCst);
                let body = format!("{}\ndata: [DONE]\n\n", sse_chunk("close\n"));
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        }
    });

    let client = reqwest::Client::new();
    let backoff = BackoffPolicy {
        max_retries: 0,
        base_delay: Duration::from_millis(5),
        max_delay: Duration::from_millis(50),
        ..Default::default()
    };

    // 1. Hosted -> hosted failover succeeds.
    let hosted_policy = FailoverPolicy::new(FailoverTarget {
        name: "primary-hosted".into(),
        base_url: format!("http://{primary_addr}/v1"),
        model: "p".into(),
        hosting: ProviderHosting::Hosted,
    })
    .with_secondary(FailoverTarget {
        name: "backup-hosted".into(),
        base_url: format!("http://{secondary_addr}/v1"),
        model: "s".into(),
        hosting: ProviderHosting::Hosted,
    });

    let summary = stream_commands_with_resilience(
        &client,
        &hosted_policy,
        &backoff,
        None,
        "test",
        (None, None),
        CoordinateSpace::Pixels,
        |_| {},
    )
    .await
    .unwrap();
    assert!(summary.failed_over);
    assert_eq!(summary.provider_used, "backup-hosted");
    assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

    // 2. Local -> hosted failover MUST be refused without consent (secondary is NOT contacted!).
    let local_blocked = FailoverPolicy::new(FailoverTarget {
        name: "local-ollama".into(),
        base_url: format!("http://{primary_addr}/v1"),
        model: "local".into(),
        hosting: ProviderHosting::Local,
    })
    .with_secondary(FailoverTarget {
        name: "cloud-gemini".into(),
        base_url: format!("http://{secondary_addr}/v1"),
        model: "gemini-3.8-flash".into(),
        hosting: ProviderHosting::Hosted,
    });

    let err = stream_commands_with_resilience(
        &client,
        &local_blocked,
        &backoff,
        None,
        "test",
        (None, None),
        CoordinateSpace::Pixels,
        |_| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("without explicit consent"));
    assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

    // 3. Local -> hosted succeeds only with explicit opt-in consent.
    let local_opted_in = local_blocked.with_local_to_cloud_consent(true);
    let summary = stream_commands_with_resilience(
        &client,
        &local_opted_in,
        &backoff,
        None,
        "test",
        (None, None),
        CoordinateSpace::Pixels,
        |_| {},
    )
    .await
    .unwrap();
    assert!(summary.failed_over);
    assert_eq!(secondary_hits.load(Ordering::SeqCst), 2);

    primary_task.abort();
    secondary_task.abort();
}

#[test]
fn models_registry_and_screenshot_disclosure_end_to_end() {
    let reg = ModelRegistry::from_file("config/models.toml").unwrap();
    assert!(reg.provider("gemini").is_some());
    assert!(reg.provider("openrouter").is_some());
    assert!(reg.provider("groq").is_some());
    assert!(reg.provider("cloudflare").is_some());
    assert!(reg.provider("nvidia_nim").is_some());
    assert!(reg.provider("ollama").is_some());
    assert!(reg.provider("lm_studio").is_some());
    assert!(reg.provider("openai").is_none());
    assert!(reg.provider("anthropic").is_some());
    assert!(reg.provider("deepseek").is_none());

    let dir = tempfile::tempdir().unwrap();
    let mut consent = ScreenshotConsent::load(dir.path().join("screenshot_consent.json"));
    assert!(
        consent
            .disclosure_needed("ollama", ProviderHosting::Local)
            .is_none()
    );
    let prompt = consent
        .disclosure_needed("gemini", ProviderHosting::Hosted)
        .expect("hosted provider requires first-screenshot disclosure");
    assert!(prompt.contains("gemini"));
    consent.acknowledge("gemini").unwrap();
    assert!(
        consent
            .disclosure_needed("gemini", ProviderHosting::Hosted)
            .is_none()
    );
}

#[tokio::test]
async fn failover_triggers_on_503_and_timeout() {
    // Primary returns 503 on first connection, then hangs on second connection.
    let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let primary_task = tokio::spawn(async move {
        let (mut sock1, _) = primary_listener.accept().await.unwrap();
        read_http_request(&mut sock1).await;
        sock1
            .write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();

        let (mut sock2, _) = primary_listener.accept().await.unwrap();
        read_http_request(&mut sock2).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secondary_addr = secondary_listener.local_addr().unwrap();
    let secondary_task = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = secondary_listener.accept().await.unwrap();
            read_http_request(&mut sock).await;
            let body = format!("{}\ndata: [DONE]\n\n", sse_chunk("minimize\n"));
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    let client = reqwest::Client::new();
    let policy = FailoverPolicy::new(FailoverTarget {
        name: "primary-flaky".into(),
        base_url: format!("http://{primary_addr}/v1"),
        model: "p".into(),
        hosting: ProviderHosting::Hosted,
    })
    .with_secondary(FailoverTarget {
        name: "backup-ok".into(),
        base_url: format!("http://{secondary_addr}/v1"),
        model: "s".into(),
        hosting: ProviderHosting::Hosted,
    });
    let backoff = BackoffPolicy {
        max_retries: 0,
        base_delay: Duration::from_millis(5),
        max_delay: Duration::from_millis(20),
        request_timeout: Some(Duration::from_millis(120)),
    };

    // 1. HTTP 503 fails over.
    let s1 = stream_commands_with_resilience(
        &client,
        &policy,
        &backoff,
        None,
        "test",
        (None, None),
        CoordinateSpace::Pixels,
        |_| {},
    )
    .await
    .unwrap();
    assert!(s1.failed_over);
    assert_eq!(s1.provider_used, "backup-ok");

    // 2. Request timeout fails over.
    let s2 = stream_commands_with_resilience(
        &client,
        &policy,
        &backoff,
        None,
        "test",
        (None, None),
        CoordinateSpace::Pixels,
        |_| {},
    )
    .await
    .unwrap();
    assert!(s2.failed_over);
    assert_eq!(s2.provider_used, "backup-ok");

    primary_task.abort();
    secondary_task.abort();
}

#[test]
fn keys_import_uses_isolated_prefix_and_deletes_only_when_all_verify() {
    use aries::{
        cli::dispatch_keys_import,
        config::{CredManStore, CredentialsStore},
    };

    let prefix = format!("AriesTest-{}/", uuid::Uuid::new_v4());
    let store = CredManStore::new(prefix);
    let dir = tempfile::tempdir().unwrap();

    // Missing key case: file MUST be kept.
    let partial_env = dir.path().join("partial.env");
    std::fs::write(
        &partial_env,
        "GEMINI_API_KEY=fake_gem_1\nOPENROUTER_API_KEY=fake_or_1\n",
    )
    .unwrap();
    let res = dispatch_keys_import(&store, &partial_env).unwrap();
    assert_eq!(res["all_verified"], false);
    assert_eq!(res["file_deleted"], false);
    assert!(partial_env.exists(), "partial .env must not be deleted");
    let rendered = res.to_string();
    assert!(!rendered.contains("fake_gem_1"));
    assert!(!rendered.contains("fake_or_1"));

    // All 3 fake keys present: all verify and file is deleted.
    let full_env = dir.path().join("full.env");
    std::fs::write(
        &full_env,
        "GEMINI_API_KEY=\"fake_gem_2\"\nexport OPENROUTER_API_KEY='fake_or_2'\nNVIDIA_API_KEY=fake_nv_2\n",
    )
    .unwrap();
    let res2 = dispatch_keys_import(&store, &full_env).unwrap();
    assert_eq!(res2["all_verified"], true);
    assert_eq!(res2["file_deleted"], true);
    assert!(!full_env.exists(), "verified .env must be deleted");
    let rendered2 = res2.to_string();
    assert!(!rendered2.contains("fake_gem_2"));
    assert!(!rendered2.contains("fake_or_2"));
    assert!(!rendered2.contains("fake_nv_2"));

    assert_eq!(
        store.lookup("GEMINI_API_KEY").unwrap().unwrap().expose(),
        "fake_gem_2"
    );
    assert_eq!(
        store
            .lookup("OPENROUTER_API_KEY")
            .unwrap()
            .unwrap()
            .expose(),
        "fake_or_2"
    );
    assert_eq!(
        store.lookup("NVIDIA_API_KEY").unwrap().unwrap().expose(),
        "fake_nv_2"
    );

    // Clean up test credentials only.
    for name in ["GEMINI_API_KEY", "OPENROUTER_API_KEY", "NVIDIA_API_KEY"] {
        store.remove(name).unwrap();
    }
}

#[path = "aries_test_bin.rs"]
mod aries_test_bin;

#[test]
fn isolation_guard_blocks_default_credman_and_redirects_memory_including_spawned_exe() {
    use std::process::Command;

    let tmp = tempfile::tempdir().unwrap();
    let mem_dir = tmp.path().join("mem");
    std::fs::create_dir_all(&mem_dir).unwrap();

    // Child process check so env vars never race with parallel tests in this binary.
    if std::env::var_os("ARIES_ISO_CHILD").is_some() {
        let default_store = aries::config::CredManStore::default();
        assert!(default_store.names().unwrap().is_empty());
        assert!(default_store.lookup("GEMINI_API_KEY").unwrap().is_none());
        assert!(!aries::models::routing::credential_present(
            "GEMINI_API_KEY"
        ));

        // Isolated test prefix STILL works when ARIES_DISABLE_CREDMAN=1.
        use aries::config::CredentialsStore;
        let test_store =
            aries::config::CredManStore::new(format!("AriesTest-{}/", uuid::Uuid::new_v4()));
        test_store
            .store("TEST_ONLY", &aries::config::SecretValue::new("dummy"))
            .unwrap();
        assert!(test_store.lookup("TEST_ONLY").unwrap().is_some());
        test_store.remove("TEST_ONLY").unwrap();

        // UI memory resolves strictly to ARIES_UI_MEMORY_DIR.
        let resolved = aries::memory::UiMemoryStore::default_dir().unwrap();
        assert_eq!(
            resolved,
            std::path::PathBuf::from(std::env::var_os("ARIES_UI_MEMORY_DIR").unwrap())
        );
        return;
    }

    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "isolation_guard_blocks_default_credman_and_redirects_memory_including_spawned_exe",
            "--test-threads=1",
        ])
        .env("ARIES_ISO_CHILD", "1")
        .env("ARIES_DISABLE_CREDMAN", "1")
        .env("ARIES_UI_MEMORY_DIR", &mem_dir)
        .env_remove("GEMINI_API_KEY")
        .status()
        .unwrap();
    assert!(status.success(), "isolation child check failed");

    // Also verify a spawned aries.exe binary respects ARIES_DISABLE_CREDMAN=1 via shared helper.
    let out = aries_test_bin::command(&mem_dir)
        .args(["credential", "list", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "aries credential list failed");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["credentials"], serde_json::json!([]));
}
