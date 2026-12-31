"""Exercise the packaged program with a clean profile and no CLI on PATH."""
import http.server
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading
import xml.etree.ElementTree as ET

from build_svn import MAC, WIN, EXE, VERSION


def require(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def verify_links(binary):
    if MAC:
        links = subprocess.check_output(["otool", "-L", binary], text=True).splitlines()[1:]
        for link in links:
            require(link.strip().startswith(("/usr/lib/", "/System/Library/")), link)
        headers = subprocess.check_output(["otool", "-l", binary], text=True)
        require("LC_RPATH" not in headers, f"Unexpected rpath in {binary}")
        minimum = next(line.split()[1] for line in headers.splitlines()
                       if line.strip().startswith("minos "))
        require(float(".".join(minimum.split(".")[:2])) <= 13.0,
                f"{binary} requires macOS {minimum}")
        # Xcode 16 lipo treats every argument after -verify_arch as an architecture.
        subprocess.run(["lipo", binary, "-verify_arch", "arm64"], check=True)
    elif not WIN:
        links = subprocess.check_output(["ldd", binary], text=True)
        for line in links.splitlines():
            if "=>" in line:
                require(line.split("=>", 1)[1].strip().startswith(
                    ("/lib/", "/lib64/", "/usr/lib/", "/usr/lib64/")), line)


def check_tls(root, cli, env, runner=()):
    """An untrusted TLS server must not receive OPTIONS. A test trust anchor must work."""
    seen = threading.Event()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_OPTIONS(self):
            seen.set()
            self.send_error(404)

        def log_message(self, *args):
            pass

    cert, key = root / "test.pem", root / "test.key"
    config = root / "openssl.cnf"
    config.write_text("[req]\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\n"
                      "[ext]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=CA:TRUE\n")
    subprocess.run(["openssl", "req", "-config", config, "-new", "-newkey", "rsa:2048",
                    "-nodes", "-x509", "-days", "1", "-subj", "/CN=127.0.0.1",
                    "-keyout", key, "-out", cert], check=True, stderr=subprocess.PIPE)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    with http.server.HTTPServer(("127.0.0.1", 0), Handler) as server:
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            args = [*runner, cli, "info", "--non-interactive", "--no-auth-cache", "--config-dir",
                    root / "config", f"https://127.0.0.1:{server.server_port}/repo"]
            failure = subprocess.run(args, cwd=root, env=env, capture_output=True, timeout=15)
            require(failure.returncode and not seen.is_set() and b"certificate" in
                    failure.stderr.lower(), failure.stderr)
            trusted = dict(env, SSL_CERT_FILE=str(cert))
            response = subprocess.run(args, cwd=root, env=trusted, capture_output=True, timeout=15)
            require(seen.is_set(), response.stderr)
        finally:
            server.shutdown()
    print("TLS: rejected unknown issuer, sent OPTIONS with explicit test root")


def smoke(binary, cli, cert, tools, runner=()):
    revisions = cli.with_name("svnversion" + EXE)
    if not runner:
        verify_links(cli)
        verify_links(revisions)
        if MAC:
            verify_links(binary)
    with tempfile.TemporaryDirectory(prefix="VSCTree smoke ") as tmp:
        root = Path(tmp).resolve()
        env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR") if k in os.environ}
        env.update(HOME=tmp, USERPROFILE=tmp, APPDATA=tmp, TMPDIR=tmp, TEMP=tmp, TMP=tmp,
                   VSCTREE_HOME=str(root / "app-config"),
                   PATH=str(root / "empty"), LANG="en_US.UTF-8" if MAC else "C.UTF-8",
                   OPENSSL_CONF=os.devnull, SSL_CERT_FILE=str(cert))

        def run(*args):
            return subprocess.check_output([*runner, *args], env=env, cwd=root, timeout=40)

        version = run(cli, "--version", "--config-dir", root / "config")
        require(run(revisions, "--version", "--quiet").strip() == VERSION.encode(), revisions)
        for token in (VERSION.encode(), b"ra_local", b"ra_serf", b"https"):
            require(token in version, version)
        print(run(binary, "--probe").decode(errors="replace").strip())

        def svn(command, *args):
            return run(cli, command, "--non-interactive", "--no-auth-cache", "--config-dir",
                       root / "config", "--username", "tester", *args)

        repo = root / "repository"
        run(tools / ("svnadmin" + EXE), "create", repo)
        url = repo.as_uri()
        a, b = root / "A", root / "B"
        svn("mkdir", "-m", "trunk", "--", url + "/trunk")
        for checkout in (a, b):
            svn("checkout", "--ignore-externals", "--compatible-version", "1.8",
                "--store-pristine", "yes", "--", url + "/trunk", checkout)
            info = ET.fromstring(svn("info", "--xml", "--", checkout))
            require(info.findtext(".//wc-format") == "31" and
                    info.findtext(".//store-pristine") == "yes", "Unexpected WC format")
        name = "文件 @ test.txt"
        if WIN:
            # svn.exe parses path arguments in the active Windows code page.
            try:
                supported = name.encode("mbcs", "strict").decode("mbcs") == name
            except UnicodeError:
                supported = False
            if not supported:
                print("This Windows code page cannot represent Chinese paths.")
                name = "file @ test.txt"
        target = str(a / name) + "@"
        (a / name).write_bytes(b"first\n")
        (a / "other.txt").write_bytes(b"local\n")
        svn("add", "--", target, a / "other.txt")
        message = root / "msg.txt"
        message.write_text("选择性提交", encoding="utf-8")
        svn("commit", "--depth", "empty", "-F", message, "--encoding", "UTF-8", "--", target)
        svn("update", "--ignore-externals", "--", b)
        require((b / name).read_bytes() == b"first\n" and not (b / "other.txt").exists(),
                "Selective commit mismatch")
        require(run(tools / ("svnlook" + EXE), "youngest", repo).strip() == b"2",
                "Unexpected repository revision")
        log = ET.fromstring(svn("log", "--xml", "-r", "2", "--", url))
        require(log.findtext(".//msg") == "选择性提交", "Log encoding mismatch")
        status = run(binary, "--status", a)
        require(b"other.txt" in status and name.encode() not in status, status)
        require("Mixed r1–r2".encode() in status.splitlines(), status)
        updated = run(binary, "--status", b)
        require(b"Working copy r2" in updated.splitlines(), updated)
        print("file://: two WC 31 checkouts, UTF-8 selective commit, mixed r1-r2 and updated r2 checked")
        if not WIN:
            check_tls(root, cli, env, runner)
