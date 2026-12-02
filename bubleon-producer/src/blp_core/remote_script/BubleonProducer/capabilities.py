"""Capability probe: introspect the LOM functions the tools rely on.

Never assume a function exists. Each entry in ``PROBES`` is (capability, class path,
attribute). We check the class from the ``Live`` module first, then fall back to a
live instance when one is available.
"""

PROBES = [
    # Song
    ("song.undo_grouping", "Song.Song", "begin_undo_step"),
    ("song.undo_grouping_end", "Song.Song", "end_undo_step"),
    ("song.undo", "Song.Song", "undo"),
    ("song.redo", "Song.Song", "redo"),
    ("song.groove_pool", "Song.Song", "groove_pool"),
    ("song.root_note", "Song.Song", "root_note"),
    ("song.scale_name", "Song.Song", "scale_name"),
    ("song.create_midi_track", "Song.Song", "create_midi_track"),
    ("song.create_audio_track", "Song.Song", "create_audio_track"),
    ("song.create_return_track", "Song.Song", "create_return_track"),
    ("song.create_scene", "Song.Song", "create_scene"),
    ("song.duplicate_track", "Song.Song", "duplicate_track"),
    ("song.cue_points", "Song.Song", "cue_points"),
    ("song.set_or_delete_cue", "Song.Song", "set_or_delete_cue"),
    ("song.capture_midi", "Song.Song", "capture_midi"),
    # Track
    ("track.create_midi_clip", "Track.Track", "create_midi_clip"),
    ("track.create_audio_clip", "Track.Track", "create_audio_clip"),
    ("track.insert_device", "Track.Track", "insert_device"),
    ("track.duplicate_clip_to_arrangement", "Track.Track", "duplicate_clip_to_arrangement"),
    ("track.arrangement_clips", "Track.Track", "arrangement_clips"),
    ("track.input_routing", "Track.Track", "available_input_routing_types"),
    ("track.delete_device", "Track.Track", "delete_device"),
    ("track.monitoring", "Track.Track", "current_monitoring_state"),
    ("song.song_length", "Song.Song", "song_length"),
    # ClipSlot
    ("clipslot.create_clip", "ClipSlot.ClipSlot", "create_clip"),
    ("clipslot.create_audio_clip", "ClipSlot.ClipSlot", "create_audio_clip"),
    # Clip
    ("clip.get_notes_extended", "Clip.Clip", "get_notes_extended"),
    ("clip.add_new_notes", "Clip.Clip", "add_new_notes"),
    ("clip.apply_note_modifications", "Clip.Clip", "apply_note_modifications"),
    ("clip.remove_notes_extended", "Clip.Clip", "remove_notes_extended"),
    ("clip.automation_envelope", "Clip.Clip", "automation_envelope"),
    ("clip.create_automation_envelope", "Clip.Clip", "create_automation_envelope"),
    ("clip.clear_envelope", "Clip.Clip", "clear_envelope"),
    ("clip.file_path", "Clip.Clip", "file_path"),
    ("clip.warp_mode", "Clip.Clip", "warp_mode"),
    # Browser
    ("browser.load_item", "Browser.Browser", "load_item"),
]

BROWSER_ROOTS = [
    "instruments", "audio_effects", "midi_effects", "drums", "sounds", "samples",
    "plugins", "packs", "user_library", "user_folders", "current_project",
    "max_for_live", "clips", "colors",
]


def _resolve_class(live_module, path):
    obj = live_module
    for part in path.split("."):
        obj = getattr(obj, part, None)
        if obj is None:
            return None
    return obj


def probe(live_module=None, song=None, application=None):
    """Return a capability map ``{name: bool}`` plus extra info."""
    instances = {}
    if song is not None:
        instances["Song.Song"] = song
        try:
            tracks = list(song.tracks)
            if tracks:
                instances["Track.Track"] = tracks[0]
                slots = list(tracks[0].clip_slots)
                if slots:
                    instances["ClipSlot.ClipSlot"] = slots[0]
        except Exception:
            pass

    caps = {}
    for name, cls_path, attr in PROBES:
        ok = False
        cls = _resolve_class(live_module, cls_path) if live_module is not None else None
        if cls is not None and hasattr(cls, attr):
            ok = True
        elif cls_path in instances and hasattr(instances[cls_path], attr):
            ok = True
        caps[name] = ok
    # Undo grouping only counts if both halves exist.
    caps["song.undo_grouping"] = caps.pop("song.undo_grouping") and caps.pop("song.undo_grouping_end")

    browser_roots = {}
    splice = None
    if application is not None:
        try:
            browser = application.browser
            for root in BROWSER_ROOTS:
                browser_roots[root] = hasattr(browser, root)
            # Splice: Live 12.3+ may expose a dedicated root, or a node under packs/places.
            for attr in dir(browser):
                if "splice" in attr.lower():
                    splice = {"mode": "browser", "root": attr}
                    break
            if splice is None:
                try:
                    for item in list(browser.user_folders) + list(browser.packs):
                        if "splice" in str(getattr(item, "name", "")).lower():
                            splice = {"mode": "browser", "root": "node:" + item.name}
                            break
                except Exception:
                    pass
        except Exception:
            pass

    return {
        "caps": caps,
        "browser_roots": browser_roots,
        "splice": splice or {"mode": "none"},
    }
