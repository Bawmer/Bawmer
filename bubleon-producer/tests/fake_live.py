"""A small fake of Live's Object Model for tests (enough for the handlers we ship)."""
import math
import types


class FakeParam:
    def __init__(self, name, value=0.0, mn=0.0, mx=1.0, quantized=False, items=None, display=None):
        self.name, self.value, self.min, self.max = name, value, mn, mx
        self.is_quantized = quantized
        self.value_items = items or []
        self._display = display

    def str_for_value(self, v):
        if self._display:
            return self._display(v)
        if self.is_quantized and self.value_items:
            return self.value_items[int(round(v - self.min))]
        return "%.2f" % v


def fader_display(v):
    # Monotonic fader law close to Live's: 0.85 -> 0 dB, 1.0 -> +6 dB
    if v <= 0:
        return "-inf dB"
    db = 40 * math.log10(v / 0.85) if v <= 0.85 else (v - 0.85) / 0.15 * 6.0
    return "%.1f dB" % db


class FakeDevice:
    def __init__(self, name, params=None, class_name=None):
        self.name = name
        self.class_name = class_name or name.replace(" ", "")
        self.type = 2
        self.parameters = [FakeParam("Device On", 1.0, 0.0, 1.0, True, ["Off", "On"])] + (params or [])
        self.can_have_chains = False


class FakeMixer:
    def __init__(self, n_sends=2):
        self.volume = FakeParam("Track Volume", 0.85, 0.0, 1.0, display=fader_display)
        self.panning = FakeParam("Track Panning", 0.0, -1.0, 1.0)
        self.sends = [FakeParam("Send %s" % chr(65 + i), 0.0, 0.0, 1.0, display=fader_display) for i in range(n_sends)]


class FakeNote:
    def __init__(self, pitch, start_time, duration, velocity, mute=False, probability=1.0):
        self.pitch, self.start_time, self.duration = pitch, start_time, duration
        self.velocity, self.mute, self.probability = velocity, mute, probability


class FakeEnvelope:
    def __init__(self):
        self.steps = []

    def insert_step(self, t, length, value):
        self.steps.append((t, length, value))


class FakeClip:
    file_path = None
    warp_mode = 0

    def __init__(self, song, length=4.0, midi=True, name="", file_path=None):
        self.song = song
        self.name, self.length = name, length
        self.is_midi_clip, self.is_audio_clip = midi, not midi
        self.loop_start, self.loop_end, self.looping = 0.0, length, True
        self.start_time, self.end_time = 0.0, length
        self.color = 0
        self.notes = []
        self.envelopes = {}
        self.file_path = file_path
        self.warping, self.warp_mode, self.pitch_coarse, self.pitch_fine, self.gain = True, 0, 0, 0.0, 0.5

    def get_notes_extended(self, from_pitch, pitch_span, from_time, time_span):
        return tuple(n for n in self.notes if from_pitch <= n.pitch < from_pitch + pitch_span
                     and from_time <= n.start_time < from_time + time_span)

    def add_new_notes(self, specs):
        self.song._mutate()
        for s in specs:
            d = s if isinstance(s, dict) else s.__dict__
            self.notes.append(FakeNote(d["pitch"], d["start_time"], d["duration"], d["velocity"],
                                       d.get("mute", False), d.get("probability", 1.0)))

    def remove_notes_extended(self, from_pitch, pitch_span, from_time, time_span):
        self.song._mutate()
        self.notes = [n for n in self.notes if not (from_pitch <= n.pitch < from_pitch + pitch_span
                                                    and from_time <= n.start_time < from_time + time_span)]

    def apply_note_modifications(self, notes):
        pass

    def automation_envelope(self, param):
        return self.envelopes.get(id(param))

    def create_automation_envelope(self, param):
        env = FakeEnvelope()
        self.envelopes[id(param)] = env
        return env

    def clear_envelope(self, param):
        self.envelopes.pop(id(param), None)


class FakeClipSlot:
    def __init__(self, song):
        self.song = song
        self.clip = None

    @property
    def has_clip(self):
        return self.clip is not None

    def create_clip(self, length):
        self.song._mutate()
        self.clip = FakeClip(self.song, length)

    def create_audio_clip(self, path):
        self.song._mutate()
        self.clip = FakeClip(self.song, 8.0, midi=False, file_path=path)

    def delete_clip(self):
        self.song._mutate()
        self.clip = None

    def fire(self):
        pass


class FakeTrack:
    def __init__(self, song, name, midi=True, n_slots=8):
        self.song = song
        self._name = name
        self.has_midi_input = midi
        self.mute = self.solo = self.arm = False
        self.color = 0
        self.devices = []
        self.mixer_device = FakeMixer()
        self.clip_slots = [FakeClipSlot(song) for _ in range(n_slots)]
        self.arrangement_clips = []
        self.output_meter_left = self.output_meter_right = 0.0
        self.is_foldable = False
        self.view = types.SimpleNamespace(selected_device=None)

    @property
    def name(self):
        return self._name

    @name.setter
    def name(self, v):
        self.song._mutate()
        self._name = v

    def duplicate_clip_to_arrangement(self, clip, time):
        self.song._mutate()
        c = FakeClip(self.song, clip.length, clip.is_midi_clip, clip.name)
        c.start_time, c.end_time = time, time + clip.length
        self.arrangement_clips.append(c)

    def create_midi_clip(self, start, length):
        self.song._mutate()
        c = FakeClip(self.song, length)
        c.start_time, c.end_time = start, start + length
        self.arrangement_clips.append(c)
        return c

    def insert_device(self, name, index):
        self.song._mutate()
        self.devices.insert(index, FakeDevice(name))


class FakeCue:
    def __init__(self, time, name=""):
        self.time, self.name = time, name


class FakeSong:
    """Undo model: every mutation outside a group is one step; a group is one step."""

    def __init__(self):
        self.tempo = 120.0
        self.signature_numerator, self.signature_denominator = 4, 4
        self.root_note, self.scale_name = 0, "Major"
        self.loop_start, self.loop_length = 0.0, 16.0
        self.current_song_time = 0.0
        self.is_playing = False
        self.tracks = [FakeTrack(self, "Drums"), FakeTrack(self, "Bass"), FakeTrack(self, "Vox", midi=False)]
        self.return_tracks = [FakeTrack(self, "A-Reverb", False), FakeTrack(self, "B-Delay", False)]
        self.master_track = FakeTrack(self, "Main", False)
        self.scenes = [types.SimpleNamespace(name="1", color=0)]
        self.cue_points = []
        self.view = types.SimpleNamespace(selected_track=self.tracks[0], selected_scene=self.scenes[0],
                                          highlighted_clip_slot=None, detail_clip=None,
                                          select_device=lambda d: None)
        self.undo_stack = []
        self._group_depth = 0
        self._group_dirty = False

    # undo bookkeeping
    def _mutate(self):
        if self._group_depth:
            self._group_dirty = True
        else:
            self.undo_stack.append("op")

    def begin_undo_step(self):
        self._group_depth += 1

    def end_undo_step(self):
        self._group_depth -= 1
        if self._group_depth == 0 and self._group_dirty:
            self.undo_stack.append("group")
            self._group_dirty = False

    @property
    def can_undo(self):
        return bool(self.undo_stack)

    @property
    def can_redo(self):
        return False

    def undo(self):
        if self.undo_stack:
            self.undo_stack.pop()

    def redo(self):
        pass

    def create_midi_track(self, index):
        self._mutate()
        t = FakeTrack(self, "MIDI", True)
        if index < 0 or index >= len(self.tracks):
            self.tracks.append(t)
        else:
            self.tracks.insert(index, t)

    def create_audio_track(self, index):
        self._mutate()
        t = FakeTrack(self, "Audio", False)
        if index < 0 or index >= len(self.tracks):
            self.tracks.append(t)
        else:
            self.tracks.insert(index, t)

    def create_return_track(self):
        self._mutate()
        self.return_tracks.append(FakeTrack(self, "Return", False))

    def create_scene(self, index):
        self._mutate()
        sc = types.SimpleNamespace(name="", color=0)
        if index < 0:
            self.scenes.append(sc)
        else:
            self.scenes.insert(index, sc)

    def delete_track(self, index):
        self._mutate()
        del self.tracks[index]

    def set_or_delete_cue(self):
        self._mutate()
        for c in self.cue_points:
            if c.time == self.current_song_time:
                self.cue_points.remove(c)
                return
        self.cue_points.append(FakeCue(self.current_song_time))

    def start_playing(self):
        self.is_playing = True

    def stop_playing(self):
        self.is_playing = False


class FakeBrowser:
    def __init__(self):
        self.audio_effects = types.SimpleNamespace(name="Audio Effects", is_folder=True, is_loadable=False, uri="ae",
                                                   children=[types.SimpleNamespace(name="EQ Eight.adv", uri="query:eq8",
                                                                                   is_folder=False, is_loadable=True,
                                                                                   children=[])])
        self.instruments = types.SimpleNamespace(name="Instruments", is_folder=True, is_loadable=False, uri="i",
                                                 children=[])
        self.packs = []
        self.user_folders = []
        self.loaded = []

    def load_item(self, item):
        self.loaded.append(item)


class FakeApplication:
    def __init__(self):
        self.browser = FakeBrowser()

    def get_major_version(self):
        return 12

    def get_minor_version(self):
        return 3

    def get_bugfix_version(self):
        return 0


def make_live_module():
    """Module-like object exposing the classes the capability probe inspects."""
    Live = types.SimpleNamespace()
    Live.Song = types.SimpleNamespace(Song=FakeSong)
    Live.Track = types.SimpleNamespace(Track=FakeTrack)
    Live.ClipSlot = types.SimpleNamespace(ClipSlot=FakeClipSlot)
    Live.Clip = types.SimpleNamespace(Clip=FakeClip, MidiNoteSpecification=None)
    Live.Browser = types.SimpleNamespace(Browser=FakeBrowser)
    return Live
