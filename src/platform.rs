use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use vsctree_svn::{Merge, WorkingCopy};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Settings {
    pub recent: Vec<PathBuf>,
    pub english: bool,
    pub external: Option<PathBuf>,
    pub window: Option<[f32; 2]>,
    pub zoom: Option<f32>,
}

#[derive(Clone)]
pub struct Platform {
    pub exe: PathBuf,
    pub home: PathBuf,
}

#[must_use = "keep the guard alive until the working-copy operation completes"]
pub struct WriteLock(File);

impl Drop for WriteLock {
    fn drop(&mut self) {
        // A concurrent fork can hold a copy until exec. Closing our descriptor
        // alone would leave the next operation blocked by that temporary copy.
        let _ = self.0.unlock();
    }
}

fn engine_in(dir: &Path) -> io::Result<PathBuf> {
    let binary = if cfg!(windows) { "svn.exe" } else { "svn" };
    let bundled = if dir.ends_with("Contents/MacOS") {
        dir.parent().unwrap().join("Helpers/svn")
    } else {
        dir.join("svn/bin").join(binary)
    };
    if bundled.is_file() {
        return Ok(bundled);
    }
    if dir.ends_with("Contents/MacOS")
        || dir.join("svn").is_dir()
        || dir.join("vsctree-bundle").exists()
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Missing bundled Subversion: {}", bundled.display()),
        ));
    }
    if let Some(path) = env::var_os("VSCTREE_SVN") {
        let path = PathBuf::from(path);
        if path.is_absolute() && path.is_file() {
            return path.canonicalize();
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "VSCTREE_SVN must be an absolute executable path",
        ));
    }
    // Do not search a working copy or a relative PATH component.
    for path in
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|x| x.is_absolute())
    {
        let exe = path.join(binary);
        if exe.is_file() {
            return exe.canonicalize();
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "SVN 1.15+ is missing. Reinstall VSCTree or set VSCTREE_SVN in a development build.",
    ))
}

impl Platform {
    pub fn discover() -> io::Result<Self> {
        let exe = engine_in(
            env::current_exe()?
                .parent()
                .ok_or(io::ErrorKind::NotFound)?,
        )?;
        let home = env::var_os("VSCTREE_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                ProjectDirs::from("org", "VSCTree", "VSCTree").map(|x| x.config_dir().to_owned())
            })
            .filter(|x| x.is_absolute())
            .ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(&home)?;
        if !home.symlink_metadata()?.is_dir() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self { exe, home })
    }
    pub fn load(&self) -> io::Result<Settings> {
        match fs::read(self.home.join("settings.json")) {
            Ok(x) => Ok(serde_json::from_slice(&x)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        let mut out = tempfile::NamedTempFile::new_in(&self.home)?;
        serde_json::to_writer_pretty(&mut out, settings)?;
        out.flush()?;
        out.persist(self.home.join("settings.json"))
            .map_err(|e| e.error)?;
        Ok(())
    }
    pub fn svn(&self) -> vsctree_svn::Svn {
        vsctree_svn::Svn::new(self.exe.clone(), self.home.join("svn"))
    }

    fn stamp(&self, root: &Path) -> PathBuf {
        let hash = blake3::hash(root.as_os_str().as_encoded_bytes());
        self.home.join(hash.to_hex().as_str())
    }
    pub fn interrupted(&self, root: &Path) -> bool {
        self.stamp(root).with_extension("pending").exists()
    }
    pub fn begin_checkout(&self, root: &Path) -> io::Result<()> {
        // Only resume a checkout at a revalidated, empty destination. Never
        // consume a commit receipt or a damaged journal at the same path.
        match self.journal(root, "checkout") {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(self.stamp(root).with_extension("pending"))? == b"checkout" {
                    Ok(())
                } else {
                    Err(io::Error::new(
                        e.kind(),
                        "Unreviewed write at this destination. Choose another directory.",
                    ))
                }
            }
            result => result,
        }
    }
    pub fn lock(&self, root: &Path) -> io::Result<WriteLock> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.stamp(root).with_extension("lock"))?;
        file.try_lock().map_err(|_| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "A write is active in another VSCTree window.",
            )
        })?;
        Ok(WriteLock(file))
    }
    pub fn journal(&self, root: &Path, kind: &str) -> io::Result<()> {
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .open(self.stamp(root).with_extension("pending"))?;
        file.write_all(kind.as_bytes())?;
        file.sync_all()
    }
    pub fn clear(&self, root: &Path) -> io::Result<()> {
        match fs::remove_file(self.stamp(root).with_extension("pending")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

#[derive(Default, Clone)]
pub struct Login {
    pub user: String,
    pub pass: Zeroizing<String>,
    pub save: bool,
}

pub fn is_https(address: &str) -> bool {
    address
        .split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
}

impl Login {
    pub fn clear_secret(&mut self) {
        self.pass = Default::default();
        self.save = false;
    }

    // Consent applies to this explicit save only. A later account dialog
    // must never authorize overwriting a stored password by default.
    pub fn for_session(&self) -> Self {
        Self {
            save: false,
            ..self.clone()
        }
    }

    fn service(&self, url: &str) -> Result<String, String> {
        let endpoint = vsctree_svn::repository_url(url).map_err(|e| e.to_string())?;
        if endpoint.scheme() != "https" || self.user.trim().is_empty() {
            return Err("HTTPS URL and account required".into());
        }
        // Checkout writes the URL from svn info, which omits the trailing
        // slash. Keep the full path and non-default port in the lookup key.
        let url = endpoint.as_str().trim_end_matches('/');
        Ok(format!(
            "org.vsctree.svn.{}",
            blake3::hash(url.as_bytes()).to_hex()
        ))
    }
    fn entry(&self, url: &str) -> Result<keyring::Entry, String> {
        let service = self.service(url)?;
        keyring::Entry::new(&service, self.user.trim()).map_err(|e| e.to_string())
    }
    pub fn load(&mut self, url: &str) -> Result<(), String> {
        self.pass = Zeroizing::new(self.entry(url)?.get_password().map_err(|e| e.to_string())?);
        Ok(())
    }
    pub fn store(&self, url: &str) -> Result<(), String> {
        if self.save && !self.pass.is_empty() {
            self.entry(url)?
                .set_password(&self.pass)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub fn remove(&self, url: &str) -> Result<(), String> {
        self.entry(url)?
            .delete_credential()
            .map_err(|e| e.to_string())
    }
    pub fn client(&self, p: &Platform, url: &str) -> vsctree_svn::Svn {
        let s = p.svn();
        if !self.user.trim().is_empty() && is_https(url) {
            s.with_credentials(self.user.trim().to_string(), self.pass.to_string())
        } else {
            s
        }
    }
}

pub fn is_kdiff3(exe: &Path) -> bool {
    exe.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("kdiff3")
            || name.eq_ignore_ascii_case("kdiff3.exe")
            || (cfg!(target_os = "macos") && name.eq_ignore_ascii_case("kdiff3.app"))
    })
}

/// Invoke a trusted merge tool with private inputs. Never pass the live file for
/// editing. The returned result must still be reviewed and checked by the engine.
pub fn external(exe: &Path, wc: &WorkingCopy, m: &Merge, draft: &str) -> io::Result<String> {
    let kdiff3 = is_kdiff3(exe);
    let program = if kdiff3 && exe.is_dir() && cfg!(target_os = "macos") {
        exe.join("Contents/MacOS/kdiff3")
    } else {
        exe.to_owned()
    };
    let root = wc.root.canonicalize()?;
    if !exe.is_absolute()
        || !program.is_file()
        || exe.canonicalize()?.starts_with(&root)
        || program.canonicalize()?.starts_with(&root)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a trusted executable outside this working copy.",
        ));
    }
    let temp = tempfile::tempdir()?;
    let mut child = Command::new(program);
    child.current_dir(temp.path());
    if kdiff3 {
        // Clean merges can return directly. A real overlap opens the GUI.
        // Keep KDiff3's file history and output inside this operation.
        child
            .args(["--auto", "--config"])
            .arg(temp.path().join("kdiff3rc"));
    }
    for (filename, data) in [
        ("base", m.base.as_str()),
        ("local", m.local.as_str()),
        ("incoming", m.incoming.as_str()),
    ] {
        let path = temp.path().join(filename);
        fs::write(&path, data)?;
        child.arg(path);
    }
    let result = temp.path().join("result");
    if kdiff3 {
        // KDiff3 treats -o as a new output. Never import a pre-existing
        // draft when the user closes without saving.
        child.arg("-o");
    } else {
        fs::write(&result, draft)?;
    }
    if !child.arg(&result).status()?.success() || !result.try_exists()? {
        return Err(io::Error::other(
            "External merge cancelled or no result was saved.",
        ));
    }
    let meta = result.symlink_metadata()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::read_to_string(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_scope_matches_checkout_and_preserves_distinct_repositories() {
        let account = Login {
            user: "fixture".into(),
            ..Default::default()
        };
        let canonical = "https://example.org/svn/Project";
        let id = account.service(canonical).unwrap();
        // Existing records for the URL returned by svn info must still work.
        assert_eq!(
            id,
            format!(
                "org.vsctree.svn.{}",
                blake3::hash(canonical.as_bytes()).to_hex()
            )
        );
        for same in [
            "https://example.org/svn/Project/",
            "https://EXAMPLE.org:443/svn/Project",
            "HTTPS://example.org/svn/Project/",
        ] {
            assert_eq!(account.service(same).unwrap(), id, "{same}");
        }
        assert_eq!(
            account.service("https://example.org").unwrap(),
            account.service("https://example.org/").unwrap()
        );
        assert_eq!(
            account.service("https://example.org/中文 目录/").unwrap(),
            account
                .service("https://example.org/%E4%B8%AD%E6%96%87%20%E7%9B%AE%E5%BD%95")
                .unwrap()
        );
        for other in [
            "https://example.org:444/svn/Project",
            "https://other.example.org/svn/Project",
            "https://example.org/svn/project",
            "https://example.org/svn/Project/sub",
            "https://example.org/svn/Project%2F",
            "https://example.org/svn",
        ] {
            assert_ne!(account.service(other).unwrap(), id, "{other}");
        }
        for invalid in [
            "file:///repo",
            "http://example.org",
            "https://user@example.org",
            "https://example.org/?x",
            "https://example.org/#y",
        ] {
            assert!(account.service(invalid).is_err());
        }
        assert!(Login::default().service(canonical).is_err());
    }
    #[test]
    fn bundled_engine_is_required_even_if_system_svn_exists() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Contents/MacOS");
        fs::create_dir_all(&d).unwrap();
        assert!(engine_in(&d).is_err());
        fs::create_dir(t.path().join("Contents/Helpers")).unwrap();
        let svn = t.path().join("Contents/Helpers/svn");
        fs::write(&svn, "").unwrap();
        assert_eq!(engine_in(&d).unwrap(), svn);
    }
    #[cfg(unix)]
    #[test]
    fn write_lock_ends_even_with_a_duplicated_descriptor() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform {
            exe: "svn".into(),
            home: t.path().into(),
        };
        let root = t.path().join("project");
        let lock = p.lock(&root).unwrap();
        // Model a concurrent fork that has not yet closed its copy on exec.
        let inherited = lock.0.try_clone().unwrap();
        assert!(p.lock(&root).is_err());
        drop(lock);
        let next = p.lock(&root).unwrap();
        drop(inherited);
        assert!(p.lock(&root).is_err());
        drop(next);
    }
    #[test]
    fn settings_and_pending_state_survive_restart() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform {
            exe: "svn".into(),
            home: t.path().into(),
        };
        let root = t.path().join("项目");
        let pref = Settings {
            recent: vec![root.clone()],
            ..Default::default()
        };
        p.save(&pref).unwrap();
        assert_eq!(p.load().unwrap().recent, pref.recent);
        let handle = p.lock(&root).unwrap();
        assert!(p.lock(&root).is_err());
        p.journal(&root, "commit").unwrap();
        drop(handle);
        assert!(p.interrupted(&root));
        assert!(p.journal(&root, "update").is_err());
        p.clear(&root).unwrap();
        assert!(!p.interrupted(&root));
    }
}
