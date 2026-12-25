"""Stem Studio: up to 18 instrument stems plus MIDI from a finished mix."""
import atexit
import os
import shutil
import tempfile

__version__ = "1.2.1"

# librosa's compiled code is cached by numba. When two processes (the app and the plugin's engine)
# fill the shared cache at the same time it is left corrupt, and every later run crashes. So each
# process gets a cache of its own. This has to happen before numba is imported.
if "NUMBA_CACHE_DIR" not in os.environ:
    os.environ["NUMBA_CACHE_DIR"] = tempfile.mkdtemp(prefix="stemstudio-numba-")
    atexit.register(shutil.rmtree, os.environ["NUMBA_CACHE_DIR"], ignore_errors=True)
