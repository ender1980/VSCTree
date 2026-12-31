//! Isolated loopback HTTPS fixture shared by adapter and desktop tests.
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};

pub const LOCALE: &str = if cfg!(target_os = "macos") {
    "en_US.UTF-8"
} else {
    "C.UTF-8"
};

pub struct Server(pub Child);

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

pub fn scan_plaintext(dir: &Path, password: &str) {
    for item in fs::read_dir(dir).unwrap() {
        let item = item.unwrap();
        let kind = item.file_type().unwrap();
        if kind.is_dir() {
            scan_plaintext(&item.path(), password);
        } else if kind.is_file() {
            let data = fs::read(item.path()).unwrap();
            assert!(
                !data
                    .windows(password.len())
                    .any(|b| b == password.as_bytes()),
                "Plaintext test credential found in {:?}",
                item.path()
            );
        }
    }
}

fn directory(key: &str) -> PathBuf {
    PathBuf::from(env::var_os(key).expect("Set test directories per docs/https.md"))
        .canonicalize()
        .unwrap()
}

pub fn bin() -> PathBuf {
    directory("VSCTREE_DAV_SVN_BIN")
}

pub fn launch(root: &Path) -> (Server, BufReader<ChildStdout>, zeroize::Zeroizing<String>) {
    let mut server = Server(
        Command::new("python3")
            .args(["-I", "-B"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/https/server.py"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("TMPDIR", root)
            .env("VSCTREE_DAV_SERVER", directory("VSCTREE_DAV_SERVER"))
            .env("VSCTREE_DAV_SVN_BIN", bin())
            .env("LC_ALL", LOCALE)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = zeroize::Zeroizing::new(String::new());
    let mut control = BufReader::new(server.0.stdout.take().unwrap());
    control.read_line(&mut line).unwrap();
    (server, control, line)
}
