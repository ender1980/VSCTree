use crate::{Error, ErrorKind, Result, Svn};
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub(crate) const XML_LIMIT: usize = 80 * 1024 * 1024;
pub(crate) const PREVIEW: usize = 2 * 1024 * 1024;
impl Error {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }
    pub(crate) fn stale() -> Self {
        Self::new(
            ErrorKind::Stale,
            "Working copy changed. Refresh and review the selection again.",
        )
    }
    pub(crate) fn too_large() -> Self {
        Self::new(
            ErrorKind::TooLarge,
            "The output exceeded the safe size limit.",
        )
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(
            match e.kind() {
                std::io::ErrorKind::PermissionDenied => ErrorKind::Permission,
                std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
                    ErrorKind::StorageFull
                }
                _ => ErrorKind::Io,
            },
            e.to_string(),
        )
    }
}

pub(crate) fn url_check(raw: &str) -> Result<Url> {
    let err =
        || Error::invalid("Use an HTTPS or local file URL without credentials, query or fragment.");
    let (_, rest) = raw.split_once("://").ok_or_else(err)?;
    if raw.trim() != raw
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
        || rest.split('/').next().unwrap_or_default().contains('@')
    {
        return Err(err());
    }
    let u = Url::parse(raw).map_err(|_| err())?;
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(err());
    }
    match u.scheme() {
        "https" if u.host_str().is_some() && !rest.starts_with('/') => (),
        "file" if u.host_str().is_none() && rest.starts_with('/') && !rest.starts_with("//") => (),
        _ => return Err(err()),
    }
    Ok(u)
}
/// SVN uses DOS paths in WC metadata. Rust canonicalization adds a verbatim
/// prefix on Windows, which cannot be compared directly with those paths.
pub(crate) fn canonical(path: &Path) -> Result<PathBuf> {
    let absolute = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(s) = string(&absolute)?.strip_prefix(r"\\?\") {
        return Ok(match s.strip_prefix(r"UNC\") {
            Some(network) => PathBuf::from(format!(r"\\{network}")),
            None => PathBuf::from(s),
        });
    }
    Ok(absolute)
}
pub(crate) fn string(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::invalid("The path is not valid UTF-8."))
}
pub(crate) fn relative(path: &Path) -> Result<()> {
    let s = string(path)?;
    if s == "." {
        return Ok(());
    }
    if s.is_empty() || s.chars().any(char::is_control) || s.starts_with("^/") || s.contains("://")
        || !path.components().all(|c| matches!(c,Component::Normal(v) if !v.eq_ignore_ascii_case(".svn") && !v.eq_ignore_ascii_case("_svn"))) {
        return Err(Error::invalid("Unsafe or unsupported working copy path."));
    }
    Ok(())
}
/// Reject symlinks, special files, admin dirs and nested roots even on the last component.
pub(crate) fn checked(root: &Path, path: &Path) -> Result<PathBuf> {
    relative(path)?;
    if path == Path::new(".") {
        return Ok(root.to_owned());
    }
    let mut abs = root.to_owned();
    for c in path.components() {
        abs.push(c);
        match fs::symlink_metadata(&abs) {
            Ok(m) if !m.is_dir() && !m.is_file() => {
                return Err(Error::invalid(
                    "Symbolic links and special files are read-only.",
                ));
            }
            Ok(m) if m.is_dir() && abs.join(".svn").try_exists()? => {
                return Err(Error::invalid("Nested working copy."));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(abs)
}
pub(crate) fn peg(path: &Path) -> Result<String> {
    let s = string(path)?;
    Ok(if s.contains('@') {
        format!("{s}@")
    } else {
        s.to_owned()
    })
}

pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
}

impl Output {
    pub(crate) fn require(self) -> Result<Vec<u8>> {
        if !self.success
            || self.stderr.lines().any(|l| {
                l.starts_with("svn: warning: W155010") || l.starts_with("svn: warning: W155007")
            })
        {
            Err(self.error())
        } else {
            Ok(self.stdout)
        }
    }
    pub(crate) fn error(&self) -> Error {
        let s = &self.stderr;
        let has = |codes: &[&str]| codes.iter().any(|c| s.contains(c));
        let kind = if has(&[
            "E230001",
            "E120125",
            "E175002: Server SSL",
            "certificate verification failed",
        ]) {
            ErrorKind::Certificate
        } else if has(&[
            "E170001",
            "E215004",
            "E215003",
            "E170013: Authentication",
            "E215000",
        ]) {
            ErrorKind::Authentication
        } else if has(&["E160028", "E155011", "E160024", "E160020"]) {
            ErrorKind::OutOfDate
        } else if has(&["E155036"]) {
            ErrorKind::UpgradeRequired
        } else if has(&[
            "E155004", "E155037", "E160035", "E160037", "E160039", "E160040",
        ]) {
            ErrorKind::Locked
        } else if has(&["E000013", "E175013", "E220004", "E220001", "E000001"]) {
            ErrorKind::Permission
        } else if has(&[
            "E000028",
            "No space left on device",
            "database or disk is full",
            "Disk quota exceeded",
            "There is not enough space on the disk",
        ]) {
            ErrorKind::StorageFull
        } else if has(&["E180001"]) {
            // ra_local wraps a failed repository open in E170013 as well.
            ErrorKind::Io
        } else if has(&[
            "E170013",
            "E175002",
            "E730",
            "E670",
            "E175012",
            "E000061",
            "E120171",
            "Connection reset by peer",
            "E120102",
            "E120108",
            "E120106",
        ]) {
            ErrorKind::Network
        } else if has(&["E155015", "E155027"]) {
            ErrorKind::Conflict
        } else {
            ErrorKind::Svn
        };
        Error::new(
            kind,
            if s.is_empty() {
                "SVN command failed."
            } else {
                s
            },
        )
    }
}

fn drain(mut src: impl Read, limit: usize, overflow: &AtomicBool) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        if out.len() + n > limit {
            overflow.store(true, Ordering::Release);
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

impl Svn {
    pub(crate) fn check_cancel(&self) -> Result<()> {
        check_cancel(&self.cancel)
    }
    pub(crate) fn setup(&self) -> Result<()> {
        self.check_cancel()?;
        if !self.executable.is_absolute()
            || !self.config_dir.is_absolute()
            || !self.executable.is_file()
        {
            return Err(Error::invalid(
                "Choose an absolute SVN executable and private configuration directory.",
            ));
        }
        fs::create_dir_all(&self.config_dir)?;
        if !self.config_dir.symlink_metadata()?.is_dir() {
            return Err(Error::invalid("Invalid private SVN directory."));
        }
        Ok(())
    }
    pub(crate) fn probe(&self) -> Result<String> {
        self.setup()?;
        let bytes = self
            .run(&self.config_dir, "--version", &[], None, PREVIEW)?
            .require()?;
        let text =
            String::from_utf8(bytes).map_err(|_| Error::invalid("Cannot read SVN version."))?;
        let v = text
            .lines()
            .next()
            .and_then(|s| s.split_whitespace().nth(2))
            .unwrap_or_default();
        if !v.starts_with("1.")
            || v.split('.')
                .nth(1)
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or_default()
                < 15
            || !text.contains("ra_serf")
            || !text.contains("ra_local")
            || !text.contains("https")
        {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Subversion 1.15+ with HTTPS and local repository support is required.",
            ));
        }
        Ok(v.into())
    }
    fn isolated(&self, wd: &Path, exe: &Path) -> Result<(tempfile::TempDir, Command)> {
        self.setup()?;
        // A fresh empty configuration prevents reads of cached credentials, helpers
        // or options from earlier invocations, including a user's ~/.subversion.
        let private = tempfile::Builder::new()
            .prefix("svn-")
            .tempdir_in(&self.config_dir)?;
        let mut cmd = Command::new(exe);
        let locale = if cfg!(target_os = "macos") {
            "en_US.UTF-8"
        } else {
            "C.UTF-8"
        };
        cmd.env_clear()
            .env("LANG", locale)
            .env("LC_ALL", locale)
            .env("LC_MESSAGES", "C")
            .env("HOME", private.path())
            .env(
                "OPENSSL_CONF",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .current_dir(wd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
            for k in ["SYSTEMROOT", "WINDIR", "TEMP", "TMP"] {
                if let Some(v) = std::env::var_os(k) {
                    cmd.env(k, v);
                }
            }
        }
        if let Some(bin) = self.executable.parent() {
            let bundle = bin.parent().unwrap_or(bin);
            for cert in [
                bundle.join("Resources/cert.pem"),
                bundle.join("ssl/cert.pem"),
                bin.join("ssl/cert.pem"),
            ] {
                if cert.is_file() {
                    cmd.env("SSL_CERT_FILE", cert);
                    break;
                }
            }
        }
        Ok((private, cmd))
    }
    pub(crate) fn revision_bytes(&self, wd: &Path) -> Result<Vec<u8>> {
        // Use the companion from this exact installation. No PATH lookup,
        // repository connection, user options or credentials.
        let exe = self
            .executable
            .with_file_name(format!("svnversion{}", std::env::consts::EXE_SUFFIX));
        if !exe.is_absolute() || !exe.is_file() {
            return Err(Error::invalid("Missing svnversion."));
        }
        let (_private, mut cmd) = self.isolated(wd, &exe)?;
        cmd.args(["-n", "."]);
        self.collect(cmd, None, 128, Duration::from_secs(5))?
            .require()
    }
    pub(crate) fn run(
        &self,
        wd: &Path,
        verb: &str,
        args: &[&str],
        endpoint: Option<&str>,
        limit: usize,
    ) -> Result<Output> {
        let (private, mut cmd) = self.isolated(wd, &self.executable)?;
        cmd.arg(verb).arg("--config-dir").arg(private.path());
        let endpoint = endpoint.map(url_check).transpose()?;
        let creds = self
            .credentials
            .as_ref()
            .filter(|_| endpoint.as_ref().is_some_and(|u| u.scheme() == "https"));
        if verb != "--version" {
            cmd.args([
                "--non-interactive",
                "--no-auth-cache",
                "--config-option",
                "config:auth:password-stores=",
                "--config-option",
                "servers:global:store-passwords=no",
                "--config-option",
                "servers:global:store-plaintext-passwords=no",
                "--config-option",
                "servers:global:store-auth-creds=no",
            ]);
        }
        if let Some((user, pass)) = creds {
            if user.is_empty()
                || user.chars().any(char::is_control)
                || pass.contains(['\n', '\r', '\0'])
                || pass.len() > 4096
            {
                return Err(Error::invalid("Unsupported credentials."));
            }
            // SVN's server groups match hostnames via glob patterns. Accept only
            // literal host names and disable HTTP authentication outside this group.
            let host = endpoint
                .as_ref()
                .and_then(Url::host_str)
                .ok_or_else(|| Error::invalid("Missing HTTPS host."))?;
            let host = host.trim_matches(['[', ']']);
            if host.is_empty()
                || !host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._:".contains(&c))
            {
                return Err(Error::invalid("Cannot scope authentication to this host."));
            }
            fs::write(
                private.path().join("servers"),
                format!(
                    "[groups]\nvsctree = {host}\n[global]\nhttp-auth-types =\n[vsctree]\nhttp-auth-types = basic;digest\n"
                ),
            )?;
            cmd.args(["--username", user, "--password-from-stdin"])
                .stdin(Stdio::piped());
        }
        cmd.args(args);
        self.collect(
            cmd,
            creds.map(|(_, pass)| pass.as_str()),
            limit,
            Duration::from_secs(600),
        )
    }
    fn collect(
        &self,
        cmd: Command,
        password: Option<&str>,
        limit: usize,
        timeout: Duration,
    ) -> Result<Output> {
        collect_process(
            &self.cancel,
            self.credentials.as_ref().map(|(_, p)| p.as_str()),
            cmd,
            password,
            limit,
            timeout,
        )
    }
    pub(crate) fn bytes(
        &self,
        wd: &Path,
        verb: &str,
        args: &[&str],
        auth: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.run(wd, verb, args, auth, XML_LIMIT)?.require()
    }
}

pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::new(ErrorKind::Cancelled, "Cancelled."))
    } else {
        Ok(())
    }
}
pub(crate) fn collect_process(
    cancel: &AtomicBool,
    redact: Option<&str>,
    mut cmd: Command,
    password: Option<&str>,
    limit: usize,
    timeout: Duration,
) -> Result<Output> {
    check_cancel(cancel)?;
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let overflow = AtomicBool::new(false);
    let (success, out, err) = thread::scope(|s| -> Result<_> {
        let out = s.spawn(|| drain(stdout, limit, &overflow));
        let err = s.spawn(|| drain(stderr, 1024 * 1024, &overflow));
        if let (Some(pass), Some(mut stdin)) = (password, child.stdin.take()) {
            // Broken pipe is expected if the CLI rejects an option before authentication.
            let _ = stdin
                .write_all(pass.as_bytes())
                .and_then(|_| stdin.write_all(b"\n"));
        }
        let started = Instant::now();
        let result = loop {
            if overflow.load(Ordering::Acquire) {
                break Err(Error::too_large());
            }
            if let Err(e) = check_cancel(cancel) {
                break Err(e);
            }
            if started.elapsed() > timeout {
                break Err(Error::new(ErrorKind::Network, "Operation timed out."));
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status.success()),
                Err(e) => break Err(e.into()),
                Ok(None) => thread::sleep(Duration::from_millis(8)),
            }
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let success = result?;
        let read_err = |_| Error::new(ErrorKind::Io, "Failed to read command output.");
        let out = out.join().map_err(read_err)??;
        let err = err.join().map_err(read_err)??;
        if overflow.load(Ordering::Acquire) {
            return Err(Error::too_large());
        }
        Ok((success, out, err))
    })?;
    let mut stderr = String::from_utf8_lossy(&err).into_owned();
    if let Some(value) = redact.filter(|v| !v.is_empty()) {
        stderr = stderr.replace(value, "[redacted]");
    }
    let stderr = stderr.trim().chars().take(4096).collect();
    Ok(Output {
        success,
        stdout: out,
        stderr,
    })
}
