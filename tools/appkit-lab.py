"""Drive the separately linked AppKit test window against disposable working copies."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = Path(sys.argv[1]).resolve(strict=True)
SVN = Path(os.environ["VSCTREE_TEST_SVN"]).resolve(strict=True)
LOOK = Path(os.environ["VSCTREE_TEST_SVNLOOK"]).resolve(strict=True)
DEMO = ROOT / "demo"
REPO = DEMO / "repository"
APP = ROOT / "安装 测试.app/Contents"
MAIN = APP / "MacOS/vsctree"
HELPERS = APP / "Helpers"
CERT = APP / "Resources/cert.pem"
EMPTY = ROOT / "empty"


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def isolated(home):
    return dict(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(home),
                LANG="en_US.UTF-8", PATH=str(EMPTY), VSCTREE_HOME=str(home / "settings"))


def run(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, timeout=20,
                          env=isolated(ROOT), cwd=ROOT).stdout


def look(cmd, *args):
    return run(LOOK, cmd, REPO, *args)


def svn(cmd, *args):
    return run(HELPERS / "svn", cmd, "--non-interactive", "--no-auth-cache",
               "--config-dir", ROOT / "cli", "--", *args)


def inspect(dest, uuid, url, rev):
    info = ET.fromstring(
        run(HELPERS / "svn", "info", "--xml", "--config-dir", ROOT / "cli", "--", dest))
    require(info.findtext("entry/repository/uuid") == uuid and info.findtext("entry/url") == url,
            "Unexpected working copy identity")
    require(info.findtext("entry/wc-info/wc-format") == "31" and
            info.findtext("entry/wc-info/store-pristine") == "yes", "Missing format 31 or pristines")
    require(info.find("entry").get("revision") == str(rev), "Unexpected checked out revision")
    require(b"0 changes, 0 conflicts" in run(MAIN, "--status", dest), "Dirty working copy")


def window(mode, *, path=None, url=None, dest=None, source=None, secret=b"", english=False, zoom=1.0, fail=False):
    home = ROOT / mode
    settings = home / "settings"
    settings.mkdir(parents=True)
    (settings / "appkit-lab").touch()
    prefs = settings / "settings.json"
    if english or zoom != 1:
        prefs.write_text(json.dumps(dict(english=english, zoom=zoom)))
    env = isolated(home)
    env.update(VSCTREE_MAC_LAB=mode, LAB_ENGLISH=str(int(english)))
    if url:
        env.update(LAB_URL=url, LAB_DEST=str(dest))
    if source:
        for folder in (source, dest):
            require(folder.is_dir() and ROOT in folder.resolve(strict=True).parents, "Invalid picker fixture")
        env["LAB_SOURCE"] = str(source)
    args = [MAIN, path] if path else [MAIN]
    result = subprocess.run(args, cwd=home, env=env, input=secret, capture_output=True, timeout=40)
    if secret:
        require(secret not in result.stdout + result.stderr, "Credential in test output")
        for item in home.rglob("*"):
            if item.is_file() and not item.is_symlink():
                require(secret not in item.read_bytes(), "Credential persisted under test HOME")
    # Never relay arbitrary app diagnostics or input values.
    for line in result.stderr.splitlines():
        if line.startswith((b"AppKit check failed:", b"AppKit timeout in ")):
            print(line.decode(), file=sys.stderr)
    require(result.returncode == 0 and f"APPKIT PASS {mode}".encode() in result.stdout.splitlines(),
            f"{mode} window failed ({result.returncode})")
    state = json.loads(prefs.read_text()) if prefs.exists() else {}
    recent = [] if fail else [str(dest or path)]
    require(state.get("recent", []) == recent, "Unexpected recent working copies")
    require(not list(settings.glob("*.pending")), "Unexpected incomplete write")
    print(f"PASS {mode} {'EN' if english else 'ZH'} {zoom:.0%}", flush=True)


def local():
    # Use the disposable repository at HEAD to test both new and occupied paths.
    url = REPO.as_uri() + "/trunk"
    raw = url.replace("file:", "FiLe:", 1)
    target = ROOT / "本地 检出"
    window("file", url=raw, dest=target)
    inspect(target, look("uuid").decode().strip(), url, 7)
    for item in ("Player.cs", "src/Legacy.cs", "src/Logic.cs", "notes.txt", "data.bin"):
        require((target / item).read_bytes() == (DEMO / "B" / item).read_bytes(), "Checkout changed bytes")
    occupied = ROOT / "已有内容"
    occupied.mkdir()
    sentinel = occupied / "保留.cs"
    sentinel.write_bytes(b"class User {}")
    window("file-existing", url=raw, dest=occupied, english=True, zoom=2, fail=True)
    require(list(occupied.iterdir()) == [sentinel] and sentinel.read_bytes() == b"class User {}",
            "Nonempty destination changed")
    a, b = DEMO / "A", DEMO / "B"
    window("picker", fail=True)
    require(look("youngest").strip() == b"7" and b"5 changes, 0 conflicts" in run(MAIN, "--status", a),
            "Cancelling the folder picker changed the fixture")
    window("picker-open", source=a / "src", dest=a)
    root_copy = ROOT / "空目录 和中文"
    root_copy.mkdir()
    window("file-picker", source=REPO, url=REPO.as_uri() + "/", dest=root_copy)
    inspect(root_copy, look("uuid").decode().strip(), REPO.as_uri(), 7)
    require((root_copy / "trunk/Player.cs").read_bytes() == (b / "Player.cs").read_bytes(),
            "Local folder checkout changed C# bytes")
    require(look("youngest").strip() == b"7" and b"5 changes, 0 conflicts" in run(MAIN, "--status", a),
            "Unexpected changes after opening folders")
    edits = {p: (a / p).read_bytes() for p in ("src/Legacy.cs", "src/Logic.cs", "scratch.cs", "data.bin")}
    require(svn("propget", "svn:mime-type", a / "Player.cs").strip() == b"application/octet-stream",
            "Expected the C# binary MIME fixture")
    player = (a / "Player.cs").read_bytes()
    window("tree", path=a)
    require(look("youngest").strip() == b"7" and b"5 changes, 0 conflicts" in run(MAIN, "--status", a)
            and all((a / p).read_bytes() == data for p, data in edits.items())
            and (a / "Player.cs").read_bytes() == player, "Tree preview or cancelled review changed files")
    require("speed = 2" in player.decode("utf-16") and "speed = 1" in
            (b / "Player.cs").read_bytes().decode("utf-16"), "C# fixture is not divergent")
    window("commit", path=a / "src", dest=a)
    require(look("youngest").strip() == b"8" and look("log").decode().strip() == "中" and
            look("changed").strip() == b"U   trunk/Player.cs" and look("cat", "trunk/Player.cs") == player,
            "Commit revision, message, contents or scope mismatch")
    require(all((a / p).read_bytes() == data for p, data in edits.items()), "Excluded edit changed")
    require(b"4 changes, 0 conflicts" in run(MAIN, "--status", a), "Expected four remaining edits")
    window("update", path=b)
    inspect(b, look("uuid").decode().strip(), url, 8)
    require((b / "Player.cs").read_bytes() == player and look("youngest").strip() == b"8",
            "Update missed the committed file")
    print("PASS r7 to r8, UTF-16 C# only, Chinese log, four excluded edits intact, B clean")
    keyboard_commit(b)
    merge(a, b)


def keyboard_commit(b):
    notes = b / "notes.txt"
    logic = b / "src/Logic.cs"
    notes.write_bytes(b"keyboard edit\n")
    logic.write_bytes(b"class Logic { int limit = 12; }\n")
    window("keyboard", path=b)
    require(look("youngest").strip() == b"9" and look("log").strip() == b"k" and
            look("changed").strip() == b"U   trunk/notes.txt" and
            look("cat", "trunk/notes.txt") == notes.read_bytes() == b"keyboard edit\n",
            "Unexpected keyboard commit scope, log or content")
    require(logic.read_bytes() == b"class Logic { int limit = 12; }\n" and
            look("cat", "trunk/src/Logic.cs") == b"class Logic { int limit = 5; }\n" and
            b"1 changes, 0 conflicts" in run(MAIN, "--status", b), "Unselected change lost")
    print("PASS r8 to r9, keyboard-only review and commit, second file excluded")


def merge(a, b):
    excluded = {p: (a / p).read_bytes() for p in ("Player.cs", "scratch.cs", "data.bin", "src/Legacy.cs")}
    run(HELPERS / "svn", "commit", "--config-dir", ROOT / "cli", "-m", "incoming", b / "src/Logic.cs")
    require(look("youngest").strip() == b"10" and look("changed").strip() == b"U   trunk/src/Logic.cs",
            "Missing incoming change")
    window("conflict", path=a)
    require(look("youngest").strip() == b"10" and
            look("cat", "trunk/src/Logic.cs") == b"class Logic { int limit = 12; }\n" and
            (a / "src/Logic.cs").read_bytes() == b"class Logic { int limit = 10; }\n",
            "Wrong local or repository merge result")
    require((a / "notes.txt").read_bytes() == b"keyboard edit\n" and
            all((a / p).read_bytes() == data for p, data in excluded.items()), "Unexpected collateral edit")
    require(b"4 changes, 0 conflicts" in run(MAIN, "--status", a) and
            not list((a / "src").glob("Logic.cs.*")), "Merge helpers left after resolving")
    print("PASS r10, three-way conflict, review cancelled then confirmed, local merge only")
    files = {p.relative_to(a) for p in a.rglob("*") if ".svn" not in p.parts}
    window("revert", path=a)
    require(look("youngest").strip() == b"10" and
            (a / "src/Logic.cs").read_bytes() == look("cat", "trunk/src/Logic.cs") and
            (a / "notes.txt").read_bytes() == b"keyboard edit\n" and
            all((a / p).read_bytes() == data for p, data in excluded.items()) and
            b"3 changes, 0 conflicts" in run(MAIN, "--status", a) and
            files == {p.relative_to(a) for p in a.rglob("*") if ".svn" not in p.parts},
            "Unexpected revert scope or extra files")
    print("PASS r10, menu revert, both cancellations, explicit confirmation, unrelated files intact")


def https():
    root = ROOT / "dav"
    root.mkdir()
    env = isolated(root)
    env.update(PATH="/usr/bin:/bin", VSCTREE_DAV_SERVER=os.environ["VSCTREE_DAV_SERVER"],
               VSCTREE_DAV_SVN_BIN=os.environ["VSCTREE_DAV_SVN_BIN"])
    script = Path(__file__).resolve().parent / "https/server.py"
    with subprocess.Popen([sys.executable, "-I", "-B", script], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as server:
        try:
            port, _, _, expired, uuid, secret = server.stdout.readline().split()
            shutil.copyfile(root / "ca.pem", CERT)
            url = f"https://127.0.0.1:{int(port)}/svn"
            dest = ROOT / "网络 检出"
            window("https", url=url.replace("https:", "HTTPS:") + "/", dest=dest, secret=secret)
            inspect(dest, uuid.decode(), url, 1)
            for name in ("测试.txt", "Player.cs"):
                require((dest / name).read_bytes() == (root / "seed" / name).read_bytes(),
                        "HTTPS file content changed")
            rejected = ROOT / "拒绝过期证书"
            window("expired", url=f"https://127.0.0.1:{int(expired)}/svn", dest=rejected,
                   secret=secret, english=True, zoom=2, fail=True)
            require(not rejected.exists() or not list(rejected.iterdir()), "Expired certificate was accepted")
        finally:
            server.stdin.close()
            server.wait(timeout=10)
        require(server.returncode == 0, "Fixture did not shut down cleanly")
    print("PASS HTTPS identity, pristine files, expired certificate rejection and credential checks")


def main():
    for folder in (MAIN.parent, HELPERS, CERT.parent, EMPTY):
        folder.mkdir(parents=True)
    shutil.copy2(Path(sys.argv[2]), MAIN)
    for name in ("svn", "svnversion"):
        shutil.copy2(SVN.with_name(name), HELPERS / name)
    require(run(MAIN, "--probe").decode().strip().endswith(str(HELPERS / "svn")), "Wrong SVN helper")
    local()
    if os.environ.get("VSCTREE_DAV_SERVER"):
        https()
    else:
        print("SKIP HTTPS (set VSCTREE_DAV_SERVER and VSCTREE_DAV_SVN_BIN)")


if __name__ == "__main__":
    main()
