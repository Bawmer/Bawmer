"""Socket thread + main-thread request pump.

The socket thread only parses and enqueues. ``Pump.drain()`` runs on Live's main
thread (from ``update_display``) and executes requests within a time budget.
"""
import queue
import socket
import threading
import time

from . import rpc


class Connection(object):
    def __init__(self, sock, addr):
        self.sock = sock
        self.addr = addr
        self.client_id = "anon-%s:%s" % addr[:2] if isinstance(addr, tuple) else "anon"
        self.lock = threading.Lock()
        self.alive = True

    def send(self, data):
        with self.lock:
            if not self.alive:
                return
            try:
                self.sock.sendall(data)
            except Exception:
                self.alive = False


class TcpServer(object):
    def __init__(self, host="127.0.0.1", port=9911, log=None):
        self.host = host
        self.port = port
        self.log = log or (lambda m: None)
        self.inbox = queue.Queue()
        self._stop = threading.Event()
        self._sock = None
        self._thread = None
        self.connections = []

    def start(self):
        self._sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._sock.bind((self.host, self.port))
        self.port = self._sock.getsockname()[1]
        self._sock.listen(4)
        self._sock.settimeout(0.5)
        self._thread = threading.Thread(target=self._accept_loop, name="BLP-accept")
        self._thread.daemon = True
        self._thread.start()
        self.log("listening on %s:%d" % (self.host, self.port))

    def stop(self):
        self._stop.set()
        for c in list(self.connections):
            c.alive = False
            try:
                c.sock.close()
            except Exception:
                pass
        if self._sock is not None:
            try:
                self._sock.close()
            except Exception:
                pass
        if self._thread is not None:
            self._thread.join(2.0)

    def _accept_loop(self):
        while not self._stop.is_set():
            try:
                s, addr = self._sock.accept()
            except socket.timeout:
                continue
            except Exception:
                if not self._stop.is_set():
                    time.sleep(0.2)
                continue
            if addr[0] not in ("127.0.0.1", "::1"):
                s.close()
                continue
            s.settimeout(None)
            conn = Connection(s, addr)
            self.connections.append(conn)
            t = threading.Thread(target=self._read_loop, args=(conn,), name="BLP-conn")
            t.daemon = True
            t.start()

    def _read_loop(self, conn):
        buf = rpc.LineBuffer()
        try:
            while not self._stop.is_set() and conn.alive:
                data = conn.sock.recv(65536)
                if not data:
                    break
                try:
                    lines = buf.feed(data)
                except rpc.RpcError as e:
                    conn.send(rpc.error(None, e.code, e.message))
                    continue
                for line in lines:
                    self.inbox.put((conn, line))
        except Exception:
            pass
        finally:
            conn.alive = False
            try:
                conn.sock.close()
            except Exception:
                pass
            if conn in self.connections:
                self.connections.remove(conn)


class Pump(object):
    """Drains the inbox on the main thread within ``budget_s`` per call."""

    def __init__(self, server, dispatcher, budget_s=0.02):
        self.server = server
        self.dispatcher = dispatcher
        self.budget_s = budget_s

    def drain(self):
        deadline = time.monotonic() + self.budget_s
        handled = 0
        while time.monotonic() < deadline or handled == 0:
            try:
                conn, line = self.server.inbox.get_nowait()
            except queue.Empty:
                break
            handled += 1
            self._handle(conn, line)
        return handled

    def _handle(self, conn, line):
        req_id = None
        try:
            req_id, method, params = rpc.parse_request(line)
            cid = params.pop("client_id", None)
            if cid:
                conn.client_id = str(cid)
            out = self.dispatcher.handle(conn.client_id, method, params)
            if req_id is not None:
                conn.send(rpc.result(req_id, out))
        except rpc.RpcError as e:
            conn.send(rpc.error(req_id, e.code, e.message, e.data))
        except Exception as e:  # never let an exception escape into Live's tick
            conn.send(rpc.error(req_id, rpc.INTERNAL_ERROR, "%s: %s" % (type(e).__name__, e)))
