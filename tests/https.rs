//! Run with the disposable DAV server described in docs/https.md.
use std::{
    fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vsctree_svn::{Action, CommitResult, ErrorKind, Plan, Status, Svn, WorkingCopy};

#[path = "support/dav.rs"]
mod dav;
use dav::{LOCALE, scan_plaintext};

#[cfg(unix)]
fn check_file_access(root: &Path, client: &Svn) {
    use std::os::unix::fs::PermissionsExt;

    let blocked = root.join("blocked");
    fs::create_dir(&blocked).unwrap();
    let url = url::Url::from_file_path(blocked.join("repo")).unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let result = client.checkout(url.as_str(), &root.join("blocked-checkout"), None);
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    let err = result.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Permission, "{err}");
    let missing = client
        .checkout(url.as_str(), &root.join("missing-checkout"), None)
        .unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Io, "{missing}");
}

fn check_cancel(root: &Path, config: &Path, client: Svn, stall: u16, password: &str) {
    let cancel = Arc::new(AtomicBool::new(false));
    let slow = client.with_cancel(Arc::clone(&cancel));
    let dest = root.join("cancelled");
    let job = thread::spawn(move || {
        slow.checkout(&format!("https://127.0.0.1:{stall}/svn"), &dest, None)
    });
    let started = Instant::now();
    while !root.join("request-received").exists()
        && started.elapsed() < Duration::from_secs(8)
        && !job.is_finished()
    {
        thread::sleep(Duration::from_millis(10));
    }
    let received = root.join("request-received").exists();
    if received {
        scan_plaintext(config, password);
        let active = fs::read_dir(config)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let servers = fs::read_to_string(active.join("servers")).unwrap();
        assert!(servers.contains("[groups]\nvsctree = 127.0.0.1\n"));
        assert!(servers.contains("[global]\nhttp-auth-types =\n"));
        assert!(servers.contains("[vsctree]\nhttp-auth-types = basic;digest\n"));
    }
    let then = Instant::now();
    cancel.store(true, Ordering::Release);
    let outcome = job.join().unwrap();
    assert!(
        received,
        "No in-flight HTTPS request reached the test endpoint"
    );
    assert_eq!(outcome.unwrap_err().kind, ErrorKind::Cancelled);
    assert!(then.elapsed() < Duration::from_secs(3));
}

fn commit_with_deadline(
    client: &Svn,
    wc: &WorkingCopy,
    plan: &Plan,
) -> vsctree_svn::Result<CommitResult> {
    let stop = Arc::new(AtomicBool::new(false));
    let writer = client.clone().with_cancel(Arc::clone(&stop));
    thread::scope(|scope| {
        let job = scope.spawn(|| writer.commit(wc, plan, "Lost response"));
        let started = Instant::now();
        while !job.is_finished() && started.elapsed() < Duration::from_secs(15) {
            thread::sleep(Duration::from_millis(10));
        }
        if !job.is_finished() {
            stop.store(true, Ordering::Release);
            panic!("The commit did not return after disconnect");
        }
        job.join().unwrap()
    })
}

#[test]
#[ignore = "Needs private httpd, mod_dav_svn and SVN binaries, see docs/https.md"]
fn isolated_svn_https() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let bin = dav::bin();
    let (mut server, mut control, line) = dav::launch(&root);
    let mut data = line.split_whitespace();
    let port: u16 = data.next().expect("Server startup failed").parse().unwrap();
    let stall: u16 = data.next().unwrap().parse().unwrap();
    let wrong_host: u16 = data.next().unwrap().parse().unwrap();
    let expired: u16 = data.next().unwrap().parse().unwrap();
    let uuid = data.next().unwrap();
    let password = data.next().unwrap();
    assert!(password.len() > 30);
    let url = format!("https://127.0.0.1:{port}/svn");
    let config = root.join("private");
    let anonymous = Svn::new(root.join("trusted/bin/svn"), config.clone());
    let client = anonymous
        .clone()
        .with_credentials("fixture".into(), password.into());
    let untrusted = Svn::new(root.join("untrusted/bin/svn"), config.clone());
    let invalid = anonymous
        .clone()
        .with_credentials("not-a-user".into(), "invalid".into());
    let check_failure = |svn: &Svn, folder: &str, expected| {
        let err = svn.checkout(&url, &root.join(folder), None).unwrap_err();
        assert!(!err.message.contains(password));
        assert_eq!(err.kind, expected, "{err}");
        assert_eq!(fs::read_dir(&config).unwrap().count(), 0);
    };
    check_failure(&untrusted, "bad-cert", ErrorKind::Certificate);
    for (port, folder) in [(wrong_host, "wrong-host"), (expired, "expired")] {
        let err = anonymous
            .checkout(
                &format!("https://127.0.0.1:{port}/svn"),
                &root.join(folder),
                None,
            )
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Certificate, "{err}");
        assert_eq!(fs::read_dir(&config).unwrap().count(), 0);
    }
    check_failure(&anonymous, "anonymous", ErrorKind::Authentication);
    check_failure(&invalid, "invalid", ErrorKind::Authentication);
    let incorrect = anonymous
        .clone()
        .with_credentials("fixture".into(), "incorrect".into());
    check_failure(&incorrect, "incorrect-password", ErrorKind::Authentication);
    let bad_password = anonymous
        .clone()
        .with_credentials("fixture".into(), format!("{password}\n"));
    check_failure(&bad_password, "invalid-input", ErrorKind::Invalid);
    let inline = client
        .checkout(
            &format!("https://fixture:{password}@127.0.0.1:{port}/svn"),
            &root.join("inline"),
            None,
        )
        .unwrap_err();
    assert!(!inline.message.contains(password));
    assert_eq!(inline.kind, ErrorKind::Invalid);
    // A local checkout should ignore even credentials that HTTPS rejected.
    let local = url::Url::from_file_path(root.join("repo")).unwrap();
    let local_wc = bad_password
        .checkout(local.as_str(), &root.join("local"), None)
        .unwrap();
    assert_eq!(local_wc.uuid, uuid);
    #[cfg(unix)]
    check_file_access(&root, &client);
    let denied = client
        .checkout(
            &format!("https://127.0.0.1:{port}/denied"),
            &root.join("denied"),
            None,
        )
        .unwrap_err();
    assert_eq!(denied.kind, ErrorKind::Permission, "{denied}");
    let wc = client.checkout(&url, &root.join("wc"), None).unwrap();
    assert_eq!(wc.uuid, uuid);
    assert_eq!(wc.revision, 1);
    assert_eq!(wc.url, url);
    let source = Path::new("Player.cs");
    let entries = client.log(&wc, source, None, 1).unwrap();
    let added = entries[0]
        .paths
        .iter()
        .find(|p| p.path == "/Player.cs")
        .unwrap();
    let historical = client.history_diff(&wc, 1, added).unwrap();
    assert!(!historical.binary && historical.unified.contains("+// 中文"));
    fs::write(wc.root.join(source), "class Local {}\n").unwrap();
    let preview = client.diff(&wc, source).unwrap();
    assert!(preview.unified.contains("-class Player {}"));
    assert!(preview.unified.contains("+class Local {}"));
    let file = PathBuf::from("测试.txt");
    assert_eq!(
        fs::read_to_string(wc.root.join(&file)).unwrap(),
        "initial\n"
    );
    fs::write(wc.root.join(&file), "updated\n").unwrap();
    let plan = client
        .plan(&wc, Action::Commit, std::slice::from_ref(&file))
        .unwrap();
    let svnlook = |args: &[&str]| {
        let result = Command::new(bin.join("svnlook"))
            .env_clear()
            .env("HOME", &root)
            .env("LC_ALL", LOCALE)
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        String::from_utf8(result.stdout).unwrap()
    };
    let unauthenticated = anonymous.commit(&wc, &plan, "No credentials").unwrap_err();
    assert_eq!(
        unauthenticated.kind,
        ErrorKind::Authentication,
        "{unauthenticated}"
    );
    assert_eq!(svnlook(&["youngest", "repo"]).trim(), "1");
    let committed = client.commit(&wc, &plan, "HTTPS test").unwrap();
    assert_eq!(committed.revision, 2);
    let versions = |copy: &WorkingCopy| {
        let range = anonymous.status_with_revisions(copy).unwrap().1.unwrap();
        (range.low, range.high)
    };
    assert_eq!(versions(&wc), (1, 2));
    let log = client.log(&wc, Path::new("."), None, 10).unwrap();
    assert_eq!(log[0].author, "fixture");
    assert_eq!(log[0].message, "HTTPS test");
    assert_eq!(svnlook(&["cat", "repo", "测试.txt"]), "updated\n");
    let past = client.checkout(&url, &root.join("prior"), Some(1)).unwrap();
    assert_eq!(versions(&past), (1, 1));
    assert_eq!(fs::read(past.root.join(&file)).unwrap(), b"initial\n");
    assert!(client.update(&past).unwrap().conflicts.is_empty());
    assert_eq!(versions(&past), (2, 2));
    assert_eq!(fs::read(past.root.join(&file)).unwrap(), b"updated\n");
    check_failure(&anonymous, "after-success", ErrorKind::Authentication);

    let transfer = format!("https://127.0.0.1:{port}/transfer");
    for folder in ["partial-checkout", "partial-update"] {
        let dest = root.join(folder);
        let err = if folder == "partial-checkout" {
            client.checkout(&transfer, &dest, None).unwrap_err()
        } else {
            let old = client.checkout(&transfer, &dest, Some(1)).unwrap();
            fs::write(dest.join(source), b"local edit\n").unwrap();
            client.update(&old).unwrap_err()
        };
        let batch = dest.join("batch");
        let count = fs::read_dir(&batch).unwrap().count();
        eprintln!("{folder}: {count}/128, {err:?}");
        assert!((1..128).contains(&count), "{err}");
        assert_eq!(err.kind, ErrorKind::Network, "{err}");
        let wc = client.open(&dest).unwrap();
        let (snapshot, range) = client.status_with_revisions(&wc).unwrap();
        assert!(range.is_none());
        assert!(snapshot.incomplete && !snapshot.wc_locked, "{snapshot:?}");
        assert!(snapshot.require_complete().is_err());
        writeln!(server.0.stdin.as_mut().unwrap(), "resume").unwrap();
        let mut ready = String::new();
        control.read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        let finished = client.update(&wc).unwrap();
        finished.require_complete().unwrap();
        assert!(finished.conflicts.is_empty());
        assert_eq!(fs::read_dir(&batch).unwrap().count(), 128);
        for file in fs::read_dir(root.join("batch")).unwrap() {
            let file = file.unwrap();
            assert!(
                fs::read(file.path()).unwrap() == fs::read(batch.join(file.file_name())).unwrap()
            );
        }
        if folder == "partial-update" {
            assert_eq!(fs::read(dest.join(source)).unwrap(), b"local edit\n");
            assert_eq!(finished.entries.len(), 1);
            assert_eq!(finished.entries[0].status, Status::Modified);
        } else {
            assert!(finished.entries.is_empty());
        }
    }

    // The post-commit hook blocks while the fixture drops this specific
    // server's TLS connection. Check the repository independently of SVN's
    // exit code. A cancellation must never count as a lost reply.
    fs::write(wc.root.join(&file), "lost response\n").unwrap();
    let plan = client
        .plan(&wc, Action::Commit, std::slice::from_ref(&file))
        .unwrap();
    let result = commit_with_deadline(&client, &wc, &plan);
    assert_eq!(svnlook(&["youngest", "repo"]).trim(), "3");
    assert_eq!(svnlook(&["author", "-r", "3", "repo"]).trim(), "fixture");
    assert_eq!(svnlook(&["log", "-r", "3", "repo"]).trim(), "Lost response");
    assert_eq!(
        svnlook(&["cat", "-r", "3", "repo", "测试.txt"]),
        "lost response\n"
    );
    assert!(root.join("disconnected").exists());
    let err = result.unwrap_err();
    assert!(!err.message.contains(password));
    assert_eq!(err.kind, ErrorKind::UnknownOutcome, "{err}");
    // Even after the server has committed r3, the offline WC is still mixed.
    assert_eq!(versions(&wc), (1, 2));
    assert!(
        client
            .status(&wc)
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.path == file
                && entry.status == Status::Modified
                && entry.revision == Some(2))
    );
    check_failure(&client, "disconnected-checkout", ErrorKind::Network);

    check_cancel(&root, &config, client, stall, password);
    drop(server);
    assert_eq!(fs::read_dir(&config).unwrap().count(), 0);
    scan_plaintext(&root, password);
}
