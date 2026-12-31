//! Drive the same egui controls as a desktop user, then check the repository with Git.
use super::*;
use vsctree_svn::git::Stage;

fn git(root: &Path, args: &[&str]) -> String {
    command(root, "git", args)
}
fn configure(root: &Path) {
    for (name, value) in [
        ("user.name", "VSCTree QA"),
        ("user.email", "qa@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(root, &["config", "--local", name, value]);
    }
}
fn drop_path(ui: &mut Window, path: PathBuf) {
    ui.draw(RawInput {
        dropped_files: vec![Arc::new(Folder(path))],
        ..Default::default()
    });
    ui.idle();
    assert!(!ui.app.failed, "{}", ui.app.notice);
}
fn visible(ui: &Window, text: &str) {
    assert!(
        ui.nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()).is_some_and(|s| s.contains(text))),
        "missing {text}: {}",
        ui.app.notice
    );
}
fn commit(ui: &mut Window, path: &Path, message: &str) {
    ui.click(Role::CheckBox, path.to_str().unwrap());
    ui.press("提交  1");
    ui.set_text(Role::MultilineTextInput, 0, message);
    ui.press("复核路径");
    assert!(
        matches!(&ui.app.dialog,Some(Dialog::Review{plan,..}) if plan.targets == [path]),
        "{}",
        ui.app.notice
    );
    ui.press("确认提交");
    assert!(ui.app.git_commit.is_some(), "{}", ui.app.notice);
}
#[test]
fn git_stage_select_commit_history_and_svn_switch() {
    let mut ui = Window::new(true);
    let root = ui.app.platform.home.join("development");
    fs::create_dir_all(root.join("src")).unwrap();
    git(&root, &["init", "-q", "--initial-branch=main"]);
    configure(&root);
    // Git reports repository-relative paths with '/' on every platform.
    let source = Path::new("src/Player.cs");
    fs::write(root.join(source), "class Original {}\n").unwrap();
    fs::write(root.join("other.txt"), "base\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "Initial"]);
    fs::write(root.join(source), "class Index {}\n").unwrap();
    git(&root, &["add", "src/Player.cs"]);
    fs::write(root.join(source), "class Working {}\n").unwrap();
    fs::write(root.join("other.txt"), "keep\n").unwrap();
    drop_path(&mut ui, root.join("src"));
    assert_eq!(ui.app.ws.as_ref().unwrap().wc.root, root);
    ui.press("Player.cs");
    visible(&ui, "部分暂存");
    visible(&ui, "HEAD");
    visible(&ui, "+ class Working");
    assert!(
        ui.element(Role::CheckBox, source.to_str().unwrap())
            .1
            .is_disabled()
    );
    for (mode, old, new) in [
        ("已暂存差异", "Original", "Index"),
        ("未暂存差异", "Index", "Working"),
        ("全部改动", "Original", "Working"),
    ] {
        ui.press(mode);
        visible(&ui, &format!("- class {old}"));
        visible(&ui, &format!("+ class {new}"));
    }
    ui.press("取消暂存…");
    ui.press("确认取消暂存");
    assert!(git(&root, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(fs::read(root.join(source)).unwrap(), b"class Working {}\n");
    ui.press("other.txt");
    ui.press("暂存文件…");
    ui.press("确认暂存");
    assert_eq!(git(&root, &["show", ":other.txt"]), "keep\n");
    commit(&mut ui, source, "只改 Player");
    let head = git(&root, &["rev-parse", "HEAD"]);
    assert_eq!(ui.app.git_commit.as_deref(), Some(head.trim()));
    assert_eq!(git(&root, &["show", "HEAD:other.txt"]), "base\n");
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        "other.txt\n"
    );
    ui.press("提交历史");
    ui.press(&head[..10]);
    ui.press("修改    src/Player.cs");
    assert!(matches!(&ui.app.history.diff, Some((title,..)) if title.contains(&head[..10])));
    visible(&ui, "+ class Working");
    let svn = ui.open_changes();
    assert!(ui.app.git().is_none());
    ui.element(Role::Button, "更新");
    drop_path(&mut ui, root);
    assert!(ui.app.git().is_some());
    assert_eq!(
        ui.app.ws.as_ref().unwrap().snapshot.entries[0].stage,
        Some(Stage::Staged)
    );
    assert_eq!(fs::read(svn.join("src/a.txt")).unwrap(), b"change A\n");
}
#[test]
fn git_init_branch_clone_and_pull() {
    let mut ui = Window::new(false);
    let root = ui.app.platform.home.join("repo");
    ui.click(Role::Link, "新建 Git 仓库");
    ui.set_text(Role::TextInput, 0, root.to_str().unwrap());
    ui.press("创建仓库");
    assert!(
        ui.app.git().is_some_and(|g| g.head.is_none()),
        "{}",
        ui.app.notice
    );
    ui.press("Git 操作");
    ui.press("提交身份");
    ui.set_text(Role::TextInput, 0, "VSCTree User");
    ui.set_text(Role::TextInput, 1, "user@example.invalid");
    ui.press("保存到当前仓库");
    assert_eq!(
        git(&root, &["config", "--local", "user.email"]),
        "user@example.invalid\n"
    );
    git(&root, &["config", "--local", "commit.gpgsign", "false"]);
    fs::write(root.join("new.txt"), "initial\n").unwrap();
    ui.press("刷新");
    ui.press("暂存文件…");
    ui.press("确认暂存");
    commit(&mut ui, Path::new("new.txt"), "初始化仓库");
    ui.press("Git 操作");
    ui.press("管理分支");
    ui.set_text(Role::TextInput, 0, "dev");
    ui.press("创建并切换");
    assert_eq!(git(&root, &["branch", "--show-current"]), "dev\n");
    ui.press("Git 操作");
    ui.press("管理分支");
    ui.press("切换");
    assert_eq!(git(&root, &["branch", "--show-current"]), "main\n");
    let clone = ui.app.platform.home.join("clone");
    ui.press("克隆 Git 仓库");
    ui.set_text(Role::TextInput, 0, root.to_str().unwrap());
    ui.set_text(Role::TextInput, 1, clone.to_str().unwrap());
    ui.press("开始克隆");
    assert_eq!(
        ui.app.ws.as_ref().unwrap().wc.root,
        clone,
        "{}",
        ui.app.notice
    );
    fs::write(root.join("new.txt"), "next\n").unwrap();
    git(&root, &["commit", "-qam", "next"]);
    ui.press("Git 操作");
    ui.press("获取远端");
    ui.press("获取");
    assert_eq!(ui.app.git().unwrap().behind, 1, "{}", ui.app.notice);
    ui.press("Git 操作");
    ui.press("拉取");
    ui.press("确认拉取");
    // A fresh clone honors the machine's core.autocrlf setting.
    assert_eq!(
        git(&clone, &["rev-parse", "HEAD"]),
        git(&root, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        fs::read_to_string(clone.join("new.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "next\n"
    );
}

#[test]
fn git_review_conflict_and_confirm_push_to_local_origin() {
    let mut ui = Window::new(false);
    ui.press("English");
    let home = ui.app.platform.home.clone();
    let origin = home.join("origin.git");
    git(
        &home,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    );
    git(&home, &["init", "--initial-branch=main", "work"]);
    let root = home.join("work");
    configure(&root);
    git(
        &root,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let file = root.join("text.txt");
    fs::write(&file, "base\n").unwrap();
    git(&root, &["add", "text.txt"]);
    git(&root, &["commit", "-qm", "seed"]);
    git(&root, &["switch", "-qc", "topic"]);
    fs::write(&file, "incoming\n").unwrap();
    git(&root, &["commit", "-qam", "incoming"]);
    git(&root, &["switch", "-q", "main"]);
    fs::write(&file, "ours\n").unwrap();
    git(&root, &["commit", "-qam", "ours"]);
    let before = git(&root, &["rev-parse", "HEAD"]);
    let merge = std::process::Command::new(tool("git"))
        .current_dir(&root)
        .args(["merge", "--no-edit", "topic"])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let conflict = fs::read(&file).unwrap();
    drop_path(&mut ui, root.clone());
    ui.press("Use incoming");
    ui.click(Role::CheckBox, "I reviewed");
    ui.press("Review and resolve");
    ui.press("Cancel");
    assert_eq!(conflict, fs::read(&file).unwrap());
    ui.press("Review and resolve");
    ui.press("Save and resolve");
    assert_eq!(git(&root, &["show", ":text.txt"]), "incoming\n");
    assert_eq!(before, git(&root, &["rev-parse", "HEAD"]));
    ui.click(Role::CheckBox, "text.txt");
    ui.press("Commit  1");
    ui.set_text(Role::MultilineTextInput, 0, "Merge topic");
    ui.press("Review paths");
    ui.press("Commit");
    let head = git(&root, &["rev-parse", "HEAD"]);
    assert_ne!(before, head, "{}", ui.app.notice);
    assert_eq!(
        git(&root, &["rev-list", "--parents", "-1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
    for label in ["Cancel", "Push"] {
        ui.press("Git");
        ui.press("Push current branch");
        visible(&ui, origin.to_str().unwrap());
        assert!(git(&origin, &["branch", "--list"]).is_empty());
        ui.press(label);
    }
    assert_eq!(git(&origin, &["rev-parse", "main"]), head);
    assert_eq!(git(&origin, &["branch", "--list"]).trim(), "* main");
}
