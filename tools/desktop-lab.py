"""Native window and interruption tests (ui-smoke), or macOS packaged status checks."""
import argparse
from contextlib import contextmanager
import json
import math
import os
from pathlib import Path
import select
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


def svn(root, *args, admin=False, timeout=240):
    name = "svnadmin" if admin else "svn"
    exe = os.environ.get("VSCTREE_TEST_" + name.upper()) or shutil.which(name)
    return subprocess.check_output([exe, args[0], "--config-dir", root / "config", *args[1:]],
                                   env={"HOME": str(root), "LC_ALL": "en_US.UTF-8"},
                                   cwd=root, timeout=timeout)


def launch(binary, root, mode):
    env = dict(HOME=str(root), PATH="/usr/bin:/bin", VSCTREE_HOME=str(root / "settings"),
               VSCTREE_SVN=os.environ.get("VSCTREE_TEST_SVN") or shutil.which("svn"),
               VSCTREE_PROBE=mode, LC_ALL="en_US.UTF-8")
    return subprocess.Popen([binary, root / "wc"], cwd=root, env=env, stdout=subprocess.PIPE,
                            text=True, start_new_session=True)


def finish(proc, timeout=30):
    try:
        output = proc.communicate(timeout=timeout)[0]
    except subprocess.TimeoutExpired:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
        raise
    if proc.returncode:
        raise RuntimeError(f"Window exited with {proc.returncode}, output {output}")
    return output.strip()


def create(root):
    svn(root, "create", "repo", admin=True)
    svn(root, "checkout", (root / "repo").as_uri(), "wc", "--compatible-version", "1.8",
        "--store-pristine", "yes")
    (root / "settings").mkdir()
    (root / "settings" / "desktop-lab").touch()


def verify_resumed(root, report, injected):
    """Only the disposable fixture's expected incoming additions may collide."""
    if not __debug__:
        raise RuntimeError("Run the recovery test with assertions enabled")

    def changes():
        entries = ET.fromstring(svn(root, "status", "--xml", "wc")).findall("target/entry")
        return {Path(e.get("path")): e.find("wc-status") for e in entries}

    local = Path("wc/Local.cs")
    status = changes()
    assert status[local].get("item") == "modified" and not status[local].get("tree-conflicted")
    collisions = set(status) - {local}
    assert len(collisions) == len(report) and collisions == {Path("wc") / path for path in report}, status
    if injected:
        assert injected in collisions, "The simulated interruption did not produce a tree conflict"
    for path in sorted(collisions):
        assert path.parent == Path("wc/incoming") and path.name in {f"{i:04}.txt" for i in range(1200)}
        node = status[path]
        assert node.get("tree-conflicted") == "true" and node.get("item") == "deleted"
        info = ET.fromstring(svn(root, "info", "--xml", path)).find("entry/tree-conflict")
        assert (info.get("reason"), info.get("action"), info.get("operation")) == ("unversioned", "add", "update")
        # Simulate a reviewed, external repair only in this new temporary WC.
        # Neither resolve nor revert belongs in the application's recovery code.
        original = (root / "incoming" / path.name).read_bytes()
        assert not (root / path).is_symlink() and (root / path).read_bytes() == original
        assert svn(root, "cat", "-r", "2", (root / "repo/incoming" / path.name).as_uri()) == original
        svn(root, "resolve", "--accept", "working", "--", path)
        remaining = changes()[path]
        assert remaining.get("item") == "deleted" and not remaining.get("tree-conflicted")
        assert (root / path).read_bytes() == original
        svn(root, "revert", "--depth", "empty", "--", path)
        assert (root / path).read_bytes() == original
        print(f"Confirmed tree conflict {path}, compared repository and disk, repaired fixture only", flush=True)
    final = changes()
    assert set(final) == {local} and final[local].get("item") == "modified", final
    assert (root / local).read_bytes() == b"class Edited {}\n"


def interrupt(binary, root, collision=False):
    create(root)
    local = root / "wc" / "Local.cs"
    local.write_text("class One {}\n")
    svn(root, "add", local)
    svn(root, "commit", "-m", "base", local)
    local.write_text("class Edited {}\n")
    source = root / "incoming"
    source.mkdir()
    for i in range(1200):
        (source / f"{i:04}.txt").write_text(f"{i:04}\n" * 800)
    svn(root, "import", "-q", "-m", "more files", source, (root / "repo").as_uri() + "/incoming")
    incoming = root / "wc" / "incoming"
    child = launch(binary, root, "interrupt")
    start = time.monotonic()
    try:
        while not (incoming.is_dir() and any(incoming.glob("*.txt"))):
            if child.poll() is not None or time.monotonic() - start > 30:
                raise RuntimeError("Did not observe an in-progress update")
            time.sleep(0.002)
    finally:
        if child.poll() is None:
            # The process group contains only the native window and its own helper.
            os.killpg(child.pid, signal.SIGKILL)
        child.wait()
    count = len(list(incoming.glob("*.txt")))
    assert 0 < count < 1200 and child.returncode == -signal.SIGKILL
    stamps = list((root / "settings").glob("*.pending"))
    assert len(stamps) == 1 and stamps[0].read_bytes() == b"update"
    report = finish(launch(binary, root, "inspect"))
    print(f"Desktop killed after {count}/1200, restarted: {report}", flush=True)
    assert report == "read-only recovery" and stamps[0].exists()
    assert local.read_text() == "class Edited {}\n"
    # Manual action outside the app, only on the test's own orphaned lock.
    if b'wc-locked="true"' in svn(root, "status", "--xml", "wc"):
        svn(root, "cleanup", "wc")
    # An interrupted update can leave the new file on disk before SVN has
    # recorded it in the WC database. Reproduce that state deterministically.
    injected = None
    if collision:
        injected = next(Path("wc/incoming") / p.name for p in sorted(source.iterdir(), reverse=True)
                        if not (incoming / p.name).exists())
        with (root / injected).open("xb") as file:
            file.write((source / injected.name).read_bytes())
    report = json.loads(finish(launch(binary, root, "recover")))
    assert not stamps[0].exists()
    assert local.read_text() == "class Edited {}\n"
    assert len(list(incoming.glob("*.txt"))) == 1200
    for path in source.iterdir():
        assert path.read_bytes() == (incoming / path.name).read_bytes()
    verify_resumed(root, report, injected)
    print("Verified 1200/1200 files and retained the uncommitted edit", flush=True)


def seed_large(root):
    create(root)
    wc = root / "wc"
    original = b"a" * 4095 + b"\n"
    for d in range(1000):
        parent = wc / f"group-{d:04}"
        parent.mkdir()
        for n in range(99):
            (parent / f"{n:02}.txt").write_bytes(original)
    svn(root, "add", "--quiet", "--force", "wc")
    # Setting up 100k paths may take several minutes on a busy disk. This
    # one-time import is outside the timed scans and native window samples.
    svn(root, "commit", "-q", "-m", "initial", "wc", timeout=900)
    for d in range(1000):
        for n in range(5):
            (wc / f"group-{d:04}/{n:02}.txt").write_bytes(b"b" * 4095 + b"\n")
    print("100000 versioned paths, 5000 edits", flush=True)


def benchmark(binary, root, runs):
    seed_large(root)
    measure(binary, root, runs)


def measure(binary, root, runs):
    samples = []
    for i in range(runs):
        before = time.monotonic()
        process = launch(binary, root, "measure")
        try:
            if not select.select([process.stdout], [], [], 15)[0]:
                raise RuntimeError("No window response")
            line = process.stdout.readline().strip()
            first = 1000 * (time.monotonic() - before)
            if line != "frame":
                raise RuntimeError("Missing first frame")
            rss = []
            while not select.select([process.stdout], [], [], 0.025)[0]:
                if time.monotonic() - before > 45:
                    raise RuntimeError("Refresh timed out")
                sample = subprocess.run(["/bin/ps", "-o", "rss=", "-p", str(process.pid)],
                                        stdout=subprocess.PIPE, text=True, timeout=3).stdout.strip()
                if sample:
                    rss.append(int(sample) / 1024)
            line = process.stdout.readline().strip()
            finish(process)
            result = json.loads(line)
            result["first_ms"] = first
            result["peak_sample_mib"] = max(rss)
            result["settled_mib"] = statistics.median(rss[-5:])
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
        print(i + 1, json.dumps(result), flush=True)
        samples.append(result)
    summarize(samples)


def summarize(samples):
    for key in samples[0]:
        values = sorted(row[key] for row in samples)
        print(f"{key}: median {statistics.median(values):.2f}, "
              f"p95 {values[math.ceil(.95*len(samples))-1]:.2f}, max {max(values):.2f}")


@contextmanager
def mounted(image, volume):
    """A new volume mount discards the previous mount's filesystem state.

    The host can still cache the underlying image. Never purge global caches.
    """
    hdi = "/usr/bin/hdiutil"
    subprocess.run([hdi, "attach", "-nobrowse", "-noautoopen", "-quiet",
                    "-mountpoint", volume, image], check=True, timeout=120)
    try:
        if volume.stat().st_dev == image.stat().st_dev:
            raise RuntimeError("Missing isolated mount")
        yield
    finally:
        subprocess.run([hdi, "detach", "-quiet", volume], check=True, timeout=120)


def status_benchmark(binary, root, runs):
    """Compare first and second scans of exactly the same 100k paths per mount."""
    if sys.platform != "darwin" or not binary.parent.match("Contents/MacOS"):
        raise ValueError("Use a macOS app's Contents/MacOS/vsctree for status checks")
    helper = binary.parent.parent / "Helpers/svn"
    image, volume = root / "fixture.dmg", root / "volume"
    (root / "empty").mkdir()
    env = dict(HOME=str(root), CFFIXED_USER_HOME=str(root), PATH=str(root / "empty"),
               LC_ALL="en_US.UTF-8", VSCTREE_HOME=str(root / "app-settings"))
    if not subprocess.check_output([binary, "--probe"], env=env, timeout=15).decode().strip().endswith(str(helper)):
        raise RuntimeError("Wrong SVN helper")
    os.environ["VSCTREE_TEST_SVN"] = str(helper)
    # Keep the slow FSFS commit and its many syncs off the disk image.
    # Preserve mtimes so SVN can use its normal unchanged-file fast path.
    seed_large(root)
    subprocess.run(["/usr/bin/hdiutil", "create", "-quiet", "-size", "2g", "-fs", "APFS",
                    "-volname", "VSCTreeStatus", image], check=True, timeout=120)
    with mounted(image, volume):
        (volume / ".metadata_never_index").touch()
        subprocess.run(["/bin/cp", "-pR", root / "wc", volume / "wc"], check=True, timeout=240)
    expected = {f"group-{d:04}/{n:02}.txt" for d in range(1000) for n in range(5)}
    commands = {
        "svn": [helper, "status", "--config-dir", root / "cli", "--xml", "--ignore-externals", "--", "."],
        "vsctree": [binary, "--status", "."],
    }
    samples = []
    for i in range(runs):
        sample = {}
        # Alternate order. Neither command may prime the other's first scan.
        for key in (list(commands) if i % 2 == 0 else reversed(commands)):
            with mounted(image, volume):
                for stage in ("first", "repeat"):
                    before = time.monotonic()
                    result = subprocess.check_output(commands[key], env=env, cwd=volume / "wc", timeout=60)
                    sample[f"{key}_{stage}_ms"] = 1000 * (time.monotonic() - before)
                    if key == "svn":
                        entries = ET.fromstring(result).findall("target/entry")
                        paths = [e.get("path") for e in entries if e.find("wc-status").get("item") == "modified"]
                        valid = len(entries) == len(paths)
                    else:
                        lines = result.decode().splitlines()
                        paths = [line.removeprefix("Modified\t") for line in lines[:-2]
                                 if line.startswith("Modified\t")]
                        valid = len(lines) == len(paths) + 2 and lines[-2:] == [
                            "Mixed r0–r1", "5000 changes, 0 conflicts"]
                    if not valid or len(paths) != len(expected) or set(paths) != expected:
                        raise RuntimeError(f"{key} returned unexpected paths, changes or revisions")
        print(i + 1, json.dumps(sample), flush=True)
        samples.append(sample)
    summarize(samples)
    p95 = math.ceil(.95 * runs) - 1
    svn_ms = sorted(row["svn_first_ms"] for row in samples)[p95]
    app_ms = sorted(row["vsctree_first_ms"] for row in samples)[p95]
    if app_ms - svn_ms > max(1000, .25 * svn_ms):
        raise RuntimeError("Excessive first scan overhead")
    print(f"PASS {runs} matched pairs, {4*runs} scans, first scan P95 overhead {app_ms-svn_ms:.2f} ms")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("mode", choices=["measure", "interrupt", "collision", "status"])
    parser.add_argument("--runs", type=int, default=20)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    with tempfile.TemporaryDirectory(prefix="vsctree-desktop-") as tmp:
        directory = Path(tmp).resolve()
        executable = args.binary.resolve(strict=True)
        if args.mode == "measure":
            benchmark(executable, directory, args.runs)
        elif args.mode == "status":
            status_benchmark(executable, directory, args.runs)
        else:
            interrupt(executable, directory, args.mode == "collision")
