"""KuGou Music's own service, asked the way `MakcRe/KuGouMusicApi` asks it.

The same layer that answers NetEase Cloud Music (server.py) also answers this, under `/kugou/`, so
both cabins' music apps share one process and no extra runtime ships. Everything here is Python's
standard library: no `requests`, no Node.

What is asked, and of whom:

    网易云 goes to `music.163.com`.  KuGou spreads its service over a few hosts, and this file uses the
    same ones its Android and web clients use:

    * `gateway.kugou.com` — the signed (x-router) API: search, the playlist square, a playlist's songs.
    * `mobilecdn.kugou.com/api/v3` — the older open catalog: charts, chart songs, singers, a singer's songs.
    * `lyrics.kugou.com` — lyric search and download (plain LRC).
    * `trackercdn.kugou.com` — where a song's audio is (the open `kgcloudv2` key, no account needed).

Signing is MD5 over the sorted parameters, with the salt of the client that signed in, plus
the `key` the play url wants (`57ae12eb…`). A song's mid and its device's are the client's own: the
`mid` is the first half of a GUID's MD5, and `dfid` is left as the guest's `-`, which the service
accepts for the catalog.

The songs come back flattened (server.py's `_song` shape): the page never has to know that a chart
song calls its title `songname` and its length `duration` while a playlist's calls them `name` and
`timelen`, or that a song's picture is `{size}` in some answers and `{size}` in others.
"""

import base64
import hashlib
import json
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

# The Android build's own names, which the service checks.
ANDROID_UA = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi"
WEB_UA = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36"
)

APPID = 1005
WEB_APPID = 1014
WEB_SALT = "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt"
CLIENTVER = 20489
ANDROID_SALT = "OIlwieks28dk2k092lksi2UIkp"
SIGNKEY_SALT = "57ae12eb6890223e355ccfcb74edf70d"

TIMEOUT = 20

# The tracker's own `pid`/`page_id` for `/v5/url` (the Android build's, as `kugou_sdk` names them).
TRACKER_PID = 2
TRACKER_PAGE_ID = 151369488
TRACKER_PPAGE_ID = "463467626,350369493,788954147"

# The device this layer is, for the run: a GUID's MD5 (the client's own way of making a `mid`).
_GUID = str(uuid.uuid4())
_MID = str(int(hashlib.md5(_GUID.encode()).hexdigest(), 16))

# The official website (getBaseInfo and infSign) uses a different client from older QR logins.
_WEB_CLIENT = {"appid": WEB_APPID, "srcappid": 2919, "clientver": 1000, "uuid": _MID}

# The account, once there is one: empty for a guest.
_lock = threading.Lock()
_account = {"token": "", "userid": 0, "nickname": "", "avatar": "", "appid": APPID}


class KuGouError(Exception):
    """What went wrong, as the page says it: the service's own words where it has them."""

    def __init__(self, message: str, code=None):
        super().__init__(message)
        self.code = code


def md5(text: str) -> str:
    return hashlib.md5(text.encode("utf-8")).hexdigest()


def _sign(params: dict, data: str = "") -> str:
    """The client signature: salt, the sorted `key=value` pairs, the body, salt."""
    parts = []
    for key in sorted(params):
        value = params[key]
        if isinstance(value, (dict, list)):
            value = json.dumps(value, separators=(",", ":"), ensure_ascii=False)
        parts.append(f"{key}={value}")
    salt = WEB_SALT if params.get("appid") == WEB_APPID else ANDROID_SALT
    return md5(salt + "".join(parts) + data + salt)


def _open(request: urllib.request.Request, timeout: int = TIMEOUT):
    """One request, its JSON answer; the service's own refusal said as an error."""
    try:
        with urllib.request.urlopen(request, timeout=timeout) as answer:
            raw = answer.read()
    except urllib.error.HTTPError as error:
        raise KuGouError(f"KuGou: {error.code}", error.code) from error
    except urllib.error.URLError as error:
        raise KuGouError(f"KuGou: {error.reason}") from error
    try:
        return json.loads(raw.decode("utf-8", "replace"))
    except json.JSONDecodeError as error:
        raise KuGouError("KuGou: not JSON") from error


def _gateway(
    path: str,
    params: dict | None = None,
    body: dict | None = None,
    router: str = "",
    extra: dict | None = None,
) -> dict:
    """The signed API on the gateway (`x-router` names the service behind it)."""
    asked = {
        "dfid": "-",
        "mid": _MID,
        "uuid": "-",
        "appid": APPID,
        "clientver": CLIENTVER,
        "clienttime": int(time.time()),
    }
    if params:
        asked.update(params)
    data = ""
    if body is not None:
        data = json.dumps(body, separators=(",", ":"), ensure_ascii=False)
    asked["signature"] = _sign(asked, data)
    headers = {
        "User-Agent": ANDROID_UA,
        "dfid": str(asked["dfid"]),
        "mid": str(asked["mid"]),
        "clienttime": str(asked["clienttime"]),
        "kg-rc": "1",
        "kg-thash": "5d816a0",
        "kg-rec": "1",
        "kg-rf": "B9EDA08A64250DEFFBCADDEE00F8F25F",
    }
    if asked["appid"] == WEB_APPID:
        headers = {"User-Agent": WEB_UA, "Referer": HOME}
    if router:
        headers["x-router"] = router
    if extra:
        headers.update(extra)
    if body is not None:
        headers["Content-Type"] = "application/json"
    url = f"https://gateway.kugou.com{path}?{urllib.parse.urlencode(asked)}"
    request = urllib.request.Request(
        url, data=data.encode("utf-8") if data else None, headers=headers, method="POST" if data else "GET"
    )
    answer = _open(request)
    status = answer.get("status")
    if status not in (1, None) and answer.get("error_code"):
        raise KuGouError(str(answer.get("error") or answer.get("errmsg") or "KuGou refused"), answer.get("error_code"))
    return answer


def _mobile(path: str, params: dict | None = None) -> dict:
    """The open catalog (`mobilecdn.kugou.com/api/v3`): charts, singers, search."""
    asked = {"format": "json"}
    if params:
        asked.update(params)
    url = f"http://mobilecdn.kugou.com/api/v3/{path}?{urllib.parse.urlencode(asked)}"
    answer = _open(urllib.request.Request(url, headers={"User-Agent": WEB_UA}))
    if answer.get("status") not in (1, None):
        raise KuGouError(str(answer.get("error") or "KuGou refused"))
    return answer


def _cover(value) -> str:
    """A picture at the size the screen draws it (KuGou writes `{size}` into its own urls).

    Its hosts answer `https` too, and the page is a secure one: an `http` picture there is mixed content,
    so the scheme is raised once, here, rather than at every use.
    """
    if not isinstance(value, str) or not value:
        return ""
    value = value.replace("{size}", "240")
    if value.startswith("http://"):
        value = "https://" + value[len("http://") :]
    return value


def _song(raw: dict) -> dict:
    """One song, however the endpoint that gave it names things."""
    if not isinstance(raw, dict):
        return {}
    title = str(
        raw.get("songname")
        or raw.get("SongName")
        or raw.get("name")
        or raw.get("filename")
        or raw.get("FileName")
        or ""
    )
    # A playlist's and a singer's songs are "artist - title", the artist not in a field of its own.
    prefix = ""
    if " - " in title:
        before, after = title.rsplit(" - ", 1)
        prefix, title = before, after
    singers = raw.get("authors") or raw.get("Singers") or raw.get("singerinfo") or []
    named = []
    for each in singers if isinstance(singers, list) else []:
        if isinstance(each, dict):
            name = str(each.get("author_name") or each.get("name") or each.get("singername") or "")
            if name:
                named.append(name)
    artist = str(raw.get("singername") or raw.get("SingerName") or "") or "、".join(named) or prefix
    album = raw.get("album_name") or raw.get("AlbumName") or (raw.get("albuminfo") or {}).get("album_name") or ""
    hashes = raw.get("hash") or raw.get("FileHash") or ""
    length = raw.get("duration") or raw.get("timelen") or raw.get("Duration") or 0
    # A playlist's `timelen` is milliseconds; a chart's and a search's `duration` is seconds.
    seconds = int(length) // 1000 if int(length) > 36_000 else int(length)
    return {
        # The 128k file's own hash is the song's identity here (it's what a url is asked with).
        "id": str(hashes),
        "name": title.strip(),
        "artists": [artist] if artist else [],
        "album": album,
        "albumId": str(raw.get("album_id") or raw.get("AlbumID") or (raw.get("albuminfo") or {}).get("album_id") or ""),
        "albumAudioId": str(
            raw.get("album_audio_id") or raw.get("MixSongID") or raw.get("mixsongid") or raw.get("audio_id") or ""
        ),
        "picture": _cover(
            raw.get("album_sizable_cover")
            or raw.get("Image")
            or raw.get("cover")
            or (raw.get("albuminfo") or {}).get("album_cover")
        ),
        # KuGou counts in seconds.
        "duration": seconds,
        "privilege": int(raw.get("privilege") or raw.get("Privilege") or 0),
    }


def _collection(raw: dict) -> dict:
    tags = [str(each.get("tag_name")) for each in (raw.get("tags") or []) if isinstance(each, dict)]
    return {
        "id": str(raw.get("global_collection_id") or raw.get("specialid") or ""),
        "kind": "playlist",
        "name": str(raw.get("specialname") or raw.get("name") or "歌单"),
        "picture": _cover(raw.get("imgurl") or raw.get("pic") or raw.get("flexible_cover")),
        "description": str(raw.get("intro") or ""),
        "trackCount": int(raw.get("percount") or raw.get("count") or 0),
        "creator": str(raw.get("nickname") or raw.get("singername") or ""),
        "plays": int(raw.get("play_count") or 0),
        "tag": tags[0] if tags else "",
    }


# --- asking -----------------------------------------------------------------------------------


def search(words: str, page: int = 1, pagesize: int = 20) -> dict:
    """Songs for `words`."""
    answer = _gateway(
        "/v2/search/song",
        {
            "keyword": words,
            "page": max(1, page),
            "pagesize": min(max(pagesize, 1), 50),
            "platform": "AndroidFilter",
            "iscorrection": 1,
            "privilegefilter": 0,
            "area_code": 1,
            "dopicfull": 1,
        },
        router="complexsearch.kugou.com",
    )
    data = answer.get("data") or {}
    songs = [_song(each) for each in (data.get("lists") or [])]
    total = int(data.get("total") or 0)
    return {"songs": songs, "total": total}


def ranks() -> dict:
    """Every chart KuGou lists (56 of them, TOP500 and the rest), as the app's own list asks them.

    The open catalog (`mobilecdn` rank/list) still names the charts but its ids are the old ones, and a
    chart asked by one of those answers a single song (TOP500) or nothing at all; the signed list carries
    the ids the app itself uses (`rankid` 8888 for TOP500), and those answer their songs.
    """
    answer = _gateway("/ocean/v6/rank/list", {"plat": 2, "withsong": 1, "parentid": 0})
    entries = []
    for raw in ((answer.get("data") or {}).get("info") or []):
        if not raw.get("rankid"):
            continue
        entries.append(
            {
                "id": str(raw.get("rankid")),
                "name": str(raw.get("rankname") or ""),
                "picture": _cover(raw.get("img_9") or raw.get("imgurl") or raw.get("banner_9")),
                "note": str(raw.get("update_frequency") or ""),
                "issue": str(raw.get("issue") or ""),
            }
        )
    return {"ranks": entries}


def rank_songs(rankid: str, page: int = 1, pagesize: int = 30) -> dict:
    """One chart's songs."""
    answer = _mobile("rank/song", {"rankid": rankid, "page": max(1, page), "pagesize": min(pagesize, 50)})
    data = answer.get("data") or {}
    return {
        "songs": [_song(each) for each in (data.get("info") or [])],
        "total": int(data.get("total") or 0),
    }


def playlists(page: int = 1, pagesize: int = 12) -> dict:
    """The playlist square's own picks (`special_recommend`, as the home screen asks it)."""
    clienttime = str(int(time.time()))
    body = {
        "appid": APPID,
        "mid": _MID,
        "clientver": CLIENTVER,
        "platform": "android",
        "clienttime": clienttime,
        "userid": 0,
        "module_id": 1,
        "page": max(1, page),
        "pagesize": min(max(pagesize, 1), 30),
        "key": md5(f"{APPID}{ANDROID_SALT}{CLIENTVER}{clienttime}"),
        "special_recommend": {
            "withtag": 1,
            "withsong": 1,
            "sort": 1,
            "ugc": 1,
            "is_selected": 0,
            "withrecommend": 1,
            "area_code": 1,
            "categoryid": 0,
        },
        "req_multi": 1,
        "retrun_min": 5,
        "return_special_falg": 1,
    }
    answer = _gateway("/v2/special_recommend", body=body, router="specialrec.service.kugou.com")
    data = answer.get("data") or {}
    entries = [_collection(each) for each in (data.get("special_list") or [])]
    return {"playlists": entries, "more": bool(data.get("has_next"))}


def playlist_songs(gid: str, page: int = 1, pagesize: int = 30) -> dict:
    """A playlist's songs, a page at a time."""
    begin = (max(1, page) - 1) * pagesize
    answer = _gateway(
        "/pubsongs/v2/get_other_list_file_nofilt",
        {
            "area_code": 1,
            "begin_idx": begin,
            "plat": 1,
            "type": 1,
            "mode": 1,
            "personal_switch": 1,
            "extend_fields": "abtags,hot_cmt,popularization",
            "pagesize": min(pagesize, 50),
            "global_collection_id": gid,
        },
    )
    data = answer.get("data") or {}
    info = data.get("list_info") or {}
    songs = [_song(each) for each in (data.get("songs") or [])]
    return {
        "songs": songs,
        "total": int(data.get("count") or 0),
        "name": str(info.get("listname") or info.get("specialname") or ""),
        "more": begin + len(songs) < int(data.get("count") or 0),
    }


def singers(page: int = 1, pagesize: int = 20) -> dict:
    """Singers, the ones KuGou lists first."""
    answer = _mobile("singer/list", {"classid": 0, "page": max(1, page), "pagesize": min(pagesize, 30)})
    data = answer.get("data") or {}
    entries = [
        {
            "id": str(raw.get("singerid") or ""),
            "name": str(raw.get("singername") or ""),
            "picture": _cover(raw.get("imgurl") or raw.get("banner_url")),
            "songs": int(raw.get("songcount") or 0),
            "fans": int(raw.get("fanscount") or 0),
        }
        for raw in (data.get("info") or [])
    ]
    return {"singers": entries, "more": len(entries) >= pagesize}


def singer_songs(singerid: str, page: int = 1, pagesize: int = 30) -> dict:
    """A singer's songs."""
    answer = _mobile("singer/song", {"singerid": singerid, "page": max(1, page), "pagesize": min(pagesize, 50)})
    data = answer.get("data") or {}
    return {
        "songs": [_song(each) for each in (data.get("info") or [])],
        "total": int(data.get("total") or 0),
    }


def lyric(hash_: str, duration: int = 0, name: str = "", artist: str = "") -> dict:
    """A song's words, as plain LRC.

    KuGou's lyric service is searched by the song itself: its hash and length pick the exact file out of
    the candidates for the words, and the words alone are the fallback when it has none for that file.
    """
    asked = {"ver": "1", "man": "yes", "client": "pc", "keyword": (f"{name} {artist}" if artist else name).strip()}
    if hash_:
        asked["hash"] = hash_.lower()
    if duration:
        asked["duration"] = str(int(duration) * 1000)
    found = {"status": 0}
    try:
        found = _open(
            urllib.request.Request(
                "http://lyrics.kugou.com/search?" + urllib.parse.urlencode(asked),
                headers={"User-Agent": WEB_UA},
            )
        )
    except KuGouError:
        found = {"status": 0}
    candidates = found.get("candidates") or []
    if not candidates and hash_:
        # The hash was too strict for this one (a remaster, a different file of the same song): ask by words.
        asked.pop("hash", None)
        asked.pop("duration", None)
        try:
            found = _open(
                urllib.request.Request(
                    "http://lyrics.kugou.com/search?" + urllib.parse.urlencode(asked),
                    headers={"User-Agent": WEB_UA},
                )
            )
        except KuGouError:
            found = {"status": 0}
        candidates = found.get("candidates") or []
    if not candidates:
        return {"lrc": "", "translation": ""}
    chosen = candidates[0]
    for each in candidates:
        if hash_ and str(each.get("hash") or "").lower() == hash_.lower():
            chosen = each
            break
    download = {
        "ver": "1",
        "client": "pc",
        "id": chosen.get("id"),
        "accesskey": chosen.get("accesskey"),
        "fmt": "lrc",
        "charset": "utf8",
    }
    try:
        got = _open(
            urllib.request.Request(
                "http://lyrics.kugou.com/download?" + urllib.parse.urlencode(download),
                headers={"User-Agent": WEB_UA},
            )
        )
    except KuGouError:
        return {"lrc": "", "translation": ""}
    try:
        text = base64.b64decode(got.get("content") or "").decode("utf-8", "replace")
    except (ValueError, TypeError):
        text = ""
    return {"lrc": text.lstrip("\ufeff"), "translation": ""}


def _quality_label(bitrate: int) -> str:
    """What a file's own bitrate means as the tier the cab shows (`320000`, `128000`, a 无损's own)."""
    for at_least, label in ((900000, "无损"), (300000, "320K"), (170000, "192K")):
        if bitrate >= at_least:
            return label
    return "128K" if bitrate else ""


def _acct_url(hash_: str, album_id: str = "", quality: str = "128") -> dict:
    """The tracker's own play url for the signed-in account (`GET /v5/url`, `trackercdn` router).

    The open `kgcloudv2` key has no account behind it, so a paid or VIP file answers `status` 2
    (本次请求需要验证) whatever the account is. Its own token opens it instead: `key` mixes the hash,
    the key salt, the appid, this client's mid and the userid. The query uses the same client
    as the account's sign-in. Without a signed-in account there is nothing to ask with, and `{}` says so.

    `quality` is the tier to ask for (`flac` 无损, `320`, `128`). The service answers with what the
    account may actually hear, which is not always what was asked: the file's own `bitrate` is the
    truth, and `audio()` reads it back out rather than trusting the request.
    """
    with _lock:
        token = _account["token"]
        userid = int(_account["userid"] or 0)
        appid = _account["appid"]
    if not token or not userid:
        return {}
    hash_ = hash_.lower()
    asked = {
        "album_id": str(album_id or 0),
        "album_audio_id": 0,
        "appid": appid,
        "area_code": 1,
        "behavior": "play",
        "cdnBackup": 1,
        "clienttime": int(time.time()),
        "clientver": CLIENTVER,
        "cmd": 26,
        "dfid": "-",
        "hash": hash_,
        "IsFreePart": 0,
        "key": md5(hash_ + SIGNKEY_SALT + str(appid) + _MID + str(userid)),
        "mid": _MID,
        "module": "",
        "page_id": TRACKER_PAGE_ID,
        "pid": TRACKER_PID,
        "pidversion": 3001,
        "ppage_id": TRACKER_PPAGE_ID,
        "quality": quality,
        "ssa_flag": "is_fromtrack",
        "token": token,
        "userid": str(userid),
        "uuid": "-",
        "version": CLIENTVER,
    }
    if appid == WEB_APPID:
        asked.update(_WEB_CLIENT, version=_WEB_CLIENT["clientver"])
    asked["signature"] = _sign(asked)
    request = urllib.request.Request(
        "https://gateway.kugou.com/v5/url?" + urllib.parse.urlencode(asked),
        headers={"User-Agent": WEB_UA, "x-router": "trackercdn.kugou.com"},
    )
    try:
        answer = _open(request)
    except KuGouError:
        return {}
    urls = answer.get("url") or answer.get("backupUrl") or []
    if isinstance(urls, str):
        urls = [urls]
    if not urls:
        return {}
    return {
        "url": urls[0],
        "bitrate": int(answer.get("bitrate") or answer.get("bitRate") or 0),
        "size": int(answer.get("fileSize") or answer.get("file_size") or 0),
        "status": answer.get("status"),
        "reason": "",
    }


def audio(hash_: str, album_id: str = "") -> dict:
    """Where a song's audio is, at the best quality this account may hear.

    2026-12-11 玩家挂了黑胶/VIP 账号问「能不能更高」：能。酷狗的 `viper_clear` 这一档是**臻品音质**
    （实测同一首《黑白照》：无损 44.1 kHz/16 bit、25.6 MB，臻品 96 kHz/24 bit、100 MB），先问它；应答里
    没有 `bitrate`，所以拿同一首的无损当尺子——文件大到 1.4 倍以上才是真的臻品，否则当它没给，照旧往下走。

    往下还是老一套：`flac` 无损、`320`，从高到低问，答案以文件自己的 `bitrate` 为准（问不到的档它会给
    回一个 128k 文件，只是 url 名字还写着 `flac`）。音乐包/VIP 账号听无损，普通账号给 320k，能给 128k
    就给 128k；付费独占的文件被拒（`status` 2）时改走公开的 `kgcloudv2` 键。
    """
    tiers = (("flac", 900000), ("320", 300000)) if signed_in() else ()
    tried: list[dict] = []
    answers: dict[str, dict] = {}
    if signed_in():
        master = _acct_url(hash_, album_id, "viper_clear")
        if master.get("url"):
            plain = _acct_url(hash_, album_id, "flac")
            answers["flac"] = plain
            if plain.get("url") and (master.get("size") or 0) > (plain.get("size") or 0) * 1.4:
                return {**master, "quality": "Hi-Res"}
    for quality, at_least in tiers:
        played = answers.get(quality) or _acct_url(hash_, album_id, quality)
        # A refusal (`status` 2) or no url is a step too far, not the end: the next tier is still asked.
        if not played.get("url"):
            continue
        if (played.get("bitrate") or 0) >= at_least:
            # The tier asked for is the tier given: nothing better is on offer for this song.
            return {**played, "quality": _quality_label(played.get("bitrate") or 0)}
        played["quality"] = _quality_label(played.get("bitrate") or 0)
        tried.append(played)
    if tried:
        # Nothing better than what the account's own route gave (it stops at the account's ceiling).
        return tried[0]
    key = md5(f"{hash_.lower()}kgcloudv2")
    asked = {
        "key": key,
        "hash": hash_.lower(),
        "pid": 2,
        "cmd": 25,
        "behavior": "play",
        "album_id": album_id or "",
        "vip": 1,
        "forceDown": 0,
    }
    answer = _open(
        urllib.request.Request(
            "http://trackercdn.kugou.com/i/v2/?" + urllib.parse.urlencode(asked),
            headers={"User-Agent": WEB_UA},
        )
    )
    urls = answer.get("url") or []
    if isinstance(urls, str):
        urls = [urls]
    bitrate = int(answer.get("bitRate") or 0)
    return {
        "url": urls[0] if urls else "",
        "bitrate": bitrate,
        "size": int(answer.get("fileSize") or 0),
        "status": answer.get("status"),
        "quality": _quality_label(bitrate),
        "reason": str(answer.get("error") or ""),
    }


def open_stream(url: str, range_header: str = "") -> tuple:
    """A song's audio, open for the page's own `<audio>` (the layer is its proxy: KuGou's CDN is plain http).

    Answers `(status, headers, stream)`: 200 or 206, the upstream's own `Content-Type`/`Content-Length`/
    `Content-Range`, and the body to copy out.
    """
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise KuGouError("KuGou: not an audio url")
    headers = {"User-Agent": WEB_UA}
    if range_header:
        headers["Range"] = range_header
    request = urllib.request.Request(url, headers=headers)
    try:
        answer = urllib.request.urlopen(request, timeout=TIMEOUT)
    except urllib.error.HTTPError as error:
        if error.code == 416:
            raise KuGouError("KuGou: range not satisfiable", 416) from error
        raise KuGouError(f"KuGou: {error.code}", error.code) from error
    except urllib.error.URLError as error:
        raise KuGouError(f"KuGou: {error.reason}") from error
    wanted = {
        "Content-Type": answer.headers.get("Content-Type") or "audio/mpeg",
        "Content-Length": answer.headers.get("Content-Length") or "",
        "Content-Range": answer.headers.get("Content-Range") or "",
        "Accept-Ranges": answer.headers.get("Accept-Ranges") or "bytes",
    }
    return answer.status, wanted, answer


def account() -> dict:
    with _lock:
        return dict(_account)


def signed_in() -> bool:
    with _lock:
        return bool(_account["token"])


def account_public() -> dict:
    """The account as the page may see it: who, not the token it signs with."""
    with _lock:
        return {
            "signedIn": bool(_account["token"]),
            "nickname": _account["nickname"],
            "avatar": _account["avatar"],
            "userId": _account["userid"],
            "account": {
                "signedIn": bool(_account["token"]),
                "nickname": _account["nickname"],
                "avatar": _account["avatar"],
                "userId": _account["userid"],
            },
        }


def forget() -> None:
    with _lock:
        _account.update({"token": "", "userid": 0, "nickname": "", "avatar": "", "appid": APPID})
    _keep_account()


# --- the account shared by the desktop and the cabin ---------------------------------------------

# Where the account is kept between runs (the layer is started with a state directory).
_account_file = ""
HOME = "https://www.kugou.com/"


def configure(state_dir: str) -> None:
    """Told where to keep the account (server.py hands it the layer's state directory)."""
    global _account_file
    _account_file = f"{state_dir}/kugou-account.json" if state_dir else ""
    if not _account_file:
        return
    try:
        with open(_account_file, "r", encoding="utf-8") as kept:
            saved = json.load(kept)
    except (OSError, ValueError):
        return
    if isinstance(saved, dict) and saved.get("token"):
        with _lock:
            _account.update(
                {
                    "token": str(saved.get("token") or ""),
                    "appid": WEB_APPID if saved.get("appid") == WEB_APPID else APPID,
                    "userid": int(saved.get("userid") or 0),
                    "nickname": str(saved.get("nickname") or ""),
                    "avatar": str(saved.get("avatar") or ""),
                }
            )


def _keep_account() -> None:
    if not _account_file:
        return
    try:
        with _lock, open(_account_file, "w", encoding="utf-8") as out:
            json.dump(_account, out, ensure_ascii=False)
    except OSError:
        pass


def take_session(session: str) -> bool:
    """Adopt the account confirmed by KuGou's official dialog, keeping the existing player format."""
    fields = {}
    for item in session.split("&"):
        name, sep, value = item.partition("=")
        if sep:
            fields[name] = urllib.parse.unquote(value)
    uid = fields.get("KugooID", "")
    token = fields.get("t", "").strip()
    if not re.fullmatch(r"[0-9]{1,20}", uid) or not int(uid) or not token or token in ("0", "null", "undefined"):
        return False
    # KuGou may encode the display name as UTF-16 escapes. Decode just those characters.
    nickname = re.sub(r"[%\\]u([0-9a-fA-F]{4})", lambda m: chr(int(m[1], 16)), fields.get("NickName", ""))
    nickname = nickname.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "replace")
    avatar = _cover(fields.get("Pic", ""))
    with _lock:
        _account.update(token=token, userid=int(uid), nickname=nickname, avatar=avatar, appid=WEB_APPID)
    _keep_account()
    return True


# --- 听书 (long audio: the audiobook shelf, its albums and chapters) -----------------------------


def _book(raw: dict) -> dict:
    rank = raw.get("rank_info") if isinstance(raw.get("rank_info"), dict) else {}
    return {
        "id": str(raw.get("album_id") or ""),
        "name": str(raw.get("album_name") or ""),
        "picture": _cover(raw.get("sizable_cover") or raw.get("cover")),
        "author": str(raw.get("author_name") or ""),
        "intro": str(raw.get("intro") or "").strip(),
        "chapters": int(raw.get("audio_total") or raw.get("chapter_count") or 0),
        "plays": int(raw.get("play_count") or raw.get("play_times") or 0),
        "note": str(rank.get("rank_name") or ""),
        "date": str(raw.get("publish_date") or raw.get("addtime") or ""),
    }


def audiobook_tags() -> dict:
    """听书's own tag tree (有声小说 906 and its children)."""
    answer = _gateway("/v3/list_audiobook_tags", {"platform": "android", "clientver": 20789}, router="longaudio.kugou.com")
    tops = []
    for raw in answer.get("data") or []:
        if not isinstance(raw, dict):
            continue
        children = []
        for son in raw.get("son") or []:
            if isinstance(son, dict) and son.get("tag_id"):
                children.append(
                    {
                        "id": str(son.get("tag_id")),
                        "name": str(son.get("tag_name") or ""),
                        # 1 男频, 2 女频, 0 通用 (the client's own split).
                        "channel": int(son.get("channel") or 0),
                    }
                )
        tops.append(
            {
                "id": str(raw.get("tag_id") or 906),
                "name": str(raw.get("top_tag_name") or raw.get("tag_name") or "听书"),
                "icon": _cover(raw.get("icon")),
                "children": children,
            }
        )
    return {"tags": tops}


def audiobooks(tag_id: str = "906", gender: int = 0, sort: int = 0, status: int = 0, page: int = 1, pagesize: int = 20) -> dict:
    """The free audiobook shelf, a tag at a time (`longaudio/v1/album/list`)."""
    answer = _gateway(
        "/longaudio/v1/album/list",
        {
            "api_ver": 2,
            "tag_id": int(tag_id or 906),
            "gender": max(0, gender),
            "sort": max(0, sort),
            "status": max(0, status),
            "free": 1,
            "page": max(1, page),
            "page_size": min(max(pagesize, 1), 30),
            "clientver": 20789,
        },
    )
    data = answer.get("data") or {}
    books = [_book(each) for each in (data.get("data_list") or [])]
    return {"books": books, "more": int(data.get("is_end") or 0) == 0}


def audiobook(album_id: str) -> dict:
    """One audiobook's own page (`openapi/v2/broadcast`: its name, author, cover and intro)."""
    answer = _gateway(
        "/openapi/v2/broadcast",
        body={
            "data": [{"album_id": album_id}],
            "show_album_tag": 1,
            "fields": "album_name,album_id,category,authors,sizable_cover,intro,author_name,trans_param,album_tag,mix_intro,full_intro,is_publish",
        },
        extra={"KG-TID": "78"},
    )
    rows = answer.get("data") or []
    raw = rows[0] if rows and isinstance(rows[0], dict) else {}
    if not raw:
        raise KuGouError("KuGou: no such audiobook")
    named = [str(each.get("author_name") or each.get("name") or "") for each in (raw.get("authors") or []) if isinstance(each, dict)]
    book = _book(raw)
    book["author"] = book["author"] or "、".join(each for each in named if each)
    tags = [str(each.get("tag_name")) for each in (raw.get("album_tag") or []) if isinstance(each, dict)]
    book["tags"] = [each for each in tags if each]
    return {"book": book}


def audiobook_chapters(album_id: str, name: str = "", picture: str = "", page: int = 1, pagesize: int = 30) -> dict:
    """An audiobook's chapters, as songs (each one's hash plays through the layer's stream route)."""
    answer = _gateway(
        "/longaudio/v2/album_audios",
        body={"album_id": album_id, "area_code": 1, "tagid": 0, "page": max(1, page), "pagesize": min(max(pagesize, 1), 50)},
        router="openapi.kugou.com",
        extra={"KG-TID": "78"},
    )
    songs = []
    for raw in answer.get("data") or []:
        if not isinstance(raw, dict):
            continue
        hashes = str(raw.get("hash") or "")
        if not hashes:
            continue
        params = raw.get("trans_param") if isinstance(raw.get("trans_param"), dict) else {}
        size = int(raw.get("filesize") or 0)
        title = str(raw.get("audio_name") or raw.get("audio_name_ch") or "")
        if not title:
            title = f"第 {raw.get('sort') or len(songs) + 1} 集"
        songs.append(
            {
                "id": hashes.upper(),
                "name": title,
                "artists": [str(raw.get("author_name"))] if raw.get("author_name") else ([name] if name else []),
                "album": name,
                "albumId": album_id,
                "albumAudioId": str(raw.get("album_audio_id") or ""),
                "picture": _cover(params.get("union_cover") or "") or picture,
                # KuGou leaves the length out here; the 128k file is 16,000 bytes a second.
                "duration": int(raw.get("timelen") or (size // 16000 if size else 0)),
                "privilege": 0 if raw.get("status_128") in (1, "1", None) else 10,
            }
        )
    total = int(answer.get("total") or 0)
    return {"songs": songs, "total": total, "more": max(1, page) * max(pagesize, 1) < total}


# --- 我的收藏 (the account's own shelf: what it keeps and what it made) ---------------------------


def _favourite(raw: dict) -> dict:
    return {
        "id": str(raw.get("global_collection_id") or raw.get("listid") or raw.get("specialid") or ""),
        "kind": "playlist",
        "name": str(raw.get("name") or raw.get("listname") or raw.get("specialname") or "歌单"),
        "picture": _cover(raw.get("pic") or raw.get("img") or raw.get("imgurl") or raw.get("flexible_cover")),
        "description": str(raw.get("intro") or ""),
        "trackCount": int(raw.get("songcount") or raw.get("count") or raw.get("percount") or 0),
        "creator": str(raw.get("nickname") or raw.get("list_create_username") or raw.get("username") or "我"),
        "plays": int(raw.get("play_count") or 0),
        "tag": str(raw.get("list_create_tag") or ""),
    }


def favourites(page: int = 1, pagesize: int = 30) -> dict:
    """The signed-in account's collected and self-made playlists (`/v7/get_all_list`)."""
    current = account()
    if not current["token"]:
        raise KuGouError("请先登录", 20010)
    auth = {"userid": current["userid"], "token": current["token"]}

    def fetch(appid):
        client = {**_WEB_CLIENT, "plat": 4} if appid == WEB_APPID else {"plat": 1}
        return _gateway(
            "/v7/get_all_list",
            {**client, **auth},
            body={**auth, "total_ver": 979, "type": 2, "page": max(1, page), "pagesize": min(max(pagesize, 1), 50)},
            router="cloudlist.service.kugou.com",
        )

    appid = current["appid"]
    try:
        answer = fetch(appid)
    except KuGouError as error:
        # Some saved web sessions predate the client field. Migrate only after a successful web request.
        if error.code != 20017 or appid == WEB_APPID:
            raise
        appid = WEB_APPID
        answer = fetch(appid)
        if answer.get("status") != 1:
            raise
    with _lock:
        if auth["token"] != _account["token"] or auth["userid"] != _account["userid"]:
            raise KuGouError("账号已切换", 20010)
        migrated = _account["appid"] != appid and appid == WEB_APPID
        if migrated:
            _account["appid"] = appid
    if migrated:
        _keep_account()
    data = answer.get("data")
    if isinstance(data, dict):
        rows = data.get("info") or data.get("list") or data.get("lists") or []
    else:
        rows = data or []
    playlists = [_favourite(each) for each in rows if isinstance(each, dict)]
    return {"playlists": [each for each in playlists if each["id"]], "more": len(playlists) >= pagesize}
