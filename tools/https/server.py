"""Private Apache + mod_dav_svn fixture, started over pipes by tests/https.rs."""
import base64
import http.server
from contextlib import contextmanager
import os
from pathlib import Path
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import threading
import time

ROOT = Path.cwd()
SERVER = Path(os.environ["VSCTREE_DAV_SERVER"]).resolve(strict=True)
BIN = Path(os.environ["VSCTREE_DAV_SVN_BIN"]).resolve(strict=True)


def run(*args, data=None):
    return subprocess.run(args, check=True, input=data, stdout=subprocess.PIPE,
                          timeout=30).stdout


def certificates():
    Path("ca.cnf").write_text("""[req]
prompt = no
distinguished_name = dn
x509_extensions = ca
[dn]
CN = VSCTree temporary test CA
[ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
""")
    run("openssl", "req", "-new", "-x509", "-config", "ca.cnf", "-sha256",
        "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-days", "1",
        "-out", "ca.pem")
    for name, common_name, san in [("server", "127.0.0.1", "IP:127.0.0.1"),
                                   ("expired", "127.0.0.1", "IP:127.0.0.1"),
                                   ("mismatch", "other.invalid", "DNS:other.invalid")]:
        Path("request.cnf").write_text(f"""[req]
prompt = no
distinguished_name = dn
[dn]
CN = {common_name}
""")
        Path("leaf.cnf").write_text(f"""basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = {san}
""")
        run("openssl", "req", "-new", "-config", "request.cnf",
            "-newkey", "rsa:2048", "-nodes", "-keyout", name + ".key", "-out", "server.csr")
        if name == "expired":
            # macOS LibreSSL rejects negative -days. Issue a matching leaf
            # with explicit past dates, without changing the system clock.
            Path("serial").write_text("1000\n")
            Path("index").touch()
            Path("issuer.cnf").write_text("""[ca]
default_ca = issuer
[issuer]
database = index
new_certs_dir = .
certificate = ca.pem
private_key = ca.key
serial = serial
default_md = sha256
policy = policy
[policy]
commonName = supplied
""")
            run("openssl", "ca", "-batch", "-config", "issuer.cnf", "-in", "server.csr",
                "-startdate", "200101000000Z", "-enddate", "200102000000Z", "-notext",
                "-extfile", "leaf.cnf", "-out", "expired.pem")
            expires = run("openssl", "x509", "-in", "expired.pem", "-noout", "-enddate")
            if ssl.cert_time_to_seconds(expires.decode().split("=", 1)[1].strip()) >= time.time():
                raise RuntimeError("Expected an expired test certificate")
            continue
        run("openssl", "x509", "-req", "-in", "server.csr", "-CA", "ca.pem",
            "-CAkey", "ca.key", "-CAcreateserial", "-sha256", "-days", "1",
            "-extfile", "leaf.cnf", "-out", name + ".pem")
    # Use exactly the private CA lookup performed by Svn::run, without
    # modifying the package, a keychain, or any system trust setting.
    for bundle in ("trusted", "untrusted"):
        dest = Path(bundle) / "bin"
        dest.mkdir(parents=True)
        for name in ("svn", "svnversion"):
            shutil.copy2(BIN / name, dest / name)
    Path("trusted/ssl").mkdir()
    shutil.copyfile("ca.pem", "trusted/ssl/cert.pem")
    Path("untrusted/ssl").mkdir()
    shutil.copyfile(BIN.parent / "ssl/cert.pem", "untrusted/ssl/cert.pem")


def repository():
    run(BIN / "svnadmin", "create", "repo")
    Path("seed").mkdir()
    Path("seed/测试.txt").write_text("initial\n", encoding="utf-8")
    Path("seed/Player.cs").write_text("// 中文\nclass Player {}\n", encoding="utf-16")
    run(BIN / "svnadmin", "create", "transfer")
    run(BIN / "svn", "import", "--config-dir", "initial-config", "--non-interactive",
        "-m", "Base", "seed", (ROOT / "transfer").as_uri())
    Path("batch").mkdir()
    for i in range(128):
        Path(f"batch/{i:03}.bin").write_bytes(os.urandom(65536))
    run(BIN / "svn", "import", "--config-dir", "initial-config", "--non-interactive",
        "-m", "Download fixture", "batch", (ROOT / "transfer").as_uri() + "/batch")
    run(BIN / "svn", "import", "--config-dir", "initial-config", "--non-interactive",
        "--no-auth-cache", "-m", "Initial import", "seed", (ROOT / "repo").as_uri())
    # SVN invokes this hook after the revision exists and before the DAV
    # response. Wait only for the test's own HTTP server to disconnect.
    hook = Path("repo/hooks/post-commit")
    hook.write_text("""#!/bin/sh
[ "$2" = 3 ] || exit 0
echo "$2" > "$1/../committed"
count=0
while [ "$count" -lt 100 ] && [ ! -e "$1/../disconnected" ]; do
    /bin/sleep 0.05
    count=$((count + 1))
done
""")
    hook.chmod(0o700)
    return run(BIN / "svnlook", "uuid", "repo").decode("ascii").strip()


def apache(port, password):
    run(SERVER / "bin/htpasswd", "-ciB", "accounts", "fixture",
        data=(password + "\n").encode())
    Path("httpd.conf").write_text(f"""
ServerRoot "{ROOT}"
ServerName 127.0.0.1
Listen 127.0.0.1:{port}
KeepAliveTimeout 1
PidFile "{ROOT}/httpd.pid"
DefaultRuntimeDir "{ROOT}"
ErrorLog "{ROOT}/httpd.log"
LogLevel warn
TypesConfig /dev/null
LoadModule dav_svn_module "{SERVER}/libexec/mod_dav_svn.so"
SSLEngine on
SSLProtocol -all +TLSv1.2 +TLSv1.3
SSLCertificateFile "{ROOT}/server.pem"
SSLCertificateKeyFile "{ROOT}/server.key"
<Directory />
  Require all denied
</Directory>
<Location /svn>
  DAV svn
  SVNPath "{ROOT}/repo"
  AuthType Basic
  AuthName "VSCTree temporary test"
  AuthBasicProvider file
  AuthUserFile "{ROOT}/accounts"
  Require valid-user
</Location>
<Location /transfer>
  DAV svn
  SVNPath "{ROOT}/transfer"
  AuthType Basic
  AuthName "VSCTree temporary test"
  AuthBasicProvider file
  AuthUserFile "{ROOT}/accounts"
  Require valid-user
</Location>
<Location /denied>
  DAV svn
  SVNPath "{ROOT}/repo"
  Require all denied
</Location>
""")
    command = [SERVER / "bin/httpd", "-f", ROOT / "httpd.conf"]
    run(*command, "-t")
    return subprocess.Popen([*command, "-X"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


def disconnect_after_commit(process):
    # -X with prefork keeps the listener and worker in this one child.
    while process.poll() is None:
        marker = Path("committed")
        if marker.exists() and marker.read_text().strip() == "3":
            process.kill()
            process.wait(timeout=5)
            Path("disconnected").touch()
            return
        time.sleep(0.01)


def interrupt_transfer(process, folder):
    # Stop only this fixture's single-process server. Keep the same URL
    # unavailable until the caller has inspected the failed working copy.
    batch = Path(folder) / "batch"
    while process.poll() is None:
        if batch.is_dir() and any(batch.glob("*.bin")):
            process.kill()
            process.wait(timeout=5)
            return
        time.sleep(0.002)


class StalledRequest(http.server.BaseHTTPRequestHandler):
    """Delay a real, TLS-verified request so cancellation is deterministic."""
    def do_OPTIONS(self):
        if not secrets.compare_digest(self.headers.get("Authorization", ""),
                                      self.server.expected_auth):
            self.send_response(401)
            self.send_header("WWW-Authenticate", 'Basic realm="VSCTree cancellation"')
            self.end_headers()
            return
        Path("request-received").touch()
        time.sleep(20)

    def log_message(self, *args):
        pass


@contextmanager
def endpoint(name, password):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), StalledRequest) as server:
        token = base64.b64encode(f"fixture:{password}".encode()).decode("ascii")
        server.expected_auth = "Basic " + token
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        context.load_cert_chain(name + ".pem", name + ".key")
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True).start()
        try:
            yield server.server_port
        finally:
            server.shutdown()


def wait_ready(process, port):
    for _ in range(100):
        if process.poll() is not None:
            raise RuntimeError(Path("httpd.log").read_text())
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                break
        except OSError:
            time.sleep(0.05)
    else:
        raise RuntimeError("Temporary Apache did not start")


def main():
    if sys.stdout.isatty() or sys.stdin.isatty() or any(ROOT.iterdir()):
        raise SystemExit("Run the isolated_svn_https Rust test in an empty temporary directory.")
    if os.geteuid() == 0:
        raise SystemExit("Run the fixture as an unprivileged user.")
    os.umask(0o077)
    certificates()
    uuid = repository()
    password = secrets.token_urlsafe(32)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    process = apache(port, password)
    try:
        wait_ready(process, port)
        with endpoint("server", password) as stall, endpoint("mismatch", password) as mismatch, \
                endpoint("expired", password) as expired:
            # A private pipe to the Rust process. No credential in argv or logs.
            print(port, stall, mismatch, expired, uuid, password, flush=True)
            for folder in ("partial-checkout", "partial-update"):
                threading.Thread(target=interrupt_transfer, args=(process, folder), daemon=True).start()
                if sys.stdin.readline().strip() != "resume":
                    return
                if process.wait(timeout=5) == 0:
                    raise RuntimeError("Expected interrupted transfer")
                process = apache(port, password)
                wait_ready(process, port)
                print("ready", flush=True)
            threading.Thread(target=disconnect_after_commit, args=(process,), daemon=True).start()
            sys.stdin.readline()
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    main()
