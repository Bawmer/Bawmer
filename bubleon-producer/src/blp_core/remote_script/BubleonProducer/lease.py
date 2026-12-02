"""Single-writer lease. One client may write at a time; others are read-only.

The lease expires after ``idle_timeout`` seconds without activity from the holder.
"""
import time


class Lease(object):
    def __init__(self, idle_timeout=60.0, clock=time.monotonic):
        self.idle_timeout = float(idle_timeout)
        self._clock = clock
        self.holder = None
        self.holder_name = None
        self._last = 0.0

    def _expired(self):
        return self.holder is not None and (self._clock() - self._last) > self.idle_timeout

    def _check_expiry(self):
        if self._expired():
            self.holder = None
            self.holder_name = None

    def acquire(self, client_id, client_name=None):
        """Acquire or refresh. Returns True if ``client_id`` now holds the lease."""
        self._check_expiry()
        if self.holder is None or self.holder == client_id:
            self.holder = client_id
            self.holder_name = client_name or client_id
            self._last = self._clock()
            return True
        return False

    def release(self, client_id):
        self._check_expiry()
        if self.holder == client_id:
            self.holder = None
            self.holder_name = None
            return True
        return False

    def touch(self, client_id):
        """Refresh activity if ``client_id`` holds the lease. Returns holder status."""
        self._check_expiry()
        if self.holder == client_id:
            self._last = self._clock()
            return True
        return False

    def can_write(self, client_id):
        """Writers auto-acquire a free lease; a held lease blocks other clients."""
        return self.acquire(client_id)

    def status(self, client_id=None):
        self._check_expiry()
        remaining = None
        if self.holder is not None:
            remaining = max(0.0, self.idle_timeout - (self._clock() - self._last))
        return {
            "holder": self.holder_name,
            "held_by_you": client_id is not None and self.holder == client_id,
            "free": self.holder is None,
            "expires_in_s": None if remaining is None else round(remaining, 1),
        }
