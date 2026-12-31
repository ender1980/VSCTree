"""Build a private SVN toolchain from locked, verified inputs. No installation."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
LOCK = HERE / "sources.lock"
BUILD = HERE / "compile-svn.sh"
WIN = sys.platform == "win32"
MAC = sys.platform == "darwin"
EXE = ".exe" if WIN else ""
CACHE = ROOT / "target" / "packaging"
VERSION = "1.15.0"
RELEASE = f"subversion-{VERSION}"
SIGNERS = {
    "E7B2A7F4EC28BE9FF8B38BA4B64FFF1209F9FA74",
    "B5938A454FEADBD43565E85F2A56BB6322864335",
    "3F8E467CB3366E3013E1120D583F00ADF981C39F",
    "DA0EF9B375D1F268764AB37E40BE5247A6CD1CF1",
}


def sha256(path):
    data = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1048576), b""):
            data.update(chunk)
    return data.hexdigest()


def download(url, digest, cache):
    output = cache / url.rsplit("/", 1)[1]
    if output.is_file() and sha256(output) == digest:
        return output
    print("Fetching", url, flush=True)
    with tempfile.TemporaryDirectory(dir=cache) as tmp:
        part = Path(tmp) / "download"
        try:
            subprocess.run(["curl.exe" if WIN else "curl", "-qfsSL", "--proto", "=https",
                            "--retry", "5", "--retry-all-errors", "--max-time", "600",
                            url, "-o", part], check=True)
        except subprocess.CalledProcessError:
            if not url.startswith("https://downloads.apache.org/"):
                raise
            archive = url.replace("downloads.apache.org/", "archive.apache.org/dist/")
            subprocess.run(["curl", "-qfsSL", "--proto", "=https", archive, "-o", part], check=True)
        if sha256(part) != digest:
            raise SystemExit(f"SHA-256 mismatch: {url}")
        part.replace(output)
    return output


def verify_svn(downloads, work):
    keydir = work / "keys"
    keydir.mkdir(mode=0o700)
    gpg = [os.environ.get("GPG", "gpg"), "--homedir", keydir, "--batch", "--no-options",
           "--no-autostart", "--no-auto-key-retrieve"]
    subprocess.run(gpg + ["--import", downloads / f"{RELEASE}.KEYS"], check=True,
                   stderr=subprocess.DEVNULL)
    archive = downloads / f"{RELEASE}.tar.bz2"
    report = subprocess.check_output(
        gpg + ["--status-fd", "1", "--verify", str(archive) + ".asc", archive], text=True)
    signed = {line.split()[2] for line in report.splitlines()
              if line.startswith("[GNUPG:] VALIDSIG ")}
    if signed != SIGNERS:
        raise SystemExit(f"Unexpected release signatures: {signed}")


def compile_unix(files, work, out, log, cross_env=None):
    verify_svn(files[0].parent, work)
    for src in files:
        if src.name.endswith((".tar.bz2", ".tar.gz", ".tar.xz", ".zip")):
            subprocess.run(["tar", "-xf", src] if src.suffix != ".zip"
                           else ["unzip", "-q", src], check=True, cwd=work)
    print(f"Building {RELEASE} (log: {log})", flush=True)
    with log.open("w") as stream:
        args = ["bash", BUILD]
        if cross_env:
            args.append("x86_64-linux-musl")
        result = subprocess.run(args, cwd=work, env=cross_env, stdout=stream,
                                stderr=subprocess.STDOUT)
    if result.returncode:
        print("\n".join(log.read_text(errors="replace").splitlines()[-20:]), file=sys.stderr)
        raise SystemExit(f"SVN compilation failed, see {log}")
    for exe in ("svn", "svnadmin", "svnlook", "svnversion"):
        target = out / "bin" / exe
        shutil.copyfile(work / RELEASE / "subversion" / exe / exe, target)
        target.chmod(0o755)
        if cross_env:
            subprocess.run([cross_env["STRIP"], "--strip-all", target], check=True)
        elif MAC:
            subprocess.run(["codesign", "--force", "--sign", "-", target], check=True)
        if os.fsencode(work) in target.read_bytes():
            raise SystemExit(f"Build path in {exe}")
    for name in ("apr-1.7.6", "apr-util-1.6.6", RELEASE, "serf-1.3.10", "openssl-3.6.5"):
        for filename in (["LICENSE.txt"] if name.startswith("openssl") else ["LICENSE", "NOTICE"]):
            shutil.copyfile(work / name / filename, out / "licenses" / f"{name}-{filename}")
    sqlite = (work / "sqlite-amalgamation-3550000/sqlite3.c").read_text()
    start = sqlite.index("** 2001 September 15")
    (out / "licenses/SQLite-3.55.0.txt").write_text(sqlite[start:sqlite.index("*/", start)])
    shutil.copyfile(BUILD, out / "licenses/compile-svn.sh.txt")


def extract_windows(files, out, target_arch=None):
    if (target_arch or platform.machine()).lower() not in ("amd64", "x86_64"):
        raise SystemExit("The pinned Windows distribution is x64 only.")
    with zipfile.ZipFile(next(f for f in files if f.suffix == ".zip")) as z:
        for entry in z.infolist():
            folder, _, name = entry.filename.replace("\\", "/").partition("/")
            if not name or "/" in name or Path(name).name != name:
                continue
            if folder == "bin" and (name.endswith(".dll") or name in
                                    ("svn.exe", "svnadmin.exe", "svnlook.exe", "svnversion.exe")):
                (out / folder / name).write_bytes(z.read(entry))
            if folder == "Licenses":
                (out / "licenses" / name).write_bytes(z.read(entry))


def build(cache):
    machine = platform.machine().lower()
    current = "windows" if WIN else "unix"
    if not (WIN or MAC or sys.platform == "linux"):
        raise SystemExit("Unsupported host")
    inputs = [line for line in LOCK.read_text().splitlines()
              if line.split(" ")[0] in (current, "all")]
    fingerprint = hashlib.sha256(LOCK.read_bytes() + BUILD.read_bytes() +
                                 Path(__file__).read_bytes()).hexdigest()[:16]
    output = cache / f"svn-{sys.platform}-{machine}-{fingerprint}"
    if output.is_dir():
        for entry in (output / "SHA256SUMS").read_text().splitlines():
            digest, name = entry.split("  ", 1)
            if sha256(output / name) != digest:
                raise SystemExit(f"Corrupt SVN build at {output}, use a fresh cache")
        return output
    downloads = cache / "downloads"
    downloads.mkdir(exist_ok=True, parents=True)
    files = [download(url, digest, downloads) for _, digest, url in map(str.split, inputs)]
    # APR and libtool require a source directory without spaces.
    with tempfile.TemporaryDirectory(prefix="vsctree-", dir=None if WIN else "/tmp") as tmp, \
            tempfile.TemporaryDirectory(dir=cache) as staging:
        out = Path(staging) / "svn"
        for part in ("bin", "licenses", "ssl"):
            (out / part).mkdir(parents=True)
        if WIN:
            extract_windows(files, out)
        else:
            compile_unix(files, Path(tmp), out, cache / "compile.log")
        shutil.copyfile(downloads / "cacert-2026-12-03.pem", out / "ssl/cert.pem")
        shutil.copyfile(downloads / "index.815ca599c9df.txt", out / "licenses/MPL-2.0.txt")
        (out / "licenses/sources.lock").write_text("\n".join(inputs) + "\n")
        version = subprocess.check_output([out / "bin" / ("svn" + EXE), "--version", "-q"],
                                          text=True).strip()
        if version != VERSION:
            raise SystemExit(f"Unexpected SVN version: {version}")
        files = sorted(p for p in out.rglob("*") if p.is_file())
        (out / "SHA256SUMS").write_text("".join(
            f"{sha256(p)}  {p.relative_to(out).as_posix()}\n" for p in files))
        out.rename(output)
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", default=CACHE, type=Path)
    print(build(parser.parse_args().cache.resolve()))
