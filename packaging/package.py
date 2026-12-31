"""Package and verify VSCTree on the current host. Does not publish a release."""
import argparse
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import tarfile
import tempfile

from build_svn import CACHE, EXE, HERE, MAC, ROOT, WIN, build, sha256
from notices import rust_notices
from smoke import smoke


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def sign(item, identity, executable=False):
    options = ["--options", "runtime"] if executable else []
    run("codesign", "--force", "--sign", identity, *options,
        "--timestamp=none" if identity == "-" else "--timestamp", item)
    run("codesign", "--verify", "--strict", item)


def notarize(item, profile, work):
    upload = item
    if item.suffix == ".app":
        upload = work / "app.zip"
        run("ditto", "-c", "-k", "--keepParent", item, upload)
    run("xcrun", "notarytool", "submit", upload, "--keychain-profile", profile, "--wait")
    run("xcrun", "stapler", "staple", item)
    run("xcrun", "stapler", "validate", item)


def macos(args, work, tools, resources, version):
    image = work / "image"
    app = image / "VSCTree.app"
    contents = app / "Contents"
    for name in ("MacOS", "Helpers", "Frameworks"):
        (contents / name).mkdir(parents=True)
    resources.rename(contents / "Resources")
    main = contents / "MacOS/vsctree"
    cli = contents / "Helpers/svn"
    revisions = contents / "Helpers/svnversion"
    shutil.copy(args.binary, main)
    shutil.copy(tools / "bin/svn", cli)
    shutil.copy(tools / "bin/svnversion", revisions)
    iconset = work / "VSCTree.iconset"
    iconset.mkdir()
    run("swift", HERE / "icon.swift", iconset)
    run("iconutil", "-c", "icns", iconset, "-o", contents / "Resources/VSCTree.icns")
    plist = {
        "CFBundleDisplayName": "VSCTree",
        "CFBundleName": "VSCTree",
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": main.name,
        "CFBundleIconFile": "VSCTree.icns",
        "CFBundleIdentifier": "app.vsctree.desktop",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "CFBundleDevelopmentRegion": "en",
        "CFBundleLocalizations": ["en", "zh-Hans"],
        "LSMinimumSystemVersion": "13.0",
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "NSHighResolutionCapable": True,
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(plist))
    sign(cli, args.identity, True)
    sign(revisions, args.identity, True)
    sign(app, args.identity, True)
    run("codesign", "--verify", "--deep", "--strict", app)
    smoke(main, cli, contents / "Resources/cert.pem", tools / "bin")
    if args.notarize_profile:
        notarize(app, args.notarize_profile, work)
        run("spctl", "--assess", "--type", "execute", app)
    (image / "Applications").symlink_to("/Applications")
    dmg = work / f"VSCTree-{version}-macOS-arm64.dmg"
    run("hdiutil", "create", "-volname", "VSCTree", "-srcfolder", image,
        "-fs", "HFS+", "-format", "UDZO", dmg)
    sign(dmg, args.identity)
    if args.notarize_profile:
        notarize(dmg, args.notarize_profile, work)
    run("hdiutil", "verify", dmg)
    return app, dmg


def portable(args, work, tools, resources, version, runner=()):
    folder = work / "VSCTree"
    (folder / "svn/bin").mkdir(parents=True)
    main = folder / ("vsctree" + EXE)
    cli = folder / "svn/bin" / ("svn" + EXE)
    (folder / "vsctree-bundle").write_text(version + "\n", encoding="ascii")
    shutil.copy(args.binary, main)
    shutil.copy(tools / "bin" / cli.name, cli)
    shutil.copy(tools / "bin" / ("svnversion" + EXE), cli.parent)
    if WIN:
        for dll in (tools / "bin").glob("*.dll"):
            shutil.copy(dll, cli.parent)
    cert = folder / "svn/ssl/cert.pem"
    cert.parent.mkdir()
    (resources / "cert.pem").rename(cert)
    (resources / "Licenses").rename(folder / "Licenses")
    shutil.copyfile(HERE.parent / "docs/release.md", folder / "README.md")
    smoke(main, cli, cert, tools / "bin", runner)
    arch = "x86_64" if runner else platform.machine()
    suffix = "Windows-x64" if WIN else "Linux-" + arch
    name = work / f"VSCTree-{version}-{suffix}"
    if WIN:
        return folder, Path(shutil.make_archive(str(name), "zip", work, folder.name))

    def clear_owner(info):
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        return info

    archive = Path(str(name) + ".tar.gz")
    with tarfile.open(archive, "w:gz") as bundle:
        bundle.add(folder, arcname=folder.name, filter=clear_owner)
    return folder, archive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="Existing VSCTree executable, skips Cargo build")
    parser.add_argument("--cache", type=Path, default=os.environ.get("VSCTREE_CACHE", CACHE))
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    parser.add_argument("--identity", default="-", help="macOS Developer ID Application identity")
    parser.add_argument("--notarize-profile", help="Explicitly submit to Apple via a Keychain profile")
    args = parser.parse_args()
    if args.notarize_profile and args.identity == "-":
        parser.error("Notarization requires --identity")
    if not MAC and (args.identity != "-" or args.notarize_profile):
        parser.error("Developer ID options require macOS")
    if MAC and platform.machine() != "arm64":
        parser.error("This release targets Apple Silicon.")
    if not args.binary:
        env = os.environ.copy()
        if MAC:
            env["MACOSX_DEPLOYMENT_TARGET"] = "13.0"
        run("cargo", "build", "--release", "--locked", "-p", "vsctree", cwd=ROOT, env=env)
        args.binary = ROOT / env.get("CARGO_TARGET_DIR", "target") / "release" / ("vsctree" + EXE)
    if not args.binary.is_file():
        parser.error(f"No executable at {args.binary}")
    args.binary = args.binary.resolve()
    tools = build(args.cache.resolve())
    destination = args.output.resolve()
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination) as tmp:
        work = Path(tmp)
        resources = work / "resources"
        licenses = resources / "Licenses"
        shutil.copytree(tools / "licenses", licenses)
        shutil.copyfile(tools / "ssl/cert.pem", resources / "cert.pem")
        version = rust_notices(licenses)
        bundle, archive = (macos if MAC else portable)(args, work, tools, resources, version)
        # Never recursively delete an existing output. Preserve previous builds.
        for result in (bundle, archive):
            path = destination / result.name
            if path.exists() or path.is_symlink():
                raise SystemExit(f"{path} exists. Choose a new --output directory.")
        checksum = f"{sha256(archive)}  {archive.name}\n"
        bundle.rename(destination / bundle.name)
        archive.rename(destination / archive.name)
        # macOS shasum treats a Windows CR before LF as part of the archive name.
        (destination / f"{archive.name}.sha256").write_bytes(checksum.encode("ascii"))
        print(destination / bundle.name)
        print(destination / archive.name)
        print(checksum.strip())


if __name__ == "__main__":
    main()
