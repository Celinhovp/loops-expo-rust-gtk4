#!/usr/bin/env python3
"""Native GTK4/Libadwaita desktop client for Loops.

Features:
- Responsive 3-column desktop layout (Dock Rail + Center Video + Right Comments/Interaction)
- Zero-glitch persistent GStreamer video playback engine (no widget recreation)
- ImageCache for avatars and video thumbnails
- Fully functional comment list with working comment likes
- Klipy GIF picker (/api/v1/klipy/gifs/trending)
- Comprehensive Profile view with avatar, bio, stats, and video grid
- Rich Explore view with suggested creators, featured hashtags, and video cards
- Search across accounts, hashtags, and videos
- Video file preview before publishing
- Direct OAuth 2.0 flow
"""

import hashlib
import json
import mimetypes
import os
import random
import secrets
import shutil
import threading
import urllib.parse
import http.server
import socketserver
from pathlib import Path

# Configure GStreamer feature ranks before initialization
HW_DECODER_RANKS = (
    "vah264dec:512,vah265dec:512,vavp9dec:512,vaav1dec:512,vavp8dec:512,"
    "vapostproc:512,avdec_h264:256,avdec_hevc:256,avdec_vp9:256,avdec_aac:256"
)
os.environ.setdefault("GST_PLUGIN_FEATURE_RANK", HW_DECODER_RANKS)

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
gi.require_version("Soup", "3.0")
gi.require_version("Gst", "1.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Adw, Gdk, GdkPixbuf, Gio, GLib, Gst, Gtk, Pango, Soup
from local_translation import translate_comment as translate_comment_locally

Gst.init(None)

APP_ID = "org.joinloops.Loops"
APP_NAME = "Loops"
DEFAULT_INSTANCE = "loops.video"
SCOPES = "user:read user:write video:create video:read"
USER_AGENT = (
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
    "Chrome/124.0.0.0 Safari/537.36 LoopsDesktop/1.0"
)

TRANSLATION_LANGUAGES = [
    ("pt", "Português"),
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("nl", "Nederlands"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("pl", "Polski"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh", "中文"),
    ("ar", "العربية"),
    ("hi", "हिन्दी"),
]


# ==============================================================================
# Helpers & Persistent Storage
# ==============================================================================

def config_path():
    root = Path(GLib.get_user_config_dir()) / "loops"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    return root / "desktop-session.json"


def preferences_path():
    root = Path(GLib.get_user_config_dir()) / "loops"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    return root / "desktop-preferences.json"


def load_preferences():
    try:
        return json.loads(preferences_path().read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def save_preferences(preferences):
    path = preferences_path()
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(preferences), encoding="utf-8")
    temp.chmod(0o600)
    temp.replace(path)


def save_session(session):
    path = config_path()
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(session), encoding="utf-8")
    temp.chmod(0o600)
    temp.replace(path)


def load_session():
    try:
        return json.loads(config_path().read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def open_external_url(url, parent_window=None):
    try:
        launcher = Gtk.UriLauncher.new(url)
        launcher.launch(parent_window, None, None)
        return True
    except Exception:
        pass
    try:
        Gio.AppInfo.launch_default_for_uri(url, None)
        return True
    except Exception:
        pass
    try:
        Gtk.show_uri(parent_window, url, 0)
        return True
    except Exception:
        return False


def load_custom_css():
    css_provider = Gtk.CssProvider()
    possible_paths = [
        Path(__file__).parent / "style.css",
        Path("/app/bin/style.css"),
        Path("/home/celinho/Downloads/loops-expo/gtk4-app/style.css"),
    ]
    for p in possible_paths:
        if p.exists():
            try:
                css_provider.load_from_path(str(p))
                display = Gdk.Display.get_default()
                if display:
                    Gtk.StyleContext.add_provider_for_display(
                        display, css_provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
                    )
                break
            except Exception as e:
                print(f"Error loading CSS from {p}: {e}")


def soup_json(method, url, token=None, form=None, json_body=None):
    session = Soup.Session.new()
    session.set_timeout(30)
    session.set_user_agent(USER_AGENT)

    if form is not None:
        multipart = Soup.Multipart.new(Soup.FORM_MIME_TYPE_MULTIPART)
        for key, value in form.items():
            multipart.append_form_string(key, str(value))
        message = Soup.Message.new_from_multipart(url, multipart)
    else:
        message = Soup.Message.new(method, url)

    if token:
        message.get_request_headers().append("Authorization", f"Bearer {token}")
    message.get_request_headers().append("Accept", "application/json")

    if form is None and method in ("POST", "PUT", "PATCH") and json_body is not None:
        message.set_request_body_from_bytes(
            "application/json",
            GLib.Bytes.new(json.dumps(json_body).encode("utf-8")),
        )

    try:
        bytes_data = session.send_and_read(message, None)
        status = message.get_status()
        body = bytes_data.get_data().decode("utf-8", "replace") if bytes_data else ""
    except Exception as e:
        raise RuntimeError(f"Falha de conexão ({e})")

    try:
        payload = json.loads(body) if body else {}
    except ValueError:
        payload = {"message": body[:500]}

    if status < 200 or status >= 300:
        detail = (
            payload.get("error_description")
            or payload.get("error")
            or payload.get("message")
        )
        raise RuntimeError(f"HTTP {status}: {detail or 'Falha ao falar com o servidor.'}")
    return payload


def payload_items_and_cursor(payload, keys=("data", "items", "videos", "accounts")):
    """Normalize common Loops collection envelopes and their pagination token."""
    if not isinstance(payload, dict):
        return (payload if isinstance(payload, list) else []), None

    meta = payload.get("meta") or payload.get("pagination") or payload.get("_pagination") or {}
    data = next((payload.get(key) for key in keys if isinstance(payload.get(key), (list, dict))), [])
    nested_container = data if isinstance(data, dict) else {}
    if isinstance(data, dict):
        nested_meta = data.get("meta") or data.get("pagination") or {}
        if isinstance(nested_meta, dict):
            meta = nested_meta or meta
        nested = next((data.get(key) for key in keys if isinstance(data.get(key), list)), None)
        data = nested if nested is not None else []

    cursor = None
    cursor_sources = (meta, nested_container, payload)
    for source in cursor_sources:
        if not isinstance(source, dict):
            continue
        cursor = source.get("next_cursor") or source.get("nextCursor") or source.get("next_page") or source.get("nextPage")
        if cursor:
            break
        meta = source
        cursor = None
        if not cursor:
            next_link = source.get("next")
            if isinstance(next_link, str):
                parsed = urllib.parse.urlparse(next_link)
                query = urllib.parse.parse_qs(parsed.query)
                cursor = next((query.get(key, [None])[0] for key in ("cursor", "max_id", "page") if query.get(key)), None)
                if not cursor and not next_link.startswith(("http://", "https://", "/")):
                    cursor = next_link
        if cursor:
            break
    return (data if isinstance(data, list) else []), cursor


# ==============================================================================
# Asynchronous Image Cache
# ==============================================================================

class ImageCache:
    """Downloads, caches, and sets remote images asynchronously."""

    def __init__(self):
        self.cache_dir = Path(GLib.get_user_cache_dir()) / "loops" / "img_cache"
        self.cache_dir.mkdir(parents=True, exist_ok=True)
        self._session = Soup.Session.new()
        self._session.set_user_agent(USER_AGENT)
        self._memory = {}

    def load_into(self, url, picture_widget):
        if not url:
            return
        if url in self._memory:
            picture_widget.set_paintable(self._memory[url])
            return

        def worker():
            try:
                fname = hashlib.sha256(url.encode()).hexdigest()
                local_path = self.cache_dir / f"{fname}.img"
                if not local_path.exists():
                    msg = Soup.Message.new("GET", url)
                    res = self._session.send_and_read(msg, None)
                    if msg.get_status() == 200 and res:
                        local_path.write_bytes(res.get_data())

                if local_path.exists():
                    texture = Gdk.Texture.new_from_file(Gio.File.new_for_path(str(local_path)))
                    self._memory[url] = texture
                    GLib.idle_add(picture_widget.set_paintable, texture)
            except Exception:
                pass

        threading.Thread(target=worker, daemon=True).start()

    def make_animated_media(self, url, width=140, height=140, fallback_video_url=None,
                            allow_video_fallback=True):
        """Show an animated GIF with GdkPixbuf, falling back to a looping video."""
        frame = Gtk.AspectFrame()
        frame.set_ratio(width / max(1, height))
        frame.set_obey_child(False)
        frame.set_size_request(width, height)
        frame.set_overflow(Gtk.Overflow.HIDDEN)

        picture = Gtk.Picture()
        picture.set_size_request(width, height)
        picture.set_content_fit(Gtk.ContentFit.COVER)
        picture.set_can_shrink(True)
        picture.set_hexpand(True)
        picture.set_vexpand(True)
        frame.set_child(picture)

        def show_video(uri):
            if not uri:
                return False
            try:
                video = Gtk.Video.new_for_file(Gio.File.new_for_uri(uri))
                video.set_size_request(width, height)
                video.set_loop(True)
                video.set_autoplay(True)
                stream = video.get_media_stream()
                if stream:
                    stream.set_muted(True)
                frame.set_child(video)
            except Exception as error:
                print(f"GIF video fallback failed: {error}")
            return False

        if not url:
            if allow_video_fallback:
                GLib.idle_add(show_video, fallback_video_url)
            return frame

        def worker():
            try:
                fname = hashlib.sha256(url.encode()).hexdigest()
                local_path = self.cache_dir / f"{fname}.img"
                if not local_path.exists():
                    msg = Soup.Message.new("GET", url)
                    response = self._session.send_and_read(msg, None)
                    if msg.get_status() != 200 or not response:
                        raise RuntimeError(f"HTTP {msg.get_status()}")
                    local_path.write_bytes(response.get_data())
                animation = GdkPixbuf.PixbufAnimation.new_from_file(str(local_path))
                if animation.is_static_image():
                    pixbuf = animation.get_static_image()
                    if pixbuf:
                        GLib.idle_add(picture.set_paintable, Gdk.Texture.new_for_pixbuf(pixbuf))
                    if allow_video_fallback:
                        GLib.idle_add(show_video, fallback_video_url)
                    return
                GLib.idle_add(self._start_pixbuf_animation, frame, picture, animation)
            except Exception as error:
                print(f"GIF image decode failed: {error}")
                if allow_video_fallback and fallback_video_url:
                    GLib.idle_add(show_video, fallback_video_url)

        threading.Thread(target=worker, daemon=True).start()
        return frame

    def make_autoplay_video(self, url, mime="video/mp4", width=140, height=140):
        """Render a muted, looping video as a paintable, without player controls."""
        frame = Gtk.AspectFrame()
        frame.set_ratio(width / max(1, height))
        frame.set_obey_child(False)
        frame.set_size_request(width, height)
        frame.set_overflow(Gtk.Overflow.HIDDEN)

        picture = Gtk.Picture()
        picture.set_size_request(width, height)
        picture.set_content_fit(Gtk.ContentFit.COVER)
        picture.set_can_shrink(True)
        picture.set_hexpand(True)
        picture.set_vexpand(True)
        frame.set_child(picture)

        extensions = {
            "video/webm": ".webm",
            "video/mp4": ".mp4",
            "video/quicktime": ".mov",
        }
        suffix = extensions.get((mime or "").lower(), ".mp4")
        local_path = self.cache_dir / f"{hashlib.sha256(url.encode()).hexdigest()}{suffix}"

        def worker():
            try:
                if not local_path.exists():
                    msg = Soup.Message.new("GET", url)
                    response = self._session.send_and_read(msg, None)
                    if msg.get_status() != 200 or not response:
                        raise RuntimeError(f"HTTP {msg.get_status()}")
                    local_path.write_bytes(response.get_data())
                GLib.idle_add(show_video_file, str(local_path))
            except Exception as error:
                print(f"Comment GIF video load failed: {error}")

        def show_video_file(path):
            try:
                media = Gtk.MediaFile.new_for_file(Gio.File.new_for_path(path))
                media.set_loop(True)
                media.set_muted(True)
                picture.set_paintable(media)
                frame.connect("map", lambda _frame: media.play())
                frame.connect("unmap", lambda _frame: media.pause())
                if frame.get_mapped():
                    media.play()
            except Exception as error:
                print(f"Comment GIF video playback failed: {error}")
            return False

        threading.Thread(target=worker, daemon=True).start()
        return frame

    def _start_pixbuf_animation(self, frame, picture, animation):
        state = {"source": None, "iterator": animation.get_iter(None)}

        def schedule_next():
            delay = state["iterator"].get_delay_time()
            if not frame.get_mapped():
                return
            if delay < 0:
                state["iterator"] = animation.get_iter(None)
                delay = state["iterator"].get_delay_time()
            if delay < 0:
                return
            state["source"] = GLib.timeout_add(max(20, delay), advance)

        def advance():
            state["source"] = None
            if not frame.get_mapped():
                return False
            iterator = state["iterator"]
            iterator.advance(None)
            if iterator.get_delay_time() < 0:
                # Ignore a GIF's finite loop count in comments: play it like an
                # inline GIF and begin again after the last frame.
                iterator = animation.get_iter(None)
                state["iterator"] = iterator
            pixbuf = iterator.get_pixbuf()
            if pixbuf:
                picture.set_paintable(Gdk.Texture.new_for_pixbuf(pixbuf))
            schedule_next()
            return False

        def on_map(_widget):
            pixbuf = state["iterator"].get_pixbuf()
            if pixbuf:
                picture.set_paintable(Gdk.Texture.new_for_pixbuf(pixbuf))
            schedule_next()

        def on_unmap(_widget):
            source_id = state.get("source")
            if source_id:
                GLib.source_remove(source_id)
                state["source"] = None

        frame.connect("map", on_map)
        frame.connect("unmap", on_unmap)
        pixbuf = state["iterator"].get_pixbuf()
        if pixbuf:
            picture.set_paintable(Gdk.Texture.new_for_pixbuf(pixbuf))
        schedule_next()
        return False

    def make_avatar(self, url, size=36):
        frame = Gtk.AspectFrame()
        frame.set_ratio(1.0)
        frame.set_obey_child(False)
        frame.set_size_request(size, size)
        frame.set_halign(Gtk.Align.CENTER)
        frame.set_valign(Gtk.Align.START)
        frame.set_hexpand(False)
        frame.set_vexpand(False)
        frame.set_overflow(Gtk.Overflow.HIDDEN)
        frame.add_css_class("avatar-circle")
        pic = Gtk.Picture()
        pic.set_size_request(size, size)
        pic.set_content_fit(Gtk.ContentFit.COVER)
        pic.set_can_shrink(True)
        pic.set_hexpand(True)
        pic.set_vexpand(True)
        if url:
            self.load_into(url, pic)
        else:
            fallback = Gtk.Image.new_from_icon_name("avatar-default-symbolic")
            fallback.set_pixel_size(size - 8)
            fallback.set_halign(Gtk.Align.CENTER)
            fallback.set_valign(Gtk.Align.CENTER)
            frame.set_child(fallback)
            return frame
        frame.set_child(pic)
        return frame

    def make_thumbnail(self, url, width=140, height=200):
        pic = Gtk.Picture()
        pic.add_css_class("video-grid-thumb")
        pic.set_size_request(width, height)
        pic.set_content_fit(Gtk.ContentFit.COVER)
        pic.set_can_shrink(True)
        if url:
            self.load_into(url, pic)
        return pic


IMAGE_CACHE = ImageCache()


# ==============================================================================
# Zero-Glitch GStreamer Video Engine
# ==============================================================================

class GstPlayer:
    """Persistent playbin3 player with seamless URI switching (zero widget recreation)."""

    def __init__(self, muted=False, loop=True, autoplay=True, on_eos=None):
        self.loop = loop
        self.playing = False
        self.uri = None
        self.on_eos = on_eos
        self.duration_sec = 0.0
        self.position_sec = 0.0
        self.volume = 1.0
        self.on_state_changed = None
        self.on_seeked = None

        self.playbin = Gst.ElementFactory.make("playbin3", None)
        self.sink = Gst.ElementFactory.make("gtk4paintablesink", None)
        self.playbin.set_property("video-sink", self.sink)
        self.playbin.set_property("mute", muted)
        self.playbin.connect("source-setup", self._on_source_setup)

        self.picture = Gtk.Picture()
        self.picture.set_paintable(self.sink.props.paintable)
        self.picture.set_content_fit(Gtk.ContentFit.CONTAIN)
        self.picture.set_hexpand(True)
        self.picture.set_vexpand(True)
        self.picture.set_can_shrink(True)

        bus = self.playbin.get_bus()
        bus.add_signal_watch()
        self._bus = bus
        self._bus_id = bus.connect("message", self._on_bus_message)
        self.playbin.set_state(Gst.State.READY)

    def _on_source_setup(self, _playbin, source):
        if hasattr(source.props, "user_agent"):
            source.props.user_agent = USER_AGENT
        if hasattr(source.props, "ssl_strict"):
            source.props.ssl_strict = False
        if hasattr(source.props, "automatic_redirect"):
            source.props.automatic_redirect = True

    def _on_bus_message(self, _bus, message):
        kind = message.type
        if kind == Gst.MessageType.EOS:
            if self.loop:
                self.seek(0)
            else:
                self.set_playing(False)
            if self.on_eos:
                self.on_eos()
        elif kind == Gst.MessageType.ERROR:
            error, debug = message.parse_error()
            print(f"[GstPlayer] Erro de vídeo: {error.message} ({debug})")

    def load_uri(self, uri, autoplay=True):
        """Seamlessly change video URI without destroying the widget."""
        self.uri = uri
        self.duration_sec = 0.0
        self.position_sec = 0.0
        self.playbin.set_state(Gst.State.READY)
        self.playbin.set_property("uri", uri)
        if autoplay:
            self.set_playing(True)

    def update_position_and_duration(self):
        ok_dur, dur = self.playbin.query_duration(Gst.Format.TIME)
        if ok_dur and dur > 0:
            self.duration_sec = dur / 1e9

        ok_pos, pos = self.playbin.query_position(Gst.Format.TIME)
        if ok_pos and pos >= 0:
            self.position_sec = pos / 1e9
        return self.position_sec, self.duration_sec

    def seek(self, position_sec):
        if position_sec < 0:
            position_sec = 0
        ns = int(position_sec * 1e9)
        self.playbin.seek_simple(
            Gst.Format.TIME,
            Gst.SeekFlags.FLUSH | Gst.SeekFlags.KEY_UNIT,
            ns,
        )
        if self.on_seeked:
            self.on_seeked(position_sec)

    def set_playing(self, playing):
        self.playing = bool(playing)
        self.playbin.set_state(Gst.State.PLAYING if playing else Gst.State.PAUSED)
        if self.on_state_changed:
            self.on_state_changed()

    def toggle_playing(self):
        self.set_playing(not self.playing)
        return self.playing

    def set_muted(self, muted):
        self.playbin.set_property("mute", bool(muted))

    def set_volume(self, volume):
        self.volume = max(0.0, min(1.0, float(volume)))
        self.playbin.set_property("volume", self.volume)

    def stop(self):
        self.playbin.set_state(Gst.State.NULL)
        try:
            self._bus.disconnect(self._bus_id)
            self._bus.remove_signal_watch()
        except Exception:
            pass


# ==============================================================================
# MPRIS D-Bus service
# ==============================================================================

class MprisService:
    """Expose the current feed video through the freedesktop MPRIS interface."""

    OBJECT_PATH = "/org/mpris/MediaPlayer2"
    BUS_NAME = "org.mpris.MediaPlayer2.Loops"

    XML = """
    <node>
      <interface name="org.mpris.MediaPlayer2">
        <method name="Raise"/>
        <method name="Quit"/>
        <property name="CanQuit" type="b" access="read"/>
        <property name="CanRaise" type="b" access="read"/>
        <property name="HasTrackList" type="b" access="read"/>
        <property name="Identity" type="s" access="read"/>
        <property name="DesktopEntry" type="s" access="read"/>
        <property name="SupportedUriSchemes" type="as" access="read"/>
        <property name="SupportedMimeTypes" type="as" access="read"/>
      </interface>
      <interface name="org.mpris.MediaPlayer2.Player">
        <method name="Next"/>
        <method name="Previous"/>
        <method name="Pause"/>
        <method name="PlayPause"/>
        <method name="Stop"/>
        <method name="Play"/>
        <method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
        <method name="SetPosition"><arg name="TrackId" type="o" direction="in"/><arg name="Position" type="x" direction="in"/></method>
        <method name="OpenUri"><arg name="Uri" type="s" direction="in"/></method>
        <signal name="Seeked"><arg name="Position" type="x"/></signal>
        <property name="PlaybackStatus" type="s" access="read"/>
        <property name="LoopStatus" type="s" access="readwrite"/>
        <property name="Rate" type="d" access="read"/>
        <property name="Shuffle" type="b" access="readwrite"/>
        <property name="Metadata" type="a{sv}" access="read"/>
        <property name="Volume" type="d" access="readwrite"/>
        <property name="Position" type="x" access="read"/>
        <property name="MinimumRate" type="d" access="read"/>
        <property name="MaximumRate" type="d" access="read"/>
        <property name="CanGoNext" type="b" access="read"/>
        <property name="CanGoPrevious" type="b" access="read"/>
        <property name="CanPlay" type="b" access="read"/>
        <property name="CanPause" type="b" access="read"/>
        <property name="CanSeek" type="b" access="read"/>
        <property name="CanControl" type="b" access="read"/>
      </interface>
    </node>
    """

    def __init__(self, window):
        self.window = window
        self.player = window.player
        self.connection = None
        self.registration_ids = []
        self.owner_id = 0
        self.track_id = "/org/mpris/MediaPlayer2/Track/NoTrack"
        self.track_url = ""
        self.title = "Loops"
        self.artist = "Loops"
        self.art_url = ""
        self.loop_status = "Track"
        self.shuffle = False
        self._last_duration = -1

        try:
            node = Gio.DBusNodeInfo.new_for_xml(self.XML)
            self.connection = Gio.bus_get_sync(Gio.BusType.SESSION, None)
            for interface_name in ("org.mpris.MediaPlayer2", "org.mpris.MediaPlayer2.Player"):
                interface = node.lookup_interface(interface_name)
                registration_id = self.connection.register_object(
                    self.OBJECT_PATH, interface, self._method_call,
                    self._get_property, self._set_property
                )
                self.registration_ids.append(registration_id)
            self.owner_id = Gio.bus_own_name_on_connection(
                self.connection, self.BUS_NAME, Gio.BusNameOwnerFlags.NONE,
                None, self._name_lost
            )
            self.player.on_state_changed = self._playback_changed
            self.player.on_seeked = self._seeked
            self.player.on_eos = self._end_of_track
        except Exception as error:
            print(f"MPRIS indisponível: {error}")
            self.close()

    def _name_lost(self, _connection, name):
        print(f"Não foi possível registrar o serviço MPRIS {name}.")

    def _emit_properties(self, interface_name, properties):
        if not self.connection:
            return
        try:
            self.connection.emit_signal(
                None, self.OBJECT_PATH, "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                GLib.Variant("(sa{sv}as)", (interface_name, properties, [])),
            )
        except Exception as error:
            print(f"Falha ao atualizar propriedades MPRIS: {error}")

    def _metadata(self):
        _position, duration = self.player.update_position_and_duration()
        values = {
            "mpris:trackid": GLib.Variant("o", self.track_id),
            "xesam:title": GLib.Variant("s", self.title),
            "xesam:artist": GLib.Variant("as", [self.artist]),
            "xesam:album": GLib.Variant("s", "Loops"),
            "xesam:url": GLib.Variant("s", self.track_url),
            "mpris:length": GLib.Variant("x", max(0, int(duration * 1_000_000))),
        }
        if self.art_url:
            values["mpris:artUrl"] = GLib.Variant("s", self.art_url)
        return GLib.Variant("a{sv}", values)

    def set_track(self, item, url, author, caption):
        self.track_url = str(url or "")
        self.title = str(caption or item.get("title") or item.get("name") or f"Vídeo de {author}")
        self.artist = str(author or "Loops")
        media = item.get("media") or item.get("video") or {}
        if not isinstance(media, dict):
            media = {}
        art = media.get("thumbnail") or media.get("thumbnail_url") or item.get("thumbnail") or item.get("thumbnail_url") or ""
        if art.startswith("/"):
            art = f"https://{self.window.session.get('instance', DEFAULT_INSTANCE)}{art}"
        self.art_url = art
        safe_id = hashlib.sha256(str(item.get("id") or url or self.title).encode()).hexdigest()[:20]
        self.track_id = f"/org/mpris/MediaPlayer2/Track/{safe_id}"
        self._last_duration = -1
        self._emit_properties("org.mpris.MediaPlayer2.Player", {
            "Metadata": self._metadata(),
            "CanGoNext": GLib.Variant("b", self._can_next()),
            "CanGoPrevious": GLib.Variant("b", self.window.video_index > 0),
        })

    def _can_next(self):
        return self.window.video_index + 1 < len(self.window.videos) or bool(self.window.feed_cursor)

    def _playback_status(self):
        if not self.track_url:
            return "Stopped"
        return "Playing" if self.player.playing else "Paused"

    def refresh(self):
        _position, duration = self.player.update_position_and_duration()
        rounded_duration = int(duration * 1_000_000)
        if rounded_duration != self._last_duration:
            self._last_duration = rounded_duration
            self._emit_properties("org.mpris.MediaPlayer2.Player", {"Metadata": self._metadata()})

    def _playback_changed(self):
        self._emit_properties("org.mpris.MediaPlayer2.Player", {
            "PlaybackStatus": GLib.Variant("s", self._playback_status())
        })

    def sync_volume(self):
        volume = 0.0 if self.player.playbin.get_property("mute") else self.player.volume
        self._emit_properties("org.mpris.MediaPlayer2.Player", {
            "Volume": GLib.Variant("d", volume)
        })

    def _seeked(self, position_sec):
        if self.connection:
            try:
                self.connection.emit_signal(
                    None, self.OBJECT_PATH, "org.mpris.MediaPlayer2.Player",
                    "Seeked", GLib.Variant("(x)", (int(position_sec * 1_000_000),))
                )
            except Exception as error:
                print(f"Falha no sinal MPRIS Seeked: {error}")

    def _set_playing(self, playing):
        self.player.set_playing(playing)
        self.window.ctrl_play_btn.set_icon_name(
            "media-playback-pause-symbolic" if playing else "media-playback-start-symbolic"
        )
        self.window.play_overlay_btn.set_visible(not playing)

    def _next(self, direction):
        videos = self.window.videos
        if self.shuffle and len(videos) > 1:
            choices = [i for i in range(len(videos)) if i != self.window.video_index]
            self.window._show_video(random.choice(choices))
        else:
            self.window._show_video(self.window.video_index + direction)

    def _end_of_track(self):
        if self.loop_status == "Playlist":
            self.window._show_video(self.window.video_index + 1)

    def _method_call(self, _connection, _sender, _path, interface, method, parameters, invocation):
        try:
            if interface == "org.mpris.MediaPlayer2":
                if method == "Raise":
                    self.window.present()
                elif method == "Quit":
                    self.window.get_application().quit()
            elif interface == "org.mpris.MediaPlayer2.Player":
                args = parameters.unpack()
                if method == "Play":
                    self._set_playing(True)
                elif method == "Pause":
                    self._set_playing(False)
                elif method == "PlayPause":
                    self._set_playing(not self.player.playing)
                elif method == "Stop":
                    self._set_playing(False)
                    self.player.seek(0)
                elif method == "Next":
                    self._next(1)
                elif method == "Previous":
                    self._next(-1)
                elif method == "Seek":
                    position, _duration = self.player.update_position_and_duration()
                    self.player.seek(max(0, position + args[0] / 1_000_000))
                elif method == "SetPosition":
                    if args[0] == self.track_id:
                        self.player.seek(max(0, args[1] / 1_000_000))
                elif method == "OpenUri":
                    self.track_url = str(args[0])
                    self.title = self.track_url.rsplit("/", 1)[-1] or "Loops"
                    self.artist = "Loops"
                    safe_id = hashlib.sha256(self.track_url.encode()).hexdigest()[:20]
                    self.track_id = f"/org/mpris/MediaPlayer2/Track/{safe_id}"
                    self.player.load_uri(self.track_url, autoplay=True)
                    self._emit_properties("org.mpris.MediaPlayer2.Player", {"Metadata": self._metadata()})
                invocation.return_value(GLib.Variant("()", ()))
            else:
                invocation.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)
        except Exception as error:
            invocation.return_dbus_error("org.mpris.MediaPlayer2.Player.Error.Failed", str(error))

    def _get_property(self, _connection, _sender, _path, interface, name):
        if interface == "org.mpris.MediaPlayer2":
            root_values = {
                "CanQuit": GLib.Variant("b", True),
                "CanRaise": GLib.Variant("b", True),
                "HasTrackList": GLib.Variant("b", False),
                "Identity": GLib.Variant("s", APP_NAME),
                "DesktopEntry": GLib.Variant("s", APP_ID),
                "SupportedUriSchemes": GLib.Variant("as", ["file", "http", "https"]),
                "SupportedMimeTypes": GLib.Variant("as", ["video/mp4", "video/webm", "video/ogg"]),
            }
            return root_values.get(name)

        position, duration = self.player.update_position_and_duration()
        player_values = {
            "PlaybackStatus": GLib.Variant("s", self._playback_status()),
            "LoopStatus": GLib.Variant("s", self.loop_status),
            "Rate": GLib.Variant("d", 1.0),
            "Shuffle": GLib.Variant("b", self.shuffle),
            "Metadata": self._metadata(),
            "Volume": GLib.Variant("d", 0.0 if self.player.playbin.get_property("mute") else self.player.volume),
            "Position": GLib.Variant("x", max(0, int(position * 1_000_000))),
            "MinimumRate": GLib.Variant("d", 1.0),
            "MaximumRate": GLib.Variant("d", 1.0),
            "CanGoNext": GLib.Variant("b", self._can_next()),
            "CanGoPrevious": GLib.Variant("b", self.window.video_index > 0),
            "CanPlay": GLib.Variant("b", bool(self.track_url)),
            "CanPause": GLib.Variant("b", bool(self.track_url)),
            "CanSeek": GLib.Variant("b", duration > 0),
            "CanControl": GLib.Variant("b", True),
        }
        return player_values.get(name)

    def _set_property(self, _connection, _sender, _path, interface, name, value):
        if interface != "org.mpris.MediaPlayer2.Player":
            return False
        unpacked = value.unpack()
        if name == "LoopStatus" and unpacked in ("None", "Track", "Playlist"):
            self.loop_status = unpacked
            self.player.loop = unpacked == "Track"
            self.player.on_eos = self._end_of_track
        elif name == "Shuffle":
            self.shuffle = bool(unpacked)
        elif name == "Volume":
            self.player.set_volume(unpacked)
            self.player.set_muted(self.player.volume == 0.0)
            self.sync_volume()
            pref = load_preferences()
            pref["video_muted"] = self.player.volume == 0.0
            save_preferences(pref)
            self.window.ctrl_volume_btn.set_icon_name(
                "audio-volume-muted-symbolic" if self.player.volume == 0.0 else "audio-volume-high-symbolic"
            )
        else:
            return False
        if name != "Volume":
            self._emit_properties(interface, {name: value})
        return True

    def close(self):
        if self.owner_id:
            Gio.bus_unown_name(self.owner_id)
            self.owner_id = 0
        if self.connection:
            for registration_id in self.registration_ids:
                try:
                    self.connection.unregister_object(registration_id)
                except Exception:
                    pass
            self.registration_ids.clear()
            self.connection = None


# ==============================================================================
# OAuth Callback Server
# ==============================================================================

class CallbackServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
    allow_reuse_address = True
    daemon_threads = True


class OAuthCallbackHandler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        if parsed.path == "/oauth-callback":
            params = urllib.parse.parse_qs(parsed.query)
            state = self.server.auth_state
            received_state = params.get("state", [None])[0]

            if received_state != state["expected_state"]:
                state["error"] = "Validação de segurança do retorno OAuth falhou."
            else:
                state["code"] = params.get("code", [None])[0]
                state["error"] = params.get(
                    "error_description", params.get("error", [None])
                )[0]

            state["event"].set()

            body = (
                "<!doctype html>"
                "<html><head><meta charset='utf-8'><title>Loops - Autorizado</title>"
                "<style>"
                "body { font-family: system-ui, sans-serif; background: #121212; color: #fff; text-align: center; padding: 4rem 2rem; }"
                ".card { background: #1e1e1e; max-width: 480px; margin: auto; padding: 2.5rem; border-radius: 16px; border: 1px solid #333; }"
                "h1 { color: #3b82f6; margin-bottom: 0.5rem; }"
                "p { color: #a1a1aa; line-height: 1.6; }"
                "</style></head>"
                "<body><div class='card'>"
                "<h1>✓ Autorização concluída!</h1>"
                "<p>Sua conta do Loops foi conectada com sucesso.<br>Você já pode fechar esta aba e voltar para o aplicativo desktop.</p>"
                "</div></body></html>"
            ).encode("utf-8")

            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_error(404)

    def log_message(self, *_args):
        pass


# ==============================================================================
# Main Application Window
# ==============================================================================

class LoopsWindow(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(
            application=app,
            title=APP_NAME,
            default_width=1120,
            default_height=780,
        )
        self.add_css_class("loops-window")
        self.session = load_session()
        self.videos = []
        self.video_index = 0
        self.feed_scope = "for-you"
        self.feed_cursor = None
        self.loading_more = False
        self.busy = False
        self.is_seeking = False
        self.data_pages = {}
        self.notification_views = {}
        self.notifications_page = None
        self.notification_poll_timer_id = None
        self.notification_poll_in_flight = False
        self.notification_snapshot_ready = False
        self.notification_known_ids = set()
        self.notification_known_order = []
        self.notification_badge_count = 0
        self.conversation_by_row = {}
        self.progress_timer_id = None
        self.create_player = None

        # Build Main View Hierarchy
        self._build_header()
        self._build_main_layout()
        self._setup_keyboard_shortcuts()
        self._setup_navigation_gestures()
        self.mpris = MprisService(self)

        # Connect window close
        self.connect("close-request", self._on_close_request)

        # Progress bar timer
        self.progress_timer_id = GLib.timeout_add(250, self._on_progress_tick)

        if self.session and self.session.get("access_token"):
            self._start_notification_polling()
            self.show_feed()
        else:
            self.show_login()

    def _on_close_request(self, *_args):
        if self.progress_timer_id:
            GLib.source_remove(self.progress_timer_id)
            self.progress_timer_id = None
        self._stop_notification_polling()
        if getattr(self, "mpris", None):
            self.mpris.close()
        if hasattr(self, "player") and self.player:
            self.player.stop()
        if self.create_player:
            self.create_player.stop()
        return False

    # --------------------------------------------------------------------------
    # Header & Tabs
    # --------------------------------------------------------------------------

    def _build_header(self):
        self.header_bar = Adw.HeaderBar()
        self.header_bar.add_css_class("flat")

        tab_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        tab_box.add_css_class("header-tab-bar")

        self.btn_following = Gtk.Button(label="👥 Following")
        self.btn_following.add_css_class("header-tab-btn")
        self.btn_following.connect("clicked", lambda *_: self._set_feed_scope("following"))

        self.btn_local = Gtk.Button(label="📍 Local")
        self.btn_local.add_css_class("header-tab-btn")
        self.btn_local.connect("clicked", lambda *_: self._set_feed_scope("local"))

        self.btn_for_you = Gtk.Button(label="🔥 For You")
        self.btn_for_you.add_css_class("header-tab-btn")
        self.btn_for_you.add_css_class("active")
        self.btn_for_you.connect("clicked", lambda *_: self._set_feed_scope("for-you"))

        tab_box.append(self.btn_following)
        tab_box.append(self.btn_local)
        tab_box.append(self.btn_for_you)
        self.header_bar.set_title_widget(tab_box)

        menu_btn = Gtk.MenuButton(icon_name="open-menu-symbolic", tooltip_text="Menu")
        menu_btn.set_popover(self._build_menu_popover())
        self.header_bar.pack_end(menu_btn)

    def _build_menu_popover(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        box.set_margin_top(8)
        box.set_margin_bottom(8)
        box.set_margin_start(8)
        box.set_margin_end(8)

        actions = [
            ("Atualizar feed", lambda: self._load_feed()),
            ("Explorar", lambda: self._open_explore_page()),
            ("Notificações", self._open_notifications_page),
            ("Mensagens", lambda: self._open_data_page("messages", "Mensagens", "/api/v1/dm/conversations")),
            ("Meu perfil", lambda: self._open_profile_view()),
            ("Publicar vídeo", lambda: self._show_page("create")),
            ("Configurações", lambda: self._show_page("settings")),
            ("Sair", self._logout),
        ]
        for label, callback in actions:
            btn = Gtk.Button(label=label)
            btn.add_css_class("flat")
            btn.connect("clicked", lambda _b, cb=callback: cb())
            box.append(btn)

        popover = Gtk.Popover()
        popover.set_child(box)
        return popover

    # --------------------------------------------------------------------------
    # Main 3-Column Layout
    # --------------------------------------------------------------------------

    def _build_main_layout(self):
        self.root_view = Adw.ToolbarView()
        self.root_view.add_top_bar(self.header_bar)

        self.main_stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
        self.root_view.set_content(self.main_stack)
        self.set_content(self.root_view)

        # Login Screen
        self._build_login_screen()

        # Workspace with Left Dock + Center/Right Stack
        self.workspace_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)

        # Left Dock
        self._build_left_dock()
        self.workspace_box.append(self.left_dock)

        # Content Stack
        self.content_stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
        self.content_stack.set_hexpand(True)
        self.content_stack.set_vexpand(True)

        # Feed layout (Center Video + Right Interaction Panel)
        self.feed_layout = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        self._build_video_area()
        self._build_interaction_panel()
        self.feed_layout.append(self.video_area)
        self.feed_layout.append(self.interaction_panel)
        self.content_stack.add_named(self.feed_layout, "feed")

        # Subpages
        self._build_create_page()
        self._build_settings_page()

        self.workspace_box.append(self.content_stack)
        self.main_stack.add_named(self.workspace_box, "workspace")

    # --------------------------------------------------------------------------
    # Left Navigation Dock
    # --------------------------------------------------------------------------

    def _build_left_dock(self):
        self.left_dock = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.left_dock.add_css_class("dock-rail")
        self.left_dock.set_size_request(60, -1)

        items = [
            ("go-home-symbolic", "Home", lambda: self._show_feed_page()),
            ("find-location-symbolic", "Explore", lambda: self._open_explore_page()),
            ("camera-video-symbolic", "Create", lambda: self._show_page("create")),
            ("mail-unread-symbolic", "Messages", lambda: self._open_data_page("messages", "Mensagens", "/api/v1/dm/conversations")),
            ("preferences-system-notifications-symbolic", "Notifications", self._open_notifications_page),
            ("", "Loops Studio", self._open_studio_page),
            ("system-users-symbolic", "Following", self._open_following_suggestions_page),
            ("avatar-default-symbolic", "Profile", lambda: self._open_profile_view()),
            ("emblem-system-symbolic", "Settings", lambda: self._show_page("settings")),
            ("system-search-symbolic", "Search", lambda: self._open_search_view()),
        ]

        self.dock_buttons = {}
        for icon_name, tooltip, callback in items:
            btn = Gtk.Button(tooltip_text=tooltip)
            btn.add_css_class("dock-btn")
            if tooltip == "Notifications":
                icon_overlay = Gtk.Overlay()
                icon_overlay.set_child(Gtk.Image.new_from_icon_name(icon_name))
                self.notification_badge_label = Gtk.Label()
                self.notification_badge_label.add_css_class("notification-count-badge")
                self.notification_badge_label.set_halign(Gtk.Align.END)
                self.notification_badge_label.set_valign(Gtk.Align.START)
                self.notification_badge_label.set_margin_top(1)
                self.notification_badge_label.set_margin_end(1)
                self.notification_badge_label.set_can_target(False)
                self.notification_badge_label.set_visible(False)
                icon_overlay.add_overlay(self.notification_badge_label)
                btn.set_child(icon_overlay)
            elif tooltip == "Loops Studio":
                icon = Gtk.DrawingArea(content_width=20, content_height=20)
                icon.set_draw_func(self._draw_studio_dock_icon)
                btn.set_child(icon)
            else:
                btn.set_icon_name(icon_name)
            btn.connect("clicked", lambda _b, cb=callback: cb())
            self.left_dock.append(btn)
            self.dock_buttons[tooltip] = btn

        self.dock_buttons["Home"].add_css_class("active")

    @staticmethod
    def _draw_studio_dock_icon(_area, cr, width, height, _data=None):
        cr.set_line_width(2.0)
        cr.set_line_cap(1)
        cr.set_line_join(1)
        cr.move_to(width * 0.10, height * 0.60)
        cr.curve_to(width * 0.28, height * 0.60, width * 0.27, height * 0.30, width * 0.45, height * 0.30)
        cr.curve_to(width * 0.62, height * 0.30, width * 0.58, height * 0.78, width * 0.75, height * 0.72)
        cr.curve_to(width * 0.85, height * 0.69, width * 0.86, height * 0.42, width * 0.96, height * 0.42)
        cr.set_source_rgba(0.94, 0.17, 0.34, 1.0)
        cr.stroke()

    def _set_active_dock_button(self, name):
        for btn_name, btn in self.dock_buttons.items():
            if btn_name == name:
                btn.add_css_class("active")
            else:
                btn.remove_css_class("active")

    def _update_notification_badge(self, count):
        self.notification_badge_count = max(0, int(count or 0))
        label = getattr(self, "notification_badge_label", None)
        if not label:
            return
        if self.notification_badge_count:
            label.set_text("99+" if self.notification_badge_count > 99 else str(self.notification_badge_count))
            label.set_visible(True)
        else:
            label.set_visible(False)

    def _start_notification_polling(self):
        if not self.session or not self.session.get("access_token"):
            return
        if self.notification_poll_timer_id is None:
            self._poll_notifications()
            # The Loops API exposes a badge-count endpoint but no desktop event
            # stream, so poll often enough to feel immediate without a tight loop.
            self.notification_poll_timer_id = GLib.timeout_add_seconds(
                12, self._notification_poll_tick
            )

    def _stop_notification_polling(self):
        if self.notification_poll_timer_id is not None:
            GLib.source_remove(self.notification_poll_timer_id)
            self.notification_poll_timer_id = None

    def _notification_poll_tick(self):
        if not self.session or not self.session.get("access_token"):
            self.notification_poll_timer_id = None
            return GLib.SOURCE_REMOVE
        self._poll_notifications()
        return GLib.SOURCE_CONTINUE

    def _poll_notifications(self):
        if self.notification_poll_in_flight or not self.session:
            return
        self.notification_poll_in_flight = True
        session = dict(self.session)

        def worker():
            count = None
            items = None
            error = None
            try:
                count_payload = soup_json(
                    "GET",
                    f"https://{session['instance']}/api/v1/account/notifications/count",
                    token=session["access_token"],
                )
                count_data = count_payload.get("data") if isinstance(count_payload, dict) else None
                if not isinstance(count_data, dict) and isinstance(count_payload, dict):
                    count_data = count_payload
                count = int((count_data or {}).get("unread_count") or 0)

                notification_payload = soup_json(
                    "GET",
                    f"https://{session['instance']}/api/v1/account/notifications",
                    token=session["access_token"],
                )
                items, _cursor = payload_items_and_cursor(
                    notification_payload,
                    keys=("data", "notifications", "items"),
                )
            except Exception as fetch_error:
                error = str(fetch_error)
            GLib.idle_add(
                self._notification_poll_done,
                count,
                items,
                error,
                session.get("access_token"),
            )

        threading.Thread(target=worker, daemon=True).start()

    def _notification_poll_done(self, count, items, error, access_token):
        self.notification_poll_in_flight = False
        if not self.session or self.session.get("access_token") != access_token:
            return GLib.SOURCE_REMOVE
        if count is not None:
            self._update_notification_badge(count)

        if items is None:
            if error:
                print(f"Notification polling failed: {error}")
            return GLib.SOURCE_REMOVE

        items = [item for item in items if isinstance(item, dict)]
        if not self.notification_snapshot_ready:
            # Establish a baseline at launch so existing unread items do not
            # trigger a burst of stale desktop alerts.
            self.notification_known_order = [
                str(item["id"]) for item in items if item.get("id") is not None
            ]
            self.notification_known_ids = set(self.notification_known_order)
            self.notification_snapshot_ready = True
            return GLib.SOURCE_REMOVE

        new_items = [
            item for item in items
            if item.get("id") is not None
            and str(item["id"]) not in self.notification_known_ids
            and not item.get("read_at")
        ]
        for item in items:
            if item.get("id") is None:
                continue
            notification_id = str(item["id"])
            if notification_id not in self.notification_known_ids:
                self.notification_known_ids.add(notification_id)
                self.notification_known_order.append(notification_id)
        while len(self.notification_known_order) > 500:
            stale_id = self.notification_known_order.pop(0)
            self.notification_known_ids.discard(stale_id)

        # Items are returned newest-first by the account notification endpoint.
        for item in reversed(new_items):
            self._show_desktop_notification(item)
        return GLib.SOURCE_REMOVE

    def _show_desktop_notification(self, item):
        notification_type = str(item.get("type") or "")
        actor = item.get("actor") or item.get("account") or item.get("user") or {}
        if not isinstance(actor, dict):
            actor = {}
        actor_name = (
            actor.get("display_name")
            or actor.get("name")
            or actor.get("username")
            or "Alguém"
        )
        username = actor.get("username")
        display_actor = f"@{username}" if username else actor_name

        like_types = {"video.like", "comment.like", "commentReply.like"}
        follower_types = {"new_follower"}
        comment_types = {"video.comment", "video.commentReply", "commentReply"}
        if notification_type.startswith("system"):
            title = str(item.get("title") or "Aviso do Loops")
            detail = str(item.get("message") or item.get("body") or item.get("content") or item.get("description") or "Você recebeu um aviso oficial.")
        elif notification_type in like_types:
            title = "Nova curtida"
            detail = "curtiu seu comentário." if notification_type != "video.like" else "curtiu seu vídeo."
        elif notification_type in follower_types:
            title = "Novo seguidor"
            detail = "começou a seguir você."
        elif notification_type in comment_types:
            title = "Novo comentário"
            detail = (
                "respondeu ao seu comentário."
                if notification_type == "video.commentReply"
                else "comentou no seu vídeo."
            )
            comment_text = item.get("comment_text") or item.get("content") or item.get("comment")
            if isinstance(comment_text, dict):
                comment_text = (
                    comment_text.get("content")
                    or comment_text.get("text")
                    or comment_text.get("caption")
                )
            if comment_text:
                detail = str(comment_text).strip()
        else:
            return

        if notification_type in comment_types and comment_text:
            body = f"{display_actor}: {detail}"
        elif notification_type.startswith("system"):
            body = str(detail)
        else:
            body = f"{display_actor} {detail}"
        if len(body) > 240:
            body = body[:237] + "…"
        notification = Gio.Notification.new(title)
        notification.set_body(body)
        notification.set_default_action("app.open-notifications")
        notification_id = str(item.get("id") or secrets.token_hex(8))
        self.get_application().send_notification(f"loops-{notification_id}", notification)

    # --------------------------------------------------------------------------
    # Center Video Player Area (Zero Glitch)
    # --------------------------------------------------------------------------

    def _build_video_area(self):
        self.video_area = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.video_area.add_css_class("video-area")
        self.video_area.set_hexpand(True)
        self.video_area.set_vexpand(True)

        self.video_overlay = Gtk.Overlay()
        self.video_overlay.set_hexpand(True)
        self.video_overlay.set_vexpand(True)

        # Single persistent GstPlayer for zero widget recreate flicker
        muted = load_preferences().get("video_muted", False)
        self.player = GstPlayer(muted=muted, loop=True, autoplay=False)

        # Video container
        self.video_frame = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.video_frame.set_hexpand(True)
        self.video_frame.set_vexpand(True)
        self.video_frame.append(self.player.picture)
        self.video_overlay.set_child(self.video_frame)

        # Scroll to switch videos
        wheel = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.VERTICAL)
        wheel.connect("scroll", self._on_video_scroll)
        self.video_frame.add_controller(wheel)

        # Click to toggle play/pause
        click = Gtk.GestureClick()
        click.connect("released", lambda *_: self._toggle_play_pause())
        self.video_frame.add_controller(click)

        # Large center play button overlay
        self.play_overlay_btn = Gtk.Button(icon_name="media-playback-start-symbolic")
        self.play_overlay_btn.add_css_class("play-overlay-circle")
        self.play_overlay_btn.set_halign(Gtk.Align.CENTER)
        self.play_overlay_btn.set_valign(Gtk.Align.CENTER)
        self.play_overlay_btn.connect("clicked", lambda *_: self._toggle_play_pause())
        self.play_overlay_btn.set_visible(False)
        self.video_overlay.add_overlay(self.play_overlay_btn)

        # Status text
        self.feed_status = Gtk.Label(label="")
        self.feed_status.set_halign(Gtk.Align.CENTER)
        self.feed_status.set_valign(Gtk.Align.START)
        self.feed_status.set_margin_top(12)
        self.feed_status.add_css_class("dim-label")
        self.feed_status.set_visible(False)
        self.video_overlay.add_overlay(self.feed_status)

        # Bottom Controls
        self._build_bottom_controls()
        self.video_overlay.add_overlay(self.controls_bar)

        self.video_area.append(self.video_overlay)

    def _build_bottom_controls(self):
        self.controls_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.controls_bar.add_css_class("video-controls-bar")
        self.controls_bar.set_valign(Gtk.Align.END)
        self.controls_bar.set_hexpand(True)

        self.ctrl_play_btn = Gtk.Button(icon_name="media-playback-pause-symbolic")
        self.ctrl_play_btn.add_css_class("video-control-btn")
        self.ctrl_play_btn.connect("clicked", lambda *_: self._toggle_play_pause())
        self.controls_bar.append(self.ctrl_play_btn)

        self.lbl_time_pos = Gtk.Label(label="0:00")
        self.lbl_time_pos.add_css_class("time-label")
        self.controls_bar.append(self.lbl_time_pos)

        self.progress_scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
        self.progress_scale.set_hexpand(True)
        self.progress_scale.set_draw_value(False)
        self.progress_scale.connect("change-value", self._on_scale_change_value)
        self.controls_bar.append(self.progress_scale)

        self.lbl_time_dur = Gtk.Label(label="0:00")
        self.lbl_time_dur.add_css_class("time-label")
        self.controls_bar.append(self.lbl_time_dur)

        self.ctrl_volume_btn = Gtk.Button(icon_name="audio-volume-high-symbolic", tooltip_text="Som")
        self.ctrl_volume_btn.add_css_class("video-control-btn")
        self.ctrl_volume_btn.connect("clicked", lambda *_: self._toggle_video_sound())
        self.controls_bar.append(self.ctrl_volume_btn)

        self.ctrl_download_btn = Gtk.Button(icon_name="document-save-symbolic", tooltip_text="Baixar vídeo")
        self.ctrl_download_btn.add_css_class("video-control-btn")
        self.ctrl_download_btn.connect("clicked", lambda *_: self._download_current_video())
        self.controls_bar.append(self.ctrl_download_btn)

        self.ctrl_fullscreen_btn = Gtk.Button(icon_name="view-fullscreen-symbolic", tooltip_text="Tela cheia")
        self.ctrl_fullscreen_btn.add_css_class("video-control-btn")
        self.ctrl_fullscreen_btn.connect("clicked", lambda *_: self._toggle_fullscreen())
        self.controls_bar.append(self.ctrl_fullscreen_btn)

    # --------------------------------------------------------------------------
    # Right Sidebar ("Comments & Interaction")
    # --------------------------------------------------------------------------

    def _build_interaction_panel(self):
        self.interaction_panel = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self.interaction_panel.add_css_class("interaction-panel")
        self.interaction_panel.set_size_request(340, -1)
        self.interaction_panel.set_vexpand(True)

        title = Gtk.Label(label="Comments & Interaction", xalign=0)
        title.add_css_class("interaction-title")
        self.interaction_panel.append(title)

        action_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        action_row.add_css_class("action-row")
        action_row.set_hexpand(True)

        self.btn_like = Gtk.Button(label="♡ Like")
        self.btn_like.add_css_class("action-card-btn")
        self.btn_like.set_hexpand(True)
        self.btn_like.connect("clicked", self._toggle_like)

        self.btn_share = Gtk.Button(label="↗ Share")
        self.btn_share.add_css_class("action-card-btn")
        self.btn_share.set_hexpand(True)
        self.btn_share.connect("clicked", self._share_video)

        self.btn_subscribe = Gtk.Button(label="🔔 Sub")
        self.btn_subscribe.add_css_class("action-card-btn")
        self.btn_subscribe.set_hexpand(True)
        self.btn_subscribe.connect("clicked", self._toggle_author_follow)

        self.btn_profile = Gtk.Button(label="👤 Profile")
        self.btn_profile.add_css_class("action-card-btn")
        self.btn_profile.set_hexpand(True)
        self.btn_profile.connect("clicked", self._open_current_author_profile)

        self.btn_save = Gtk.Button(label="☆ Save")
        self.btn_save.add_css_class("action-card-btn")
        self.btn_save.set_hexpand(True)
        self.btn_save.connect("clicked", self._toggle_bookmark)

        action_row.append(self.btn_like)
        action_row.append(self.btn_share)
        action_row.append(self.btn_subscribe)
        action_row.append(self.btn_profile)
        action_row.append(self.btn_save)
        self.interaction_panel.append(action_row)

        self.comments_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        self.comments_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        self.comments_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.comments_box.add_css_class("comments-list-box")
        self.comments_scroll.set_child(self.comments_box)
        self.interaction_panel.append(self.comments_scroll)

        composer = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        composer.add_css_class("comment-composer-box")

        self.comment_entry = Gtk.Entry(placeholder_text="Add a comment…", hexpand=True)
        self.comment_entry.add_css_class("comment-entry")
        self.comment_entry.connect("activate", lambda *_: self._post_comment())

        self.gif_btn = Gtk.Button(label="GIF")
        self.gif_btn.add_css_class("composer-btn")
        self.gif_btn.add_css_class("gif-btn")
        self.gif_btn.connect("clicked", lambda *_: self._open_gif_picker())

        self.post_btn = Gtk.Button(label="Post")
        self.post_btn.add_css_class("composer-btn")
        self.post_btn.add_css_class("post-btn")
        self.post_btn.connect("clicked", lambda *_: self._post_comment())

        composer.append(self.comment_entry)
        composer.append(self.gif_btn)
        composer.append(self.post_btn)
        self.interaction_panel.append(composer)

    # --------------------------------------------------------------------------
    # Login Screen
    # --------------------------------------------------------------------------

    def _build_login_screen(self):
        page = Adw.ToolbarView()
        header = Adw.HeaderBar()
        header.set_title_widget(Adw.WindowTitle(title="Loops", subtitle="Entrar na conta"))
        page.add_top_bar(header)

        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16)
        body.set_valign(Gtk.Align.CENTER)
        body.set_halign(Gtk.Align.CENTER)
        body.set_size_request(420, -1)
        body.set_margin_start(24)
        body.set_margin_end(24)

        title = Gtk.Label(label="Entre no Loops")
        title.add_css_class("title-1")
        body.append(title)

        subtitle = Gtk.Label(
            label="Conecte seu servidor Fediverse / Pixelfed / Loops para assistir e interagir.",
            wrap=True,
            justify=Gtk.Justification.CENTER,
        )
        subtitle.add_css_class("dim-label")
        body.append(subtitle)

        self.server_entry = Gtk.Entry(text=DEFAULT_INSTANCE, placeholder_text="servidor, ex.: loops.video")
        self.server_entry.set_input_purpose(Gtk.InputPurpose.URL)
        body.append(self.server_entry)

        self.login_button = Gtk.Button(label="Entrar com o navegador")
        self.login_button.add_css_class("suggested-action")
        self.login_button.add_css_class("pill")
        self.login_button.connect("clicked", self._begin_login)
        body.append(self.login_button)

        self.login_status = Gtk.Label(wrap=True, selectable=True, justify=Gtk.Justification.CENTER)
        self.login_status.add_css_class("dim-label")
        body.append(self.login_status)

        self.login_fallback_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.login_fallback_box.set_visible(False)
        self.manual_auth_btn = Gtk.Button(label="Abrir link no navegador")
        self.copy_auth_btn = Gtk.Button(label="Copiar link de autorização")
        self.login_fallback_box.append(self.manual_auth_btn)
        self.login_fallback_box.append(self.copy_auth_btn)
        body.append(self.login_fallback_box)

        page.set_content(body)
        self.main_stack.add_named(page, "login")

    def _begin_login(self, *_args):
        if self.busy:
            return
        instance = self.server_entry.get_text().strip().lower()
        instance = instance.removeprefix("https://").removeprefix("http://").strip("/")
        if not instance or "/" in instance or " " in instance:
            self.login_status.set_text("Digite apenas o endereço do servidor, ex.: loops.video")
            return
        self._set_login_busy(True, "Conectando ao servidor e registrando aplicativo…")
        threading.Thread(target=self._oauth_flow, args=(instance,), daemon=True).start()

    def _oauth_flow(self, instance):
        server = None
        try:
            server = CallbackServer(("127.0.0.1", 0), OAuthCallbackHandler)
            port = server.server_address[1]
            redirect_uri = f"http://127.0.0.1:{port}/oauth-callback"
            state = secrets.token_urlsafe(24)

            server.auth_state = {
                "event": threading.Event(),
                "expected_state": state,
                "code": None,
                "error": None,
            }
            threading.Thread(target=server.serve_forever, daemon=True).start()

            app_data = soup_json(
                "POST",
                f"https://{instance}/api/v1/apps",
                form={
                    "client_name": "Loops Desktop GTK",
                    "redirect_uris[]": redirect_uri,
                    "scopes": SCOPES,
                    "website": "https://joinloops.org",
                },
            )

            client_id = app_data.get("client_id")
            client_secret = app_data.get("client_secret")
            if not client_id or not client_secret:
                raise RuntimeError("O servidor não retornou credenciais de aplicativo.")

            query = urllib.parse.urlencode({
                "client_id": client_id,
                "scope": SCOPES,
                "redirect_uri": redirect_uri,
                "response_type": "code",
                "state": state,
            })
            auth_url = f"https://{instance}/oauth/authorize?{query}"

            GLib.idle_add(self._setup_manual_auth_links, auth_url)
            GLib.idle_add(open_external_url, auth_url, self)
            GLib.idle_add(
                self.login_status.set_text,
                "Navegador aberto! Autorize o Loops na página web.\nRetornarei ao aplicativo automaticamente após a autorização.",
            )

            server.auth_state["event"].wait(600)
            auth = server.auth_state
            server.shutdown()
            server.server_close()
            server = None

            if auth["error"]:
                raise RuntimeError(f"Autorização recusada: {auth['error']}")
            if not auth["code"]:
                raise RuntimeError("Tempo limite de autorização esgotado.")

            GLib.idle_add(self.login_status.set_text, "Concluindo autorização e recebendo token…")
            token_data = soup_json(
                "POST",
                f"https://{instance}/oauth/token",
                form={
                    "grant_type": "authorization_code",
                    "code": auth["code"],
                    "client_id": client_id,
                    "client_secret": client_secret,
                    "redirect_uri": redirect_uri,
                },
            )
            token = token_data.get("access_token")
            if not token:
                raise RuntimeError("O servidor não retornou um token de acesso válido.")

            account = soup_json(
                "GET",
                f"https://{instance}/api/v1/account/info/self",
                token=token,
            )

            save_session({
                "instance": instance,
                "access_token": token,
                "account": account,
            })
            self.session = load_session()
            GLib.idle_add(self._login_succeeded)

        except Exception as error:
            if server:
                try:
                    server.shutdown()
                    server.server_close()
                except Exception:
                    pass
            GLib.idle_add(self._login_failed, str(error))

    def _setup_manual_auth_links(self, auth_url):
        self.login_fallback_box.set_visible(True)
        self.manual_auth_btn.connect("clicked", lambda *_: open_external_url(auth_url, self))
        self.copy_auth_btn.connect("clicked", lambda *_: self._copy_to_clipboard(auth_url))

    def _set_login_busy(self, busy, message=""):
        self.busy = busy
        self.login_button.set_sensitive(not busy)
        self.login_status.set_text(message)

    def _login_succeeded(self):
        self._set_login_busy(False)
        self.login_fallback_box.set_visible(False)
        self.show_feed()

    def _login_failed(self, message):
        self._set_login_busy(False, f"Falha no login: {message}")

    def show_login(self):
        if hasattr(self, "player") and self.player:
            self.player.set_playing(False)
        self.main_stack.set_visible_child_name("login")

    def show_feed(self):
        self.main_stack.set_visible_child_name("workspace")
        self._start_notification_polling()
        self._show_feed_page()
        self._load_feed()

    # --------------------------------------------------------------------------
    # Subpage: Video Creation / Upload with Live Preview
    # --------------------------------------------------------------------------

    def _build_create_page(self):
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        # Simple nav bar (no HeaderBar = no duplicate window buttons)
        nav = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        nav.add_css_class("subpage-nav")
        nav.set_margin_start(12)
        nav.set_margin_end(12)
        nav.set_margin_top(10)
        nav.set_margin_bottom(10)
        back = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text="Voltar ao Feed")
        back.add_css_class("flat")
        back.connect("clicked", lambda *_: self._show_feed_page())
        title_lbl = Gtk.Label(label="Publicar vídeo")
        title_lbl.add_css_class("title-4")
        title_lbl.set_hexpand(True)
        title_lbl.set_xalign(0)
        nav.append(back)
        nav.append(title_lbl)
        page.append(nav)

        sep = Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL)
        page.append(sep)

        scroll = Gtk.ScrolledWindow(vexpand=True)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        box.set_valign(Gtk.Align.CENTER)
        box.set_halign(Gtk.Align.CENTER)
        box.set_size_request(450, -1)
        box.set_margin_top(24)
        box.set_margin_bottom(24)
        scroll.set_child(box)
        page.append(scroll)

        # Video Preview Holder
        self.create_preview_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.create_preview_box.set_size_request(240, 320)
        self.create_preview_box.add_css_class("video-grid-thumb")
        self.create_preview_box.set_halign(Gtk.Align.CENTER)
        box.append(self.create_preview_box)

        self.create_file_label = Gtk.Label(label="Selecione um arquivo de vídeo (MP4)", wrap=True)
        self.create_file_label.add_css_class("dim-label")

        choose_btn = Gtk.Button(label="Escolher arquivo…")
        choose_btn.connect("clicked", self._choose_video)

        self.caption_entry = Gtk.Entry(placeholder_text="Escreva uma legenda…")

        publish_btn = Gtk.Button(label="Publicar vídeo")
        publish_btn.add_css_class("suggested-action")
        publish_btn.connect("clicked", self._publish_video)

        self.create_status = Gtk.Label(wrap=True, selectable=True)

        box.append(self.create_file_label)
        box.append(choose_btn)
        box.append(self.caption_entry)
        box.append(publish_btn)
        box.append(self.create_status)

        self.content_stack.add_named(page, "create")


    def _choose_video(self, *_args):
        chooser = Gtk.FileChooserNative.new(
            "Escolher vídeo", self, Gtk.FileChooserAction.OPEN, "Escolher", "Cancelar"
        )
        media_filter = Gtk.FileFilter()
        media_filter.set_name("Vídeos (MP4/WebM)")
        media_filter.add_mime_type("video/mp4")
        media_filter.add_mime_type("video/webm")
        chooser.add_filter(media_filter)
        chooser.connect("response", self._video_chosen)
        chooser.show()

    def _video_chosen(self, chooser, response):
        if response == Gtk.ResponseType.ACCEPT:
            gfile = chooser.get_file()
            if gfile:
                self.selected_video_path = gfile.get_path()
                self.create_file_label.set_text(f"Selecionado: {Path(self.selected_video_path).name}")

                # Live preview of selected video
                child = self.create_preview_box.get_first_child()
                while child:
                    nxt = child.get_next_sibling()
                    self.create_preview_box.remove(child)
                    child = nxt

                if self.create_player:
                    self.create_player.stop()

                uri = f"file://{self.selected_video_path}"
                self.create_player = GstPlayer(muted=False, loop=True, autoplay=True)
                self.create_player.load_uri(uri, autoplay=True)
                self.create_preview_box.append(self.create_player.picture)

        chooser.destroy()

    def _publish_video(self, *_args):
        if not getattr(self, "selected_video_path", None):
            self.create_status.set_text("Escolha um arquivo de vídeo primeiro.")
            return
        caption = self.caption_entry.get_text().strip()
        self.create_status.set_text("Enviando vídeo para o servidor…")

        def upload():
            try:
                video_data = Path(self.selected_video_path).read_bytes()
                mime, _ = mimetypes.guess_type(self.selected_video_path)
                mime = mime or "video/mp4"

                session = Soup.Session.new()
                session.set_timeout(120)
                session.set_user_agent(USER_AGENT)

                multipart = Soup.Multipart.new(Soup.FORM_MIME_TYPE_MULTIPART)
                multipart.append_form_string("caption", caption)
                multipart.append_form_string("visibility", "public")
                multipart.append_form_string("is_local", "1")
                multipart.append_form_string("is_sensitive", "0")

                buf = GLib.Bytes.new(video_data)
                multipart.append_form_file(
                    "video",
                    Path(self.selected_video_path).name,
                    mime,
                    buf,
                )

                msg = Soup.Message.new_from_multipart(
                    f"https://{self.session['instance']}/api/v1/studio/upload",
                    multipart,
                )
                msg.get_request_headers().append("Authorization", f"Bearer {self.session['access_token']}")
                res = session.send_and_read(msg, None)

                if msg.get_status() in (200, 201):
                    GLib.idle_add(self.create_status.set_text, "Vídeo publicado com sucesso!")
                    GLib.idle_add(self._show_feed_page)
                    GLib.idle_add(self._load_feed)
                else:
                    GLib.idle_add(self.create_status.set_text, f"Falha no envio: HTTP {msg.get_status()}")
            except Exception as e:
                GLib.idle_add(self.create_status.set_text, f"Erro ao enviar vídeo: {e}")

        threading.Thread(target=upload, daemon=True).start()

    # --------------------------------------------------------------------------
    # Subpage: Settings
    # --------------------------------------------------------------------------

    def _build_settings_page(self):
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        nav = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        nav.add_css_class("subpage-nav")
        nav.set_margin_start(12)
        nav.set_margin_end(12)
        nav.set_margin_top(10)
        nav.set_margin_bottom(10)
        back = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text="Voltar ao Feed")
        back.add_css_class("flat")
        back.connect("clicked", lambda *_: self._show_feed_page())
        title_lbl = Gtk.Label(label="Configurações")
        title_lbl.add_css_class("title-4")
        title_lbl.set_hexpand(True)
        title_lbl.set_xalign(0)
        nav.append(back)
        nav.append(title_lbl)
        page.append(nav)

        sep = Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL)
        page.append(sep)

        scroll = Gtk.ScrolledWindow(vexpand=True)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16)
        box.set_margin_start(32)
        box.set_margin_end(32)
        box.set_margin_top(24)
        box.set_margin_bottom(24)
        box.set_size_request(500, -1)
        box.set_halign(Gtk.Align.CENTER)
        scroll.set_child(box)
        page.append(scroll)

        self.account_info_label = Gtk.Label(xalign=0, wrap=True)
        self.account_info_label.add_css_class("heading")
        box.append(self.account_info_label)

        account_title = Gtk.Label(label="Conta e privacidade", xalign=0)
        account_title.add_css_class("heading")
        box.append(account_title)
        edit_profile_button = Gtk.Button(label="Editar perfil")
        edit_profile_button.set_halign(Gtk.Align.FILL)
        edit_profile_button.connect("clicked", lambda *_: self._open_profile_editor())
        box.append(edit_profile_button)
        privacy_button = Gtk.Button(label="Privacidade e segurança")
        privacy_button.set_halign(Gtk.Align.FILL)
        privacy_button.connect("clicked", lambda *_: self._open_privacy_settings())
        box.append(privacy_button)

        theme_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        lbl_theme = Gtk.Label(label="Tema / Aparência", xalign=0, hexpand=True)
        self.theme_choice = Gtk.DropDown.new_from_strings(["Usar o sistema", "Claro", "Escuro"])
        self.theme_choice.connect("notify::selected", self._save_theme)
        theme_row.append(lbl_theme)
        theme_row.append(self.theme_choice)
        box.append(theme_row)

        translation_title = Gtk.Label(label="Tradução local de comentários", xalign=0)
        translation_title.add_css_class("heading")
        box.append(translation_title)
        translation_description = Gtk.Label(
            label=(
                "Detecta o idioma automaticamente e traduz somente quando você pedir. "
                "O Argos Translate processa no aparelho; o modelo de cada par é baixado "
                "uma vez e fica salvo para uso offline."
            ),
            xalign=0,
            wrap=True,
        )
        translation_description.add_css_class("dim-label")
        box.append(translation_description)

        language_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        language_label = Gtk.Label(label="Traduzir para", xalign=0, hexpand=True)
        self.translation_language_choice = Gtk.DropDown.new_from_strings(
            [label for _code, label in TRANSLATION_LANGUAGES]
        )
        self.translation_language_choice.connect(
            "notify::selected", self._save_translation_language
        )
        language_row.append(language_label)
        language_row.append(self.translation_language_choice)
        box.append(language_row)

        logout_btn = Gtk.Button(label="Sair desta conta")
        logout_btn.add_css_class("destructive-action")
        logout_btn.connect("clicked", self._logout)
        box.append(logout_btn)

        self.content_stack.add_named(page, "settings")


    def _update_settings_display(self):
        profile = (self.session or {}).get("account") or {}
        username = profile.get("username") or profile.get("acct") or ""
        instance = (self.session or {}).get("instance", "")
        self.account_info_label.set_text(f"Conectado como @{username}\nServidor: {instance}")

        settings = load_preferences()
        theme = settings.get("theme", "system")
        idx = {"system": 0, "light": 1, "dark": 2}.get(theme, 0)
        self.theme_choice.set_selected(idx)
        target_language = settings.get("translation_language", "pt")
        language_idx = next(
            (i for i, (code, _label) in enumerate(TRANSLATION_LANGUAGES) if code == target_language),
            0,
        )
        self.translation_language_choice.set_selected(language_idx)

    def _save_translation_language(self, *_args):
        selected = self.translation_language_choice.get_selected()
        if selected >= len(TRANSLATION_LANGUAGES):
            return
        pref = load_preferences()
        pref["translation_language"] = TRANSLATION_LANGUAGES[selected][0]
        save_preferences(pref)

    def _save_theme(self, *_args):
        selected = self.theme_choice.get_selected()
        theme = {0: "system", 1: "light", 2: "dark"}.get(selected, "system")
        pref = load_preferences()
        pref["theme"] = theme
        save_preferences(pref)
        style = Adw.StyleManager.get_default()
        style.set_color_scheme({
            "system": Adw.ColorScheme.DEFAULT,
            "light": Adw.ColorScheme.FORCE_LIGHT,
            "dark": Adw.ColorScheme.FORCE_DARK,
        }.get(theme, Adw.ColorScheme.DEFAULT))

    def _setup_navigation_gestures(self):
        """Use horizontal two-finger trackpad scrolls for page history."""
        self._navigation_back_stack = []
        self._navigation_forward_stack = []
        self._navigation_suppress_history = False
        self._navigation_scroll_delta = 0.0
        self._navigation_gesture = Gtk.EventControllerScroll.new(
            Gtk.EventControllerScrollFlags.BOTH_AXES
            | Gtk.EventControllerScrollFlags.KINETIC
        )
        self._navigation_gesture.connect("scroll", self._on_navigation_scroll)
        self._navigation_gesture.connect("scroll-end", self._on_navigation_scroll_end)
        self._navigation_gesture.connect("decelerate", self._on_navigation_decelerate)
        self._navigation_gesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        self.content_stack.add_controller(self._navigation_gesture)
        self._navigation_current_page = self.content_stack.get_visible_child_name()
        self.content_stack.connect("notify::visible-child-name", self._on_visible_page_changed)

    def _on_visible_page_changed(self, stack, _property):
        name = stack.get_visible_child_name()
        previous = self._navigation_current_page
        self._navigation_current_page = name
        if self._navigation_suppress_history or not previous or not name or previous == name:
            return
        self._navigation_back_stack.append(previous)
        if len(self._navigation_back_stack) > 80:
            del self._navigation_back_stack[:-80]
        self._navigation_forward_stack.clear()

    def _on_navigation_scroll(self, _controller, dx, dy):
        # Ignore vertical wheel/trackpad movement; feed videos keep their own
        # vertical paging gesture. Horizontal streams stay unconsumed so nested
        # horizontal carousels continue to scroll normally.
        if abs(dx) <= max(0.01, abs(dy) * 1.15):
            return False
        self._navigation_scroll_delta += dx
        return False

    def _on_navigation_scroll_end(self, controller):
        delta = self._navigation_scroll_delta
        self._navigation_scroll_delta = 0.0
        try:
            unit = controller.get_unit()
        except Exception:
            unit = None
        surface_unit = getattr(getattr(Gdk, "ScrollUnit", None), "SURFACE", None)
        threshold = 55.0 if surface_unit is not None and unit == surface_unit else 1.25
        if abs(delta) < threshold:
            return
        # In GTK scroll deltas describe content movement: a leftward delta is a
        # rightward finger swipe, which is the conventional Back gesture.
        self._navigate_history(-1 if delta < 0 else 1)

    def _on_navigation_decelerate(self, _controller, _velocity_x, _velocity_y):
        # Some touchpads emit deceleration instead of scroll-end at gesture end.
        self._on_navigation_scroll_end(self._navigation_gesture)

    def _navigate_history(self, direction):
        source = self._navigation_back_stack if direction < 0 else self._navigation_forward_stack
        destination = self._navigation_forward_stack if direction < 0 else self._navigation_back_stack
        if not source:
            return False
        target = source.pop()
        current = self.content_stack.get_visible_child_name()
        if current and current != target:
            destination.append(current)
        self._navigation_suppress_history = True
        try:
            if target == "feed":
                self._show_feed_page()
            else:
                self._show_page(target)
            self._sync_dock_to_page(target)
            self._navigation_current_page = target
        finally:
            self._navigation_suppress_history = False
        return True

    def _sync_dock_to_page(self, name):
        if name == "feed":
            dock_name = "Home"
        elif name.startswith("profile_"):
            dock_name = "Profile"
        else:
            dock_name = {
                "explore_full": "Explore",
                "search_view": "Search",
                "following_suggestions": "Following",
                "notifications": "Notifications",
                "studio": "Loops Studio",
                "messages": "Messages",
                "create": "Create",
                "settings": "Settings",
            }.get(name)
        if dock_name:
            self._set_active_dock_button(dock_name)

    def _show_page(self, name):
        if hasattr(self, "player") and self.player:
            self.player.set_playing(False)
        if name == "settings":
            self._update_settings_display()
        self.content_stack.set_visible_child_name(name)
        # sync dock active state
        dock_map = {
            "create": "Create",
            "settings": "Settings",
            "notifications": "Notifications",
            "studio": "Loops Studio",
        }
        if name in dock_map:
            self._set_active_dock_button(dock_map[name])

    def _make_subpage(self, title, back_label="Voltar ao Feed"):
        """Build an in-content title row without another window-controls bar."""
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        nav = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        nav.add_css_class("subpage-nav")
        nav.set_margin_start(12)
        nav.set_margin_end(12)
        nav.set_margin_top(8)
        nav.set_margin_bottom(8)

        back = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text=back_label)
        back.add_css_class("flat")
        back.connect("clicked", lambda *_: self._show_feed_page())
        title_label = Gtk.Label(label=title, xalign=0, hexpand=True)
        title_label.add_css_class("title-4")
        nav.append(back)
        nav.append(title_label)
        page.append(nav)
        page.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        return page


    def _show_feed_page(self):
        self.content_stack.set_visible_child_name("feed")
        self._set_active_dock_button("Home")
        if hasattr(self, "player") and self.player and self.player.uri:
            self.player.set_playing(True)

    # --------------------------------------------------------------------------
    # Feed Engine & Switching
    # --------------------------------------------------------------------------

    def _set_feed_scope(self, scope):
        self.feed_scope = scope
        self.btn_following.remove_css_class("active")
        self.btn_local.remove_css_class("active")
        self.btn_for_you.remove_css_class("active")

        if scope == "following":
            self.btn_following.add_css_class("active")
        elif scope == "local":
            self.btn_local.add_css_class("active")
        else:
            self.btn_for_you.add_css_class("active")

        self._show_feed_page()
        self._load_feed()

    def _load_feed(self):
        if not self.session:
            self.show_login()
            return
        self.feed_cursor = None
        self.videos = []
        self.loading_more = False
        self.feed_status.set_text("Carregando vídeos…")
        self.feed_status.set_visible(True)
        threading.Thread(target=self._fetch_feed, args=(None, False), daemon=True).start()

    def _fetch_feed(self, cursor=None, append=False):
        try:
            if self.feed_scope == "following":
                route = "/api/v1/feed/following"
            elif self.feed_scope == "local":
                route = "/api/v1/feed/for-you"
            else:
                route = "/api/v0/feed/recommended"

            if cursor:
                route += f"?cursor={urllib.parse.quote(str(cursor))}"

            try:
                payload = soup_json(
                    "GET",
                    f"https://{self.session['instance']}{route}",
                    token=self.session["access_token"],
                )
            except RuntimeError as route_err:
                if route.startswith("/api/v0/"):
                    payload = soup_json(
                        "GET",
                        f"https://{self.session['instance']}/api/v1/feed/for-you",
                        token=self.session["access_token"],
                    )
                else:
                    raise route_err

            meta = payload.get("meta") or {} if isinstance(payload, dict) else {}
            data = payload
            if isinstance(payload, dict):
                data = payload.get("data") or payload.get("items") or payload.get("videos") or []
            videos = [item for item in data if isinstance(item, dict)] if isinstance(data, list) else []

            GLib.idle_add(self._feed_loaded, videos, None, meta.get("next_cursor"), append)
        except Exception as error:
            GLib.idle_add(self._feed_loaded, [], str(error), None, append)

    def _feed_loaded(self, videos, error, cursor, append):
        self.loading_more = False
        if append:
            self.videos.extend(videos)
        else:
            self.videos = videos
            self.video_index = 0

        if cursor:
            self.feed_cursor = cursor

        if error:
            self.feed_status.set_text(f"Erro ao carregar: {error}")
            self.feed_status.set_visible(True)
        elif not self.videos:
            self.feed_status.set_text("Nenhum vídeo encontrado.")
            self.feed_status.set_visible(True)
        else:
            self.feed_status.set_text("")
            self.feed_status.set_visible(False)

        self._show_video(self.video_index)

    def _set_feed_status(self, text):
        text = str(text or "")
        self.feed_status.set_text(text)
        self.feed_status.set_visible(bool(text))

    def _on_video_scroll(self, _controller, _dx, dy):
        if dy > 0:
            self._show_video(self.video_index + 1)
            return True
        elif dy < 0:
            self._show_video(self.video_index - 1)
            return True
        return False

    def _setup_keyboard_shortcuts(self):
        controller = Gtk.EventControllerKey.new()
        controller.connect("key-pressed", self._on_key_pressed)
        self.add_controller(controller)

    def _on_key_pressed(self, _controller, keyval, _keycode, _state):
        if keyval == Gdk.KEY_space:
            self._toggle_play_pause()
            return True
        elif keyval in (Gdk.KEY_Down, Gdk.KEY_Page_Down):
            self._show_video(self.video_index + 1)
            return True
        elif keyval in (Gdk.KEY_Up, Gdk.KEY_Page_Up):
            self._show_video(self.video_index - 1)
            return True
        elif keyval in (Gdk.KEY_m, Gdk.KEY_M):
            self._toggle_video_sound()
            return True
        elif keyval in (Gdk.KEY_f, Gdk.KEY_F):
            self._toggle_fullscreen()
            return True
        return False

    def _video_fields(self, item):
        if not isinstance(item, dict):
            return None, "", ""
        media = item.get("media") or item.get("video") or {}
        url = None
        if isinstance(media, dict):
            url = (
                media.get("src_url")
                or media.get("url")
                or media.get("playback_url")
                or media.get("video_url")
            )
        if not url:
            for att in item.get("media_attachments", []):
                if isinstance(att, dict) and att.get("type") in ("video", "gifv"):
                    url = att.get("url") or att.get("remote_url")
                    break

        if url and url.startswith("/"):
            inst = (self.session or {}).get("instance", "loops.video")
            url = f"https://{inst}{url}"

        author = item.get("account") or item.get("user") or {}
        name = author.get("display_name") or author.get("username") or author.get("acct") or "Loops"
        caption = item.get("caption") or item.get("description") or ""
        return url, name, caption

    def _show_video(self, index):
        if index < 0:
            return
        if self.videos and index >= len(self.videos):
            if self.feed_cursor and not self.loading_more:
                self.loading_more = True
                self.feed_status.set_text("Carregando mais vídeos…")
                self.feed_status.set_visible(True)
                threading.Thread(target=self._fetch_feed, args=(self.feed_cursor, True), daemon=True).start()
            return

        if not self.videos:
            self.player.set_playing(False)
            self._update_interaction_panel_empty()
            return

        self.video_index = min(index, len(self.videos) - 1)
        item = self.videos[self.video_index]
        url, author, caption = self._video_fields(item)

        if url:
            # Seamless URI transition (no widget recreation!)
            self.player.load_uri(url, autoplay=True)
            self.ctrl_play_btn.set_icon_name("media-playback-pause-symbolic")
            self.play_overlay_btn.set_visible(False)
        else:
            self.player.set_playing(False)
            self.play_overlay_btn.set_visible(False)

        if getattr(self, "mpris", None):
            self.mpris.set_track(item, url or "", author, caption)
        self._update_interaction_panel(item, author)
        self._load_comments(item)

    def _toggle_play_pause(self):
        playing = self.player.toggle_playing()
        self.ctrl_play_btn.set_icon_name(
            "media-playback-pause-symbolic" if playing else "media-playback-start-symbolic"
        )
        self.play_overlay_btn.set_visible(not playing)

    def _toggle_video_sound(self):
        pref = load_preferences()
        muted = not pref.get("video_muted", False)
        pref["video_muted"] = muted
        save_preferences(pref)
        self.player.set_muted(muted)
        if getattr(self, "mpris", None):
            self.mpris.sync_volume()
        self.ctrl_volume_btn.set_icon_name(
            "audio-volume-muted-symbolic" if muted else "audio-volume-high-symbolic"
        )

    def _on_progress_tick(self):
        if not hasattr(self, "player") or not self.player or self.is_seeking:
            return True
        pos, dur = self.player.update_position_and_duration()
        if dur > 0:
            self.progress_scale.set_range(0, dur)
            self.progress_scale.set_value(pos)
            self.lbl_time_pos.set_text(self._format_seconds(pos))
            self.lbl_time_dur.set_text(self._format_seconds(dur))
        if getattr(self, "mpris", None):
            self.mpris.refresh()
        return True

    def _on_scale_change_value(self, _scale, _scroll, value):
        self.is_seeking = True
        self.player.seek(value)
        self.is_seeking = False
        return False

    def _format_seconds(self, s):
        mins = int(s) // 60
        secs = int(s) % 60
        return f"{mins}:{secs:02d}"

    def _toggle_fullscreen(self):
        if self.is_fullscreen():
            self.unfullscreen()
            self.ctrl_fullscreen_btn.set_icon_name("view-fullscreen-symbolic")
        else:
            self.fullscreen()
            self.ctrl_fullscreen_btn.set_icon_name("view-restore-symbolic")

    def _download_current_video(self):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        url, _author, _caption = self._video_fields(item)
        if not url:
            return

        download_dir = Path(
            GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_DOWNLOAD) or (Path.home() / "Downloads")
        )
        download_dir.mkdir(parents=True, exist_ok=True)
        vid_id = item.get("id") or secrets.token_hex(4)
        target = download_dir / f"loops_{vid_id}.mp4"

        def download():
            try:
                GLib.idle_add(self._set_feed_status, "Baixando vídeo…")
                session = Soup.Session.new()
                session.set_user_agent(USER_AGENT)
                msg = Soup.Message.new("GET", url)
                res = session.send_and_read(msg, None)
                if msg.get_status() == 200 and res:
                    target.write_bytes(res.get_data())
                    GLib.idle_add(self._set_feed_status, f"Vídeo salvo em Downloads/loops_{vid_id}.mp4")
                else:
                    GLib.idle_add(self._set_feed_status, f"Falha ao baixar vídeo: HTTP {msg.get_status()}")
            except Exception as e:
                GLib.idle_add(self._set_feed_status, f"Erro no download: {e}")

        threading.Thread(target=download, daemon=True).start()

    # --------------------------------------------------------------------------
    # Right Panel: Interactions & Comments
    # --------------------------------------------------------------------------

    def _update_interaction_panel(self, item, author_name):
        has_liked = bool(item.get("has_liked"))
        has_bookmarked = bool(item.get("has_bookmarked"))
        author = item.get("account") or item.get("user") or {}
        is_following = bool(author.get("is_following"))

        self.btn_like.set_label("♥ Liked" if has_liked else "♡ Like")
        if has_liked:
            self.btn_like.add_css_class("active-like")
        else:
            self.btn_like.remove_css_class("active-like")

        self.btn_save.set_label("★ Saved" if has_bookmarked else "☆ Save")
        if has_bookmarked:
            self.btn_save.add_css_class("active-save")
        else:
            self.btn_save.remove_css_class("active-save")

        self.btn_subscribe.set_label("✓ Subbed" if is_following else "🔔 Sub")
        if is_following:
            self.btn_subscribe.add_css_class("active-sub")
        else:
            self.btn_subscribe.remove_css_class("active-sub")

    def _update_interaction_panel_empty(self):
        self.btn_like.set_sensitive(False)
        self.btn_share.set_sensitive(False)
        self.btn_subscribe.set_sensitive(False)
        self.btn_profile.set_sensitive(False)
        self.btn_save.set_sensitive(False)
        self._clear_comments_box()

    def _toggle_like(self, *_args):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        liked = not bool(item.get("has_liked"))
        action = "like" if liked else "unlike"
        item["has_liked"] = liked
        self._update_interaction_panel(item, "")

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/video/{action}/{urllib.parse.quote(str(item['id']))}",
                    token=self.session["access_token"],
                    form={},
                )
            except Exception as e:
                print(f"Error toggling like: {e}")

        threading.Thread(target=send, daemon=True).start()

    def _toggle_bookmark(self, *_args):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        saved = not bool(item.get("has_bookmarked"))
        action = "bookmark" if saved else "unbookmark"
        item["has_bookmarked"] = saved
        self._update_interaction_panel(item, "")

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/video/{action}/{urllib.parse.quote(str(item['id']))}",
                    token=self.session["access_token"],
                    form={},
                )
            except Exception as e:
                print(f"Error toggling bookmark: {e}")

        threading.Thread(target=send, daemon=True).start()

    def _toggle_author_follow(self, *_args):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        author = item.get("account") or item.get("user") or {}
        author_id = author.get("id")
        if not author_id:
            return
        is_following = bool(author.get("is_following"))
        action = "unfollow" if is_following else "follow"
        author["is_following"] = not is_following
        self._update_interaction_panel(item, "")

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/account/{action}/{urllib.parse.quote(str(author_id))}",
                    token=self.session["access_token"],
                )
            except Exception as e:
                print(f"Error following author: {e}")

        threading.Thread(target=send, daemon=True).start()

    def _share_video(self, *_args):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        inst = (self.session or {}).get("instance", "loops.video")
        url = item.get("url") or f"https://{inst}/p/{item.get('id')}"
        self._copy_to_clipboard(url)
        self.feed_status.set_text("Link copiado para a área de transferência!")
        self.feed_status.set_visible(True)

    def _copy_to_clipboard(self, text):
        display = Gdk.Display.get_default()
        if display:
            clipboard = display.get_clipboard()
            clipboard.set(text)

    def _open_current_author_profile(self, *_args):
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        author = item.get("account") or item.get("user") or {}
        author_id = author.get("id")
        if author_id:
            self._open_profile_view(account_id=author_id)

    # --------------------------------------------------------------------------
    # Comments Engine with Like & Avatar Support
    # --------------------------------------------------------------------------

    def _clear_comments_box(self):
        child = self.comments_box.get_first_child()
        while child:
            following = child.get_next_sibling()
            self.comments_box.remove(child)
            child = following

    def _load_comments(self, item):
        self._clear_comments_box()
        loading_lbl = Gtk.Label(label="Carregando comentários…", wrap=True)
        loading_lbl.add_css_class("dim-label")
        self.comments_box.append(loading_lbl)
        threading.Thread(target=self._fetch_comments_worker, args=(item,), daemon=True).start()

    def _fetch_comments_worker(self, item):
        video_id = item.get("id")
        try:
            payload = soup_json(
                "GET",
                f"https://{self.session['instance']}/api/v1/video/comments/{urllib.parse.quote(str(video_id))}",
                token=self.session["access_token"],
            )
            comments = payload
            if isinstance(payload, dict):
                comments = payload.get("data") or payload.get("comments") or payload.get("items") or []
            GLib.idle_add(self._render_comments, item, comments, None)
        except Exception as error:
            GLib.idle_add(self._render_comments, item, [], str(error))

    def _render_comments(self, item, comments, error):
        self._clear_comments_box()
        if error:
            lbl = Gtk.Label(label=f"Não foi possível carregar comentários: {error}", wrap=True)
            self.comments_box.append(lbl)
            return

        if not comments:
            empty_lbl = Gtk.Label(label="Nenhum comentário ainda. Seja o primeiro!", wrap=True)
            empty_lbl.add_css_class("dim-label")
            empty_lbl.set_margin_top(16)
            self.comments_box.append(empty_lbl)
            return

        video_id = str(item.get("id"))
        for comment in comments:
            if not isinstance(comment, dict):
                continue
            card = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
            card.add_css_class("comment-card")
            card.set_margin_bottom(4)

            acc = comment.get("account") or comment.get("user") or {}
            avatar_url = acc.get("avatar")
            author_id = acc.get("id")
            author_name = acc.get("display_name") or acc.get("username") or "Usuário"

            # ── Clickable avatar button (42px circle) ──────────────────────────
            avatar_btn = Gtk.Button()
            avatar_btn.add_css_class("comment-avatar-btn")
            avatar_btn.set_size_request(42, 42)
            avatar_btn.set_halign(Gtk.Align.START)
            avatar_btn.set_valign(Gtk.Align.START)
            avatar_btn.set_hexpand(False)
            avatar_btn.set_vexpand(False)
            avatar_btn.set_overflow(Gtk.Overflow.HIDDEN)
            avatar_img = IMAGE_CACHE.make_avatar(avatar_url, size=42)
            avatar_btn.set_child(avatar_img)
            if author_id:
                avatar_btn.connect(
                    "clicked",
                    lambda _b, aid=author_id: self._open_profile_view(aid),
                )
            card.append(avatar_btn)

            # ── Center: bold username button + comment text ────────────────────
            details_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
            details_box.set_hexpand(True)

            name_btn = Gtk.Button(label=author_name)
            name_btn.add_css_class("comment-author-btn")
            name_btn.set_halign(Gtk.Align.START)
            if author_id:
                name_btn.connect(
                    "clicked",
                    lambda _b, aid=author_id: self._open_profile_view(aid),
                )
            details_box.append(name_btn)

            # Comment text
            text = (
                comment.get("caption")
                or comment.get("comment")
                or comment.get("content")
                or comment.get("text")
                or ""
            )
            if text:
                lbl_text = Gtk.Label(label=text, xalign=0, wrap=True, selectable=True)
                lbl_text.add_css_class("comment-text")
                details_box.append(lbl_text)

                translation_button = Gtk.Button(label="Traduzir")
                translation_button.add_css_class("flat")
                translation_button.set_halign(Gtk.Align.START)
                translation_button.set_tooltip_text("Traduzir este comentário localmente")
                translation_result = Gtk.Label(xalign=0, wrap=True, selectable=True)
                translation_result.add_css_class("comment-translation")
                translation_result.set_visible(False)
                translation_state = {"result": None}
                translation_button.connect(
                    "clicked",
                    lambda button, source=text, result=translation_result, state=translation_state:
                    self._translate_comment_clicked(button, source, result, state),
                )
                details_box.append(translation_button)
                details_box.append(translation_result)

            # Loops can return media as a list, a single object, or nested under
            # `item`/`gif`; normalize these forms before creating the preview.
            media = (
                comment.get("media")
                or comment.get("media_attachments")
                or comment.get("attachments")
                or comment.get("gif")
                or []
            )
            if isinstance(media, (dict, str)):
                media = [media]
            if isinstance(media, list):
                for attachment in media:
                    if not isinstance(attachment, dict):
                        gif_url, video_url = self._comment_gif_urls(attachment)
                        mime = "video/webm" if video_url.lower().split("?", 1)[0].endswith(".webm") else "video/mp4"
                    elif attachment.get("provider") == "klipy" and attachment.get("url"):
                        gif_url = attachment.get("url")
                        video_url = gif_url if (attachment.get("mime") or "").lower().startswith("video/") else ""
                        mime = attachment.get("mime") or "image/gif"
                    else:
                        gif_url, video_url = self._comment_gif_urls(attachment)
                        mime = "video/webm" if video_url.lower().split("?", 1)[0].endswith(".webm") else "video/mp4"
                    if not gif_url and not video_url:
                        continue
                    if video_url:
                        gif_view = IMAGE_CACHE.make_autoplay_video(
                            video_url, mime=mime, width=140, height=140
                        )
                    else:
                        gif_view = IMAGE_CACHE.make_animated_media(
                            gif_url,
                            width=140,
                            height=140,
                            allow_video_fallback=False,
                        )
                    gif_view.set_margin_top(4)
                    details_box.append(gif_view)

            card.append(details_box)

            # ── Right: like button ─────────────────────────────────────────────
            comment_id = str(comment.get("id", ""))
            is_liked = bool(comment.get("liked") or comment.get("has_liked"))
            likes_count = int(comment.get("likes") or comment.get("likes_count") or 0)

            like_btn = Gtk.Button()
            like_btn.add_css_class("comment-like-btn")
            like_btn.set_valign(Gtk.Align.CENTER)
            self._update_comment_like_button(like_btn, is_liked, likes_count)

            like_btn.connect(
                "clicked",
                lambda _btn, cid=comment_id, c=comment, b=like_btn: self._toggle_comment_like(video_id, cid, c, b),
            )
            card.append(like_btn)

            self.comments_box.append(card)

    def _translate_comment_clicked(self, button, original_text, result_label, state):
        if state.get("result") is not None:
            visible = not result_label.get_visible()
            result_label.set_visible(visible)
            button.set_label("Ocultar tradução" if visible else "Ver tradução")
            return
        if not button.get_sensitive():
            return

        target_code = load_preferences().get("translation_language", "pt")
        button.set_sensitive(False)
        button.set_label("Traduzindo localmente…")
        result_label.set_text("Reconhecendo o idioma e preparando o modelo offline…")
        result_label.set_visible(True)
        threading.Thread(
            target=self._translate_comment_worker,
            args=(button, original_text, result_label, state, target_code),
            daemon=True,
        ).start()

    def _translate_comment_worker(self, button, original_text, result_label, state, target_code):
        try:
            model_data = Path(GLib.get_user_data_dir()) / "loops" / "translation" / "argos"
            translated, source_code = translate_comment_locally(
                original_text, target_code, model_data
            )
            GLib.idle_add(
                self._finish_comment_translation,
                button,
                result_label,
                state,
                translated,
                source_code,
                target_code,
                None,
            )
        except Exception as error:
            GLib.idle_add(
                self._finish_comment_translation,
                button,
                result_label,
                state,
                None,
                None,
                target_code,
                str(error),
            )

    def _finish_comment_translation(
        self, button, result_label, state, translated, source_code, target_code, error
    ):
        button.set_sensitive(True)
        if error:
            result_label.set_text(error)
            button.set_label("Tentar novamente")
            return GLib.SOURCE_REMOVE

        labels = dict(TRANSLATION_LANGUAGES)
        source_name = labels.get(source_code, source_code)
        target_name = labels.get(target_code, target_code)
        if translated is None:
            result_label.set_text(f"Este comentário já está em {target_name}.")
        else:
            result_label.set_text(f"{source_name} → {target_name}: {translated}")
        state["result"] = result_label.get_text()
        button.set_label("Ocultar tradução")
        return GLib.SOURCE_REMOVE

    @staticmethod
    def _comment_gif_urls(media):
        """Extract playable and image URLs from Loops/Klipy comment media."""
        video_urls = []
        image_urls = []
        seen = set()

        def visit(value, key=""):
            if isinstance(value, str):
                url = value.strip()
                if not url.startswith(("https://", "http://")) or url in seen:
                    return
                seen.add(url)
                lowered_key = key.lower()
                lowered_url = url.lower().split("?", 1)[0]
                if any(tag in lowered_key for tag in ("webm", "mp4", "video")) or lowered_url.endswith((".webm", ".mp4", ".m4v")):
                    video_urls.append(url)
                else:
                    image_urls.append(url)
                return
            if isinstance(value, dict):
                for child_key, child in value.items():
                    visit(child, f"{key}.{child_key}" if key else str(child_key))
            elif isinstance(value, (list, tuple)):
                for child in value:
                    visit(child, key)

        visit(media)
        return (image_urls[0] if image_urls else "", video_urls[0] if video_urls else "")

    def _update_comment_like_button(self, button, liked, count):
        label_text = f"♥ {count}" if liked else (f"♡ {count}" if count > 0 else "♡")
        button.set_label(label_text)
        if liked:
            button.add_css_class("liked")
        else:
            button.remove_css_class("liked")

    def _toggle_comment_like(self, video_id, comment_id, comment_obj, button):
        is_liked = bool(comment_obj.get("liked") or comment_obj.get("has_liked"))
        new_liked = not is_liked
        comment_obj["liked"] = new_liked
        comment_obj["has_liked"] = new_liked

        count = int(comment_obj.get("likes") or comment_obj.get("likes_count") or 0)
        new_count = count + 1 if new_liked else max(0, count - 1)
        comment_obj["likes"] = new_count
        self._update_comment_like_button(button, new_liked, new_count)

        action = "like" if new_liked else "unlike"
        def worker():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/comments/{action}/{urllib.parse.quote(video_id)}/{urllib.parse.quote(comment_id)}",
                    token=self.session["access_token"],
                    form={},
                )
            except Exception as e:
                print(f"Error toggling comment like: {e}")

        threading.Thread(target=worker, daemon=True).start()

    def _post_comment(self):
        text = self.comment_entry.get_text().strip()
        if not text or not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        self.comment_entry.set_text("")
        self.comment_entry.set_sensitive(False)

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/video/comments/{urllib.parse.quote(str(item['id']))}",
                    token=self.session["access_token"],
                    json_body={"comment": text},
                )
                self._fetch_comments_worker(item)
            except Exception as e:
                print(f"Error posting comment: {e}")
            finally:
                GLib.idle_add(self.comment_entry.set_sensitive, True)

        threading.Thread(target=send, daemon=True).start()

    def _open_gif_picker(self):
        """Klipy GIF picker — search uses ?q=, clicking a GIF sends it directly as a comment."""
        if not self.videos or self.video_index >= len(self.videos):
            return
        item = self.videos[self.video_index]
        video_id = str(item.get("id"))

        dialog = Gtk.Dialog(title="Escolher GIF", transient_for=self, modal=True)
        dialog.set_default_size(480, 560)
        dialog.add_button("Fechar", Gtk.ResponseType.CLOSE)
        area = dialog.get_content_area()
        area.set_spacing(10)

        search_entry = Gtk.SearchEntry(placeholder_text="Buscar GIFs…")
        area.append(search_entry)

        scroll = Gtk.ScrolledWindow(vexpand=True)
        flow = Gtk.FlowBox()
        flow.set_valign(Gtk.Align.START)
        flow.set_min_children_per_line(2)
        flow.set_max_children_per_line(4)
        flow.set_homogeneous(True)
        flow.set_selection_mode(Gtk.SelectionMode.NONE)
        scroll.set_child(flow)
        area.append(scroll)

        status = Gtk.Label(label="Carregando GIFs do Klipy…", wrap=True)
        area.append(status)

        dialog.connect("response", lambda d, _r: d.destroy())
        dialog.present()

        # Debounce timer id
        self._gif_search_timer = None

        def fetch(query=None):
            try:
                if query:
                    url = (
                        f"https://{self.session['instance']}/api/v1/klipy/gifs/search"
                        f"?q={urllib.parse.quote(query)}&type=gifs"
                    )
                else:
                    url = f"https://{self.session['instance']}/api/v1/klipy/gifs/trending"

                payload = soup_json("GET", url, token=self.session["access_token"])
                # API returns {"items": [...]} per the TypeScript types
                items = payload.get("items") or payload.get("data") or []
                GLib.idle_add(self._render_gif_results, flow, items, dialog, status, video_id)
            except Exception as e:
                GLib.idle_add(status.set_text, f"Falha ao carregar GIFs: {e}")

        def on_search_changed(entry):
            if self._gif_search_timer:
                GLib.source_remove(self._gif_search_timer)
            q = entry.get_text().strip()
            self._gif_search_timer = GLib.timeout_add(
                400,
                lambda: (threading.Thread(target=fetch, args=(q,), daemon=True).start(), False)[1],
            )

        search_entry.connect("search-changed", on_search_changed)
        search_entry.connect("activate", lambda e: fetch(e.get_text().strip()))
        threading.Thread(target=fetch, daemon=True).start()

    def _render_gif_results(self, flow, items, dialog, status, video_id):
        child = flow.get_first_child()
        while child:
            nxt = child.get_next_sibling()
            flow.remove(child)
            child = nxt

        if not items:
            status.set_text("Nenhum GIF encontrado.")
            return
        status.set_text(f"{len(items)} GIFs disponíveis")

        for gif in items:
            btn = Gtk.Button()
            btn.add_css_class("flat")

            full_obj = gif.get("full") or {}
            preview_obj = gif.get("preview") or {}
            webm_obj = gif.get("webm") or {}
            mp4_obj = gif.get("mp4") or {}
            full_url = full_obj.get("url") or ""
            preview_url = full_url or preview_obj.get("url") or gif.get("url") or ""
            fallback_video_url = webm_obj.get("url") or mp4_obj.get("url") or ""
            preview = IMAGE_CACHE.make_animated_media(
                preview_url,
                width=140,
                height=140,
                fallback_video_url=fallback_video_url,
            )
            btn.set_child(preview)

            # Send GIF directly as a comment when clicked (no URL text insertion)
            btn.connect(
                "clicked",
                lambda _b, g=gif, d=dialog, vid=video_id: self._send_gif_comment(g, d, vid),
            )
            flow.append(btn)

    def _send_gif_comment(self, gif, dialog, video_id):
        """POST the GIF item directly as a media comment, then close the dialog."""
        dialog.destroy()

        # Build the item payload matching commentPostMedia in requests.ts
        full_obj   = gif.get("full") or {}
        mp4_obj    = gif.get("mp4") or {}
        webm_obj   = gif.get("webm") or {}
        preview_obj = gif.get("preview") or {}

        item_payload = {
            "id":      gif.get("id"),
            "slug":    gif.get("slug") or "",
            "title":   gif.get("title") or "",
            "width":   gif.get("width") or 0,
            "height":  gif.get("height") or 0,
            "full":    {"url": full_obj.get("url") or preview_obj.get("url") or ""},
            "mp4":     {"url": mp4_obj.get("url") or ""},
            "webm":    {"url": webm_obj.get("url") or ""},
            "preview": {"url": preview_obj.get("url") or ""},
        }

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/video/comments/{urllib.parse.quote(video_id)}/media",
                    token=self.session["access_token"],
                    json_body={
                        "comment": None,
                        "type": "gifs",
                        "item": item_payload,
                    },
                )
            except Exception as e:
                print(f"Error sending GIF comment (media endpoint): {e}")
                # Fallback: post the preview URL as plain text
                try:
                    fallback_url = preview_obj.get("url") or full_obj.get("url") or ""
                    if fallback_url:
                        soup_json(
                            "POST",
                            f"https://{self.session['instance']}/api/v1/video/comments/{urllib.parse.quote(video_id)}",
                            token=self.session["access_token"],
                            json_body={"comment": fallback_url},
                        )
                except Exception as e2:
                    print(f"Error sending GIF fallback comment: {e2}")
            finally:
                # Reload comments for current video
                if self.videos and self.video_index < len(self.videos):
                    self._fetch_comments_worker(self.videos[self.video_index])

        threading.Thread(target=send, daemon=True).start()

    # --------------------------------------------------------------------------
    # Subpage: Comprehensive Profile View (Self and Creators)
    # --------------------------------------------------------------------------

    def _open_profile_view(self, account_id=None):
        page_name = f"profile_{account_id or 'self'}"
        # Reuse an existing profile page. Gtk.Stack child names must be unique;
        # adding another child with the same name leaves navigation unreliable.
        if self.content_stack.get_child_by_name(page_name) is not None:
            self._show_page(page_name)
            if account_id is None or str(account_id) == str((self.session or {}).get("account", {}).get("id")):
                self._set_active_dock_button("Profile")
            return
        is_self = (
            account_id is None
            or str(account_id) == str((self.session or {}).get("account", {}).get("id"))
        )

        # ── Outer container (no Adw.ToolbarView = no duplicate window buttons) ──
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        # ── Top nav bar ──────────────────────────────────────────────────────────
        nav = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        nav.add_css_class("subpage-nav")
        nav.set_margin_start(12)
        nav.set_margin_end(12)
        nav.set_margin_top(10)
        nav.set_margin_bottom(10)
        back = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text="Voltar")
        back.add_css_class("flat")
        back.connect("clicked", lambda *_: self._show_feed_page())
        title_nav = Gtk.Label(label="Meu Perfil" if is_self else "Perfil")
        title_nav.add_css_class("title-4")
        title_nav.set_hexpand(True)
        title_nav.set_xalign(0)
        nav.append(back)
        nav.append(title_nav)
        page.append(nav)
        page.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))

        # ── Scrollable body ──────────────────────────────────────────────────────
        scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        scroll.set_child(body)
        page.append(scroll)

        # ── Banner ───────────────────────────────────────────────────────────────
        banner_box = Gtk.Box()
        banner_box.add_css_class("profile-banner")
        banner_box.set_size_request(-1, 160)
        banner_pic = Gtk.Picture()
        banner_pic.set_can_shrink(True)
        banner_pic.set_content_fit(Gtk.ContentFit.COVER)
        banner_pic.set_hexpand(True)
        banner_box.append(banner_pic)
        body.append(banner_box)

        # ── Header info (avatar centered over banner, name, username, bio) ───────
        header_section = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        header_section.add_css_class("profile-header-section")
        header_section.set_halign(Gtk.Align.CENTER)
        header_section.set_margin_top(-48)   # overlap with banner
        header_section.set_margin_bottom(12)
        header_section.set_margin_start(24)
        header_section.set_margin_end(24)
        body.append(header_section)

        # Avatar (large, circular)
        avatar_box = Gtk.Box()
        avatar_box.set_halign(Gtk.Align.CENTER)
        avatar_box.add_css_class("profile-avatar-ring")
        header_section.append(avatar_box)

        # Display name
        lbl_name = Gtk.Label(label="Carregando…", xalign=0.5)
        lbl_name.add_css_class("profile-name")
        header_section.append(lbl_name)

        # @username
        lbl_username = Gtk.Label(label="", xalign=0.5)
        lbl_username.add_css_class("profile-username")
        header_section.append(lbl_username)

        # Bio
        lbl_bio = Gtk.Label(label="", xalign=0.5, wrap=True, justify=Gtk.Justification.CENTER)
        lbl_bio.add_css_class("profile-bio")
        lbl_bio.set_max_width_chars(60)
        header_section.append(lbl_bio)

        # Website link
        lbl_website = Gtk.Label(label="", xalign=0.5, use_markup=True)
        lbl_website.add_css_class("profile-website")
        header_section.append(lbl_website)

        # ── Stats row ────────────────────────────────────────────────────────────
        stats_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        stats_row.set_halign(Gtk.Align.CENTER)
        stats_row.set_margin_top(8)
        stats_row.set_margin_bottom(8)

        lbl_videos_stat  = Gtk.Label(label="0 vídeos")
        lbl_followers_stat = Gtk.Label(label="0 seguidores")
        lbl_likes_stat   = Gtk.Label(label="0 curtidas")

        dot1 = Gtk.Label(label="•")
        dot2 = Gtk.Label(label="•")
        dot1.add_css_class("dim-label")
        dot2.add_css_class("dim-label")

        for w in (lbl_videos_stat, dot1, lbl_followers_stat, dot2, lbl_likes_stat):
            w.add_css_class("profile-stat-text")
            stats_row.append(w)

        body.append(stats_row)

        # ── Action buttons (Seguir / Mensagem) — only for other users ────────────
        if not is_self:
            actions_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
            actions_row.set_halign(Gtk.Align.CENTER)
            actions_row.set_margin_bottom(8)

            follow_btn = Gtk.Button(label="Seguir")
            follow_btn.add_css_class("suggested-action")
            follow_btn.add_css_class("profile-action-btn")
            follow_btn.set_sensitive(False)

            msg_btn = Gtk.Button(label="Enviar Mensagem")
            msg_btn.add_css_class("profile-action-btn")
            msg_btn.connect("clicked", lambda *_: self._open_direct_message(account_id))

            actions_row.append(follow_btn)
            actions_row.append(msg_btn)
            body.append(actions_row)
        else:
            follow_btn = None
            msg_btn = None
            self_actions = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            self_actions.set_halign(Gtk.Align.CENTER)
            self_actions.set_margin_bottom(8)
            edit_profile = Gtk.Button(label="Editar perfil")
            edit_profile.add_css_class("profile-action-btn")
            edit_profile.connect("clicked", lambda *_: self._open_profile_editor())
            studio = Gtk.Button(label="Loops Studio")
            studio.add_css_class("profile-action-btn")
            studio.connect("clicked", lambda *_: self._open_studio_page())
            self_actions.append(edit_profile)
            self_actions.append(studio)
            body.append(self_actions)

        # ── Tab bar ──────────────────────────────────────────────────────────────
        tab_sep = Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL)
        body.append(tab_sep)

        tab_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        tab_bar.add_css_class("profile-tab-bar")
        body.append(tab_bar)

        tab_sep2 = Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL)
        body.append(tab_sep2)

        # Tab content (FlowBox for each tab)
        tabs_stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
        tabs_stack.set_hexpand(True)
        # Keep the whole profile in one scroll area so scrolling naturally
        # moves from the header and tabs down through every video row.
        tabs_stack.set_vexpand(False)
        tabs_stack.set_valign(Gtk.Align.START)
        body.append(tabs_stack)

        # Create tab pages
        def make_flow():
            flow = Gtk.FlowBox()
            flow.set_valign(Gtk.Align.START)
            flow.set_min_children_per_line(3)
            flow.set_max_children_per_line(6)
            flow.set_homogeneous(True)
            flow.set_column_spacing(6)
            flow.set_row_spacing(6)
            flow.set_selection_mode(Gtk.SelectionMode.NONE)
            flow.set_margin_start(16)
            flow.set_margin_end(16)
            flow.set_margin_top(16)
            flow.set_margin_bottom(16)
            return flow

        if is_self:
            tab_defs = [("Vídeos", "videos"), ("Curtidas", "liked"), ("Salvos", "saved")]
        else:
            tab_defs = [("Vídeos", "videos"), ("Populares", "popular")]

        flows = {}
        tab_btns = []
        for tab_label, tab_key in tab_defs:
            flow = make_flow()
            flows[tab_key] = flow
            tabs_stack.add_named(flow, tab_key)

            tb = Gtk.Button(label=tab_label.upper())
            tb.add_css_class("profile-tab-btn")
            tab_bar.append(tb)
            tab_btns.append((tb, tab_key))

        # tab switching logic
        def switch_tab(key):
            tabs_stack.set_visible_child_name(key)
            for b, k in tab_btns:
                if k == key:
                    b.add_css_class("active")
                else:
                    b.remove_css_class("active")
            GLib.idle_add(profile_pagination["load_more"], scroll.get_vadjustment())

        for btn, key in tab_btns:
            btn.connect("clicked", lambda _b, k=key: switch_tab(k))

        # Activate first tab
        first_key = tab_defs[0][1]
        tabs_stack.set_visible_child_name(first_key)
        tab_btns[0][0].add_css_class("active")

        profile_route = (
            "/api/v1/feed/account/self"
            if is_self
            else f"/api/v1/feed/account/{urllib.parse.quote(str(account_id))}"
        )
        profile_pagination = {"cursors": {}, "loading": None}

        def profile_page_loaded(tab_key, videos_page, next_cursor, error):
            profile_pagination["loading"] = None
            if error:
                print(f"Error loading more profile {tab_key}: {error}")
                return
            profile_pagination["cursors"][tab_key] = next_cursor
            self._append_profile_video_cards(videos_page, flows.get(tab_key))
            GLib.idle_add(profile_pagination["load_more"], scroll.get_vadjustment())

        def load_profile_page(adjustment):
            tab_key = tabs_stack.get_visible_child_name()
            route = {
                "videos": profile_route,
                "liked": "/api/v1/account/videos/likes",
                "saved": "/api/v1/account/favourites",
            }.get(tab_key)
            cursor = profile_pagination["cursors"].get(tab_key)
            if (
                profile_pagination["loading"] is not None
                or not cursor
                or not route
            ):
                return
            remaining = adjustment.get_upper() - (adjustment.get_value() + adjustment.get_page_size())
            if remaining >= 320:
                return
            profile_pagination["loading"] = tab_key

            def worker():
                try:
                    url = f"https://{self.session['instance']}{route}?cursor={urllib.parse.quote(str(cursor))}"
                    payload = soup_json("GET", url, token=self.session["access_token"])
                    videos_page, next_cursor = payload_items_and_cursor(payload)
                    GLib.idle_add(profile_page_loaded, tab_key, videos_page, next_cursor, None)
                except Exception as error:
                    GLib.idle_add(profile_page_loaded, tab_key, [], None, str(error))

            threading.Thread(target=worker, daemon=True).start()

        profile_adjustment = scroll.get_vadjustment()
        profile_pagination["load_more"] = load_profile_page
        profile_pagination["adjustment"] = profile_adjustment
        profile_adjustment.connect("value-changed", load_profile_page)
        profile_adjustment.connect("changed", load_profile_page)

        # Register page
        self.content_stack.add_named(page, page_name)
        self._show_page(page_name)
        if is_self:
            self._set_active_dock_button("Profile")

        # ── Fetch data in background ─────────────────────────────────────────────
        def fetch_profile():
            try:
                if is_self:
                    acc_info = soup_json(
                        "GET",
                        f"https://{self.session['instance']}/api/v1/account/info/self",
                        token=self.session["access_token"],
                    )
                    vids_payload = soup_json(
                        "GET",
                        f"https://{self.session['instance']}/api/v1/feed/account/self",
                        token=self.session["access_token"],
                    )
                    # The API exposes the signed-in account's liked videos here.
                    try:
                        liked_payload = soup_json(
                            "GET",
                            f"https://{self.session['instance']}/api/v1/account/videos/likes",
                            token=self.session["access_token"],
                        )
                        liked_videos, liked_cursor = payload_items_and_cursor(liked_payload)
                    except Exception:
                        liked_videos, liked_cursor = [], None
                    try:
                        saved_payload = soup_json(
                            "GET",
                            f"https://{self.session['instance']}/api/v1/account/favourites",
                            token=self.session["access_token"],
                        )
                        saved_videos, saved_cursor = payload_items_and_cursor(saved_payload)
                    except Exception:
                        saved_videos, saved_cursor = [], None
                else:
                    acc_info = soup_json(
                        "GET",
                        f"https://{self.session['instance']}/api/v1/account/info/{account_id}",
                        token=self.session["access_token"],
                    )
                    vids_payload = soup_json(
                        "GET",
                        f"https://{self.session['instance']}/api/v1/feed/account/{account_id}",
                        token=self.session["access_token"],
                    )
                    liked_videos = []
                    saved_videos = []
                    liked_cursor = None
                    saved_cursor = None

                user_data = acc_info.get("data") or acc_info
                videos, video_cursor = payload_items_and_cursor(vids_payload)

                GLib.idle_add(
                    self._populate_profile_view,
                    user_data,
                    videos,
                    liked_videos,
                    saved_videos,
                    is_self,
                    avatar_box,
                    banner_pic,
                    lbl_name,
                    lbl_username,
                    lbl_bio,
                    lbl_website,
                    lbl_videos_stat,
                    lbl_followers_stat,
                    lbl_likes_stat,
                    flows,
                    follow_btn,
                    account_id,
                    video_cursor,
                    liked_cursor,
                    saved_cursor,
                    profile_pagination,
                )
            except Exception as e:
                print(f"Error fetching profile: {e}")

        threading.Thread(target=fetch_profile, daemon=True).start()

    def _make_video_grid_card(self, vid):
        """Build a uniform video card matching the mockup: thumbnail with play icon + duration badge + title + views."""
        media = vid.get("media") or {}
        thumb_url = media.get("thumbnail") or vid.get("thumbnail") or ""
        caption = vid.get("caption") or ""
        views = vid.get("plays_count") or vid.get("views") or vid.get("view_count") or 0
        duration = media.get("duration") or vid.get("duration") or 0

        def fmt_views(n):
            n = int(n)
            if n >= 1_000_000:
                return f"{n / 1_000_000:.1f}M"
            if n >= 1_000:
                return f"{n / 1_000:.0f}K"
            return str(n)

        def fmt_dur(secs):
            try:
                secs = int(float(secs))
                return f"{secs // 60}:{secs % 60:02d}"
            except Exception:
                return ""

        # Outer wrapper
        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        outer.set_size_request(155, -1)
        outer.set_margin_start(2)
        outer.set_margin_end(2)

        # Thumbnail with overlay
        overlay = Gtk.Overlay()
        thumb = IMAGE_CACHE.make_thumbnail(thumb_url, width=155, height=155)
        thumb.add_css_class("profile-video-thumb")
        thumb.set_hexpand(True)
        thumb.set_vexpand(True)
        overlay.set_child(thumb)
        square_frame = Gtk.AspectFrame()
        square_frame.set_ratio(1.0)
        square_frame.set_obey_child(False)
        square_frame.set_child(overlay)

        # Play icon overlay
        play_icon = Gtk.Image.new_from_icon_name("media-playback-start-symbolic")
        play_icon.set_pixel_size(28)
        play_icon.set_halign(Gtk.Align.CENTER)
        play_icon.set_valign(Gtk.Align.CENTER)
        play_icon.add_css_class("video-play-overlay-icon")
        overlay.add_overlay(play_icon)

        # Duration badge (bottom-right)
        dur_str = fmt_dur(duration)
        if dur_str:
            dur_lbl = Gtk.Label(label=dur_str)
            dur_lbl.add_css_class("video-duration-badge")
            dur_lbl.set_halign(Gtk.Align.END)
            dur_lbl.set_valign(Gtk.Align.END)
            dur_lbl.set_margin_end(6)
            dur_lbl.set_margin_bottom(6)
            overlay.add_overlay(dur_lbl)

        outer.append(square_frame)

        # Title
        cap_lbl = Gtk.Label(label=caption[:40] + ("…" if len(caption) > 40 else ""), xalign=0.5, wrap=True, justify=Gtk.Justification.CENTER)
        cap_lbl.add_css_class("video-grid-title")
        cap_lbl.set_halign(Gtk.Align.CENTER)
        cap_lbl.set_justify(Gtk.Justification.CENTER)
        cap_lbl.set_max_width_chars(22)
        outer.append(cap_lbl)

        # Views
        views_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        views_box.set_halign(Gtk.Align.CENTER)
        eye_icon = Gtk.Image.new_from_icon_name("camera-video-symbolic")
        eye_icon.set_pixel_size(12)
        eye_icon.add_css_class("dim-label")
        views_lbl = Gtk.Label(label=fmt_views(views), xalign=0)
        views_lbl.add_css_class("video-grid-views")
        views_box.append(eye_icon)
        views_box.append(views_lbl)
        outer.append(views_box)

        return outer

    def _append_profile_video_cards(self, videos, flow):
        if flow is None:
            return
        for vid in videos:
            if not isinstance(vid, dict):
                continue
            btn = Gtk.Button()
            btn.add_css_class("flat")
            btn.add_css_class("video-grid-btn")
            btn.set_child(self._make_video_grid_card(vid))
            btn.connect("clicked", lambda _b, it=vid: self._open_list_video(it))
            flow.append(btn)

    def _populate_profile_view(
        self, user_data, videos, liked_videos, saved_videos, is_self,
        avatar_box, banner_pic, lbl_name, lbl_username, lbl_bio, lbl_website,
        lbl_videos_stat, lbl_followers_stat, lbl_likes_stat,
        flows, follow_btn, account_id, video_cursor=None, liked_cursor=None,
        saved_cursor=None, profile_pagination=None,
    ):
        # Banner
        banner_url = user_data.get("header") or user_data.get("banner") or ""
        if banner_url:
            IMAGE_CACHE.load_into(banner_url, banner_pic)

        # Avatar (96px)
        avatar_url = user_data.get("avatar") or ""
        child = avatar_box.get_first_child()
        while child:
            nxt = child.get_next_sibling()
            avatar_box.remove(child)
            child = nxt
        avatar_box.append(IMAGE_CACHE.make_avatar(avatar_url, size=96))

        # Text fields
        name = user_data.get("display_name") or user_data.get("username") or "Usuário"
        username = user_data.get("username") or user_data.get("acct") or ""
        bio = user_data.get("note") or user_data.get("bio") or ""
        # Strip HTML tags from bio (Mastodon returns HTML)
        import re as _re
        bio = _re.sub(r"<[^>]+>", " ", bio).strip()
        website = user_data.get("website") or user_data.get("url") or ""
        links = user_data.get("links") or []
        if not website and links:
            first_link = links[0] if isinstance(links[0], dict) else {}
            website = first_link.get("link") or first_link.get("url") or ""

        lbl_name.set_text(name)
        lbl_username.set_text(f"@{username}")
        lbl_bio.set_text(bio)

        if website:
            short = website.replace("https://", "").replace("http://", "").rstrip("/")
            lbl_website.set_markup(f'<a href="{website}">🔗 {short}</a>')
            lbl_website.set_visible(True)
        else:
            lbl_website.set_visible(False)

        # Account info uses the same count fields consumed by the mobile client.
        v_count = user_data.get("post_count") or user_data.get("statuses_count") or user_data.get("loops_count") or len(videos)
        f_count = user_data.get("follower_count") or user_data.get("followers_count") or 0
        l_count = user_data.get("likes_count") or user_data.get("liked_count") or 0

        def fmt_stat(n):
            n = int(n)
            if n >= 1_000_000:
                return f"{n / 1_000_000:.1f}M"
            if n >= 1_000:
                return f"{n / 1_000:.1f}K"
            return str(n)

        lbl_videos_stat.set_text(f"{fmt_stat(v_count)} vídeos")
        lbl_followers_stat.set_text(f"{fmt_stat(f_count)} seguidores")
        lbl_likes_stat.set_text(f"{fmt_stat(l_count)} curtidas")

        # Follow button wiring
        if follow_btn and account_id:
            is_following = bool(user_data.get("is_following") or user_data.get("following"))
            follow_btn.set_label("Seguindo" if is_following else "Seguir")
            follow_btn.set_sensitive(True)
            acc_ref = {"id": account_id, "is_following": is_following}
            follow_btn.connect(
                "clicked",
                lambda _b, a=acc_ref, b=follow_btn: self._toggle_follow_account(a, b),
            )

        # Fill video tab flows and preserve the cursor for scroll pagination.
        self._append_profile_video_cards(videos, flows.get("videos"))
        if profile_pagination is not None:
            profile_pagination["cursors"].update({"videos": video_cursor, "liked": liked_cursor, "saved": saved_cursor})
            GLib.idle_add(profile_pagination["load_more"], profile_pagination["adjustment"])

        # Liked tab
        if "liked" in flows:
            for vid in liked_videos:
                if not isinstance(vid, dict):
                    continue
                card = self._make_video_grid_card(vid)
                btn = Gtk.Button()
                btn.add_css_class("flat")
                btn.add_css_class("video-grid-btn")
                btn.set_child(card)
                btn.connect("clicked", lambda _b, it=vid: self._open_list_video(it))
                flows["liked"].append(btn)

        # Saved tab
        if "saved" in flows:
            for vid in saved_videos:
                if not isinstance(vid, dict):
                    continue
                card = self._make_video_grid_card(vid)
                btn = Gtk.Button()
                btn.add_css_class("flat")
                btn.add_css_class("video-grid-btn")
                btn.set_child(card)
                btn.connect("clicked", lambda _b, it=vid: self._open_list_video(it))
                flows["saved"].append(btn)

        # Popular tab (other users): re-sort by likes
        if "popular" in flows:
            sorted_vids = sorted(
                [v for v in videos if isinstance(v, dict)],
                key=lambda v: int(v.get("likes_count") or v.get("likes") or 0),
                reverse=True,
            )
            for vid in sorted_vids:
                card = self._make_video_grid_card(vid)
                btn = Gtk.Button()
                btn.add_css_class("flat")
                btn.add_css_class("video-grid-btn")
                btn.set_child(card)
                btn.connect("clicked", lambda _b, it=vid: self._open_list_video(it))
                flows["popular"].append(btn)



    # --------------------------------------------------------------------------
    # Subpage: Rich Explore View (Creators, Hashtags, Videos)
    # --------------------------------------------------------------------------

    def _open_explore_page(self):
        page = self._make_subpage("Explorar · Criadores, tags e vídeos em alta")

        scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        container = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=20)
        container.set_margin_start(24)
        container.set_margin_end(24)
        container.set_margin_top(16)
        container.set_margin_bottom(24)
        scroll.set_child(container)
        page.append(scroll)

        # Section 1: Suggested Creators
        lbl_creators = Gtk.Label(label="Perfis sugeridos para você", xalign=0)
        lbl_creators.add_css_class("heading")
        container.append(lbl_creators)

        creators_scroll = Gtk.ScrolledWindow()
        creators_scroll.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.NEVER)
        creators_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        creators_scroll.set_child(creators_box)
        container.append(creators_scroll)

        # Section 2: Featured Hashtags
        lbl_tags = Gtk.Label(label="Hashtags em destaque", xalign=0)
        lbl_tags.add_css_class("heading")
        container.append(lbl_tags)

        tags_flow = Gtk.FlowBox()
        tags_flow.set_selection_mode(Gtk.SelectionMode.NONE)
        tags_flow.set_max_children_per_line(8)
        container.append(tags_flow)

        # Section 3: Trending Videos Grid
        lbl_vids = Gtk.Label(label="Vídeos em alta", xalign=0)
        lbl_vids.add_css_class("heading")
        container.append(lbl_vids)

        vids_flow = Gtk.FlowBox()
        vids_flow.set_selection_mode(Gtk.SelectionMode.NONE)
        vids_flow.set_min_children_per_line(3)
        vids_flow.set_max_children_per_line(6)
        vids_flow.set_homogeneous(True)
        container.append(vids_flow)
        vids_status = Gtk.Label(label="Carregando vídeos…", xalign=0)
        vids_status.add_css_class("dim-label")
        container.append(vids_status)

        self.explore_flow = vids_flow
        self.explore_status = vids_status
        self.explore_scroll = scroll
        self.explore_tag = None
        self.explore_cursor = None
        self.explore_loading = False
        self.explore_video_ids = set()
        explore_adjustment = scroll.get_vadjustment()
        explore_adjustment.connect("value-changed", self._on_explore_scroll)
        explore_adjustment.connect("changed", self._on_explore_scroll)

        self.content_stack.add_named(page, "explore_full")
        self._show_page("explore_full")
        self._set_active_dock_button("Explore")

        def fetch_explore():
            accounts = []
            tags = []
            try:
                accs_payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/accounts/suggested", token=self.session["access_token"])
                accounts = accs_payload.get("data") if isinstance(accs_payload, dict) else accs_payload
            except Exception as e:
                print(f"Error fetching suggested profiles: {e}")
            try:
                tags_payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/explore/tags", token=self.session["access_token"])
                tags = tags_payload.get("data") if isinstance(tags_payload, dict) else tags_payload
            except Exception as e:
                print(f"Error fetching trending tags: {e}")
            GLib.idle_add(
                self._populate_explore_view,
                accounts or [],
                tags or [],
                creators_box,
                tags_flow,
                vids_flow,
                vids_status,
            )

        threading.Thread(target=fetch_explore, daemon=True).start()

    def _populate_explore_view(self, accounts, tags, creators_box, tags_flow, vids_flow, vids_status):
        # 1. Creators
        for acc in accounts:
            if not isinstance(acc, dict):
                continue
            card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
            card.add_css_class("creator-card")
            card.set_halign(Gtk.Align.CENTER)
            card.set_size_request(148, -1)

            avatar_url = acc.get("avatar")
            account_id = acc.get("id")
            profile_button = Gtk.Button()
            profile_button.add_css_class("flat")
            profile_button.add_css_class("profile-card-open")
            profile_content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
            profile_content.set_halign(Gtk.Align.CENTER)
            profile_content.append(IMAGE_CACHE.make_avatar(avatar_url, size=56))

            name = acc.get("display_name") or acc.get("username") or "Usuário"
            lbl_name = Gtk.Label(label=name[:24], xalign=0.5)
            lbl_name.add_css_class("heading")
            lbl_name.set_halign(Gtk.Align.CENTER)
            lbl_name.set_max_width_chars(20)
            lbl_name.set_wrap(True)
            profile_content.append(lbl_name)
            if acc.get("username"):
                username = Gtk.Label(label=f"@{acc['username']}", xalign=0.5)
                username.add_css_class("dim-label")
                profile_content.append(username)
            f_count = acc.get("follower_count") or 0
            lbl_f = Gtk.Label(label=f"{f_count} seg.", xalign=0.5)
            lbl_f.add_css_class("dim-label")
            profile_content.append(lbl_f)
            profile_button.set_child(profile_content)
            profile_button.connect("clicked", lambda _b, uid=account_id: self._open_profile_view(uid) if uid else None)
            card.append(profile_button)

            follow_btn = Gtk.Button(label="Seguir")
            follow_btn.add_css_class("suggested-action")
            follow_btn.connect("clicked", lambda _b, a=acc, b=follow_btn: self._toggle_follow_account(a, b))
            card.append(follow_btn)

            creators_box.append(card)

        # 2. Hashtags
        for tag in tags:
            if not isinstance(tag, dict):
                continue
            tag_name = tag.get("name") or tag.get("slug") or ""
            count = tag.get("count", 0)
            btn = Gtk.Button(label=f"#{tag_name} ({count})")
            btn.add_css_class("tag-pill")
            btn.connect("clicked", lambda _b, tn=tag_name: self._filter_by_tag(tn, vids_flow))
            tags_flow.append(btn)

        self.explore_status = vids_status
        self.explore_loading = False
        self.explore_cursor = None
        self.explore_video_ids = set()
        first_tag = next((t.get("name") or t.get("slug") for t in tags if isinstance(t, dict) and (t.get("name") or t.get("slug"))), None)
        self._filter_by_tag(first_tag, vids_flow, reset=True)

    def _filter_by_tag(self, tag_name, vids_flow, reset=True):
        if self.explore_loading:
            return
        self.explore_tag = tag_name
        if reset:
            self.explore_cursor = None
            self.explore_video_ids = set()
            self.explore_status.set_text("Carregando vídeos…")
            child = vids_flow.get_first_child()
            while child:
                nxt = child.get_next_sibling()
                vids_flow.remove(child)
                child = nxt
        self.explore_loading = True
        cursor = self.explore_cursor

        def worker():
            try:
                if tag_name:
                    route = f"/api/v1/explore/tag-feed/{urllib.parse.quote(tag_name)}"
                else:
                    route = "/api/v1/feed/for-you"
                if cursor:
                    route += f"?cursor={urllib.parse.quote(str(cursor))}"
                payload = soup_json("GET", f"https://{self.session['instance']}{route}", token=self.session["access_token"])
                vids, next_cursor = payload_items_and_cursor(payload)
                GLib.idle_add(self._render_explore_videos, vids, vids_flow, reset, next_cursor, None)
            except Exception as e:
                GLib.idle_add(self._render_explore_videos, [], vids_flow, reset, None, str(e))

        threading.Thread(target=worker, daemon=True).start()

    def _on_explore_scroll(self, adjustment):
        if self.explore_loading or not self.explore_cursor:
            return
        remaining = adjustment.get_upper() - (adjustment.get_value() + adjustment.get_page_size())
        if remaining < 280:
            self._filter_by_tag(self.explore_tag, self.explore_flow, reset=False)

    def _render_explore_videos(self, videos, vids_flow, reset, next_cursor, error):
        self.explore_loading = False
        self.explore_cursor = next_cursor
        if error:
            self.explore_status.set_text(f"Falha ao carregar vídeos: {error}")
            return

        for vid in videos:
            if not isinstance(vid, dict):
                continue
            vid_id = str(vid.get("id") or "")
            if vid_id and vid_id in self.explore_video_ids:
                continue
            if vid_id:
                self.explore_video_ids.add(vid_id)
            btn = Gtk.Button()
            btn.add_css_class("flat")
            btn.add_css_class("video-grid-btn")
            btn.set_child(self._make_video_grid_card(vid))
            btn.connect("clicked", lambda _b, it=vid: self._open_list_video(it))
            vids_flow.append(btn)
        if next_cursor:
            self.explore_status.set_text("Role para carregar mais vídeos…")
            # If the first page is shorter than the viewport, fill it until the
            # user has enough content to scroll; also recheck after adjustment changes.
            GLib.idle_add(self._on_explore_scroll, self.explore_scroll.get_vadjustment())
        else:
            self.explore_status.set_text("Você chegou ao fim desta lista.")

    def _toggle_follow_account(self, account, button):
        acc_id = account.get("id")
        if not acc_id:
            return
        is_following = bool(account.get("is_following"))
        action = "unfollow" if is_following else "follow"
        account["is_following"] = not is_following
        button.set_label("Seguindo" if not is_following else "Seguir")

        def worker():
            try:
                soup_json("POST", f"https://{self.session['instance']}/api/v1/account/{action}/{acc_id}", token=self.session["access_token"])
            except Exception as e:
                print(f"Follow error: {e}")

        threading.Thread(target=worker, daemon=True).start()

    # --------------------------------------------------------------------------
    # Subpage: Search View (Users, Hashtags, Videos)
    # --------------------------------------------------------------------------

    def _open_search_view(self):
        page = self._make_subpage("Pesquisar · Contas, hashtags e vídeos")

        scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        container = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        container.set_margin_start(24)
        container.set_margin_end(24)
        container.set_margin_top(16)
        container.set_margin_bottom(24)
        scroll.set_child(container)
        page.append(scroll)

        query_entry = Gtk.SearchEntry(placeholder_text="Buscar no Loops…")
        container.append(query_entry)

        # Tab filter pills: Tudo | Usuários | Vídeos | Hashtags
        tab_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.search_type = "all"
        self.search_filter_buttons = []
        for label, stype in (("Tudo", "all"), ("Usuários", "users"), ("Vídeos", "videos"), ("Hashtags", "hashtags")):
            b = Gtk.Button(label=label)
            b.add_css_class("tag-pill")
            if stype == self.search_type:
                b.add_css_class("active")
            self.search_filter_buttons.append((b, stype))
            b.connect("clicked", lambda _b, t=stype, qe=query_entry: self._set_search_filter(t, qe))
            tab_box.append(b)
        container.append(tab_box)

        status_lbl = Gtk.Label(label="Digite algo para pesquisar.", wrap=True)
        status_lbl.add_css_class("dim-label")
        container.append(status_lbl)

        results_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        container.append(results_box)

        query_entry.connect("activate", lambda e: self._perform_search(e.get_text().strip(), status_lbl, results_box))

        self.content_stack.add_named(page, "search_view")
        self._show_page("search_view")
        self._set_active_dock_button("Search")

    def _set_search_filter(self, stype, entry):
        self.search_type = stype
        for button, button_type in self.search_filter_buttons:
            if button_type == stype:
                button.add_css_class("active")
            else:
                button.remove_css_class("active")
        entry.activate()

    def _perform_search(self, query, status_lbl, results_box):
        if not query:
            return
        status_lbl.set_text("Pesquisando…")

        child = results_box.get_first_child()
        while child:
            nxt = child.get_next_sibling()
            results_box.remove(child)
            child = nxt

        def worker():
            try:
                params = urllib.parse.urlencode({
                    "query": query,
                    "type": self.search_type,
                    "limit": 20,
                })
                payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/search?{params}", token=self.session["access_token"])
                if isinstance(payload, dict) and isinstance(payload.get("data"), dict):
                    payload = payload["data"]
                GLib.idle_add(self._render_search_results, payload, status_lbl, results_box)
            except Exception as e:
                GLib.idle_add(status_lbl.set_text, f"Falha na busca: {e}")

        threading.Thread(target=worker, daemon=True).start()

    def _render_search_results(self, payload, status_lbl, results_box):
        users = (payload.get("users") or payload.get("accounts") or []) if isinstance(payload, dict) else []
        videos = (payload.get("videos") or payload.get("posts") or []) if isinstance(payload, dict) else []
        hashtags = (payload.get("hashtags") or payload.get("tags") or []) if isinstance(payload, dict) else []

        total = len(users) + len(videos) + len(hashtags)
        if total == 0:
            status_lbl.set_text("Nenhum resultado encontrado.")
            return
        status_lbl.set_text(f"{total} resultados encontrados")

        # Render Users
        if users:
            results_box.append(Gtk.Label(label="Contas", xalign=0, css_classes=["heading"]))
            for u in users:
                row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
                row.add_css_class("comment-card")
                avatar = u.get("avatar")
                row.append(IMAGE_CACHE.make_avatar(avatar, size=36))

                ubox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
                ubox.set_hexpand(True)
                name = u.get("display_name") or u.get("username") or "Usuário"
                ubox.append(Gtk.Label(label=name, xalign=0, css_classes=["comment-author"]))
                ubox.append(Gtk.Label(label=f"@{u.get('username')}", xalign=0, css_classes=["dim-label"]))
                row.append(ubox)

                btn_f = Gtk.Button(label="Ver perfil")
                btn_f.connect("clicked", lambda _b, uid=u.get("id"): self._open_profile_view(uid))
                row.append(btn_f)
                results_box.append(row)

        # Render Hashtags
        if hashtags:
            results_box.append(Gtk.Label(label="Hashtags", xalign=0, css_classes=["heading"]))
            tag_flow = Gtk.FlowBox()
            tag_flow.set_selection_mode(Gtk.SelectionMode.NONE)
            for h in hashtags:
                hname = h.get("name") or h.get("slug") or ""
                tbtn = Gtk.Button(label=f"#{hname}")
                tbtn.add_css_class("tag-pill")
                tbtn.connect("clicked", lambda _b, hn=hname: self._open_data_page(f"tag_{hn}", f"#{hn}", f"/api/v1/explore/tag-feed/{hn}"))
                tag_flow.append(tbtn)
            results_box.append(tag_flow)

        # Render Videos
        if videos:
            results_box.append(Gtk.Label(label="Vídeos", xalign=0, css_classes=["heading"]))
            vflow = Gtk.FlowBox()
            vflow.set_selection_mode(Gtk.SelectionMode.NONE)
            vflow.set_min_children_per_line(3)
            vflow.set_max_children_per_line(6)
            vflow.set_homogeneous(True)
            for v in videos:
                vbtn = Gtk.Button()
                vbtn.add_css_class("flat")
                vbtn.add_css_class("video-grid-btn")
                vbtn.set_child(self._make_video_grid_card(v))
                vbtn.connect("clicked", lambda _b, it=v: self._open_list_video(it))
                vflow.append(vbtn)
            results_box.append(vflow)

    # --------------------------------------------------------------------------
    # Subpage: Generic Collections with Avatars (Following, Suggested, DMs)
    # --------------------------------------------------------------------------

    def _open_following_suggestions_page(self):
        page_name = "following_suggestions"
        if page_name not in self.data_pages:
            page = self._make_subpage("Seguindo e sugestões")
            tabs = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
            tabs.set_margin_start(18)
            tabs.set_margin_end(18)
            tabs.set_margin_top(12)
            tabs.set_margin_bottom(8)
            stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
            stack.set_hexpand(True)
            stack.set_vexpand(True)

            tab_buttons = []
            for label, key in (("Seguindo", "following"), ("Sugestões", "suggestions")):
                button = Gtk.Button(label=label)
                button.add_css_class("tag-pill")
                button.connect("clicked", lambda _b, k=key: self._switch_relation_tab(k, stack, tab_buttons))
                tabs.append(button)
                tab_buttons.append((button, key))

                status = Gtk.Label(label="Carregando…", wrap=True)
                status.set_margin_top(12)
                rows = Gtk.FlowBox()
                rows.set_selection_mode(Gtk.SelectionMode.NONE)
                rows.set_min_children_per_line(2)
                rows.set_max_children_per_line(6)
                rows.set_homogeneous(True)
                rows.set_column_spacing(10)
                rows.set_row_spacing(10)
                scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
                scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
                scroll.set_child(rows)
                content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
                content.set_margin_start(18)
                content.set_margin_end(18)
                content.append(status)
                content.append(scroll)
                stack.add_named(content, key)

                account = (self.session or {}).get("account") or {}
                if isinstance(account.get("data"), dict):
                    account = account["data"]
                account_id = account.get("id") or "self"
                path = (
                    f"/api/v1/account/following/{urllib.parse.quote(str(account_id))}"
                    if key == "following"
                    else "/api/v1/accounts/suggested"
                )
                self.data_pages[key] = (path, status, rows)

            page.append(tabs)
            page.append(stack)
            self.content_stack.add_named(page, page_name)
            self.data_pages[page_name] = "built"
            self._switch_relation_tab("following", stack, tab_buttons)

        self._show_page(page_name)
        self._set_active_dock_button("Following")
        for key in ("following", "suggestions"):
            path, status, _rows = self.data_pages[key]
            status.set_text("Carregando…")
            threading.Thread(target=self._fetch_collection, args=(key, path), daemon=True).start()

    def _switch_relation_tab(self, key, stack, buttons):
        stack.set_visible_child_name(key)
        for button, button_key in buttons:
            if key == button_key:
                button.add_css_class("active")
            else:
                button.remove_css_class("active")

    def _open_notifications_page(self):
        categories = (
            ("likes", "Curtidas", "videoLike"),
            ("followers", "Quem me seguiu", "followers"),
            ("comments", "Comentários", "comments"),
            ("system", "Sistema", "system"),
        )
        if self.notifications_page is None:
            page = self._make_subpage("Notificações")
            tabs = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            tabs.set_margin_start(18)
            tabs.set_margin_end(18)
            tabs.set_margin_top(12)
            tabs.set_margin_bottom(10)
            stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE)
            stack.set_hexpand(True)
            stack.set_vexpand(True)
            tab_buttons = []

            for key, label, api_type in categories:
                tab = Gtk.Button(label=label)
                tab.add_css_class("tag-pill")
                tab.connect("clicked", lambda _b, k=key: self._switch_notification_tab(k))
                tabs.append(tab)
                tab_buttons.append((tab, key))

                status = Gtk.Label(label="Carregando…", xalign=0, wrap=True)
                status.set_margin_start(18)
                status.set_margin_end(18)
                mark_all = Gtk.Button(label="Marcar tudo como lido")
                mark_all.add_css_class("notification-mark-read")
                mark_all.set_halign(Gtk.Align.END)
                mark_all.set_margin_start(18)
                mark_all.set_margin_end(18)
                mark_all.connect("clicked", lambda _b, c=key: self._mark_all_notifications_read(c))

                rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
                rows.add_css_class("boxed-list")
                rows.connect("row-activated", self._on_notification_row_activated, key)
                scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
                scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
                scroll.set_child(rows)

                content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
                content.append(mark_all)
                content.append(status)
                content.append(scroll)
                stack.add_named(content, key)
                self.notification_views[key] = {
                    "api_type": api_type,
                    "path": f"/api/v1/account/notifications?type={urllib.parse.quote(api_type)}",
                    "status": status,
                    "mark_all": mark_all,
                    "rows": rows,
                    "items": [],
                }

            page.append(tabs)
            page.append(stack)
            self.content_stack.add_named(page, "notifications")
            self.notifications_page = page
            self.notification_stack = stack
            self.notification_tab_buttons = tab_buttons
            self._switch_notification_tab("likes")

        self._show_page("notifications")
        self._set_active_dock_button("Notifications")
        for key, _label, _api_type in categories:
            view = self.notification_views[key]
            view["status"].set_text("Carregando…")
            view["mark_all"].set_sensitive(False)
            threading.Thread(target=self._fetch_notifications, args=(key,), daemon=True).start()

    def _switch_notification_tab(self, key):
        self.notification_stack.set_visible_child_name(key)
        for button, button_key in self.notification_tab_buttons:
            if button_key == key:
                button.add_css_class("active")
            else:
                button.remove_css_class("active")

    def _fetch_notifications(self, category):
        view = self.notification_views[category]
        try:
            payload = soup_json(
                "GET",
                f"https://{self.session['instance']}{view['path']}",
                token=self.session["access_token"],
            )
            items, _cursor = payload_items_and_cursor(payload, keys=("data", "notifications", "items"))
            GLib.idle_add(self._render_notifications, category, items, None)
        except Exception as error:
            GLib.idle_add(self._render_notifications, category, [], str(error))

    def _render_notifications(self, category, items, error):
        view = self.notification_views[category]
        rows = view["rows"]
        child = rows.get_first_child()
        while child is not None:
            following = child.get_next_sibling()
            rows.remove(child)
            child = following

        if error:
            view["items"] = []
            view["status"].set_text(f"Não foi possível carregar: {error}")
            view["mark_all"].set_sensitive(False)
            return

        items = [item for item in items if isinstance(item, dict)]
        view["items"] = items
        if not items:
            view["status"].set_text("Nenhuma notificação por aqui ainda.")
            view["mark_all"].set_sensitive(False)
            return

        unread_count = sum(1 for item in items if not item.get("read_at"))
        view["status"].set_text(f"{len(items)} notificações · {unread_count} não lidas")
        view["mark_all"].set_sensitive(unread_count > 0)

        for item in items:
            actor = item.get("actor") or item.get("account") or item.get("user") or {}
            if not isinstance(actor, dict):
                actor = {}
            is_system = category == "system"
            row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            row_box.set_margin_start(12)
            row_box.set_margin_end(12)
            row_box.set_margin_top(10)
            row_box.set_margin_bottom(10)
            if not item.get("read_at"):
                unread_dot = Gtk.Label(label="●")
                unread_dot.add_css_class("notification-unread-dot")
                row_box.append(unread_dot)
            if not is_system:
                row_box.append(IMAGE_CACHE.make_avatar(actor.get("avatar"), size=42))

            text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3)
            text_box.set_hexpand(True)
            username = (item.get("title") or "Loops") if is_system else (actor.get("username") or actor.get("name") or actor.get("display_name") or "Alguém")
            actor_label = Gtk.Label(label=f"@{username}" if actor.get("username") else username, xalign=0)
            actor_label.add_css_class("heading")
            text_box.append(actor_label)
            text_box.append(Gtk.Label(label=self._notification_message(category, item), xalign=0, wrap=True))
            created = str(item.get("created_at") or "")
            if created:
                time_label = Gtk.Label(label=created.replace("T", " ")[:16], xalign=0)
                time_label.add_css_class("dim-label")
                text_box.append(time_label)
            row_box.append(text_box)

            if item.get("video_thumbnail"):
                row_box.append(IMAGE_CACHE.make_thumbnail(item["video_thumbnail"], width=52, height=52))

            row = Gtk.ListBoxRow()
            row.set_child(row_box)
            row.set_activatable(is_system or bool(actor.get("id")))
            rows.append(row)

        return False

    def _notification_message(self, category, item):
        kind = str(item.get("type") or "")
        if category == "system" or kind.startswith("system"):
            return str(
                item.get("message")
                or item.get("body")
                or item.get("content")
                or item.get("description")
                or item.get("title")
                or "Aviso oficial do Loops."
            )
        if category == "followers" or kind == "new_follower":
            return "começou a seguir você."
        if category == "likes":
            if kind in ("comment.like", "commentReply.like"):
                return "curtiu seu comentário."
            return "curtiu seu vídeo."
        if kind in ("video.commentReply", "commentReply"):
            return "respondeu ao seu comentário."
        return "comentou no seu vídeo."

    def _on_notification_row_activated(self, rows, row, category):
        view = self.notification_views.get(category) or {}
        index = row.get_index()
        items = view.get("items") or []
        if index < 0 or index >= len(items):
            return
        item = items[index]
        actor = item.get("actor") or item.get("account") or item.get("user") or {}
        self._mark_notification_read(category, item)
        if category == "system":
            self._show_system_notification(item)
            return
        if isinstance(actor, dict) and actor.get("id"):
            self._open_profile_view(actor["id"])

    def _show_system_notification(self, item):
        notification_id = item.get("id")
        dialog = Gtk.Dialog(title="Notificação do Loops", transient_for=self, modal=True)
        dialog.set_default_size(480, 300)
        dialog.add_button("Fechar", Gtk.ResponseType.CLOSE)
        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        body.set_margin_start(18); body.set_margin_end(18); body.set_margin_top(16); body.set_margin_bottom(16)
        title = Gtk.Label(label=item.get("title") or "Aviso oficial", xalign=0, wrap=True, css_classes=["heading"])
        message = Gtk.Label(label=self._notification_message("system", item), xalign=0, wrap=True, selectable=True)
        body.append(title); body.append(message)
        dialog.get_content_area().append(body)
        dialog.connect("response", lambda d, _r: d.destroy())
        dialog.present()
        if not notification_id:
            return
        def worker():
            try:
                payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/account/notifications/system/{urllib.parse.quote(str(notification_id))}", token=self.session["access_token"])
                detail = payload.get("data") or payload
                GLib.idle_add(self._update_system_notification_dialog, dialog, title, message, detail)
            except Exception as error:
                print(f"Detalhes da notificação do sistema indisponíveis: {error}")
        threading.Thread(target=worker, daemon=True).start()

    def _update_system_notification_dialog(self, dialog, title, message, detail):
        if not dialog.get_visible():
            return GLib.SOURCE_REMOVE
        title.set_text(detail.get("title") or "Aviso oficial")
        message.set_text(str(detail.get("message") or detail.get("body") or detail.get("content") or detail.get("description") or message.get_text()))
        return GLib.SOURCE_REMOVE

    def _mark_notification_read(self, category, item):
        notification_id = item.get("id")
        if not notification_id or item.get("read_at"):
            return

        def worker():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/account/notifications/{urllib.parse.quote(str(notification_id))}/read",
                    token=self.session["access_token"],
                )
                GLib.idle_add(self._notification_read_done, category, item, None)
            except Exception as error:
                GLib.idle_add(self._notification_read_done, category, item, str(error))

        threading.Thread(target=worker, daemon=True).start()

    def _notification_read_done(self, category, item, error):
        if error:
            self.notification_views[category]["status"].set_text(f"Falha ao marcar como lida: {error}")
            return False
        item["read_at"] = "read"
        self._render_notifications(category, self.notification_views[category]["items"], None)
        self._poll_notifications()
        return False

    def _mark_all_notifications_read(self, category):
        view = self.notification_views[category]
        view["mark_all"].set_sensitive(False)
        view["mark_all"].set_label("Marcando…")
        api_type = view["api_type"]

        def worker():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/account/notifications/mark-all-read",
                    token=self.session["access_token"],
                    json_body={"type": api_type},
                )
                GLib.idle_add(self._mark_all_notifications_done, category, None)
            except Exception as error:
                GLib.idle_add(self._mark_all_notifications_done, category, str(error))

        threading.Thread(target=worker, daemon=True).start()

    def _mark_all_notifications_done(self, category, error):
        view = self.notification_views[category]
        view["mark_all"].set_label("Marcar tudo como lido")
        if error:
            view["status"].set_text(f"Falha ao marcar como lidas: {error}")
            view["mark_all"].set_sensitive(True)
        else:
            for item in view["items"]:
                item["read_at"] = item.get("read_at") or "read"
            self._render_notifications(category, view["items"], None)
            self._poll_notifications()
        return False

    def _open_messages_page(self):
        if not self.session:
            return
        if getattr(self, "dm_page", None) is None:
            page = self._make_subpage("Mensagens")
            content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
            content.set_margin_start(20)
            content.set_margin_end(20)
            content.set_margin_bottom(16)
            self.dm_search = Gtk.SearchEntry(placeholder_text="Buscar pessoas para conversar")
            self.dm_search.connect("search-changed", self._on_dm_search_changed)
            content.append(self.dm_search)
            self.dm_tab_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            self.dm_tab_buttons = []
            for key, label in (("primary", "Caixa de entrada"), ("requests", "Solicitações"), ("hidden", "Ocultos")):
                button = Gtk.Button(label=label)
                button.add_css_class("tag-pill")
                button.connect("clicked", lambda _b, k=key: self._switch_dm_filter(k))
                self.dm_tab_bar.append(button)
                self.dm_tab_buttons.append((button, key))
            content.append(self.dm_tab_bar)
            self.dm_status = Gtk.Label(label="Carregando conversas…", xalign=0, wrap=True)
            content.append(self.dm_status)
            self.dm_rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            self.dm_rows.add_css_class("boxed-list")
            self.dm_rows.connect("row-activated", self._open_conversation_row)
            scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
            scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            scroll.set_child(self.dm_rows)
            content.append(scroll)
            page.append(content)
            self.content_stack.add_named(page, "messages")
            self.dm_page = page
            self.dm_filter = "primary"
            self.dm_search_timer_id = None

        self._show_page("messages")
        self._set_active_dock_button("Messages")
        self._switch_dm_filter(getattr(self, "dm_filter", "primary"))

    def _switch_dm_filter(self, filter_name):
        self.dm_filter = filter_name
        for button, key in self.dm_tab_buttons:
            button.add_css_class("active") if key == filter_name else button.remove_css_class("active")
        if not self.dm_search.get_text().strip():
            self._load_dm_conversations(filter_name)

    def _on_dm_search_changed(self, search_entry):
        if self.dm_search_timer_id:
            GLib.source_remove(self.dm_search_timer_id)
            self.dm_search_timer_id = None
        query = search_entry.get_text().strip()
        self.dm_latest_search_query = query
        if not query:
            self._load_dm_conversations(self.dm_filter)
            return
        self.dm_status.set_text("Buscando pessoas…")
        self.dm_search_timer_id = GLib.timeout_add(350, self._search_dm_contacts, query)

    def _search_dm_contacts(self, query):
        self.dm_search_timer_id = None

        def worker():
            try:
                payload = soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/dm/search",
                    token=self.session["access_token"],
                    json_body={"q": query},
                )
                accounts, _cursor = payload_items_and_cursor(payload, keys=("data", "accounts", "items"))
                GLib.idle_add(self._render_dm_contacts, accounts, None)
            except Exception as error:
                GLib.idle_add(self._render_dm_contacts, [], str(error))

        threading.Thread(target=worker, daemon=True).start()
        return GLib.SOURCE_REMOVE

    def _clear_dm_rows(self):
        child = self.dm_rows.get_first_child()
        while child:
            next_child = child.get_next_sibling()
            self.dm_rows.remove(child)
            child = next_child

    def _render_dm_contacts(self, accounts, error):
        if self.dm_search.get_text().strip() == "" or self.dm_search.get_text().strip() != getattr(self, "dm_latest_search_query", ""):
            return GLib.SOURCE_REMOVE
        self._clear_dm_rows()
        if error:
            self.dm_status.set_text(f"Falha na busca: {error}")
            return GLib.SOURCE_REMOVE
        accounts = [a for a in accounts if isinstance(a, dict)]
        self.dm_status.set_text(f"{len(accounts)} contatos encontrados" if accounts else "Nenhuma pessoa encontrada.")
        for account in accounts:
            title = account.get("display_name") or account.get("name") or account.get("username") or "Pessoa"
            username = account.get("username") or account.get("acct") or ""
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            box.set_margin_start(12); box.set_margin_end(12); box.set_margin_top(8); box.set_margin_bottom(8)
            box.append(IMAGE_CACHE.make_avatar(account.get("avatar"), size=42))
            text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, hexpand=True)
            text_box.append(Gtk.Label(label=title, xalign=0, css_classes=["heading"]))
            if username:
                text_box.append(Gtk.Label(label=f"@{username}", xalign=0, css_classes=["dim-label"]))
            box.append(text_box)
            start = Gtk.Button(label="Mensagem")
            start.connect("clicked", lambda _b, uid=account.get("id"): self._open_direct_message(uid))
            box.append(start)
            row = Gtk.ListBoxRow(); row.set_child(box); self.dm_rows.append(row)
        return GLib.SOURCE_REMOVE

    def _load_dm_conversations(self, filter_name):
        if not getattr(self, "dm_rows", None):
            return
        self.dm_status.set_text("Carregando conversas…")

        def worker():
            try:
                query = urllib.parse.urlencode({"filter": filter_name})
                payload = soup_json(
                    "GET",
                    f"https://{self.session['instance']}/api/v1/dm/conversations?{query}",
                    token=self.session["access_token"],
                )
                items, _cursor = payload_items_and_cursor(payload, keys=("data", "conversations", "items"))
                GLib.idle_add(self._render_dm_conversations, filter_name, items, None)
            except Exception as error:
                GLib.idle_add(self._render_dm_conversations, filter_name, [], str(error))

        threading.Thread(target=worker, daemon=True).start()

    def _render_dm_conversations(self, filter_name, conversations, error):
        if filter_name != self.dm_filter or self.dm_search.get_text().strip():
            return GLib.SOURCE_REMOVE
        self._clear_dm_rows()
        if error:
            self.dm_status.set_text(f"Não foi possível carregar: {error}")
            return GLib.SOURCE_REMOVE
        conversations = [c for c in conversations if isinstance(c, dict)]
        self.dm_status.set_text(f"{len(conversations)} conversas" if conversations else "Nenhuma conversa nesta seção.")
        for conv in conversations:
            participants = conv.get("participants") or []
            participant = conv.get("participant") or conv.get("account") or {}
            if not participant and participants:
                my_id = str((self.session.get("account") or {}).get("id") or "")
                participant = next((p for p in participants if str(p.get("id")) != my_id), participants[0])
            if not isinstance(participant, dict):
                participant = {}
            last_message = conv.get("last_message") or conv.get("lastMessage") or {}
            title = participant.get("display_name") or participant.get("name") or participant.get("username") or conv.get("name") or "Conversa"
            detail = last_message.get("body") if isinstance(last_message, dict) else str(last_message or "")
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            box.set_margin_start(12); box.set_margin_end(12); box.set_margin_top(8); box.set_margin_bottom(8)
            box.append(IMAGE_CACHE.make_avatar(participant.get("avatar"), size=42))
            text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, hexpand=True)
            text_box.append(Gtk.Label(label=title, xalign=0, css_classes=["heading"]))
            if detail:
                text_box.append(Gtk.Label(label=str(detail), xalign=0, wrap=True, css_classes=["dim-label"]))
            box.append(text_box)
            row = Gtk.ListBoxRow(); row.set_child(box); row.set_activatable(True)
            self.conversation_by_row[id(row)] = conv
            self.dm_rows.append(row)
            if filter_name == "requests":
                for label, endpoint in (("Aceitar", "accept"), ("Recusar", "decline")):
                    action = Gtk.Button(label=label)
                    action.connect("clicked", lambda _b, c=conv, e=endpoint: self._dm_conversation_action(c, e))
                    box.append(action)
            elif filter_name == "hidden":
                action = Gtk.Button(label="Mostrar")
                action.connect("clicked", lambda _b, c=conv: self._dm_conversation_action(c, "unhide"))
                box.append(action)
            else:
                action = Gtk.Button(label="Ocultar")
                action.connect("clicked", lambda _b, c=conv: self._dm_conversation_action(c, "hide"))
                box.append(action)
        return GLib.SOURCE_REMOVE

    def _dm_conversation_action(self, conversation, action):
        conversation_id = conversation.get("id")
        if not conversation_id:
            return
        def worker():
            try:
                soup_json("POST", f"https://{self.session['instance']}/api/v1/dm/conversations/{urllib.parse.quote(str(conversation_id))}/{action}", token=self.session["access_token"])
                GLib.idle_add(self._load_dm_conversations, self.dm_filter)
            except Exception as error:
                GLib.idle_add(self.dm_status.set_text, f"Falha ao atualizar conversa: {error}")
        threading.Thread(target=worker, daemon=True).start()

    def _open_data_page(self, name, title, path):
        if name == "notifications":
            self._open_notifications_page()
            return
        if name == "messages":
            self._open_messages_page()
            return
        if name not in self.data_pages:
            page = self._make_subpage(title)

            status = Gtk.Label(label="Carregando…", wrap=True)
            status.set_margin_top(14)
            status.set_margin_bottom(14)

            rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            rows.add_css_class("boxed-list")
            if name == "messages":
                rows.connect("row-activated", self._open_conversation_row)

            scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
            scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            scroll.set_child(rows)

            content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
            content.set_margin_start(24)
            content.set_margin_end(24)
            content.set_margin_bottom(18)
            content.append(status)
            content.append(scroll)
            page.append(content)

            self.content_stack.add_named(page, name)
            self.data_pages[name] = (path, status, rows)

        self._show_page(name)
        dock_name = {"explore": "Explore", "suggested": "Following", "messages": "Messages"}.get(name)
        if dock_name:
            self._set_active_dock_button(dock_name)

        _p, status, rows = self.data_pages[name]
        status.set_text("Carregando…")
        threading.Thread(target=self._fetch_collection, args=(name, path), daemon=True).start()

    def _fetch_collection(self, name, path):
        try:
            payload = soup_json(
                "GET",
                f"https://{self.session['instance']}{path}",
                token=self.session["access_token"],
            )
            GLib.idle_add(self._collection_loaded, name, payload, None)
        except Exception as error:
            GLib.idle_add(self._collection_loaded, name, None, str(error))

    def _collection_loaded(self, name, payload, error):
        _path, status, rows = self.data_pages[name]
        child = rows.get_first_child()
        while child is not None:
            following = child.get_next_sibling()
            rows.remove(child)
            child = following
        if error:
            status.set_text(f"Não foi possível carregar: {error}")
            return

        collection = payload
        if isinstance(payload, dict):
            for k in ("data", "items", "tags", "notifications", "videos", "accounts"):
                if isinstance(payload.get(k), list):
                    collection = payload[k]
                    break
            else:
                collection = [payload]

        if not isinstance(collection, list) or not collection:
            status.set_text("Nenhum item encontrado.")
            return

        status.set_text(f"{len(collection)} itens")
        for item in collection:
            if not isinstance(item, dict):
                continue
            account = item.get("participant") or item.get("account") or item.get("user")
            if not isinstance(account, dict):
                account = item if item.get("id") and item.get("avatar") else {}
            avatar_url = account.get("avatar") or item.get("avatar")

            title = (
                account.get("name")
                or
                item.get("display_name")
                or item.get("title")
                or item.get("name")
                or account.get("display_name")
                or account.get("username")
                or "Loops"
            )
            detail = (
                (f"@{account.get('username')} · {account.get('follower_count', 0)} seguidores" if account.get("username") else "")
                or
                item.get("caption")
                or item.get("content")
                or item.get("message")
                or item.get("description")
                or item.get("body")
                or item.get("acct")
                or ""
            )

            account_id = account.get("id") or item.get("id")
            if detail:
                detail_text = str(detail)
            else:
                detail_text = ""
            if name in ("suggestions", "following"):
                card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
                card.add_css_class("creator-card")
                card.add_css_class("relation-profile-card")
                card.set_size_request(184, 184)
                profile_button = Gtk.Button()
                profile_button.add_css_class("flat")
                profile_button.add_css_class("profile-card-open")
                profile_content = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
                profile_content.set_halign(Gtk.Align.CENTER)
                profile_content.append(IMAGE_CACHE.make_avatar(avatar_url, size=48))
                title_lbl = Gtk.Label(label=str(title), xalign=0.5, wrap=True, css_classes=["heading"])
                title_lbl.set_max_width_chars(20)
                profile_content.append(title_lbl)
                if detail_text:
                    det_lbl = Gtk.Label(label=detail_text, xalign=0.5, wrap=True, css_classes=["dim-label"])
                    det_lbl.set_max_width_chars(24)
                    profile_content.append(det_lbl)
                profile_button.set_child(profile_content)
                profile_button.connect("clicked", lambda _b, uid=account_id: self._open_profile_view(uid) if uid else None)
                card.append(profile_button)
                rows.append(card)
                if account.get("id"):
                    follow_btn = Gtk.Button(label="Seguindo" if account.get("is_following") else "Seguir")
                    follow_btn.connect("clicked", lambda _b, a=account, b=follow_btn: self._toggle_follow_account(a, b))
                    card.append(follow_btn)
                continue

            row_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            row_box.set_margin_start(14)
            row_box.set_margin_end(14)
            row_box.set_margin_top(10)
            row_box.set_margin_bottom(10)
            row_box.append(IMAGE_CACHE.make_avatar(avatar_url, size=40))
            line = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
            line.set_hexpand(True)
            title_lbl = Gtk.Label(label=str(title), xalign=0, wrap=True, css_classes=["heading"])
            line.append(title_lbl)
            if detail_text:
                line.append(Gtk.Label(label=detail_text, xalign=0, wrap=True, selectable=True, css_classes=["dim-label"]))
            row_box.append(line)

            if name in ("suggestions", "following") and account.get("id"):
                follow_btn = Gtk.Button(label="Seguindo" if account.get("is_following") else "Seguir")
                follow_btn.set_valign(Gtk.Align.CENTER)
                follow_btn.connect("clicked", lambda _b, a=account, b=follow_btn: self._toggle_follow_account(a, b))
                row_box.append(follow_btn)

            if (item.get("media") or item.get("src_url")) and item.get("id"):
                btn_play = Gtk.Button(label="▶ Assistir")
                btn_play.connect("clicked", lambda _b, it=item: self._open_list_video(it))
                row_box.append(btn_play)

            row = Gtk.ListBoxRow()
            row.set_child(row_box)
            if name == "messages":
                self.conversation_by_row[id(row)] = item
                row.set_activatable(True)
            rows.append(row)

    def _open_list_video(self, item):
        self.videos = [item]
        self.video_index = 0
        self.feed_cursor = None
        self._show_feed_page()
        self.feed_status.set_text("")
        self.feed_status.set_visible(False)
        self._show_video(0)

    def _open_direct_message(self, account_id):
        if not account_id:
            return

        def worker():
            try:
                payload = soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/dm/conversations/lookup",
                    token=self.session["access_token"],
                    json_body={"participant_id": account_id},
                )
                conv = payload.get("data") or payload
                GLib.idle_add(self._show_conversation, conv)
            except Exception as e:
                GLib.idle_add(self._set_feed_status, f"Não foi possível abrir a conversa: {e}")

        threading.Thread(target=worker, daemon=True).start()

    def _open_conversation_row(self, _listbox, row):
        conv = self.conversation_by_row.get(id(row))
        if not conv:
            return
        self._show_conversation(conv)

    def _show_conversation(self, conv):
        conv_id = conv.get("id")
        participant = conv.get("participant") or {}
        p_name = participant.get("display_name") or participant.get("username") or "Chat"

        dialog = Gtk.Dialog(title=p_name, transient_for=self, modal=True)
        dialog.set_default_size(440, 560)
        dialog.add_button("Fechar", Gtk.ResponseType.CLOSE)
        area = dialog.get_content_area()

        rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        scroll = Gtk.ScrolledWindow(vexpand=True)
        scroll.set_child(rows)
        area.append(scroll)

        composer = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        entry = Gtk.Entry(placeholder_text="Escreva uma mensagem…", hexpand=True)
        send_btn = Gtk.Button(label="Enviar")
        composer.append(entry)
        composer.append(send_btn)
        area.append(composer)

        dialog.connect("response", lambda d, _r: d.destroy())
        send_btn.connect("clicked", lambda *_: self._send_dm_message(conv_id, entry, rows))
        dialog.present()

        threading.Thread(target=self._fetch_dm_messages, args=(conv_id, rows), daemon=True).start()

    def _fetch_dm_messages(self, conv_id, rows):
        try:
            payload = soup_json(
                "GET",
                f"https://{self.session['instance']}/api/v1/dm/conversations/{urllib.parse.quote(str(conv_id))}/messages",
                token=self.session["access_token"],
            )
            items = payload.get("data", []) if isinstance(payload, dict) else []
            GLib.idle_add(self._render_dm_messages, rows, items)
        except Exception as e:
            print(f"Error fetching DMs: {e}")

    def _render_dm_messages(self, rows, items):
        rows.remove_all()
        for msg in items:
            text = msg.get("body") or "Mídia / Vídeo"
            lbl = Gtk.Label(label=text, xalign=0, wrap=True, selectable=True)
            lbl.set_margin_start(12)
            lbl.set_margin_end(12)
            lbl.set_margin_top(6)
            lbl.set_margin_bottom(6)
            rows.append(lbl)

    def _send_dm_message(self, conv_id, entry, rows):
        text = entry.get_text().strip()
        if not text:
            return
        entry.set_text("")

        def send():
            try:
                soup_json(
                    "POST",
                    f"https://{self.session['instance']}/api/v1/dm/messages",
                    token=self.session["access_token"],
                    json_body={"type": "text", "body": text, "conversation_id": str(conv_id)},
                )
                self._fetch_dm_messages(conv_id, rows)
            except Exception as e:
                print(f"Error sending DM: {e}")

        threading.Thread(target=send, daemon=True).start()

    # --------------------------------------------------------------------------
    # Starter Kits, Studio, privacy, and profile editing
    # --------------------------------------------------------------------------

    def _open_starter_kits(self):
        if getattr(self, "starter_kits_page", None) is None:
            page = self._make_subpage("Starter Kits")
            body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
            body.set_margin_start(20); body.set_margin_end(20); body.set_margin_bottom(16)
            intro = Gtk.Label(label="Pacotes de perfis e temas recomendados pela comunidade.", xalign=0, wrap=True)
            intro.add_css_class("dim-label")
            body.append(intro)
            self.kits_status = Gtk.Label(label="Carregando kits…", xalign=0, wrap=True)
            body.append(self.kits_status)
            self.kits_rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            self.kits_rows.add_css_class("boxed-list")
            scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
            scroll.set_child(self.kits_rows); body.append(scroll); page.append(body)
            self.kits_more = Gtk.Button(label="Carregar mais kits")
            self.kits_more.set_halign(Gtk.Align.CENTER)
            self.kits_more.set_visible(False)
            self.kits_more.connect("clicked", lambda *_: self._load_starter_kits(getattr(self, "kits_cursor", None)))
            body.append(self.kits_more)
            self.content_stack.add_named(page, "starter_kits")
            self.starter_kits_page = page
        self._show_page("starter_kits")
        self._set_active_dock_button("Explore")
        self._load_starter_kits()

    def _load_starter_kits(self, cursor=None):
        self.kits_requested_cursor = cursor
        self.kits_status.set_text("Carregando Starter Kits…")
        def worker():
            try:
                query = urllib.parse.urlencode({"cursor": cursor}) if cursor else ""
                suffix = f"?{query}" if query else ""
                payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/starter-kits/browse{suffix}", token=self.session["access_token"])
                kits, cursor = payload_items_and_cursor(payload, keys=("data", "kits", "items"))
                GLib.idle_add(self._render_starter_kits, kits, cursor, None)
            except Exception as error:
                GLib.idle_add(self._render_starter_kits, [], None, str(error))
        threading.Thread(target=worker, daemon=True).start()

    def _render_starter_kits(self, kits, cursor, error):
        if not getattr(self, "kits_requested_cursor", None):
            child = self.kits_rows.get_first_child()
            while child:
                nxt = child.get_next_sibling(); self.kits_rows.remove(child); child = nxt
        if error:
            self.kits_status.set_text(f"Não foi possível carregar: {error}"); return GLib.SOURCE_REMOVE
        kits = [kit for kit in kits if isinstance(kit, dict)]
        prior_count = sum(1 for _ in self._iter_listbox_rows(self.kits_rows))
        self.kits_status.set_text(f"{prior_count + len(kits)} kits disponíveis" if kits else "Nenhum Starter Kit encontrado.")
        for kit in kits:
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
            box.set_margin_start(12); box.set_margin_end(12); box.set_margin_top(10); box.set_margin_bottom(10)
            icon = kit.get("icon_url") or kit.get("creator", {}).get("avatar")
            box.append(IMAGE_CACHE.make_avatar(icon, size=48))
            info = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3, hexpand=True)
            info.append(Gtk.Label(label=kit.get("title") or "Starter Kit", xalign=0, css_classes=["heading"]))
            if kit.get("description"):
                info.append(Gtk.Label(label=str(kit["description"]), xalign=0, wrap=True, css_classes=["dim-label"]))
            creator = kit.get("creator") or {}
            info.append(Gtk.Label(label=f"{kit.get('approved_accounts', 0)} perfis · {kit.get('uses', 0)} usos · @{creator.get('username', '')}", xalign=0, css_classes=["dim-label"]))
            box.append(info)
            show = Gtk.Button(label="Ver kit")
            show.connect("clicked", lambda _b, item=kit: self._show_starter_kit(item))
            box.append(show)
            row = Gtk.ListBoxRow(); row.set_child(box); self.kits_rows.append(row)
        self.kits_cursor = cursor
        self.kits_more.set_visible(bool(cursor))
        self.kits_more.set_sensitive(True)
        return GLib.SOURCE_REMOVE

    @staticmethod
    def _iter_listbox_rows(rows):
        row = rows.get_first_child()
        while row:
            yield row
            row = row.get_next_sibling()

    def _show_starter_kit(self, kit):
        kit_id = kit.get("id")
        dialog = Gtk.Dialog(title=kit.get("title") or "Starter Kit", transient_for=self, modal=True)
        dialog.set_default_size(520, 520); dialog.add_button("Fechar", Gtk.ResponseType.CLOSE)
        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        body.set_margin_start(18); body.set_margin_end(18); body.set_margin_top(16); body.set_margin_bottom(16)
        status = Gtk.Label(label="Carregando detalhes…", xalign=0, wrap=True); body.append(status)
        accounts = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        scroll = Gtk.ScrolledWindow(vexpand=True); scroll.set_child(accounts); body.append(scroll)
        dialog.get_content_area().append(body)
        dialog.connect("response", lambda d, _r: d.destroy())
        dialog.present()
        def worker():
            try:
                detail_payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/starter-kits/details/{urllib.parse.quote(str(kit_id))}", token=self.session["access_token"])
                account_payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/starter-kits/details/{urllib.parse.quote(str(kit_id))}/accounts", token=self.session["access_token"])
                detail = detail_payload.get("data") or detail_payload
                people, _ = payload_items_and_cursor(account_payload, keys=("data", "accounts", "items"))
                GLib.idle_add(self._render_starter_kit_detail, status, accounts, detail, people, None)
            except Exception as error:
                GLib.idle_add(self._render_starter_kit_detail, status, accounts, kit, [], str(error))
        threading.Thread(target=worker, daemon=True).start()

    def _render_starter_kit_detail(self, status, rows, kit, people, error):
        if error:
            status.set_text(f"Não foi possível carregar detalhes: {error}"); return GLib.SOURCE_REMOVE
        status.set_text(f"{kit.get('title') or 'Starter Kit'}\n{kit.get('description') or ''}\n{kit.get('approved_accounts', 0)} perfis aprovados · {kit.get('uses', 0)} usos")
        for person in people:
            if not isinstance(person, dict): continue
            account = person.get("account") or person
            line = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
            line.set_margin_start(8); line.set_margin_end(8); line.set_margin_top(6); line.set_margin_bottom(6)
            line.append(IMAGE_CACHE.make_avatar(account.get("avatar"), size=38))
            name = account.get("display_name") or account.get("username") or "Usuário"
            button = Gtk.Button(label=f"{name}  @{account.get('username', '')}")
            button.set_hexpand(True); button.set_halign(Gtk.Align.START)
            button.connect("clicked", lambda _b, uid=account.get("id"): self._open_profile_view(uid) if uid else None)
            line.append(button); rows.append(line)
            if account.get("id"):
                follow=Gtk.Button(label="Seguindo" if account.get("is_following") else "Seguir")
                follow.connect("clicked",lambda _b,a=account,b=follow:self._toggle_follow_account(a,b))
                line.append(follow)
        return GLib.SOURCE_REMOVE

    def _open_studio_page(self):
        if getattr(self, "studio_page", None) is None:
            page = self._make_subpage("Loops Studio")
            body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
            body.set_margin_start(20); body.set_margin_end(20); body.set_margin_bottom(16)
            controls = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            self.studio_metric = Gtk.DropDown.new_from_strings(["Visualizações", "Curtidas", "Comentários", "Compartilhamentos", "Seguidores", "Cliques em links"])
            self.studio_metric.set_selected(0)
            self.studio_metric.connect("notify::selected", lambda *_: self._load_studio_analytics())
            self.studio_range = Gtk.DropDown.new_from_strings(["7 dias", "30 dias", "60 dias"])
            self.studio_range.set_selected(1)
            self.studio_range.connect("notify::selected", lambda *_: self._load_studio_analytics())
            controls.append(self.studio_metric); controls.append(self.studio_range); body.append(controls)
            playlist_button = Gtk.Button(label="Gerenciar playlists")
            playlist_button.set_halign(Gtk.Align.START); playlist_button.connect("clicked", lambda *_: self._open_studio_playlists())
            body.append(playlist_button)
            self.studio_summary = Gtk.Label(label="Carregando métricas…", xalign=0, wrap=True)
            self.studio_summary.add_css_class("title-3"); body.append(self.studio_summary)
            self.studio_chart = Gtk.DrawingArea(content_width=600, content_height=250, hexpand=True)
            self.studio_chart.add_css_class("studio-wave-chart")
            self.studio_chart.set_draw_func(self._draw_studio_wave_chart)
            body.append(self.studio_chart)
            self.studio_status = Gtk.Label(label="", xalign=0, wrap=True); self.studio_status.add_css_class("dim-label"); body.append(self.studio_status)
            scroll = Gtk.ScrolledWindow(vexpand=True); scroll.set_child(body); page.append(scroll)
            self.content_stack.add_named(page, "studio"); self.studio_page = page
        self._show_page("studio"); self._load_studio_analytics()

    def _draw_studio_wave_chart(self, _area, cr, width, height, _data=None):
        left, right, top, bottom = 38.0, max(40.0, width - 18.0), 18.0, max(45.0, height - 30.0)
        plot_height = bottom - top
        cr.set_line_width(1.0)
        cr.set_source_rgba(0.65, 0.68, 0.73, 0.16)
        for fraction in (0.0, 0.33, 0.66, 1.0):
            y = top + plot_height * fraction
            cr.move_to(left, y); cr.line_to(right, y); cr.stroke()

        values = list(getattr(self, "studio_chart_values", []))
        if not values:
            cr.set_source_rgba(0.65, 0.68, 0.73, 0.8)
            cr.select_font_face("Sans", 0, 0); cr.set_font_size(13)
            cr.move_to(left, height / 2); cr.show_text("Sem dados para este período")
            return

        max_value = max(values) or 1.0
        points = []
        for index, value in enumerate(values):
            x = left + (right - left) * (index / max(1, len(values) - 1))
            y = bottom - (plot_height * 0.86) * (value / max_value)
            points.append((x, y))

        # Soft color wash under the smooth analytics line.
        cr.new_path(); cr.move_to(points[0][0], bottom); cr.line_to(*points[0])
        for index in range(1, len(points)):
            x1, y1 = points[index - 1]; x2, y2 = points[index]
            curve = (x2 - x1) * 0.42
            cr.curve_to(x1 + curve, y1, x2 - curve, y2, x2, y2)
        cr.line_to(points[-1][0], bottom); cr.close_path()
        cr.set_source_rgba(0.94, 0.17, 0.34, 0.14); cr.fill()

        # Smooth trend line with a highlighted latest value.
        cr.new_path(); cr.move_to(*points[0])
        for index in range(1, len(points)):
            x1, y1 = points[index - 1]; x2, y2 = points[index]
            curve = (x2 - x1) * 0.42
            cr.curve_to(x1 + curve, y1, x2 - curve, y2, x2, y2)
        cr.set_source_rgba(0.94, 0.17, 0.34, 1.0); cr.set_line_width(2.8); cr.stroke()

        latest_x, latest_y = points[-1]
        cr.arc(latest_x, latest_y, 4.2, 0, 6.283185307179586)
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0); cr.fill_preserve()
        cr.set_source_rgba(0.94, 0.17, 0.34, 1.0); cr.set_line_width(2.0); cr.stroke()

        labels = getattr(self, "studio_chart_labels", [])
        if labels:
            cr.set_source_rgba(0.68, 0.70, 0.74, 0.9); cr.set_font_size(10)
            cr.move_to(left, height - 8); cr.show_text(str(labels[0])[-5:])
            cr.move_to(max(left, right - 42), height - 8); cr.show_text(str(labels[-1])[-5:])

    def _load_studio_analytics(self):
        if not getattr(self, "studio_page", None): return
        metrics = ["views", "likes", "comments", "shares", "followers", "links"]
        metric = metrics[self.studio_metric.get_selected()]
        ranges = [7, 30, 60]
        days = ranges[self.studio_range.get_selected()]
        self.studio_summary.set_text("Carregando métricas…")
        def worker():
            try:
                if metric == "links":
                    payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/studio/analytics/links", token=self.session["access_token"])
                else:
                    query = urllib.parse.urlencode({"range": days})
                    payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/studio/analytics/{metric}?{query}", token=self.session["access_token"])
                summary = soup_json("GET", f"https://{self.session['instance']}/api/v1/studio/analytics/summary", token=self.session["access_token"])
                points, _ = payload_items_and_cursor(payload, keys=("data", "items", "analytics"))
                GLib.idle_add(self._render_studio_analytics, metric, points, payload, summary, None)
            except Exception as error:
                GLib.idle_add(self._render_studio_analytics, metric, [], {}, {}, str(error))
        threading.Thread(target=worker, daemon=True).start()

    def _render_studio_analytics(self, metric, points, payload, summary, error):
        if error:
            self.studio_chart_values = []
            self.studio_chart_labels = []
            self.studio_chart.queue_draw()
            self.studio_summary.set_text("Métricas indisponíveis"); self.studio_status.set_text(error); return GLib.SOURCE_REMOVE
        summary_data = summary.get("data") or summary if isinstance(summary, dict) else {}
        total = payload.get("total") if isinstance(payload, dict) else None
        if total is None: total = summary_data.get(metric) or summary_data.get(f"total_{metric}") or 0
        self.studio_summary.set_text(f"Total: {total}")
        values = []
        for point in points if isinstance(points, list) else []:
            try: values.append((str(point.get("date") or point.get("label") or ""), float(point.get(metric) or point.get("value") or point.get("count") or 0)))
            except (TypeError, ValueError): pass
        chart_values = values[-60:]
        self.studio_chart_values = [value for _date, value in chart_values]
        self.studio_chart_labels = [date for date, _value in chart_values]
        self.studio_chart.queue_draw()
        self.studio_status.set_text(f"Série diária · janela de { [7, 30, 60][self.studio_range.get_selected()] } dias")
        return GLib.SOURCE_REMOVE

    def _open_studio_playlists(self):
        dialog = Gtk.Dialog(title="Playlists do Studio", transient_for=self, modal=True)
        dialog.set_default_size(560, 560); dialog.add_button("Fechar", Gtk.ResponseType.CLOSE)
        area = dialog.get_content_area()
        header = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        create = Gtk.Button(label="Nova playlist"); create.connect("clicked", lambda *_: self._create_studio_playlist(dialog))
        header.append(create); area.append(header)
        status = Gtk.Label(label="Carregando playlists…", xalign=0, wrap=True); area.append(status)
        rows = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE); scroll = Gtk.ScrolledWindow(vexpand=True); scroll.set_child(rows); area.append(scroll)
        self.studio_playlist_rows=rows;self.studio_playlist_status=status
        dialog.connect("response", lambda d, _r: d.destroy()); dialog.present()
        self._load_studio_playlists(rows, status)

    def _load_studio_playlists(self, rows, status):
        def worker():
            try:
                payload = soup_json("GET", f"https://{self.session['instance']}/api/v1/studio/playlists?limit=50", token=self.session["access_token"])
                items, _ = payload_items_and_cursor(payload, keys=("data", "playlists", "items"))
                GLib.idle_add(self._render_studio_playlists, rows, status, items, None)
            except Exception as error:
                GLib.idle_add(self._render_studio_playlists, rows, status, [], str(error))
        threading.Thread(target=worker, daemon=True).start()

    def _render_studio_playlists(self, rows, status, items, error):
        child=rows.get_first_child()
        while child:
            nxt=child.get_next_sibling(); rows.remove(child); child=nxt
        if error: status.set_text(f"Falha ao carregar playlists: {error}"); return GLib.SOURCE_REMOVE
        items=[i for i in items if isinstance(i,dict)]
        status.set_text(f"{len(items)} playlists")
        for item in items:
            row=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=8)
            label=Gtk.Label(label=f"{item.get('name') or 'Playlist'} · {item.get('videos_count', 0)} vídeos",xalign=0,hexpand=True)
            row.append(label)
            view=Gtk.Button(label="Ver vídeos")
            view.connect("clicked",lambda _b,p=item:self._show_studio_playlist_videos(p))
            row.append(view)
            remove=Gtk.Button(label="Excluir")
            remove.connect("clicked",lambda _b,pid=item.get("id"),r=rows,s=status:self._delete_studio_playlist(pid,r,s))
            row.append(remove); rows.append(row)
        return GLib.SOURCE_REMOVE

    def _show_studio_playlist_videos(self,playlist):
        playlist_id=playlist.get("id")
        dialog=Gtk.Dialog(title=playlist.get("name") or "Playlist",transient_for=self,modal=True)
        dialog.set_default_size(520,480);dialog.add_button("Fechar",Gtk.ResponseType.CLOSE)
        area=dialog.get_content_area();status=Gtk.Label(label="Carregando vídeos…",xalign=0);area.append(status)
        rows=Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE);scroll=Gtk.ScrolledWindow(vexpand=True);scroll.set_child(rows);area.append(scroll)
        dialog.connect("response",lambda d,_r:d.destroy());dialog.present()
        def worker():
            try:
                payload=soup_json("GET",f"https://{self.session['instance']}/api/v1/playlists/{urllib.parse.quote(str(playlist_id))}/videos",token=self.session["access_token"])
                videos,_=payload_items_and_cursor(payload,keys=("data","videos","items"))
                GLib.idle_add(self._render_studio_playlist_videos,status,rows,videos,None)
            except Exception as error:GLib.idle_add(self._render_studio_playlist_videos,status,rows,[],str(error))
        threading.Thread(target=worker,daemon=True).start()

    def _render_studio_playlist_videos(self,status,rows,videos,error):
        if error:status.set_text(f"Não foi possível carregar: {error}");return GLib.SOURCE_REMOVE
        status.set_text(f"{len(videos)} vídeos")
        for video in videos:
            if not isinstance(video,dict):continue
            row=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=8)
            media=video.get("media") or {}
            row.append(IMAGE_CACHE.make_thumbnail(media.get("thumbnail") or video.get("thumbnail"),width=56,height=56))
            play=Gtk.Button(label=(video.get("caption") or "Vídeo")[:100],hexpand=True,halign=Gtk.Align.START)
            play.connect("clicked",lambda _b,v=video:self._open_list_video(v));row.append(play);rows.append(row)
        return GLib.SOURCE_REMOVE

    def _create_studio_playlist(self, parent):
        dialog=Gtk.Dialog(title="Criar playlist",transient_for=parent,modal=True)
        dialog.add_button("Cancelar",Gtk.ResponseType.CANCEL); dialog.add_button("Criar",Gtk.ResponseType.ACCEPT)
        name=Gtk.Entry(placeholder_text="Nome da playlist")
        description=Gtk.Entry(placeholder_text="Descrição (opcional)")
        box=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=8); box.set_margin_start(16);box.set_margin_end(16);box.set_margin_top(16);box.set_margin_bottom(16)
        box.append(name);box.append(description);dialog.get_content_area().append(box)
        def respond(d,response):
            if response!=Gtk.ResponseType.ACCEPT or not name.get_text().strip(): d.destroy();return
            playlist_name=name.get_text().strip()
            playlist_description=description.get_text().strip()
            def worker():
                try:
                    soup_json("POST",f"https://{self.session['instance']}/api/v1/studio/playlists",token=self.session["access_token"],json_body={"name":playlist_name,"description":playlist_description})
                    GLib.idle_add(self._studio_playlist_created,d,parent)
                except Exception as error: GLib.idle_add(self.studio_status.set_text,f"Falha ao criar playlist: {error}")
            threading.Thread(target=worker,daemon=True).start()
        dialog.connect("response",respond);dialog.present()

    def _studio_playlist_created(self,dialog,parent):
        dialog.destroy()
        if getattr(self,"studio_playlist_rows",None):
            self._load_studio_playlists(self.studio_playlist_rows,self.studio_playlist_status)
        return GLib.SOURCE_REMOVE

    def _delete_studio_playlist(self, playlist_id, rows, status):
        if not playlist_id:return
        def worker():
            try:
                soup_json("DELETE",f"https://{self.session['instance']}/api/v1/studio/playlists/{urllib.parse.quote(str(playlist_id))}",token=self.session["access_token"])
                GLib.idle_add(self._load_studio_playlists,rows,status)
            except Exception as error:GLib.idle_add(status.set_text,f"Falha ao excluir playlist: {error}")
        threading.Thread(target=worker,daemon=True).start()

    def _open_privacy_settings(self):
        dialog=Gtk.Dialog(title="Privacidade e ajustes",transient_for=self,modal=True)
        dialog.set_default_size(520,560);dialog.add_button("Fechar",Gtk.ResponseType.CLOSE)
        body=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=10);body.set_margin_start(18);body.set_margin_end(18);body.set_margin_top(16);body.set_margin_bottom(16)
        status=Gtk.Label(label="Carregando preferências…",xalign=0,wrap=True);body.append(status)
        body.append(Gtk.Label(label="Conta sugerida para outras pessoas",xalign=0,css_classes=["heading"]))
        discover=Gtk.Switch();discover.set_halign(Gtk.Align.START);discover.set_sensitive(False);body.append(discover)
        dm_status=Gtk.Label(label="Mensagens diretas: carregando…",xalign=0,wrap=True);body.append(dm_status)
        dm_choice=Gtk.DropDown.new_from_strings(["Servidor não informou opções disponíveis"])
        dm_choice.set_sensitive(False);body.append(dm_choice)
        extra_privacy=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=8);body.append(extra_privacy)
        body.append(Gtk.Label(label="Contas bloqueadas",xalign=0,css_classes=["heading"]))
        blocked=Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE);scroll=Gtk.ScrolledWindow(vexpand=True);scroll.set_child(blocked);body.append(scroll)
        dialog.get_content_area().append(body);dialog.connect("response",lambda d,_r:d.destroy());dialog.present()
        def worker():
            privacy={};dm={};accounts=[];errors=[]
            for label,path in (("privacy","/api/v1/account/settings/privacy"),("dm","/api/v1/account/settings/dm/status"),("blocked","/api/v1/account/settings/blocked-accounts")):
                try:
                    data=soup_json("GET",f"https://{self.session['instance']}{path}",token=self.session["access_token"])
                    if label=="privacy":privacy=data.get("data") or data
                    elif label=="dm":dm=data.get("data") or data
                    else:accounts,_=payload_items_and_cursor(data,keys=("data","accounts","items"))
                except Exception as error:errors.append(f"{label}: {error}")
            GLib.idle_add(self._render_privacy_settings,status,discover,dm_status,dm_choice,extra_privacy,blocked,privacy,dm,accounts,"\n".join(errors))
        threading.Thread(target=worker,daemon=True).start()

    def _render_privacy_settings(self,status,discover,dm_status,dm_choice,extra_privacy,blocked,privacy,dm,accounts,error):
        status.set_text("Preferências carregadas." if not error else error)
        discover.set_sensitive(True);discover.set_active(bool(privacy.get("discoverable",True)))
        discover.connect("state-set",lambda _s,value:self._save_privacy_value("discoverable",value))
        privacy_labels={"private_account":"Conta privada","private":"Conta privada","allow_comments":"Permitir comentários","comments_enabled":"Permitir comentários","allow_messages":"Permitir mensagens","discoverable":"Conta sugerida para outras pessoas"}
        for key,label in privacy_labels.items():
            if key=="discoverable" or not isinstance(privacy.get(key),bool):continue
            row=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=10)
            row.append(Gtk.Label(label=label,xalign=0,hexpand=True))
            toggle=Gtk.Switch(active=privacy[key]);toggle.set_halign(Gtk.Align.END)
            toggle.connect("state-set",lambda _s,value,k=key:self._save_privacy_value(k,value))
            row.append(toggle);extra_privacy.append(row)
        dm_state=dm.get("state") or dm.get("status") or dm.get("enabled")
        dm_status.set_text(f"Mensagens diretas: {dm_state if dm_state is not None else 'configuração não informada pelo servidor'}")
        raw_options=dm.get("options") or dm.get("allowed_states") or []
        if isinstance(raw_options,dict):raw_options=list(raw_options.keys())
        options=[]
        for option in raw_options:
            if isinstance(option,dict):options.append((str(option.get("label") or option.get("name") or option.get("value")),str(option.get("value") or option.get("state") or option.get("name"))))
            elif isinstance(option,str):options.append((option,option))
        if options:
            dm_choice.set_model(Gtk.StringList.new([label for label,_value in options]));dm_choice.set_sensitive(True)
            selected=next((i for i,(_label,value) in enumerate(options) if value==dm_state),0);dm_choice.set_selected(selected)
            dm_choice.connect("notify::selected",lambda choice,*_:self._save_dm_privacy_state(options,choice.get_selected()))
        for item in accounts:
            if not isinstance(item,dict):continue
            acc=item.get("account") or item
            line=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=8)
            line.append(IMAGE_CACHE.make_avatar(acc.get("avatar"),size=36))
            line.append(Gtk.Label(label=acc.get("display_name") or acc.get("username") or "Conta",xalign=0,hexpand=True))
            unblock=Gtk.Button(label="Desbloquear")
            unblock.connect("clicked",lambda _b,uid=acc.get("id"),r=blocked,s=status:self._unblock_account(uid,r,s))
            line.append(unblock);blocked.append(line)
        if not accounts:blocked.append(Gtk.Label(label="Nenhuma conta bloqueada.",margin_top=8))
        return GLib.SOURCE_REMOVE

    def _save_dm_privacy_state(self,options,index):
        if index<0 or index>=len(options):return
        state=options[index][1]
        def worker():
            try:soup_json("POST",f"https://{self.session['instance']}/api/v1/account/settings/dm/update",token=self.session["access_token"],json_body={"state":state})
            except Exception as error:print(f"Falha ao salvar privacidade das mensagens: {error}")
        threading.Thread(target=worker,daemon=True).start()

    def _save_privacy_value(self,key,value):
        def worker():
            try:soup_json("POST",f"https://{self.session['instance']}/api/v1/account/settings/privacy",token=self.session["access_token"],json_body={key:bool(value)})
            except Exception as error:print(f"Falha ao salvar privacidade: {error}")
        threading.Thread(target=worker,daemon=True).start()

    def _unblock_account(self,account_id,rows,status):
        if not account_id:return
        def worker():
            try:
                soup_json("POST",f"https://{self.session['instance']}/api/v1/account/unblock/{urllib.parse.quote(str(account_id))}",token=self.session["access_token"])
                GLib.idle_add(self._reload_blocked_accounts,rows,status)
            except Exception as error:GLib.idle_add(status.set_text,f"Falha ao desbloquear: {error}")
        threading.Thread(target=worker,daemon=True).start()

    def _reload_blocked_accounts(self,rows,status):
        child=rows.get_first_child()
        while child:
            nxt=child.get_next_sibling();rows.remove(child);child=nxt
        def worker():
            try:
                data=soup_json("GET",f"https://{self.session['instance']}/api/v1/account/settings/blocked-accounts",token=self.session["access_token"])
                people,_=payload_items_and_cursor(data,keys=("data","accounts","items"));GLib.idle_add(self._render_blocked_rows,rows,people)
            except Exception as error:GLib.idle_add(status.set_text,str(error))
        threading.Thread(target=worker,daemon=True).start()

    def _render_blocked_rows(self,rows,people):
        for item in people:
            if not isinstance(item,dict):continue
            acc=item.get("account") or item;line=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=8)
            line.append(IMAGE_CACHE.make_avatar(acc.get("avatar"),size=36));line.append(Gtk.Label(label=acc.get("username") or "Conta",xalign=0,hexpand=True))
            btn=Gtk.Button(label="Desbloquear");btn.connect("clicked",lambda _b,uid=acc.get("id"):self._unblock_account(uid,rows,self.account_info_label));line.append(btn);rows.append(line)
        return GLib.SOURCE_REMOVE

    def _open_profile_editor(self):
        account=(self.session or {}).get("account") or {}
        dialog=Gtk.Dialog(title="Editar perfil",transient_for=self,modal=True)
        dialog.set_default_size(480,500);dialog.add_button("Cancelar",Gtk.ResponseType.CANCEL);dialog.add_button("Salvar",Gtk.ResponseType.ACCEPT)
        body=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=8);body.set_margin_start(18);body.set_margin_end(18);body.set_margin_top(16);body.set_margin_bottom(16)
        name=Gtk.Entry(text=account.get("display_name") or account.get("name") or "",placeholder_text="Nome de exibição",max_length=30)
        username=Gtk.Entry(text=account.get("username") or "",placeholder_text="Nome de usuário",editable=False)
        bio=Gtk.TextView(wrap_mode=Gtk.WrapMode.WORD_CHAR);bio.set_size_request(-1,110)
        buffer=bio.get_buffer();buffer.set_text(account.get("bio") or account.get("note") or "")
        bio_scroll=Gtk.ScrolledWindow(min_content_height=110);bio_scroll.set_child(bio)
        link=Gtk.Entry(placeholder_text="Adicionar link HTTPS ao perfil")
        links_box=Gtk.Box(orientation=Gtk.Orientation.VERTICAL,spacing=4)
        status=Gtk.Label(label="O nome de usuário é somente leitura: o servidor não oferece endpoint de alteração no app oficial.",xalign=0,wrap=True);status.add_css_class("dim-label")
        avatar_btn=Gtk.Button(label="Alterar foto de perfil…");avatar_btn.connect("clicked",lambda *_:self._choose_profile_image("avatar"))
        header_btn=Gtk.Button(label="Alterar capa…");header_btn.connect("clicked",lambda *_:self._choose_profile_image("header"))
        for widget in (Gtk.Label(label="Nome",xalign=0),name,Gtk.Label(label="Nome de usuário",xalign=0),username,Gtk.Label(label="Bio",xalign=0),bio_scroll,Gtk.Label(label="Links",xalign=0),links_box,link,avatar_btn,header_btn,status):body.append(widget)
        dialog.get_content_area().append(body)
        dialog.connect("map",lambda *_:self._fetch_profile_links(links_box))
        def respond(d,response):
            if response!=Gtk.ResponseType.ACCEPT:d.destroy();return
            start,end=buffer.get_bounds();bio_text=buffer.get_text(start,end,True).strip();link_text=link.get_text().strip();name_text=name.get_text().strip()
            if link_text and not link_text.startswith("https://"):
                status.set_text("O link precisa começar com https://");return
            status.set_text("Salvando perfil…")
            def worker():
                try:
                    result=soup_json("POST",f"https://{self.session['instance']}/api/v1/account/settings/bio",token=self.session["access_token"],json_body={"name":name_text,"bio":bio_text})
                    if link_text:soup_json("POST",f"https://{self.session['instance']}/api/v1/account/settings/links/add",token=self.session["access_token"],json_body={"url":link_text})
                    GLib.idle_add(self._profile_edit_done,d,result,None)
                except Exception as error:GLib.idle_add(status.set_text,f"Não foi possível salvar: {error}")
            threading.Thread(target=worker,daemon=True).start()
        dialog.connect("response",respond);dialog.present()

    def _fetch_profile_links(self,container):
        def worker():
            try:
                payload=soup_json("GET",f"https://{self.session['instance']}/api/v1/account/settings/links",token=self.session["access_token"])
                links=payload.get("data") or payload.get("links") or []
                GLib.idle_add(self._render_profile_links,container,links,None)
            except Exception as error:GLib.idle_add(self._render_profile_links,container,[],str(error))
        threading.Thread(target=worker,daemon=True).start()

    def _render_profile_links(self,container,links,error):
        child=container.get_first_child()
        while child:
            nxt=child.get_next_sibling();container.remove(child);child=nxt
        if error:
            container.append(Gtk.Label(label=f"Links existentes indisponíveis: {error}",xalign=0,css_classes=["dim-label"]))
            return GLib.SOURCE_REMOVE
        if isinstance(links,dict):links=links.get("links") or []
        for item in links if isinstance(links,list) else []:
            if not isinstance(item,dict):continue
            link_id=item.get("id");url=item.get("url") or item.get("link") or ""
            row=Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL,spacing=8)
            row.append(Gtk.Label(label=url,xalign=0,hexpand=True,ellipsize=Pango.EllipsizeMode.END))
            remove=Gtk.Button(label="Remover")
            remove.connect("clicked",lambda _b,lid=link_id,c=container:self._delete_profile_link(lid,c))
            row.append(remove);container.append(row)
        return GLib.SOURCE_REMOVE

    def _delete_profile_link(self,link_id,container):
        if not link_id:return
        def worker():
            try:
                soup_json("POST",f"https://{self.session['instance']}/api/v1/account/settings/links/delete/{urllib.parse.quote(str(link_id))}",token=self.session["access_token"])
                GLib.idle_add(self._fetch_profile_links,container)
            except Exception as error:print(f"Falha ao remover link do perfil: {error}")
        threading.Thread(target=worker,daemon=True).start()

    def _choose_profile_image(self,field):
        chooser=Gtk.FileChooserNative.new("Escolher imagem",self,Gtk.FileChooserAction.OPEN,"Enviar","Cancelar")
        chooser.connect("response",lambda d,response:self._upload_profile_image(d.get_file().get_path(),field) if response==Gtk.ResponseType.ACCEPT and d.get_file() else None)
        chooser.show()

    def _upload_profile_image(self,path,field):
        if not path:return
        def worker():
            try:
                mime=mimetypes.guess_type(path)[0] or "image/jpeg"
                multipart=Soup.Multipart.new(Soup.FORM_MIME_TYPE_MULTIPART)
                multipart.append_form_file(field,Path(path).name,mime,path)
                url=f"https://{self.session['instance']}/api/v1/account/settings/update-avatar"
                message=Soup.Message.new_from_multipart(url,multipart)
                message.get_request_headers().append("Authorization",f"Bearer {self.session['access_token']}")
                message.get_request_headers().append("Accept","application/json")
                response=Soup.Session.new().send_and_read(message,None)
                if message.get_status()<200 or message.get_status()>=300:
                    body=response.get_data().decode("utf-8","replace") if response else ""
                    raise RuntimeError(f"HTTP {message.get_status()}: {body[:200]}")
                payload=json.loads(response.get_data().decode("utf-8","replace")) if response and response.get_data() else {}
                GLib.idle_add(self._profile_image_upload_done,field,None,payload)
            except Exception as error:
                GLib.idle_add(self._profile_image_upload_done,field,str(error),{})
        threading.Thread(target=worker,daemon=True).start()

    def _profile_image_upload_done(self,field,error,payload):
        if error:
            self.feed_status.set_text(f"Não foi possível atualizar a imagem: {error}")
            self.feed_status.set_visible(True)
            return GLib.SOURCE_REMOVE
        data=payload.get("data") or payload if isinstance(payload,dict) else {}
        if isinstance(data,dict):
            account=self.session.get("account") or {};account.update(data);self.session["account"]=account
        page=self.content_stack.get_child_by_name("profile_self")
        if page:self.content_stack.remove(page)
        self._open_profile_view()
        return GLib.SOURCE_REMOVE

    def _profile_edit_done(self,dialog,result,error):
        if error:
            return GLib.SOURCE_REMOVE
        data=result.get("data") or result
        if isinstance(data,dict):
            account=self.session.get("account") or {};account.update(data);self.session["account"]=account
        dialog.destroy()
        page=self.content_stack.get_child_by_name("profile_self")
        if page:self.content_stack.remove(page)
        self._open_profile_view()
        return GLib.SOURCE_REMOVE

    # --------------------------------------------------------------------------
    # Logout
    # --------------------------------------------------------------------------

    def _logout(self, *_args):
        self._stop_notification_polling()
        self.notification_snapshot_ready = False
        self.notification_known_ids.clear()
        self.notification_known_order.clear()
        self._update_notification_badge(0)
        try:
            config_path().unlink(missing_ok=True)
        except OSError:
            pass
        self.session = None
        self.videos = []
        if hasattr(self, "player") and self.player:
            self.player.set_playing(False)
        self.show_login()


# ==============================================================================
# Application Entry Point
# ==============================================================================

class LoopsApp(Adw.Application):
    def __init__(self):
        super().__init__(application_id=APP_ID, flags=Gio.ApplicationFlags.DEFAULT_FLAGS)
        open_notifications = Gio.SimpleAction.new("open-notifications", None)
        open_notifications.connect("activate", self._open_notifications_action)
        self.add_action(open_notifications)

    def _open_notifications_action(self, *_args):
        window = self.props.active_window
        if window is None:
            self.activate()
            window = self.props.active_window
        if window is not None:
            window.present()
            if window.session and window.session.get("access_token"):
                window._open_notifications_page()

    def do_activate(self):
        load_custom_css()
        window = self.props.active_window or LoopsWindow(self)
        window.present()


def main():
    Adw.init()
    return LoopsApp().run(None)


if __name__ == "__main__":
    raise SystemExit(main())
