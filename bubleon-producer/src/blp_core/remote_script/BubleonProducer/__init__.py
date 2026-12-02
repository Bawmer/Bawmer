"""Bubleon Producer — Ableton Live Remote Script.

Select "BubleonProducer" in Live → Settings → Link, Tempo & MIDI → Control Surface.
"""


def create_instance(c_instance):
    from .control_surface import BubleonProducer
    return BubleonProducer(c_instance)
