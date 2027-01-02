use super::*;

#[test]
fn input_limits_exclude_framing_and_never_split_a_request() {
    let mut line = b"abc".to_vec();
    prepare_input(&mut line, false, 3).unwrap();
    assert_eq!(line, b"abc\n");
    prepare_input(&mut line, false, 3).unwrap();
    assert_eq!(line, b"abc\n");
    assert_eq!(
        prepare_input(&mut line, true, 3),
        Err(HelperError::LimitExceeded)
    );
    let mut binary = b"a\nb".to_vec();
    assert_eq!(prepare_input(&mut binary, false, 3), Err(HelperError::Io));
    prepare_input(&mut binary, true, 3).unwrap();
    assert_eq!(binary, b"a\nb");
}

#[test]
fn default_deadlines_and_clear_environment() {
    for kind in [
        HelperKind::SemanticEntry,
        HelperKind::SemanticSnapshot,
        HelperKind::SemanticWorker,
        HelperKind::PolicyEvaluator,
        HelperKind::ExternalSurface,
    ] {
        let config = HelperConfig::new(kind, "test".into(), 0, 8);
        let timeout = if kind == HelperKind::ExternalSurface {
            3000
        } else {
            250
        };
        assert_eq!(config.timeout, Duration::from_millis(timeout));
        assert!(config.command().get_envs().all(|(key, _)| matches!(
            key.to_str().unwrap(),
            "SystemRoot"
                | "DISPLAY"
                | "XAUTHORITY"
                | "XDG_RUNTIME_DIR"
                | "WAYLAND_DISPLAY"
                | "DBUS_SESSION_BUS_ADDRESS"
        )));
    }
    assert_eq!(TEARDOWN_GRACE, Duration::from_millis(100));
}

#[tokio::test]
async fn cancelled_and_expired_launch_skip_the_program() {
    let mut config = HelperConfig::new(HelperKind::SemanticEntry, "nonexistent".into(), 0, 0);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        OsSupervisor.spawn(config.clone(), cancel).await,
        Err(HelperError::Cancelled)
    ));
    config.timeout = Duration::ZERO;
    assert!(matches!(
        OsSupervisor.spawn(config, CancellationToken::new()).await,
        Err(HelperError::TimedOut)
    ));
}

#[cfg(unix)]
mod unix {
    use super::*;

    fn shell(script: &str) -> HelperConfig {
        let mut config = HelperConfig::new(HelperKind::PolicyEvaluator, "/bin/sh".into(), 64, 64);
        config.args = vec!["-c".into(), script.into()];
        config
    }

    async fn launch(config: HelperConfig) -> Box<dyn Helper> {
        OsSupervisor
            .spawn(config, CancellationToken::new())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn explicit_arguments_and_no_inherited_secrets() {
        // Run the test binary in a child with a synthetic key so this test never
        // mutates the multithreaded test runner's environment.
        const KEY: &str = "ARIES_TEST_PROVIDER_SECRET";
        if std::env::var_os(KEY).is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env(KEY, "test-value")
                .args([
                    "--exact",
                    "subprocess::tests::unix::explicit_arguments_and_no_inherited_secrets",
                ])
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let mut config = shell(r#"printf '%s\n' "${ARIES_TEST_PROVIDER_SECRET-unset} $1""#);
        config.args.extend(["sh".into(), "$(echo expanded)".into()]);
        assert_eq!(
            launch(config).await.receive().await.unwrap(),
            b"unset $(echo expanded)"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn even_inheritable_descriptors_are_closed_at_exec() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        let file = std::fs::File::open("/dev/null").unwrap();
        // F_DUPFD deliberately clears CLOEXEC on the new descriptor.
        let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 64) };
        assert!(fd >= 64);
        let _owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut config = shell(r#"test ! -e "/proc/self/fd/$1" && echo closed"#);
        config.args.extend(["sh".into(), fd.to_string().into()]);
        assert_eq!(launch(config).await.receive().await.unwrap(), b"closed");
    }

    #[tokio::test]
    async fn single_line_round_trip_and_limits() {
        let mut config = shell("cat");
        config.max_input_bytes = 4;
        config.max_output_bytes = 4;
        let helper = launch(config.clone()).await;
        helper.send(b"test".to_vec()).await.unwrap();
        assert_eq!(helper.receive().await.unwrap(), b"test");
        assert_eq!(
            launch(config).await.send(b"longer".to_vec()).await,
            Err(HelperError::LimitExceeded)
        );
        let mut config = shell("printf 'excess'");
        config.max_output_bytes = 5;
        assert_eq!(
            launch(config).await.receive().await,
            Err(HelperError::LimitExceeded)
        );
    }

    #[tokio::test]
    async fn evaluator_rejects_trailing_records() {
        for script in [
            "printf 'allow\ndeny\n'",
            "echo allow; sleep 0.02; echo deny",
            "echo allow; sleep 0.02; (sleep 1; echo deny) & exit 0",
        ] {
            assert!(launch(shell(script)).await.receive().await.is_err());
        }
    }

    #[tokio::test]
    async fn stalled_read_and_full_stdin_time_out() {
        let mut config = shell("exec sleep 10");
        config.timeout = Duration::from_millis(70);
        config.max_input_bytes = 2 * 1024 * 1024;
        let stalled = launch(config.clone()).await;
        assert_eq!(stalled.receive().await, Err(HelperError::TimedOut));
        let input = vec![b'x'; config.max_input_bytes];
        assert_eq!(
            launch(config).await.send(input).await,
            Err(HelperError::TimedOut)
        );
    }

    #[tokio::test]
    async fn cancellation_discards_a_queued_reply_without_waiting_for_grace() {
        let token = CancellationToken::new();
        let helper = OsSupervisor
            .spawn(shell("echo late"), token.clone())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        token.cancel();
        assert_eq!(helper.receive().await, Err(HelperError::Cancelled));
    }

    #[tokio::test]
    async fn parent_exit_with_stdout_held_by_descendant() {
        // A length-prefixed startup reply reports both PIDs. The parent
        // exits on our next frame while the descendant ignores TERM.
        let mut config = shell(
            r#"trap '' TERM; sleep 10 &
            printf '\000\000\000\024%010d%010d' "$$" "$!"
            read -r stop; exit 0"#,
        );
        config.kind = HelperKind::ExternalSurface;
        config.timeout = ADAPTER_STARTUP_TIMEOUT;
        let helper = launch(config).await;
        let reply = String::from_utf8(helper.receive().await.unwrap()).unwrap();
        let (parent, descendant) = reply.split_at(10);
        let pids: [i32; 2] = [parent.parse().unwrap(), descendant.parse().unwrap()];
        let start = Instant::now();
        helper.send(vec![b'\n']).await.unwrap();
        assert_eq!(helper.receive().await, Err(HelperError::Exited));
        for pid in pids {
            while unsafe { libc::kill(pid, 0) } == 0 {
                assert!(
                    start.elapsed() < Duration::from_secs(1),
                    "pid {pid} still present"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        }
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn stateless_exit_rejects_late_descendant_output() {
        let helper = launch(shell("(trap '' TERM; sleep 0.05; echo late) & exit 0")).await;
        assert_eq!(helper.receive().await, Err(HelperError::Exited));
    }

    #[tokio::test]
    async fn adapter_echoes_binary_frames_and_rejects_oversized_header() {
        let mut config = shell("exec cat");
        config.kind = HelperKind::ExternalSurface;
        let helper = launch(config).await;
        for bytes in [vec![0, b'\n', 255], vec![], vec![2; 64]] {
            helper.send(bytes.clone()).await.unwrap();
            assert_eq!(helper.receive().await.unwrap(), bytes);
        }
        let mut config = shell(r"printf '\377\377\377\377'; sleep 1");
        config.kind = HelperKind::ExternalSurface;
        assert_eq!(
            launch(config).await.receive().await,
            Err(HelperError::LimitExceeded)
        );
    }
}

#[cfg(windows)]
mod windows {
    use std::os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    };
    use std::process::Stdio;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            JobObjects::IsProcessInJob,
            Threading::{
                CREATE_BREAKAWAY_FROM_JOB, GetCurrentProcess, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
    };

    use super::*;

    const ROLE_ENV: &str = "ARIES_TEST_JOB_ROLE";
    const MODE_ENV: &str = "ARIES_TEST_JOB_MODE";
    const READY_ENV: &str = "ARIES_TEST_READY_FILE";

    fn cmd_exe() -> PathBuf {
        let root = std::env::var_os("SystemRoot").expect("SystemRoot must be set on Windows");
        PathBuf::from(root).join(r"System32\cmd.exe")
    }

    fn cmd_config(kind: HelperKind, script: &str) -> HelperConfig {
        let mut config = HelperConfig::new(kind, cmd_exe(), 64, 64);
        config.args = vec!["/D".into(), "/C".into(), script.into()];
        config.timeout = Duration::from_secs(3);
        config
    }

    fn open_process_sync(pid: u32) -> OwnedHandle {
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(!raw.is_null(), "OpenProcess failed for pid {pid}");
        unsafe { OwnedHandle::from_raw_handle(raw) }
    }

    fn wait_state(handle: &OwnedHandle, timeout_ms: u32) -> u32 {
        unsafe { WaitForSingleObject(handle.as_raw_handle(), timeout_ms) }
    }

    fn maybe_run_job_child(test_name: &str) -> bool {
        let Some(role) = std::env::var_os(ROLE_ENV) else {
            return false;
        };
        if role == "descendant" {
            thread::sleep(Duration::from_secs(30));
            std::process::exit(0);
        }
        assert_eq!(role, "worker");

        let mut in_job = 0;
        let queried =
            unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut in_job) };
        let in_job = queried != 0 && in_job != 0;

        let exe = std::env::current_exe().unwrap();
        let mut breakaway_cmd = Command::new(&exe);
        breakaway_cmd
            .args(["--exact", test_name, "--nocapture"])
            .env_clear()
            .env(ROLE_ENV, "descendant")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_BREAKAWAY_FROM_JOB);
        if let Some(root) = std::env::var_os("SystemRoot") {
            breakaway_cmd.env("SystemRoot", root);
        }
        let breakaway_denied = match breakaway_cmd.spawn() {
            Ok(mut leaked) => {
                let _ = leaked.kill();
                let _ = leaked.wait();
                false
            }
            Err(_) => true,
        };

        let mut desc_cmd = Command::new(&exe);
        desc_cmd
            .args(["--exact", test_name, "--nocapture"])
            .env_clear()
            .env(ROLE_ENV, "descendant")
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null());
        if let Some(root) = std::env::var_os("SystemRoot") {
            desc_cmd.env("SystemRoot", root);
        }
        let descendant = desc_cmd.spawn().unwrap();
        let ready = PathBuf::from(std::env::var_os(READY_ENV).unwrap());
        let tmp = ready.with_extension("tmp");
        let payload = format!(
            "{} {} {} {}",
            std::process::id(),
            descendant.id(),
            u8::from(in_job),
            u8::from(breakaway_denied),
        );
        std::fs::write(&tmp, payload).unwrap();
        std::fs::rename(&tmp, &ready).unwrap();

        let mode = std::env::var_os(MODE_ENV).unwrap_or_default();
        if mode == "exit_leader" {
            std::process::exit(0);
        }
        let _ = io::stdin().read_to_end(&mut Vec::new());
        std::process::exit(0);
    }

    fn spawn_job_worker(
        test_name: &str,
        mode: &str,
        ready: &std::path::Path,
    ) -> (platform::Process, PipeWriter, PipeReader) {
        let (stdin, input) = io::pipe().unwrap();
        let (reader, stdout) = io::pipe().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", test_name, "--nocapture"])
            .env_clear()
            .env(ROLE_ENV, "worker")
            .env(MODE_ENV, mode)
            .env(READY_ENV, ready);
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        let process = platform::spawn(command, stdin, stdout).unwrap();
        (process, input, reader)
    }

    fn read_worker_ready(
        process: &platform::Process,
        ready: &std::path::Path,
    ) -> (u32, u32, bool, bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let text = loop {
            if let Ok(content) = std::fs::read_to_string(ready) {
                break content;
            }
            if let Some(status) = process.exit_status().unwrap() {
                panic!("worker exited before writing ready file: {status:?}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for worker ready file"
            );
            thread::sleep(Duration::from_millis(10));
        };
        let mut parts = text.split_whitespace();
        let worker_pid = parts.next().unwrap().parse().unwrap();
        let descendant_pid = parts.next().unwrap().parse().unwrap();
        let in_job = parts.next().unwrap() == "1";
        let breakaway_denied = parts.next().unwrap() == "1";
        (worker_pid, descendant_pid, in_job, breakaway_denied)
    }

    #[tokio::test]
    async fn env_allowlist_strips_dummy_secret_and_extra_vars() {
        const SECRET_KEY: &str = "ARIES_TEST_SECRET_DUMMY";
        const API_KEY: &str = "OPENAI_API_KEY";
        const SECRET_VAL: &str = "dummy-secret-value";
        const API_VAL: &str = "dummy-provider-key";

        if std::env::var_os(SECRET_KEY).is_none() {
            // Use platform::spawn (PROC_THREAD_ATTRIBUTE_HANDLE_LIST) rather than
            // Command::status() so this re-exec never inherits a concurrent test's
            // transiently inheritable pipe handle during windows::spawn().
            let (stdin, _input) = io::pipe().unwrap();
            let (mut reader, stdout) = io::pipe().unwrap();
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.env_clear()
                .env(SECRET_KEY, SECRET_VAL)
                .env(API_KEY, API_VAL)
                .args([
                    "--exact",
                    "subprocess::tests::windows::env_allowlist_strips_dummy_secret_and_extra_vars",
                ]);
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
            let process = platform::spawn(cmd, stdin, stdout).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut output = Vec::new();
            let status = loop {
                match platform::available(&reader, false) {
                    Ok(0) => {}
                    Ok(n) => {
                        let mut buf = vec![0; n];
                        reader.read_exact(&mut buf).unwrap();
                        output.extend_from_slice(&buf);
                    }
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
                    Err(error) => panic!("failed reading env re-exec pipe: {error}"),
                }
                if let Some(status) = process.exit_status().unwrap() {
                    break status;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for env re-exec child"
                );
                thread::sleep(Duration::from_millis(10));
            };
            while let Ok(n) = platform::available(&reader, true) {
                if n == 0 {
                    break;
                }
                let mut buf = vec![0; n];
                reader.read_exact(&mut buf).unwrap();
                output.extend_from_slice(&buf);
            }
            assert!(
                status.success(),
                "env re-exec failed: {status:?}\n{}",
                String::from_utf8_lossy(&output)
            );
            return;
        }

        let worker_cfg = HelperConfig::new(HelperKind::SemanticWorker, cmd_exe(), 64, 64);
        assert!(
            worker_cfg
                .command()
                .get_envs()
                .all(|(key, _)| { key.to_str() == Some("SystemRoot") })
        );

        let config = cmd_config(
            HelperKind::SemanticEntry,
            "echo A=%ARIES_TEST_SECRET_DUMMY% B=%OPENAI_API_KEY%",
        );
        let helper = OsSupervisor
            .spawn(config, CancellationToken::new())
            .await
            .unwrap();
        let reply = helper.receive().await.unwrap();
        let text = String::from_utf8(reply).unwrap();
        let trimmed = text.trim_end();
        assert_eq!(trimmed, "A=%ARIES_TEST_SECRET_DUMMY% B=%OPENAI_API_KEY%");
        assert!(!trimmed.contains(SECRET_VAL));
        assert!(!trimmed.contains(API_VAL));
    }

    #[tokio::test]
    async fn semantic_worker_limits_and_oversized_output_rejected() {
        let oversized_frame = OsSupervisor
            .spawn(
                cmd_config(HelperKind::SemanticWorker, "echo XXXX & set /p line="),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), oversized_frame.receive())
                .await
                .expect("oversized frame receive hung"),
            Err(HelperError::LimitExceeded)
        );
        oversized_frame.cancel();

        let mut input_cfg = cmd_config(HelperKind::SemanticWorker, "set /p line=");
        input_cfg.max_input_bytes = 8;
        let input_helper = OsSupervisor
            .spawn(input_cfg, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            input_helper.send(vec![b'x'; 9]).await,
            Err(HelperError::LimitExceeded)
        );

        let mut stateless_cfg = cmd_config(HelperKind::SemanticEntry, "echo 0123456789abcdef");
        stateless_cfg.max_output_bytes = 5;
        let stateless_helper = OsSupervisor
            .spawn(stateless_cfg, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), stateless_helper.receive())
                .await
                .expect("oversized stateless receive hung"),
            Err(HelperError::LimitExceeded)
        );
    }

    #[tokio::test]
    async fn cancel_unblocks_blocked_worker_without_hanging() {
        let mut config = cmd_config(HelperKind::SemanticWorker, "set /p line=");
        config.timeout = Duration::from_secs(5);
        let token = CancellationToken::new();
        let helper = OsSupervisor
            .spawn(config.clone(), token.clone())
            .await
            .unwrap();
        let cancel_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            token.cancel();
        });
        let started = Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(2), helper.receive())
            .await
            .expect("receive hung after token cancel");
        cancel_task.await.unwrap();
        assert_eq!(result, Err(HelperError::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(2));

        let helper = OsSupervisor
            .spawn(config, CancellationToken::new())
            .await
            .unwrap();
        helper.cancel();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), helper.receive())
                .await
                .expect("receive hung after helper cancel"),
            Err(HelperError::Cancelled)
        );
    }

    #[test]
    fn job_object_terminates_worker_and_descendant_on_drop() {
        const TEST_NAME: &str =
            "subprocess::tests::windows::job_object_terminates_worker_and_descendant_on_drop";
        if maybe_run_job_child(TEST_NAME) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready.txt");
        let (process, _input, _reader) = spawn_job_worker(TEST_NAME, "hold", &ready);
        let (worker_pid, descendant_pid, in_job, breakaway_denied) =
            read_worker_ready(&process, &ready);
        assert!(
            in_job,
            "worker must be inside the job object before running"
        );
        assert!(
            breakaway_denied,
            "job object must deny CREATE_BREAKAWAY_FROM_JOB"
        );
        let worker_handle = open_process_sync(worker_pid);
        let descendant_handle = open_process_sync(descendant_pid);
        assert_eq!(wait_state(&worker_handle, 0), WAIT_TIMEOUT);
        assert_eq!(wait_state(&descendant_handle, 0), WAIT_TIMEOUT);

        // Drop process while stdin is still open to verify job termination kills the tree.
        drop(process);
        assert_eq!(
            wait_state(&worker_handle, 2000),
            WAIT_OBJECT_0,
            "worker still alive after job drop"
        );
        assert_eq!(
            wait_state(&descendant_handle, 2000),
            WAIT_OBJECT_0,
            "descendant still alive after job drop"
        );
    }

    #[test]
    fn parent_exit_with_stdout_held_by_descendant_does_not_hang_reader() {
        const TEST_NAME: &str = "subprocess::tests::windows::parent_exit_with_stdout_held_by_descendant_does_not_hang_reader";
        if maybe_run_job_child(TEST_NAME) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready.txt");
        let (process, _input, mut reader) = spawn_job_worker(TEST_NAME, "exit_leader", &ready);
        let (worker_pid, descendant_pid, in_job, breakaway_denied) =
            read_worker_ready(&process, &ready);
        assert!(
            in_job,
            "worker must be inside the job object before running"
        );
        assert!(
            breakaway_denied,
            "job object must deny CREATE_BREAKAWAY_FROM_JOB"
        );
        let worker_handle = open_process_sync(worker_pid);
        let descendant_handle = open_process_sync(descendant_pid);
        assert_eq!(wait_state(&worker_handle, 2000), WAIT_OBJECT_0);
        assert_eq!(
            process.exit_status().unwrap().and_then(|s| s.code()),
            Some(0)
        );
        assert_eq!(wait_state(&descendant_handle, 0), WAIT_TIMEOUT);

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match platform::available(&reader, true) {
                Ok(0) => {
                    assert!(Instant::now() < deadline, "pipe stayed empty without EOF");
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(n) => {
                    reader.read_exact(&mut vec![0; n]).unwrap();
                }
                Err(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
                    break;
                }
            }
        }

        drop(process);
        assert_eq!(
            wait_state(&descendant_handle, 2000),
            WAIT_OBJECT_0,
            "descendant still alive after leader exit and job drop"
        );
    }
}
