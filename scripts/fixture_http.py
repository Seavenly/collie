"""Local HTTP and WebSocket relay for delaying selected Collie reads."""
import threading
from urllib.parse import urlsplit


def relay(origin, stack, before_get):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from select import select
    import socket

    port = urlsplit(origin).port

    class Transport(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            if self.command == "GET" and before_get(self):
                return
            # BaseHTTPRequestHandler may already have buffered a POST body.
            body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            # One ordinary HTTP request per downstream connection. An upgraded
            # connection relays WebSocket frames in both directions until EOF.
            if not self.headers.get("Upgrade"):
                del self.headers["Connection"]
                self.headers["Connection"] = "close"
            with socket.create_connection(("127.0.0.1", port), timeout=8) as upstream:
                # email.message serialization can fold the bearer or ETag.
                headers = "".join(f"{k}: {v}\r\n" for k, v in self.headers.raw_items())
                upstream.sendall(self.raw_requestline + headers.encode("latin1") + b"\r\n" + body)
                peers = {upstream: self.connection, self.connection: upstream}
                while readable := select(list(peers), [], [], 35)[0]:
                    for peer in readable:
                        chunk = peer.recv(65536)
                        if not chunk:
                            return
                        peers[peer].sendall(chunk)

        do_POST = do_GET

    server = ThreadingHTTPServer(("127.0.0.1", 0), Transport)
    stack.callback(server.server_close)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return f"http://127.0.0.1:{server.server_port}"
