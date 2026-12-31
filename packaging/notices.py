"""Collect Cargo notices for this platform without requiring cargo-about."""
from collections import defaultdict
import json
from pathlib import Path
import shutil
import subprocess

from build_svn import HERE, ROOT


def rust_notices(destination, target=None):
    rust = subprocess.check_output(["rustc", "-vV"], text=True)
    host = target or next(s.split(": ")[1] for s in rust.splitlines() if s.startswith("host: "))
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked", "--offline",
        "--filter-platform", host,
    ], cwd=ROOT))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "vsctree")
    manifest = [f"VSCTree {version} — Cargo packages resolved for {host}", rust]
    texts = defaultdict(list)
    missing = []
    for p in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        if not p["source"]:
            continue
        name = p["name"] + "-" + p["version"]
        folder = Path(p["manifest_path"]).parent
        spdx = p["license"] or p["license_file"] or ""
        manifest += [f"{name}  {spdx}  https://crates.io/crates/{p['name']}/{p['version']}"]
        paths = {f for f in folder.rglob("*") if f.is_file() and f.name.lower().startswith(
            ("license", "licence", "copying", "notice", "copyright", "unlicense", "ofl"))}
        if p["license_file"]:
            paths.add(folder / p["license_file"])
        if p["name"] == "epaint_default_fonts":
            paths.update((folder / "fonts").glob("*.txt"))
        if spdx == "BSL-1.0":
            paths.add(HERE / "licenses/BSL-1.0.txt")
        if p["repository"] == "https://github.com/madsmtm/objc2" or p["name"] == "dispatch":
            paths.add(HERE / "licenses/Steven-Sheldon-MIT.txt")
            if p["name"] != "dispatch":
                paths.add(HERE / "licenses/objc2-LICENSE.md")
            manifest.append("  MIT attribution: " + ", ".join(p["authors"] or
                                                               ["objc2 contributors"]))
        if not paths:
            if "Apache-2.0" in spdx:
                manifest.append("  Apache License 2.0 accompanies Subversion in this directory.")
            else:
                missing.append(name)
        for path in sorted(paths):
            text = path.read_bytes().decode("utf-8-sig", errors="replace").strip()
            if text:
                texts[text].append(f"{name} ({path.name})")
    (destination / "Cargo-packages.txt").write_text("\n".join(manifest), encoding="utf-8")
    with (destination / "Cargo-notices.txt").open("w", encoding="utf-8") as stream:
        for text, packages in texts.items():
            stream.write("\n".join(packages) + "\n\n" + text + "\n\n" + "-" * 72 + "\n\n")
    shutil.copyfile(ROOT / "Cargo.lock", destination / "Cargo.lock")
    rust_home = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    shutil.copyfile(rust_home / "share/doc/rust/COPYRIGHT-library.html",
                    destination / "Rust-library.html")
    if missing:
        raise SystemExit("Missing Cargo license texts: " + ", ".join(missing))
    return version
