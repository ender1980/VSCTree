"""Cross-build a Linux x64 app and static SVN on macOS. Verify with a Linux runner."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from build_svn import BUILD, LOCK, ROOT, HERE, compile_unix, download, sha256
from notices import rust_notices
from package import portable

TARGET = "x86_64-unknown-linux-gnu"
STATIC_LOCK = HERE / "linux-static.lock"
LINKER = '''#!/bin/bash
args=()
for arg in "$@"; do
    if [[ "$arg" != --target=* ]]; then args+=("$arg"); fi
done
exec "$VSCTREE_ZIG" cc -target x86_64-linux-gnu "${args[@]}"
'''


def wrapper(directory, name, contents):
    script = directory / name
    script.write_text(contents)
    script.chmod(0o700)
    return str(script)


def svn(args, env, llvm):
    inputs = [line for line in LOCK.read_text().splitlines() if line.startswith(("all ", "unix "))]
    inputs += STATIC_LOCK.read_text().splitlines()
    fingerprint = hashlib.sha256(("\n".join(inputs)).encode() + BUILD.read_bytes() +
                                 Path(__file__).read_bytes()).hexdigest()[:16]
    tools = args.build / f"linux-svn-{fingerprint}"
    if tools.is_dir():
        return tools
    args.downloads.mkdir(parents=True, exist_ok=True)
    files = [download(url, digest, args.downloads) for _, digest, url in map(str.split, inputs)]
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        work = Path(tmp)
        out = work / "out"
        for part in ("bin", "licenses", "ssl"):
            (out / part).mkdir(parents=True)
        cc = '#!/bin/sh\nexec "$VSCTREE_ZIG" {} "$@"\n'
        cross = dict(env, CC=wrapper(work, "cc", cc.format("cc -target x86_64-linux-musl -Wno-date-time")),
                     CXX=wrapper(work, "c++", cc.format("c++ -target x86_64-linux-musl")),
                     AR=wrapper(work, "ar", cc.format("ar")),
                     RANLIB=wrapper(work, "ranlib", cc.format("ranlib")),
                     STRIP=str(llvm / "llvm-strip"))
        compile_unix(files, work, out, args.build / "compile-linux.log", cross)
        notices = out / "licenses"
        for source, name in [(work / "expat-2.11.0/COPYING", "Expat"),
                             (work / "zlib-1.3.2/LICENSE", "zlib"),
                             (args.zig.parent / "lib/libc/musl/COPYRIGHT", "musl"),
                             (args.zig.parent / "LICENSE", "Zig"),
                             (args.downloads / "index.815ca599c9df.txt", "MPL-2.0")]:
            shutil.copyfile(source, notices / f"{name}.txt")
        (notices / "sources.lock").write_text("\n".join(inputs) + "\n")
        shutil.copyfile(args.downloads / "cacert-2026-12-03.pem", out / "ssl/cert.pem")
        shutil.move(out, tools)
    return tools


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zig", type=Path, required=True, help="Zig 0.14.1 executable")
    parser.add_argument("--runner", type=Path, required=True, help="Executes a Linux x64 program and arguments")
    parser.add_argument("--output", type=Path, default=ROOT / "dist/linux")
    parser.add_argument("--build", type=Path, default=ROOT / "target/linux-cross")
    parser.add_argument("--downloads", type=Path, default=ROOT / "target/packaging/downloads")
    args = parser.parse_args()
    args.zig = args.zig.resolve(strict=True)
    args.runner = args.runner.resolve(strict=True)
    args.build = args.build.resolve()
    args.output = args.output.resolve()
    args.downloads = args.downloads.resolve()
    args.build.mkdir(parents=True, exist_ok=True)
    args.output.mkdir(parents=True, exist_ok=True)
    if subprocess.check_output([args.zig, "version"], text=True).strip() != "0.14.1":
        parser.error("Expected Zig 0.14.1")
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
    rust = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    llvm = rust / "lib/rustlib" / host / "bin"
    linker = wrapper(args.build, "linux-link", LINKER)
    env = dict(os.environ, VSCTREE_ZIG=str(args.zig), CARGO_TARGET_DIR=str(args.build),
               CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=linker,
               AR_x86_64_unknown_linux_gnu=str(llvm / "llvm-ar"), CC_x86_64_unknown_linux_gnu=linker,
               ZIG_GLOBAL_CACHE_DIR=str(args.build / "zig-global"),
               ZIG_LOCAL_CACHE_DIR=str(args.build / "zig-local"))
    tools = svn(args, env, llvm)
    subprocess.run(["cargo", "build", "--release", "--locked", "--offline", "-p", "vsctree",
                    "--target", TARGET], env=env, cwd=ROOT, check=True)
    args.binary = args.build / TARGET / "release/vsctree"
    with tempfile.TemporaryDirectory(dir=args.output) as tmp:
        work = Path(tmp)
        resources = work / "resources"
        notices = resources / "Licenses"
        shutil.copytree(tools / "licenses", notices)
        shutil.copyfile(tools / "ssl/cert.pem", resources / "cert.pem")
        version = rust_notices(notices, TARGET)
        cli = tools / "bin/svn"
        report = subprocess.check_output([llvm / "llvm-readobj", "--needed-libs",
                                          args.binary, cli, tools / "bin/svnversion"], text=True)
        if report.count("Format: elf64-x86-64") != 3 or report.count("NeededLibraries [\n]") < 2:
            raise SystemExit("Expected an x64 Linux program with a static SVN client")
        (notices / "ELF.txt").write_text(report.replace(str(args.build) + "/", ""))
        bundle, archive = portable(args, work, tools, resources, version, runner=[args.runner])
        checksum = work / f"{archive.name}.sha256"
        checksum.write_text(f"{sha256(archive)}  {archive.name}\n", encoding="ascii")
        outputs = (bundle, archive, checksum)
        if any((args.output / p.name).exists() for p in outputs):
            raise SystemExit("Select a fresh --output. Existing builds are preserved.")
        for item in outputs:
            item.rename(args.output / item.name)
        print(args.output / archive.name)


if __name__ == "__main__":
    main()
