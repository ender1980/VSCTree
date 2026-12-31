//! Build a reusable two-developer lab. Never reuse or clean an existing directory.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use vsctree_svn::{Action, ErrorKind, Resolution, Svn, WorkingCopy};

fn tool(name: &str) -> PathBuf {
    if let Some(exe) = env::var_os(format!("VSCTREE_TEST_{}", name.to_uppercase())) {
        return fs::canonicalize(exe).unwrap();
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|d| d.is_absolute())
        .map(|d| d.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("Missing {name} on PATH"))
}

fn command(root: &Path, name: &str, args: &[&str]) -> String {
    let mut cmd = Command::new(tool(name));
    cmd.current_dir(root)
        .env("HOME", root)
        .env("LANG", "en_US.UTF-8")
        .arg(args[0]);
    if name == "svn" {
        cmd.args(["--non-interactive", "--no-auth-cache", "--config-dir"])
            .arg(root.join("config"));
    }
    let output = cmd.args(&args[1..]).output().unwrap();
    assert!(
        output.status.success(),
        "{name} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(PathBuf::from).collect()
}

fn commit(s: &Svn, w: &WorkingCopy, names: &[&str], note: &str, revision: u64) {
    let plan = s.plan(w, Action::Commit, &paths(names)).unwrap();
    let result = s.commit(w, &plan, note).unwrap();
    assert_eq!(result.revision, revision);
    assert_eq!(result.warning, None);
    println!("r{revision}  {note}");
}

fn utf16(value: u8) -> Vec<u8> {
    format!("\u{feff}// 移动速度\r\nclass Player {{ int speed = {value}; }}\r\n")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env::args_os().nth(1).ok_or("Pass a new lab directory")?);
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.ancestors().any(|p| p.join(".svn").exists()) {
        return Err("Choose a directory outside any working copy".into());
    }
    for name in ["svnadmin", "svnlook", "svn"] {
        tool(name);
    }
    if let Err(e) = fs::create_dir(&root) {
        if e.kind() == io::ErrorKind::AlreadyExists {
            return Err("Destination exists. No files changed. Choose a new lab directory.".into());
        }
        return Err(e.into());
    }
    let root = env::current_dir()?.join(root);
    command(&root, "svnadmin", &["create", "repository"]);
    let url = url::Url::from_directory_path(root.join("repository"))
        .map_err(|_| "Invalid local URL")?
        .join("trunk")?;
    println!("URL  {url}");
    command(
        &root,
        "svn",
        &["mkdir", "-m", "Create trunk", "--", url.as_str()],
    );
    let s = Svn::new(tool("svn"), root.join("private"));
    println!("SVN {}", s.version()?);
    let a = s.checkout(url.as_str(), &root.join("A"), None)?;
    let old = "src/Old name@1.cs";
    let new = "src/Controller.cs";
    let player = "Player.cs";
    let script = "src/Logic.cs";
    let notes = "notes.txt";
    let gbk = "src/Legacy.cs";
    let image = "data.bin";
    let initial = [
        "src",
        script,
        player,
        old,
        gbk,
        notes,
        image,
        "retired",
        "retired/sub",
        "retired/sub/item",
    ];
    fs::create_dir(a.root.join("src"))?;
    fs::create_dir_all(a.root.join("retired/sub"))?;
    fs::write(a.root.join(script), "class Logic { int limit = 1; }\n")?;
    fs::write(a.root.join(player), utf16(1))?;
    fs::write(a.root.join(old), "class Controller {}\n")?;
    fs::write(a.root.join(gbk), b"// \xd6\xd0\xce\xc4\nclass Legacy {}\n")?;
    fs::write(a.root.join(notes), "release 1\n")?;
    fs::write(a.root.join(image), b"\x00\x01\x02\x03")?;
    fs::write(a.root.join("retired/sub/item"), "previous\n")?;
    s.add(&a, &paths(&initial))?;
    commit(&s, &a, &initial, "加入 C#、中文、二进制和目录样例", 2);
    let b = s.checkout(url.as_str(), &root.join("B"), None)?;
    assert_eq!(a.uuid, b.uuid);
    assert_eq!(s.open(&a.root.join("src"))?.root, a.root);
    fs::write(a.root.join(notes), "release 2\n")?;
    fs::write(a.root.join(script), "class Logic { int limit = 2; }\n")?;
    commit(&s, &a, &[notes], "只提交说明文件", 3);
    assert_eq!(
        command(&root, "svnlook", &["changed", "-r", "3", "repository"]).trim(),
        "U   trunk/notes.txt"
    );
    assert_eq!(
        command(
            &root,
            "svnlook",
            &["cat", "-r", "3", "repository", "trunk/src/Logic.cs"]
        ),
        "class Logic { int limit = 1; }\n"
    );
    fs::write(b.root.join(script), "class Logic { int limit = 3; }\n")?;
    commit(&s, &b, &[script], "B 修改同一行", 4);
    let stale = s.plan(&a, Action::Commit, &paths(&[script]))?;
    assert_eq!(
        s.commit(&a, &stale, "过期提交必须失败").unwrap_err().kind,
        ErrorKind::OutOfDate
    );
    let snap = s.update(&a)?;
    assert_eq!(snap.conflicts.len(), 1);
    let m = s.merge(&a, Path::new(script))?;
    assert!(m.local.contains("= 2") && m.incoming.contains("= 3") && m.base.contains("= 1"));
    assert!(
        s.resolve(&a, &m, Resolution::Text(m.working.clone()))
            .is_err()
    );
    s.resolve(
        &a,
        &m,
        Resolution::Text("class Logic { int limit = 5; }\n".into()),
    )?;
    assert_eq!(
        command(&root, "svnlook", &["youngest", "repository"]).trim(),
        "4"
    );
    commit(&s, &a, &[script], "A 完成三方合并后单独提交", 5);
    s.move_path(&a, Path::new(old), Path::new(new))?;
    assert_eq!(s.plan(&a, Action::Commit, &paths(&[new]))?.targets.len(), 2);
    commit(&s, &a, &[new], "重命名并保留来源", 6);
    let copy = command(
        &root,
        "svnlook",
        &["changed", "--copy-info", "-r", "6", "repository"],
    );
    assert!(
        copy.contains("trunk/src/Old name@1.cs")
            && copy.contains("trunk/src/Controller.cs")
            && copy.contains("(from ")
    );
    for undo in [true, false] {
        let del = s.plan(&a, Action::Delete, &paths(&["retired"]))?;
        assert_eq!(del.impacts.len(), 3);
        s.delete(&a, &del)?;
        if undo {
            s.revert(&a, &s.plan(&a, Action::Revert, &paths(&["retired"]))?)?;
            assert_eq!(fs::read(a.root.join("retired/sub/item"))?, b"previous\n");
        }
    }
    commit(&s, &a, &["retired"], "删除已复核的目录树", 7);
    for wc in [&a, &b] {
        assert!(s.update(wc)?.entries.is_empty());
        assert_eq!(s.log(wc, Path::new("."), None, 100)?.len(), 7);
        assert_eq!(
            fs::read(wc.root.join(script))?,
            b"class Logic { int limit = 5; }\n"
        );
    }
    command(&root, "svnadmin", &["verify", "--quiet", "repository"]);
    fs::write(a.root.join(player), utf16(2))?;
    fs::write(
        a.root.join(gbk),
        b"// \xd6\xd0\xce\xc4\nclass Legacy { int level = 2; }\n",
    )?;
    fs::write(a.root.join(script), "class Logic { int limit = 8; }\n")?;
    fs::write(a.root.join(image), b"\x00\x01\x02\x03\x04")?;
    fs::write(a.root.join("scratch.cs"), "class Scratch {}\n")?;
    assert!(
        s.diff(&a, Path::new(player))?
            .unified
            .contains("+class Player")
    );
    assert!(s.diff(&a, Path::new(gbk))?.unified.contains("中文"));
    assert!(s.diff(&a, Path::new(image))?.binary);
    assert_eq!(s.status(&a)?.entries.len(), 5);
    assert!(s.status(&b)?.entries.is_empty());
    println!(
        "Verified r1–r7. A has five demo changes. B is clean.\n{}",
        root.display()
    );
    Ok(())
}
