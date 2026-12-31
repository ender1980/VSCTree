//! macOS-only test. The keyring builder is installed in a separate process
//! before it opens any dialog. Only the private file created here is used.
use super::{Action, ActionRequest, Dialog, Event, Role, TreeId, Window, temp_root};
use keyring::{
    Result,
    credential::{Credential, CredentialApi, CredentialBuilderApi},
    macos::{MacCredential, decode_error},
};
use security_framework::os::macos::keychain::{CreateOptions, SecKeychain};
use std::{
    any::Any,
    env,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[path = "../../tests/support/dav.rs"]
mod dav;

struct PrivateStore(SecKeychain);
struct Item(SecKeychain, MacCredential);

impl CredentialBuilderApi for PrivateStore {
    fn build(&self, target: Option<&str>, service: &str, user: &str) -> Result<Box<Credential>> {
        assert!(target.is_none() && service.starts_with("org.vsctree.svn."));
        let key = MacCredential::new_with_target(target, service, user)?;
        Ok(Box::new(Item(self.0.clone(), key)))
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// Use the same generic password APIs and error mapping as keyring's
// apple-native implementation, with an explicit non-default keychain.
impl CredentialApi for Item {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        self.0
            .set_generic_password(&self.1.service, &self.1.account, secret)
            .map_err(decode_error)
    }
    fn get_secret(&self) -> Result<Vec<u8>> {
        let (bytes, _) = self
            .0
            .find_generic_password(&self.1.service, &self.1.account)
            .map_err(decode_error)?;
        Ok(bytes.to_vec())
    }
    fn delete_credential(&self) -> Result<()> {
        let (_, item) = self
            .0
            .find_generic_password(&self.1.service, &self.1.account)
            .map_err(decode_error)?;
        item.delete();
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn form(exe: &Path, url: &str) -> Window {
    let mut ui = Window::with_executable(Some(exe.to_owned()));
    ui.press("English");
    ui.press("Check out from repository");
    ui.set_text(Role::TextInput, 0, url);
    let dest = ui.app.platform.home.join("checkout");
    ui.set_text(Role::TextInput, 1, dest.to_str().unwrap());
    ui.set_text(Role::TextInput, 3, "fixture");
    ui
}

#[test]
#[ignore = "Needs macOS and a private HTTPS fixture. Run tools/https/run.sh"]
fn private_keychain_checkout() {
    const CHILD: &str = "VSCTREE_TEST_KEYCHAIN_CHILD";
    const DONE: &str = "Private Keychain deletion and plaintext checks passed";
    if env::var_os(CHILD).is_none() {
        let sandbox = tempfile::tempdir().unwrap();
        let dir = temp_root(&sandbox);
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "ui_tests::keychain::private_keychain_checkout",
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .env("CFFIXED_USER_HOME", &dir)
            .env("TMPDIR", &dir)
            .env("LC_ALL", dav::LOCALE)
            .env(
                "VSCTREE_DAV_SERVER",
                env::var_os("VSCTREE_DAV_SERVER").unwrap(),
            )
            .env("VSCTREE_DAV_SVN_BIN", dav::bin())
            .env(CHILD, "1")
            .output()
            .unwrap();
        // Do not forward arbitrary child diagnostics containing form data.
        let log = String::from_utf8_lossy(&output.stderr);
        for line in log.lines().filter(|s| {
            s.starts_with("Private Keychain ")
                || s.starts_with("Read while locked returned OSStatus ")
        }) {
            eprintln!("{line}");
        }
        // Keep a source location for debugging without forwarding form contents.
        if !output.status.success() {
            for line in log.lines() {
                if let Some((_, site)) = line.split_once("panicked at src/ui_tests/keychain.rs:")
                    && site.chars().all(|c| c.is_ascii_digit() || c == ':')
                {
                    eprintln!("Isolated test failed at src/ui_tests/keychain.rs:{site}");
                }
            }
        }
        assert!(output.status.success(), "Isolated Keychain test failed");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        assert!(log.lines().any(|s| s == DONE), "Child test did not finish");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp_root(&temp);
    let (server, _control, initial) = dav::launch(&root);
    let fields: Vec<_> = initial.split_whitespace().collect();
    assert_eq!(fields.len(), 6);
    let port: u16 = fields[0].parse().unwrap();
    let url = format!("https://127.0.0.1:{port}/svn");
    let pass = fields[5];
    assert!(pass.len() > 30);
    let exe = root.join("trusted/bin/svn");
    let _no_dialogs = SecKeychain::disable_user_interaction().unwrap();
    let keyfile = root.join("vsctree-fixture.keychain");
    let key = zeroize::Zeroizing::new(blake3::hash(initial.as_bytes()).to_hex().to_string());
    let mut store = CreateOptions::new()
        .password(&key)
        .create(&keyfile)
        .unwrap();
    keyring::set_default_credential_builder(Box::new(PrivateStore(store.clone())));

    let service = |address: &str| {
        format!(
            "org.vsctree.svn.{}",
            blake3::hash(address.as_bytes()).to_hex()
        )
    };
    let read = |store: &SecKeychain| store.find_generic_password(&service(&url), "fixture");
    let mut wrong = form(&exe, &url);
    wrong.set_text(Role::PasswordInput, 0, "incorrect");
    wrong.click(Role::CheckBox, "Save in system credential store");
    wrong.press("Check out");
    assert!(
        matches!(&wrong.app.dialog, Some(Dialog::Checkout { login, error, .. })
        if error.starts_with("Authentication failed") && login.pass.is_empty() && !login.save)
    );
    assert!(wrong.app.ws.is_none());
    assert!(matches!(read(&store), Err(e) if e.code() == -25300));
    wrong.press("Cancel");
    assert!(wrong.app.dialog.is_none());
    eprintln!("Private Keychain failed authentication did not store a password");

    let stall = format!("https://127.0.0.1:{}/svn", fields[1]);
    let mut cancelled = form(&exe, &stall);
    cancelled.set_text(Role::PasswordInput, 0, pass);
    cancelled.click(Role::CheckBox, "Save in system credential store");
    let id = cancelled.element(Role::Button, "Check out").0;
    cancelled.frame(vec![Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_node: id,
        target_tree: TreeId::ROOT,
        data: None,
    })]);
    let start = Instant::now();
    while !root.join("request-received").is_file() {
        assert!(cancelled.app.worker.busy() && start.elapsed() < Duration::from_secs(10));
        cancelled.frame(vec![]);
        thread::sleep(Duration::from_millis(10));
    }
    cancelled.frame(vec![]);
    let start = Instant::now();
    cancelled.press("Cancel");
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(
        matches!(&cancelled.app.dialog, Some(Dialog::Checkout { login, error, .. })
        if error.starts_with("Cancelled") && login.pass.is_empty() && !login.save)
    );
    assert!(cancelled.app.ws.is_none());
    assert!(
        matches!(store.find_generic_password(&service(&stall), "fixture"), Err(e) if e.code() == -25300)
    );
    eprintln!("Private Keychain cancellation during authenticated checkout passed");

    let mut session = form(&exe, &url);
    session.set_text(Role::PasswordInput, 0, pass);
    session.press("Check out");
    assert!(session.app.ws.is_some() && !session.app.failed);
    assert!(session.app.session.login.pass.as_str() == pass);
    assert!(matches!(read(&store), Err(e) if e.code() == -25300));
    eprintln!("Private Keychain successful checkout without consent left the store empty");

    let mut ui = form(&exe, &format!("{url}/").replacen("https:", "HTTPS:", 1));
    ui.set_text(Role::PasswordInput, 0, pass);
    ui.click(Role::CheckBox, "Save in system credential store");
    ui.press("Check out");
    let ws = ui.app.ws.as_ref().expect("HTTPS checkout failed");
    assert_eq!(ws.wc.url, url);
    assert_eq!(ws.wc.uuid, fields[4]);
    assert!(ws.wc.store_pristine && ws.wc.format == 31);
    assert!(!ui.app.session.login.save);
    assert!(read(&store).unwrap().0.as_ref() == pass.as_bytes());
    eprintln!("Private Keychain HTTPS checkout, explicit save and read passed");

    let mut next = form(&exe, &format!("{url}/"));
    next.set_text(Role::TextInput, 3, "other-fixture");
    next.press("Load saved password");
    assert!(
        matches!(&next.app.dialog, Some(Dialog::Checkout { login, error, .. })
        if login.pass.is_empty() && !error.is_empty())
    );
    next.set_text(Role::TextInput, 0, &format!("{url}/other"));
    next.set_text(Role::TextInput, 3, "fixture");
    next.press("Load saved password");
    assert!(
        matches!(&next.app.dialog, Some(Dialog::Checkout { login, error, .. })
        if login.pass.is_empty() && !error.is_empty())
    );
    next.set_text(Role::TextInput, 0, &format!("{url}/"));
    next.set_text(Role::TextInput, 3, "fixture");
    next.press("Load saved password");
    assert!(
        matches!(&next.app.dialog, Some(Dialog::Checkout { login, .. }) if login.pass.as_str() == pass && !login.save),
        "The same checkout address did not retrieve the stored password"
    );
    next.press("Check out");
    assert!(next.app.ws.is_some() && !next.app.failed);
    eprintln!("Private Keychain repository path, account and trailing slash checks passed");
    next.press("Settings");
    next.press("Credentials");
    // A fully specified path is mandatory. Do not operate on a default keychain.
    assert!(keyfile.is_absolute() && keyfile.starts_with(&root));
    assert!(
        Command::new("/usr/bin/security")
            .arg("lock-keychain")
            .arg(&keyfile)
            .status()
            .unwrap()
            .success()
    );
    let Err(locked) = read(&store) else {
        panic!("Private Keychain should now be locked")
    };
    assert!(matches!(locked.code(), -25293 | -25308));
    eprintln!("Read while locked returned OSStatus {}", locked.code());
    next.press("Load saved password");
    next.element(Role::Label, "Could not load the password");
    next.press("Cancel");
    assert!(next.app.dialog.is_none());
    assert!(next.app.session.login.pass.as_str() == pass);
    next.press("Settings");
    next.press("Credentials");
    next.press("Forget saved password");
    next.element(Role::Label, "Could not delete the saved password");
    next.click(Role::CheckBox, "Save in system credential store");
    next.press("Apply");
    next.element(Role::Label, "Password not saved");
    next.press("Apply");
    assert!(next.app.dialog.is_none() && !next.app.session.login.save);
    store.unlock(Some(&key)).unwrap();
    assert!(read(&store).unwrap().0.as_ref() == pass.as_bytes());
    eprintln!("Private Keychain lock, failure, cancel, session fallback and unlock passed");

    next.press("Settings");
    next.press("Credentials");
    next.press("Forget saved password");
    assert!(matches!(read(&store), Err(e) if e.code() == -25300));
    next.press("Apply");
    assert!(next.app.session.login.pass.is_empty());
    drop(server);
    for path in [
        &root,
        &wrong.app.platform.home,
        &cancelled.app.platform.home,
        &session.app.platform.home,
        &ui.app.platform.home,
        &next.app.platform.home,
    ] {
        dav::scan_plaintext(path, pass);
    }
    eprintln!("{DONE}");
}
