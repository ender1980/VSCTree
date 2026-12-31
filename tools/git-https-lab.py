"""Run the Git adapter against a disposable loopback-only Git HTTPS repository."""
import http.server
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import tempfile
import threading


class Backend(http.server.BaseHTTPRequestHandler):
    def service(self):
        path, _, query = self.path.partition("?")
        if path not in ("/origin.git/info/refs", "/origin.git/git-upload-pack",
                        "/origin.git/git-receive-pack"):
            return self.send_error(404)
        size = int(self.headers.get("Content-Length", 0))
        if size > 1024 * 1024 or self.headers.get("Transfer-Encoding"):
            return self.send_error(413)
        env = dict(self.server.env, GIT_PROJECT_ROOT=str(self.server.root), GIT_HTTP_EXPORT_ALL="1",
                   REQUEST_METHOD=self.command, CONTENT_TYPE=self.headers.get("Content-Type", ""),
                   CONTENT_LENGTH=str(size), QUERY_STRING=query, PATH_INFO=path, REMOTE_ADDR="127.0.0.1")
        data = subprocess.run(["git", "http-backend"], cwd=self.server.root,
                              env=env, input=self.rfile.read(size), stdout=subprocess.PIPE,
                              check=True, timeout=15).stdout
        headers, payload = data.split(b"\r\n\r\n", 1)
        values = dict(line.split(": ", 1) for line in headers.decode("ascii").splitlines())
        self.send_response(int(values.pop("Status", "200").split()[0]))
        for name, value in values.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    do_GET = service
    do_POST = service


def main():
    project = Path(__file__).resolve().parent.parent
    exe = os.environ.get("VSCTREE_OPENSSL") or shutil.which("openssl")
    build = subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "vsctree-svn",
                            "--test", "real_git", "--no-run", "--message-format=json"],
                           cwd=project, stdout=subprocess.PIPE, check=True, text=True)
    binary = next(obj["executable"] for obj in map(json.loads, build.stdout.splitlines())
                  if obj.get("executable") and obj["target"]["name"] == "real_git")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        env = dict(PATH=os.environ["PATH"], HOME=str(root), XDG_CONFIG_HOME=str(root),
                   TMPDIR=str(root), NO_PROXY="127.0.0.1", LANG="en_US.UTF-8")

        def run(*args):
            subprocess.run(args, cwd=root, env=env, check=True, timeout=90)

        run("git", "init", "-q", "--bare", "--initial-branch=main", "origin.git")
        run("git", "-C", "origin.git", "config", "http.receivepack", "true")
        (root / "cert.cnf").write_text("""[req]
distinguished_name = dn
prompt = no
x509_extensions = extensions
[dn]
CN = 127.0.0.1
[extensions]
subjectAltName = IP:127.0.0.1
basicConstraints = critical,CA:TRUE
keyUsage = critical,digitalSignature,keyEncipherment,keyCertSign
extendedKeyUsage = serverAuth
""")
        run(exe, "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-config", "cert.cnf", "-keyout", "key.pem", "-out", "cert.pem")
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(root / "cert.pem", root / "key.pem")
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Backend) as server:
            server.root, server.env = root, env
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                port = server.server_port
                env["VSCTREE_GIT_LAB_PORT"] = str(port)
                run(binary, "--exact", "git_https_loopback", "--ignored", "--nocapture")
            finally:
                server.shutdown()
                thread.join()
        run("git", "-C", "origin.git", "fsck", "--full")
        run("git", "-C", "origin.git", "log", "-1", "--oneline")
        print("PASS Git HTTPS on loopback, TLS rejection, trusted clone, push and fast-forward")


if __name__ == "__main__":
    main()
