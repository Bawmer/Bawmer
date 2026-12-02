"""Live entry point: a minimal control surface with no MIDI mapping.

Live calls ``update_display`` roughly every 100 ms on the main thread; we drain the
request queue there, so all LOM access happens on the main thread.
"""
import os
import sys

from .dispatcher import Context, Dispatcher, SCRIPT_VERSION
from .transport import TcpServer, Pump

try:
    import Live  # noqa: F401  (only exists inside Live)
except ImportError:  # pragma: no cover
    Live = None

DEFAULT_PORT = int(os.environ.get("BLP_PORT", "9911"))


class BubleonProducer(object):
    def __init__(self, c_instance):
        self._c = c_instance
        self.log("Bubleon Producer %s starting; python %s" % (SCRIPT_VERSION, sys.version.replace("\n", " ")))
        app = Live.Application.get_application() if Live is not None else None
        self.ctx = Context(self.song(), app, Live, log=self.log)
        try:
            probe = self.ctx.reprobe()
            missing = sorted(k for k, v in probe["caps"].items() if not v)
            self.log("capabilities ok=%d missing=%s splice=%s"
                     % (sum(probe["caps"].values()), missing, probe["splice"]))
        except Exception as e:
            self.log("capability probe failed: %s" % e)
        self.dispatcher = Dispatcher(self.ctx, on_status=self.show_message)
        self.server = TcpServer("127.0.0.1", DEFAULT_PORT, log=self.log)
        try:
            self.server.start()
            self.show_message("Bubleon Producer: waiting for client on :%d" % self.server.port)
        except Exception as e:
            self.log("could not bind port %d: %s" % (DEFAULT_PORT, e))
            self.show_message("Bubleon Producer: port %d busy" % DEFAULT_PORT)
        self.pump = Pump(self.server, self.dispatcher)

    # --------------------------------------------------------------- helpers
    def song(self):
        return self._c.song()

    def log(self, msg):
        try:
            self._c.log_message("[BubleonProducer] " + str(msg))
        except Exception:
            pass

    def show_message(self, msg):
        try:
            self._c.show_message(str(msg))
        except Exception:
            pass

    # --------------------------------------------------------------- Live API
    def update_display(self):
        try:
            self.pump.drain()
        except Exception as e:
            self.log("pump error: %s" % e)

    def disconnect(self):
        self.log("disconnecting")
        self.server.stop()

    def refresh_state(self):
        pass

    def build_midi_map(self, midi_map_handle):
        pass

    def receive_midi(self, midi_bytes):
        pass

    def connect_script_instances(self, instanciated_scripts):
        pass

    def can_lock_to_devices(self):
        return False

    def suggest_input_port(self):
        return ""

    def suggest_output_port(self):
        return ""

    def suggest_map_mode(self, cc_no, channel):
        return -1

    def port_settings_changed(self):
        pass
