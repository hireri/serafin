#!/usr/bin/env python3
"""Runs an xtool command with a corrected fake-Mac name.

    python3 ios/apple-signin.py xtool auth login --mode password

Apple answers 503 to "macOS;27.0" and takes "Mac OS X;27.0" (xtool-org/xtool#538). This passes xtool's anisette traffic on to
mac-ani.jkcoxson.com and changes only that name. xtool talks to Apple directly, so the Apple ID and password never come here.
Drop this once xtool does it itself.
"""
import os, socket, socketserver, ssl, subprocess, sys, threading, urllib.request

HOST = "mac-ani.jkcoxson.com"


def pump(a, b):
    try:
        while data := a.recv(65536):
            b.sendall(data)
    except OSError:
        pass
    try:
        b.shutdown(socket.SHUT_WR)
    except OSError:
        pass


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        data = b""
        while b"\r\n\r\n" not in data:
            more = self.request.recv(65536)
            if not more or len(data) > 1 << 20:
                return
            data += more
        head, rest = data.split(b"\r\n\r\n", 1)
        lines = head.split(b"\r\n")
        if lines[0].split(b" ")[1].endswith(b"/v3/client_info"):
            req = urllib.request.Request(f"https://{HOST}/v3/client_info", headers={"User-Agent": "xtool"})
            body = urllib.request.urlopen(req, timeout=20).read().replace(b"<macOS;", b"<Mac OS X;")
            self.request.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
            return
        upgrade = any(l.lower().startswith(b"upgrade:") for l in lines)
        drop = (b"host:",) if upgrade else (b"host:", b"connection:")
        lines = [l for l in lines if not l.lower().startswith(drop)] + [b"Host: " + HOST.encode()]
        if not upgrade:
            lines.append(b"Connection: close")  # one request per connection, so each one is seen here
        with ssl.create_default_context().wrap_socket(socket.create_connection((HOST, 443), 20), server_hostname=HOST) as up:
            up.settimeout(None)
            up.sendall(b"\r\n".join(lines) + b"\r\n\r\n" + rest)
            threading.Thread(target=pump, args=(self.request, up), daemon=True).start()
            pump(up, self.request)


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True


if len(sys.argv) < 2:
    sys.exit(__doc__)
with Server(("127.0.0.1", 0), Handler) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = os.environ | {"XTL_OMNISETTE_URL": f"http://127.0.0.1:{server.server_address[1]}"}
    try:
        code = subprocess.call(sys.argv[1:], env=env)
    except KeyboardInterrupt:
        code = 130
    server.shutdown()
sys.exit(code)
