//! Create a disposable, local-only Git origin and two worktrees. Never reuse a directory.
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
use vsctree_svn::{
    Action,
    git::{Comparison, Git, Operation, Stage},
};

fn command(root: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for (key, _) in env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    let output = cmd
        .args(args)
        .current_dir(root)
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}
fn identity(root: &Path) {
    for (key, value) in [
        ("user.name", "VSCTree Demo"),
        ("user.email", "demo@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        command(root, &["config", "--local", key, value]);
    }
}
fn player(speed: u8) -> Vec<u8> {
    format!("\u{feff}namespace Game;\r\n\r\npublic sealed class Player\r\n{{\r\n    // 每秒移动的距离\r\n    public int Speed {{ get; }} = {speed};\r\n\r\n    public int Move(int seconds)\r\n    {{\r\n        return Speed * seconds;\r\n    }}\r\n}}\r\n")
        .encode_utf16().flat_map(u16::to_le_bytes).collect()
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        env::args_os()
            .nth(1)
            .ok_or("Usage: git_lab NEW_DIRECTORY")?,
    );
    fs::create_dir(&dir)?;
    #[cfg(not(windows))]
    let dir = dir.canonicalize()?;
    #[cfg(windows)]
    let dir = std::path::absolute(dir)?;
    let origin = dir.join("origin.git");
    let a = dir.join("A");
    let b = dir.join("B");
    command(
        &dir,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    );
    let git = Git::detect(Default::default())?;
    let remote = origin.to_str().ok_or("Use a UTF-8 path")?;
    let operate = |root: &Path, op| git.operate(&git.scan(root)?.0, &op);
    let stage = |path: &str| operate(&a, Operation::Stage(path.into()));
    let commit = |root: &Path, names: &[&str], message: &str| {
        let wc = git.scan(root)?.0;
        let paths = names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let plan = git.plan(&wc, Action::Commit, &paths)?;
        git.apply(&wc, &plan, message)
    };
    git.create(Some(remote), &a)?;
    identity(&a);
    fs::create_dir(a.join("src"))?;
    fs::write(a.join("Player.cs"), player(4))?;
    fs::write(
        a.join("src/Logic.cs"),
        "public static class Logic { public const int Max = 8; }\n",
    )?;
    fs::write(a.join("data.bin"), [0, 1, 2, 3, 0, 5])?;
    fs::write(a.join("notes.txt"), "待办事项\n")?;
    let files = ["Player.cs", "src/Logic.cs", "data.bin", "notes.txt"];
    for file in files {
        stage(file)?;
    }
    commit(&a, &files, "添加玩家移动逻辑与测试数据")?;
    operate(&a, Operation::Push)?;
    git.create(Some(remote), &b)?;
    identity(&b);
    git.move_path(
        &git.scan(&a)?.0,
        Path::new("notes.txt"),
        Path::new("notes.md"),
    )?;
    commit(&a, &["notes.md"], "将开发笔记改为 Markdown")?;
    operate(&a, Operation::Push)?;
    operate(&b, Operation::Fetch)?;
    assert_eq!(git.scan(&b)?.0.git.unwrap().behind, 1);
    operate(&b, Operation::Pull)?;
    fs::write(b.join("Player.cs"), player(6))?;
    commit(&b, &["Player.cs"], "调整角色初始速度")?;
    operate(&b, Operation::Push)?;
    operate(&a, Operation::Pull)?;
    operate(&a, Operation::CreateBranch("feature/movement".into()))?;
    operate(&a, Operation::Switch("main".into()))?;
    fs::write(a.join("Player.cs"), player(9))?;
    fs::write(a.join("notes.md"), "待办事项\n- 校验移动距离\n")?;
    stage("notes.md")?;
    fs::write(
        a.join("src/Logic.cs"),
        "public static class Logic { public const int Max = 10; }\n",
    )?;
    stage("src/Logic.cs")?;
    fs::write(
        a.join("src/Logic.cs"),
        "public static class Logic { public const int Max = 12; }\n",
    )?;
    fs::write(a.join("data.bin"), [0, 2, 3, 4, 0, 6])?;
    fs::write(a.join("草稿.txt"), "这个文件尚未跟踪。\n")?;
    let (wc, snap) = git.scan(&a)?;
    assert_eq!(snap.entries.len(), 5);
    assert_eq!(
        snap.entries
            .iter()
            .find(|e| e.path == Path::new("src/Logic.cs"))
            .unwrap()
            .stage,
        Some(Stage::Partial)
    );
    assert!(git.scan(&b)?.1.entries.is_empty());
    let diff = git.diff(&wc, Path::new("Player.cs"), Comparison::Working, false)?;
    assert!(!diff.binary && diff.unified.contains("= 9;"));
    let history = git.history(&wc, Path::new("."), 0, 10)?;
    assert_eq!(history.len(), 3);
    for repo in [&origin, &a, &b] {
        command(repo, &["fsck", "--full"]);
        assert_eq!(command(repo, &["rev-parse", "HEAD"]), history[0].id);
        println!("{}  {}", history[0].id, repo.display());
    }
    println!("PASS • 3 commits, 2 local clones, 5 changes in A, clean B");
    Ok(())
}
