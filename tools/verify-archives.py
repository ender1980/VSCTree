"""Check generated archive digests and compare each payload with its unpacked files."""
from pathlib import Path, PurePosixPath
import argparse
import hashlib
import plistlib
import subprocess
import sys
import tarfile
import tempfile
import zipfile


def check(result, detail):
    if not result:
        raise ValueError(detail)


def digest(stream):
    state = hashlib.sha256()
    for block in iter(lambda: stream.read(1 << 20), b''):
        state.update(block)
    return state.hexdigest()


def files_in(folder):
    files = {}
    for path in folder.rglob('*'):
        check(not path.is_symlink(), f'Unexpected symlink {path}')
        if path.is_file():
            with path.open('rb') as stream:
                files[path.relative_to(folder).as_posix()] = digest(stream)
    return files


def record(files, name, stream):
    path = PurePosixPath(name)
    check(not path.is_absolute() and path.parts[0] == 'VSCTree' and '..' not in path.parts, name)
    key = path.relative_to('VSCTree').as_posix()
    check(key not in files, f'Duplicate entry {key}')
    with stream:
        files[key] = digest(stream)


def dmg(path):
    check(sys.platform == 'darwin', 'DMG payload checks require macOS')
    subprocess.run(['codesign', '--verify', '--strict', path], check=True)
    subprocess.run(['hdiutil', 'verify', path], check=True, stdout=subprocess.DEVNULL)
    with tempfile.TemporaryDirectory() as mount:
        subprocess.run(['hdiutil', 'attach', '-readonly', '-nobrowse', '-mountpoint',
                        mount, path], check=True, stdout=subprocess.DEVNULL)
        try:
            app = Path(mount) / 'VSCTree.app'
            subprocess.run(['codesign', '--verify', '--deep', '--strict', app], check=True)
            plist = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
            check(plist['LSMinimumSystemVersion'] == '13.0', 'Unexpected deployment target')
            executables = ['MacOS/vsctree', 'Helpers/svn']
            if tuple(map(int, plist['CFBundleShortVersionString'].split('.'))) >= (0, 1, 5):
                executables.append('Helpers/svnversion')
            for item in executables:
                exe = app / 'Contents' / item
                check(subprocess.check_output(['lipo', exe, '-archs']).strip() == b'arm64', item)
            return files_in(app)
        finally:
            subprocess.run(['hdiutil', 'detach', mount], check=True, stdout=subprocess.DEVNULL)


def verify(path):
    # Read bytes so universal newline conversion cannot hide an incompatible CRLF.
    checksum_file = Path(str(path) + '.sha256').read_bytes()
    with path.open('rb') as stream:
        checksum = digest(stream)
    check(checksum_file == f'{checksum}  {path.name}\n'.encode('ascii'),
          f'Expected SHA-256, two spaces, filename and LF for {path}')
    files = {}
    if path.suffix == '.dmg':
        files = dmg(path)
        folder = path.parent / 'VSCTree.app'
        required = ['Contents/MacOS/vsctree', 'Contents/Helpers/svn', 'Contents/Resources/cert.pem',
                    'Contents/Resources/Licenses/Cargo.lock', 'Contents/Resources/Licenses/subversion-1.15.0-NOTICE']
    else:
        folder = path.parent / 'VSCTree'
        if path.suffix == '.zip':
            with zipfile.ZipFile(path) as z:
                for info in z.infolist():
                    if not info.is_dir():
                        record(files, info.filename, z.open(info))
            suffix = '.exe'
        else:
            with tarfile.open(path, 'r:gz') as tar:
                for member in tar:
                    if not member.isdir():
                        check(member.isfile(), member.name)
                        record(files, member.name, tar.extractfile(member))
            suffix = ''
        required = ['vsctree' + suffix, 'svn/bin/svn' + suffix, 'svn/ssl/cert.pem',
                    'Licenses/Cargo.lock', 'vsctree-bundle', 'README.md']
        if tuple(map(int, (folder / 'vsctree-bundle').read_text().strip().split('.'))) >= (0, 1, 5):
            required.append('svn/bin/svnversion' + suffix)
    check(all(key in files for key in required), f'Incomplete package {path}')
    check(files == files_in(folder), f'Files differ between {path} and {folder}')
    print(f'{path.name}  {checksum}  {len(files)} files OK')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archives', nargs='+', type=Path, help='Generated DMG, ZIP or tar.gz next to its .sha256 and unpacked folder')
    for archive in parser.parse_args().archives:
        verify(archive.resolve())
