"""Build and audit an offline Windows x64 portable bundle from a Unix host."""
import argparse
import json
from pathlib import Path
import os
import re
import shutil
import subprocess
import tempfile
import zipfile

from build_svn import LOCK, ROOT, download, extract_windows, sha256
from notices import rust_notices

TARGET = "x86_64-pc-windows-gnu"
SYSTEM = set("""
advapi32 bcrypt bcryptprimitives combase crypt32 dbghelp dwrite dwmapi
gdi32 imm32 kernel32 ntdll ole32 oleaut32 opengl32 propsys rpcrt4
secur32 shell32 uiautomationcore user32 userenv uxtheme version ws2_32
""".split())

# cc-rs adds the Rust target triple. Zig takes the shorter Windows triple.
COMPILER = r'''#!/bin/bash
set -eu
args=()
for arg in "$@"; do
    if [[ "$arg" != --target=* ]]; then args+=("$arg"); fi
done
exec "$VSCTREE_ZIG" cc -target x86_64-windows-gnu "${args[@]}"
'''

# Let Zig provide the Windows CRT, SEH unwinder and MinGW system imports.
# Rust's windows-targets archives are static import libraries. Pass these by
# filename as Zig's dynamic search otherwise looks for windows.0.xx.0.dll.
LINKER = r'''#!/bin/bash
set -eu
args=()
for arg in "$@"; do
    case "$arg" in
    --target=*|-lgcc_eh|-lgcc|-lmsvcrt|-lsynchronization|-lmingwex|-lmingw32|-l:libpthread.a|-nodefaultlibs|-Wl,--disable-auto-image-base|-Wl,-O1) ;;
    -lwindows.*) args+=("$VSCTREE_IMPORTS/lib${arg#-l}.a") ;;
    *) args+=("$arg") ;;
    esac
done
exec "$VSCTREE_ZIG" cc -target x86_64-windows-gnu -lunwind "${args[@]}" "$VSCTREE_IMPORTS/libsynch.a"
'''


def read(args, **kw):
    return subprocess.check_output(args, text=True, cwd=ROOT, **kw).strip()


def compile_app(zig, work, build, llvm, tests):
    if read([zig, "version"]) != "0.14.1":
        raise SystemExit("This linker wrapper targets Zig 0.14.1")
    metadata = json.loads(read(["cargo", "metadata", "--format-version", "1", "--locked",
                                "--offline", "--filter-platform", TARGET]))
    imports = work / "imports"
    imports.mkdir()
    for package in metadata["packages"]:
        if package["name"] == "windows_x86_64_gnu":
            for lib in Path(package["manifest_path"]).parent.joinpath("lib").glob("libwindows.*.a"):
                (imports / lib.name).symlink_to(lib)
    linker = work / "zigwin"
    linker.write_text(LINKER, encoding="utf-8")
    linker.chmod(0o700)
    # cc-rs also preprocesses and compiles single translation units. Passing
    # import archives on those invocations makes Zig try to merge COFF files.
    compiler = work / "zigcc"
    compiler.write_text(COMPILER, encoding="utf-8")
    compiler.chmod(0o700)
    dlltool = work / "x86_64-w64-mingw32-dlltool"
    dlltool.symlink_to(llvm / "llvm-ar")
    # The Rust test harness needs WaitOnAddress even without windows-targets.
    definition = zig.parent / "lib/libc/mingw/lib-common/api-ms-win-core-synch-l1-2-0.def"
    subprocess.run([dlltool, "-m", "i386:x86-64", "-d", definition, "-l", imports / "libsynch.a"],
                   check=True)
    env = dict(os.environ)
    env.update(
        CARGO_TARGET_DIR=str(build),
        CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=str(linker),
        AR_x86_64_pc_windows_gnu=str(llvm / "llvm-ar"),
        CC_x86_64_pc_windows_gnu=str(compiler),
        VSCTREE_ZIG=str(zig), VSCTREE_IMPORTS=str(imports),
        PATH=str(work) + os.pathsep + env["PATH"],
        ZIG_GLOBAL_CACHE_DIR=str(build / "zig-global"),
        ZIG_LOCAL_CACHE_DIR=str(build / "zig-local"),
    )
    subprocess.run(["cargo", "build", "--locked", "--offline", "--release",
                    "--target", TARGET, "-p", "vsctree"], check=True, cwd=ROOT, env=env)
    binaries = {}
    if tests:
        output = read(["cargo", "test", "--locked", "--offline", "--release", "--workspace",
                       "--target", TARGET, "--no-run", "--message-format=json-render-diagnostics"],
                      env=env)
        for line in output.splitlines():
            msg = json.loads(line)
            if (msg["reason"] == "compiler-artifact" and msg["profile"]["test"]
                    and msg.get("executable")):
                binaries[msg["target"]["name"]] = Path(msg["executable"])
        if not {"vsctree", "vsctree_svn", "vsctree_views", "real_svn"} <= binaries.keys():
            raise SystemExit(f"Missing test binaries, built {sorted(binaries)}")
    return build / TARGET / "release" / "vsctree.exe", binaries


def inspect_pe(root, llvm):
    summary = []
    images = sorted(p for p in root.rglob("*") if p.suffix.lower() in {".exe", ".dll"})
    for image in images:
        report = read([llvm / "llvm-readobj", "--file-headers", "--coff-imports", image])
        if "IMAGE_FILE_MACHINE_AMD64" not in report:
            raise SystemExit(f"Expected x64 PE file at {image}")
        if image.name == "vsctree.exe" and "IMAGE_SUBSYSTEM_WINDOWS_GUI" not in report:
            raise SystemExit("Expected Windows GUI subsystem")
        dependencies = sorted(set(re.findall(r"^  name: (.+?\.dll)$", report.lower(), re.MULTILINE)))
        if not dependencies:
            raise SystemExit(f"No import data for {image}")
        bundled = {dll.name.lower() for dll in image.parent.glob("*.dll")}
        for dep in dependencies:
            if dep in bundled or dep[:-4] in SYSTEM or dep.startswith("api-ms-win-"):
                continue
            raise SystemExit(f"Unresolved import in {image}: {dep}")
        relative = image.relative_to(root).as_posix()
        summary.append(f"AMD64  {relative}\n  " + ", ".join(dependencies))
    print(f"Inspected imports for {len(images)} AMD64 images.")
    return "\n".join(summary) + "\n"


def wine_smoke(wine, archive, bin_dir, tests):
    """Check the unpacked archive with no system SVN and a disposable Wine prefix."""
    from xml.etree import ElementTree
    with tempfile.TemporaryDirectory(prefix="vsctree-win-") as d:
        tmp = Path(d).resolve()
        prefix = tmp / "prefix"
        home = tmp / "home"
        home.mkdir()
        env = dict(HOME=str(home), TMPDIR=str(tmp), PATH="/usr/bin:/bin",
                   LC_ALL="zh_CN.UTF-8", WINEPREFIX=str(prefix),
                   WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree,mshtml,winemac.drv=d",
                   WINEDEBUG="-all", VSCTREE_HOME=r"C:\vsctree-home")

        def run(*args):
            p = subprocess.run([wine, *args], cwd=tmp, env=env, timeout=100, capture_output=True)
            if p.returncode:
                detail = p.stderr.decode("utf-8", "replace")[-1500:]
                raise SystemExit(f"Wine failed ({p.returncode}) running {args[0]} {args[1]}: {detail}")
            return p.stdout

        try:
            run("cmd.exe", "/c", "exit", "0")
            drive = prefix / "drive_c"
            target = drive / "Unpacked VSCTree"
            with zipfile.ZipFile(archive) as z:
                z.extractall(target)
            app = target / "VSCTree/vsctree.exe"
            svn = target / "VSCTree/svn/bin/svn.exe"
            admin = bin_dir / "svnadmin.exe"
            look = bin_dir / "svnlook.exe"
            config = ["--config-dir", r"C:\svn-config"]
            options = ["--non-interactive", "--no-auth-cache", "--username", "tester", *config]
            probe = run(app, "--probe")
            print(probe.decode("utf-8", "replace").strip())
            if b"SVN 1.15.0" not in probe or b"svn/bin/svn.exe" not in probe.replace(b"\\", b"/"):
                raise SystemExit("The ZIP did not use its bundled SVN client")
            repo = r"C:\test-repo"
            run(admin, "create", *config, repo)
            for name in ("A", "B"):
                run(svn, "checkout", *options, "--compatible-version", "1.8", "--store-pristine",
                    "yes", "--ignore-externals", "--", "file:///C:/test-repo", "C:\\" + name)
            filename = "测试 @ sample.txt"
            (drive / "A" / filename).write_bytes(b"chosen\n")
            (drive / "A/keep.txt").write_bytes(b"stay local\n")
            source = "C:\\A\\" + filename + "@"
            run(svn, "add", *options, "--depth", "empty", "--", source, r"C:\A\keep.txt")
            run(svn, "commit", *options, "--depth", "empty", "-m", "selected", "--", source)
            run(svn, "update", *options, "--accept", "postpone", "--", r"C:\B")
            data = run(look, "cat", repo, filename)
            if data != b"chosen\n" or data != (drive / "B" / filename).read_bytes():
                raise SystemExit("Unexpected repository bytes")
            if (drive / "B/keep.txt").exists():
                raise SystemExit("An unselected path reached the server")
            log = ElementTree.fromstring(run(svn, "log", *options, "--xml", "-v",
                                            "-r", "HEAD:1", "--", "file:///C:/test-repo"))
            if [e.text for e in log.findall(".//path")] != ["/" + filename]:
                raise SystemExit("Unexpected changed paths in the repository log")
            status = run(app, "--status", r"C:\A")
            if b"Added\tkeep.txt" not in status or b"1 changes, 0 conflicts" not in status:
                raise SystemExit(f"Unexpected status from VSCTree: {status!r}")
            if "Mixed r0–r1".encode() not in status.splitlines():
                raise SystemExit(f"Missing mixed revisions: {status!r}")
            print("Wine smoke passed: ZIP, probe, two working copies, commit, log, svnlook, status")
            if tests:
                shutil.copytree(bin_dir, drive / "tools")
                for tool in ("svn", "svnadmin", "svnlook"):
                    env["VSCTREE_TEST_" + tool.upper()] = "C:\\tools\\" + tool + ".exe"
                for name, path in sorted(tests.items()):
                    threads = "1" if name == "vsctree" else "4"
                    result = subprocess.run([wine, path, "--test-threads=" + threads],
                                            cwd=tmp, env=env, timeout=900, capture_output=True)
                    print(name, result.stdout.decode("utf-8", "replace"), flush=True)
                    if result.returncode:
                        raise SystemExit(result.stderr.decode("utf-8", "replace")[-2000:])
        finally:
            subprocess.run([wine.with_name("wineserver"), "-k"], cwd=tmp, env=env,
                           capture_output=True, timeout=15)
            subprocess.run([wine.with_name("wineserver"), "-w"], cwd=tmp, env=env,
                           capture_output=True, timeout=15)


def package(args, work, llvm, binary, tests):
    inputs = [s for s in LOCK.read_text().splitlines() if s.startswith(("windows ", "all "))]
    args.downloads.mkdir(parents=True, exist_ok=True)
    files = [download(url, digest, args.downloads) for _, digest, url in map(str.split, inputs)]
    tools = work / "tools"
    (tools / "bin").mkdir(parents=True)
    (tools / "licenses").mkdir()
    extract_windows(files, tools, target_arch="x86_64")
    folder = work / "VSCTree"
    cli = folder / "svn/bin"
    cli.mkdir(parents=True)
    shutil.copyfile(binary, folder / "vsctree.exe")
    for file in (tools / "bin").iterdir():
        if file.name in ("svn.exe", "svnversion.exe") or file.suffix.lower() == ".dll":
            shutil.copyfile(file, cli / file.name)
    for name in ("svn.exe", "svnversion.exe"):
        if not (cli / name).is_file():
            raise SystemExit(f"Missing {name}")
    (folder / "svn/ssl").mkdir()
    shutil.copyfile(next(p for p in files if p.suffix == ".pem"), folder / "svn/ssl/cert.pem")
    licenses = folder / "Licenses"
    shutil.copytree(tools / "licenses", licenses)
    shutil.copyfile(next(p for p in files if p.suffix == ".txt"), licenses / "MPL-2.0.txt")
    (licenses / "sources.lock").write_text("\n".join(inputs) + "\n")
    for src, name in [("LICENSE", "Zig"), ("lib/libc/mingw/COPYING", "MinGW-w64"),
                      ("lib/libunwind/LICENSE.TXT", "LLVM-libunwind")]:
        shutil.copyfile(args.zig.parent / src, licenses / f"{name}.txt")
    version = rust_notices(licenses, target=TARGET)
    (folder / "vsctree-bundle").write_text(version + "\n", encoding="ascii")
    shutil.copyfile(ROOT / "docs/release.md", folder / "README.md")
    report = inspect_pe(folder, llvm)
    name = f"VSCTree-{version}-Windows-x64.zip"
    archive = work / name
    with zipfile.ZipFile(archive, "x", compression=zipfile.ZIP_DEFLATED) as bundle:
        for path in sorted(p for p in folder.rglob("*") if p.is_file()):
            bundle.write(path, path.relative_to(work).as_posix())
    with zipfile.ZipFile(archive) as bundle:
        if bundle.testzip() is not None:
            raise SystemExit("ZIP validation failed")
    if args.wine:
        wine_smoke(args.wine.resolve(strict=True), archive, tools / "bin", tests)
    checksum = f"{sha256(archive)}  {name}\n"
    digest = work / f"{name}.sha256"
    digest.write_text(checksum, encoding="ascii")
    audit = work / f"{name}.imports.txt"
    audit.write_text(report, encoding="utf-8")
    output = (folder, archive, digest, audit)
    if any((args.output / p.name).exists() for p in output):
        raise SystemExit("Output already exists. Select another --output directory.")
    for path in output:
        path.rename(args.output / path.name)
    print(args.output / name, flush=True)
    print(checksum.strip())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zig", type=Path, required=True, help="Path to Zig 0.14.1")
    parser.add_argument("--wine", type=Path, help="Optional Wine binary for an isolated ZIP test")
    parser.add_argument("--wine-tests", action="store_true", help="Also run Windows workspace tests")
    parser.add_argument("--output", type=Path, default=ROOT / "dist/windows")
    parser.add_argument("--build", type=Path, default=ROOT / "target/windows-cross")
    parser.add_argument("--downloads", type=Path, default=ROOT / "target/packaging/downloads")
    args = parser.parse_args()
    if args.wine_tests and not args.wine:
        parser.error("--wine-tests requires --wine")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    args.zig = args.zig.resolve(strict=True)
    rust = Path(read(["rustc", "--print", "sysroot"]))
    host = next(line[6:] for line in read(["rustc", "-vV"]).splitlines() if line.startswith("host: "))
    llvm = rust / "lib/rustlib" / host / "bin"
    with tempfile.TemporaryDirectory(dir=args.output) as directory:
        work = Path(directory)
        binary, tests = compile_app(args.zig, work, args.build.resolve(), llvm, args.wine_tests)
        package(args, work, llvm, binary, tests)


if __name__ == "__main__":
    main()
