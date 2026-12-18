"""Kuwo Music's own service, as the site's own web player asks it.

The same layer that answers NetEase Cloud Music and KuGou (server.py) answers this too, under `/kuwo/`, so
the cabin's music apps share one process and no extra runtime ships. Everything here is Python's standard
library: no `requests`, no Node.

What is asked, and of whom:

    * `search.kuwo.cn/r.s` — search (the old open catalog: no signing, real JSON-ish answers).
    * `www.kuwo.cn/api/www/…` — the site's own API: the home page's playlists, a playlist's songs. Every call
      carries the site's `Secret` header (the bundle's own `function f`, ported below) and its session cookie.
    * `antiserver.kuwo.cn/anti.s` — where a song's audio is, at the bitrate asked for: 无损, 320k, 128k, AAC.
    * `m.kuwo.cn/newh5/singles/songinfoandlrc` — the words (a mobile user agent is what it answers).
    * `www.kuwo.cn` hosts the sign-in dialog. The player receives the resulting session from WebView2.

A song's answer is flattened to the shape the page takes (server.py's `_kuwo_url` adds the stream route):
the page never has to know that a search result calls its title `SONGNAME` and a playlist's `name`, or that
the audio is `MUSIC_<rid>` there and a bare number here.
"""

import ast
import http.cookiejar
import html
import json
import math
import os
import random
import re
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

WEB_UA = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
)
MOBILE_UA = (
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 "
    "(KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1"
)

HOME = "https://www.kuwo.cn/"
SEARCH_HOST = "http://search.kuwo.cn"
ANTI_HOST = "http://antiserver.kuwo.cn"
MOBILE_HOST = "https://m.kuwo.cn"

# The site's own session cookie: its name is the `Secret`'s other half, and it changes between runs.
COOKIE_NAME = "Hm_Iuvt_cdb524f42f23cer9b268564v7y735ewrq2324"
CEILING = 2**31 - 1
TIMEOUT = 20


class KuwoError(Exception):
    """What went wrong, as the page says it: the service's own words where it has them."""

    def __init__(self, message: str, code=None):
        super().__init__(message)
        self.code = code


# --- the site's `Secret` header --------------------------------------------------------------
# The bundle's own `function f(cookie_value, cookie_name)`: the cookie name's character codes make the
# digits; a slice of them is the prime; a random salt tails the number; the state walks the value's
# characters, each XOR'd into a byte, and the salt closes it. The reduction keeps JavaScript's own
# number semantics, which is the part that had to be got exactly right.


def _leading_int(text: str):
    """`parseInt`: the digits at the front, as a double (a long tail overflows into one)."""
    digits = ""
    for character in text.lstrip():
        if character.isdigit():
            digits += character
        else:
            break
    if not digits:
        return float("nan")
    return int(digits) if len(digits) <= 15 else float(digits)


def _to_string(number) -> str:
    """`Number.prototype.toString`, near enough: plain below 1e21, the shortest round-trip above."""
    if isinstance(number, int):
        return str(number)
    if number != number:
        return "NaN"
    if number in (float("inf"), float("-inf")):
        return "Infinity" if number > 0 else "-Infinity"
    if number.is_integer() and abs(number) < 1e21:
        return str(int(number))
    text = repr(number)
    return text.replace("e+0", "e+").replace("e-0", "e-")


def secret(cookie_value: str, cookie_name: str = COOKIE_NAME, salt: int | None = None) -> str:
    """The `Secret` a request with this cookie carries."""
    if not cookie_name:
        return ""
    digits = "".join(str(ord(character)) for character in cookie_name)
    fifth = len(digits) // 5
    picked = "".join(digits[i] if i < len(digits) else "" for i in (fifth, 2 * fifth, 3 * fifth, 4 * fifth, 5 * fifth))
    prime = int(picked or 0)
    add = math.ceil(len(cookie_name) / 2)
    if prime < 2:
        return ""

    salt = random.randrange(0, 10**8) if salt is None else salt
    number = digits + str(salt)
    while len(number) > 10:
        left = _leading_int(number[:10])
        right = _leading_int(number[10:])
        number = _to_string(left + right)
    state = (prime * int(float(number)) + add) % CEILING

    out = []
    for character in cookie_value:
        mixed = ord(character) ^ math.floor(state / CEILING * 255)
        out.append(f"{mixed:02x}")
        state = (prime * state + add) % CEILING
    return "".join(out) + f"{salt:08x}"


# --- the session: one cookie jar, kept between runs ---------------------------------------------

_lock = threading.Lock()
_jar = http.cookiejar.CookieJar()
_opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(_jar))
# Every cookie the site gave this layer, by name (the jar's own view, kept so it can be written out).
_cookies: dict = {}
_account = {"nickname": "", "avatar": "", "userId": 0}
_kept_file = ""

# The cookies that mean someone signed in (any of them, non-empty).
SIGNED_COOKIES = ("kw_token", "userid", "sid", "kwtoken")


def _drop(name: str) -> None:
    """Removes every jar cookie of this name, whatever host or path it was filed under."""
    for cookie in list(_jar):
        if cookie.name == name:
            try:
                _jar.clear(cookie.domain, cookie.path, cookie.name)
            except KeyError:
                pass


def _inject(name: str, value: str) -> None:
    """Puts a cookie in the jar as the site's own (`.kuwo.cn`, every path).

    2026-12-11：同名 cookie 不能留两份。扫码登录把窗口 profile 上的 cookie 灌进来时，这个层自己那份
    访客 cookie（`Hm_Iuvt…`，`www.kuwo.cn` 的 host-only 一份、`.kuwo.cn` 的一份）会跟它并存，请求里就带上
    `name=v1; name=v2`，酷我判成非法（`The request is illegal!`），首页和搜索全 500。灌之前先按名字清掉。
    """
    if not name:
        return
    _drop(name)
    _cookies[name] = str(value)
    try:
        _jar.set_cookie(
            http.cookiejar.Cookie(
                version=0,
                name=name,
                value=str(value),
                port=None,
                port_specified=False,
                domain=".kuwo.cn",
                domain_specified=True,
                domain_initial_dot=True,
                path="/",
                path_specified=True,
                secure=False,
                expires=None,
                discard=False,
                comment=None,
                comment_url=None,
                rest={},
            )
        )
    except (http.cookiejar.CookieError, ValueError):
        pass


def _harvest() -> None:
    """The jar's cookies, as they are now (the site sets its session on the way through)."""
    for cookie in _jar:
        _cookies[cookie.name] = cookie.value


def _value(name: str) -> str:
    return str(_cookies.get(name) or "")


def _get(url: str, headers: dict | None = None, timeout: int = TIMEOUT) -> bytes:
    wanted = {"User-Agent": WEB_UA}
    wanted.update(headers or {})
    try:
        # Through the opener, not `urlopen`: the jar keeps what the site sets (its session cookie), and
        # sends what it kept on the way back.
        with _opener.open(urllib.request.Request(url, headers=wanted), timeout=timeout) as answer:
            raw = answer.read()
    except urllib.error.HTTPError as error:
        raise KuwoError(f"Kuwo: {error.code}", error.code) from error
    except urllib.error.URLError as error:
        raise KuwoError(f"Kuwo: {error.reason}") from error
    _harvest()
    return raw


def _json(raw: bytes) -> dict:
    try:
        answer = json.loads(raw.decode("utf-8", "replace"))
    except json.JSONDecodeError as error:
        raise KuwoError("Kuwo: not JSON") from error
    return answer if isinstance(answer, dict) else {"data": answer}


def _session() -> str:
    """The site's session cookie, taken from its home page the first time (or after a restart)."""
    value = _value(COOKIE_NAME)
    if value:
        return value
    try:
        _get(HOME, {"Referer": HOME})
    except KuwoError:
        return ""
    return _value(COOKIE_NAME)


def _web_headers() -> dict:
    value = _session()
    return {
        "User-Agent": WEB_UA,
        "Referer": HOME,
        "Origin": "https://www.kuwo.cn",
        "Accept": "application/json, text/plain, */*",
        "Secret": secret(value),
        "csrf": value,
    }


def _web(path: str, params: dict | None = None, tries: int = 2) -> dict:
    """The site's own API, signed; its answer's `data` (a refusal said as an error).

    Kuwo answers `{"success": false, "message": …}` when asked too often, so a try is repeated before the
    page is told: the same call one second later usually has its data (`playListInfo` especially).

    2026-12-11：回 `The request is illegal!` 不是一个「等一秒再来」的错——那是签名用的访客会话不作数了
    （扫码登录把 `i.kuwo.cn`/窗口那份 `Hm_Iuvt…` 灌了进来，`Secret` 是拿它算的）。碰上它就换一条干净会话
    立刻重问，别按「稍后再试」那样睡两轮再报 500（玩家看到的就是「中间层无响应」）。
    """
    asked = {"httpsStatus": "1", "reqId": str(uuid.uuid4())}
    asked.update(params or {})
    url = f"{HOME.rstrip('/')}{path}?{urllib.parse.urlencode(asked)}"
    answer = {}
    refreshed = False
    for attempt in range(max(1, tries)):
        answer = _json(_get(url, _web_headers()))
        if answer.get("data") is not None:
            return answer
        said = str(answer.get("message") or answer.get("msg") or "no data")
        if "illegal" in said.lower() and not refreshed:
            refreshed = True
            _refresh_session()
            answer = _json(_get(url, _web_headers()))
            if answer.get("data") is not None:
                return answer
            said = str(answer.get("message") or answer.get("msg") or "no data")
        if attempt + 1 < tries:
            time.sleep(1.0)
    raise KuwoError(f"Kuwo: {said}", answer.get("code"))


# --- songs, flattened ------------------------------------------------------------------------


def _text(value) -> str:
    return html.unescape(str(value or "")).replace("\xa0", " ").strip()


def _cover(url, size: str = "500") -> str:
    """A picture at a size the page can show (Kuwo's own paths carry the size as a folder)."""
    # 存档里的 cookie 值有时带着成对的引号（`"https://…/132"`），先去掉，否则会被当成相对路径拼前缀。
    text = str(url or "").strip().strip('"').strip("'").strip()
    if not text:
        return ""
    if not text.startswith("http"):
        text = "https://img1.kuwo.cn/star/albumcover/" + text.lstrip("/")
    return re.sub(
        # Only these two carry the size as a folder (`…/albumcover/120/…`); the playlists' own paths already
        # end in `_500.jpg`, and the folder before theirs is the account's own number, not a size.
        r"/(albumcover|starheads)/(\d+)",
        lambda found: f"/{found.group(1)}/{size}",
        text,
    )


def _artists(name: str) -> list:
    parts = [each.strip() for each in re.split(r"[&、/,;]", name) if each.strip()]
    return parts or ["未知歌手"]


def _fee(raw: dict) -> dict:
    pay = raw.get("payInfo") if isinstance(raw.get("payInfo"), dict) else {}
    fee = pay.get("feeType") if isinstance(pay.get("feeType"), dict) else {}
    return fee


def _vip(raw: dict) -> bool:
    """Whether the service keeps this one for its paid listeners (`feeType.vip`)."""
    fee = _fee(raw)
    return str(fee.get("vip") or "0") == "1" or str(fee.get("song") or "0") == "1"


def _song(raw: dict) -> dict:
    rid = str(raw.get("rid") or raw.get("DC_TARGETID") or "").strip()
    musicrid = str(raw.get("musicrid") or raw.get("MUSICRID") or "")
    if not rid:
        rid = musicrid.replace("MUSIC_", "")
    name = _text(raw.get("name") or raw.get("SONGNAME") or raw.get("NAME"))
    artist = _text(raw.get("artist") or raw.get("ARTIST") or raw.get("AARTIST"))
    picture = _cover(raw.get("albumpic") or raw.get("pic") or raw.get("web_albumpic_short") or raw.get("PICPATH"))
    if not picture:
        picture = _cover(raw.get("web_artistpic_short"))
    return {
        "id": rid,
        "name": name or "未知歌曲",
        "artists": _artists(artist),
        "album": _text(raw.get("album") or raw.get("ALBUM")),
        "albumId": str(raw.get("albumid") or raw.get("ALBUMID") or ""),
        "picture": picture,
        "duration": int(float(raw.get("duration") or raw.get("DURATION") or 0)),
        "vip": _vip(raw),
        # Whether the service has this one lossless (the page's own badge).
        "lossless": bool(raw.get("hasLossless")) or "FLAC" in str(raw.get("FORMATS") or ""),
    }


def _playlist(raw: dict) -> dict:
    return {
        "id": str(raw.get("id") or ""),
        "kind": "playlist",
        "name": _text(raw.get("name")),
        "picture": _cover(raw.get("img500") or raw.get("img") or raw.get("img300")),
        "description": _text(raw.get("info") or raw.get("desc")),
        "trackCount": int(raw.get("total") or 0),
        "creator": _text(raw.get("uname") or raw.get("userName")),
        "plays": int(raw.get("listencnt") or 0),
        "tag": _text(raw.get("tag")),
    }


# --- what the pages ask ----------------------------------------------------------------------


def search(words: str, page: int = 1, size: int = 20) -> dict:
    """Search (`r.s`): its answer is a Python-literal-ish dict, not JSON, so it is read as one."""
    size = min(max(int(size), 1), 50)
    asked = {
        "all": words,
        "ft": "music",
        "itemset": "web_2013",
        "client": "kt",
        "pn": max(0, int(page) - 1),
        "rn": size,
        "rformat": "json",
        "encoding": "utf8",
    }
    raw = _get(f"{SEARCH_HOST}/r.s?{urllib.parse.urlencode(asked)}", {"User-Agent": WEB_UA, "Referer": "http://www.kuwo.cn/"})
    text = raw.decode("utf-8", "replace")
    try:
        answer = ast.literal_eval(text)
    except (ValueError, SyntaxError) as error:
        raise KuwoError("Kuwo: search didn't answer") from error
    rows = answer.get("abslist") if isinstance(answer, dict) else None
    songs = [_song(each) for each in (rows or []) if isinstance(each, dict)]
    return {"songs": songs, "more": len(songs) >= size, "total": int(float(answer.get("TOTAL") or 0)) if isinstance(answer, dict) else 0}


def home(page: int = 1, size: int = 12) -> dict:
    """The home page's playlists (the site's own picks: one answer carries them all)."""
    answer = _web("/api/www/rcm/index/playlist")
    rows = (answer.get("data") or {}).get("list") or []
    playlists = [_playlist(each) for each in rows if isinstance(each, dict)]
    playlists = [each for each in playlists if each["id"]]
    return {"playlists": playlists, "more": False}


def playlist_songs(pid: str, page: int = 1, size: int = 30) -> dict:
    """A playlist's songs, a page at a time."""
    size = min(max(int(size), 1), 100)
    answer = _web("/api/www/playlist/playListInfo", {"pid": pid, "pn": max(1, int(page)), "rn": size})
    data = answer.get("data") or {}
    rows = data.get("musicList") or []
    songs = [_song(each) for each in rows if isinstance(each, dict)]
    songs = [each for each in songs if each["id"]]
    total = int(data.get("total") or 0)
    return {
        "name": _text(data.get("name")),
        "picture": _cover(data.get("img500") or data.get("img")),
        "songs": songs,
        "total": total,
        "more": (max(1, int(page)) * size < total) if total else len(songs) >= size,
    }


def _lrc_of(rid: str) -> str | None:
    """The words of one rid, as LRC text (the mobile page is the one that answers).

    `""` = the source really has none for this rid (its `lrclist` is null, the site's own page shows `[]`);
    `None` = the request itself didn't come back, which is a different thing: no borrowing on that.
    """
    url = f"{MOBILE_HOST}/newh5/singles/songinfoandlrc?musicId={urllib.parse.quote(str(rid))}"
    try:
        answer = _json(_get(url, {"User-Agent": MOBILE_UA, "Referer": "https://m.kuwo.cn/"}))
    except KuwoError:
        return None
    data = answer.get("data")
    if not isinstance(data, dict):
        return ""  # `音乐查询失败`/`data:null`：酷我对这个 rid 就是没词（它自己的播放页里也是 `lrclist: []`）
    rows = data.get("lrclist") or []
    lines = []
    for each in rows:
        if not isinstance(each, dict):
            continue
        words = _text(each.get("lineLyric"))
        try:
            at = float(each.get("time") or 0)
        except (TypeError, ValueError):
            at = 0.0
        minutes, seconds = divmod(max(0.0, at), 60.0)
        lines.append(f"[{int(minutes):02d}:{seconds:05.2f}]{words}")
    return "\n".join(lines)


_BARE = re.compile(r"（[^）]*）|\([^)]*\)|【[^】]*】|\[[^\]]*\]")


def _bare(name: str) -> str:
    """一个标题的骨头：去掉括号里的后缀（(cover: …)/(DJ 阿若版)），只留字。"""
    text = _BARE.sub("", str(name or ""))
    return re.sub(r"[^0-9a-z\u4e00-\u9fff]", "", text.lower())


_STAMP = re.compile(r"\[(\d+):(\d+(?:\.\d+)?)\]")


def _last_time(lrc: str) -> float:
    """一份 LRC 的最后一句在第几秒。"""
    last = 0.0
    for minutes, seconds in _STAMP.findall(lrc):
        last = max(last, int(minutes) * 60 + float(seconds))
    return last


def _fits(lrc: str, duration: int) -> bool:
    """借来的词得和这首歌一样长：片段版（一首 4 分钟的歌只有 40 秒的词）不算。"""
    lines = len(lrc.splitlines())
    if not duration:
        return lines >= 12
    reached = _last_time(lrc)
    return reached >= duration * 0.4 and reached <= duration + 90


def _borrow(rid: str, name: str, artist: str, duration: int = 0) -> dict:
    """同一首歌的别的版本上找词。

    2026-12-11 玩家：有的歌直接显示"这首歌没有歌词"。查下来是那个 rid 源上就没有词——`songinfoandlrc`
    回 `lrclist: null`（www 的播放页里也是 `lrclist: []`），不是我们解析错了。酷我没有按歌名查词的接口
    （`www` 的 `lyricInfo` 404、`newlyric` 回 `TP=ERROR REQUEST`、App 网关 402），所以拿歌名+歌手搜一圈，
    只认标题骨头一致的候选，取词最全的那份（同歌手的版本先试）。
    """
    empty = {"lrc": "", "translation": ""}
    if not name:
        return empty
    asked = f"{name} {artist}".strip()
    try:
        rows = search(asked, 1, 12).get("songs") or []
    except KuwoError:
        return empty
    wanted = _bare(name)
    if not wanted:
        return empty
    same_artist = []
    others = []
    for each in rows:
        other = str(each.get("id") or "")
        if not other or other == str(rid):
            continue
        if _bare(each.get("name")) != wanted:
            continue
        who = " ".join(each.get("artists") or [])
        if artist and artist.lower() in who.lower():
            same_artist.append(each)
        else:
            others.append(each)
    best = ""
    best_name = ""
    for each in (same_artist + others)[:6]:
        words = _lrc_of(str(each.get("id")))
        if not words or not _fits(words, duration):
            continue
        if len(words.splitlines()) > len(best.splitlines()):
            best = words
            best_name = _text(each.get("name"))
    if not best:
        return empty
    return {"lrc": best, "translation": "", "from": best_name}


def lyric(rid: str, duration: int = 0, name: str = "", artist: str = "") -> dict:
    """A song's words, as LRC text; a same-song 其他版本兜底 when this rid has none on the source."""
    words = _lrc_of(rid)
    if words is None:
        raise KuwoError("lyric: 上游没答")  # 页面会说"歌词没有取到"，重进一次还能再问
    if words:
        return {"lrc": words, "translation": "", "from": ""}
    return _borrow(rid, name, artist, duration)


def song_info(rid: str) -> dict:
    """一首歌的唱片信息（封面、专辑），搜索结果里常常没有封面。

    2026-12-11 玩家：酷我的封面出不来。`r.s` 的搜索结果是不带图的（`PICPATH`、`web_albumpic_short` 对
    电台/翻唱/片段那类上传常常是空的），而歌单详情 (`playListInfo`) 的条目带 `pic`。所以播放一首没图的
    歌时，让页面再来问一次这里——`musicInfo` 按 rid 回 `pic`/`albumpic`，有专辑的就有图。
    """
    answer = _web("/api/www/music/musicInfo", {"mid": rid})
    data = answer.get("data") or {}
    song = _song(
        {
            "rid": data.get("rid") or rid,
            "name": data.get("name"),
            "artist": data.get("artist"),
            "album": data.get("album"),
            "albumid": data.get("albumid"),
            "albumpic": data.get("albumpic") or data.get("pic") or data.get("pic120"),
            "duration": data.get("duration"),
            "hasLossless": data.get("hasLossless"),
        }
    )
    return song


def audio(rid: str) -> dict:
    """Where a song's audio is, at the best quality this layer can get.

    The ladder is the one the service itself offers: 无损 (a signed-in account's, when the song has one),
    then 320k, then the plain 128k, then AAC. The first that answers with a URL is the one played — so a
    VIP account hears 无损 where a guest is given 320k, and a paid-only song is the one that answers
    nothing (`code` below 0), which the page says and skips.
    """
    ladder = []
    if signed_in():
        # The account's own route first: signed in, the site hands the song's best file the account may hear
        # (无损 where it has one and the account does; 320k otherwise), which is what a paid account's 赋权 is.
        for params, label in (
            ({"mid": rid, "type": "music", "br": "320kflac", "format": "flac", "response": "url"}, "无损"),
            ({"mid": rid, "type": "music", "br": "320kmp3", "format": "mp3", "response": "url"}, "320K"),
        ):
            try:
                answer = _web("/api/v1/www/music/playUrl", params)
            except KuwoError:
                continue
            data = answer.get("data") or {}
            found = str(data.get("url") or "").strip()
            if found.startswith("http"):
                return {"url": found, "quality": label, "code": 0, "reason": ""}
    ladder += [("br=320kmp3", "320K"), ("", "128K"), ("format=aac", "AAC")]
    last = ""
    for query, label in ladder:
        url = f"{ANTI_HOST}/anti.s?type=convert_url3&rid=MUSIC_{urllib.parse.quote(str(rid))}&response=url"
        if query:
            url += "&" + query
        # The service refuses a step now and then (asked too often): the same step once more, before the
        # ladder drops to a worse file than the song deserves.
        for attempt in range(2):
            try:
                answer = _json(_get(url, {"User-Agent": WEB_UA, "Referer": "http://www.kuwo.cn/"}))
            except KuwoError as error:
                last = str(error)
                time.sleep(0.35)
                continue
            found = str(answer.get("url") or "").strip()
            if found.startswith("http"):
                return {"url": found, "quality": label, "code": 0, "reason": ""}
            last = str(answer.get("msg") or answer.get("message") or "no url")
            if attempt == 0:
                time.sleep(0.35)
    return {"url": "", "quality": "", "code": -1, "reason": last or "res not found"}


def open_stream(url: str, range_header: str = "") -> tuple:
    """A song's audio, open for the page's own `<audio>` (the layer is its proxy).

    Kwuo's CDN is plain `http` and the page is a secure one, so every byte comes through here: `(status,
    headers, stream)`, 200 or 206, the upstream's own content headers.
    """
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise KuwoError("Kuwo: not an audio url")
    headers = {"User-Agent": WEB_UA, "Referer": "https://www.kuwo.cn/"}
    if range_header:
        headers["Range"] = range_header
    try:
        answer = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=TIMEOUT)
    except urllib.error.HTTPError as error:
        if error.code == 416:
            raise KuwoError("Kuwo: range not satisfiable", 416) from error
        raise KuwoError(f"Kuwo: {error.code}", error.code) from error
    except urllib.error.URLError as error:
        raise KuwoError(f"Kuwo: {error.reason}") from error
    wanted = {
        "Content-Type": answer.headers.get("Content-Type") or "audio/mpeg",
        "Content-Length": answer.headers.get("Content-Length") or "",
        "Content-Range": answer.headers.get("Content-Range") or "",
        "Accept-Ranges": answer.headers.get("Accept-Ranges") or "bytes",
    }
    return answer.status, wanted, answer


# --- the account -----------------------------------------------------------------------------


def signed_in() -> bool:
    return any(_value(name) for name in SIGNED_COOKIES)


def account() -> dict:
    with _lock:
        return {
            "signedIn": signed_in(),
            "nickname": _account["nickname"],
            "avatar": _account["avatar"],
            "userId": int(_account["userId"] or 0),
        }


def account_public() -> dict:
    """The account as the page may see it: who, not the cookies it signs with."""
    who = account()
    return {"ok": True, **who, "account": who}


def configure(state_dir: str) -> None:
    """Told where to keep the account between runs (server.py hands it the layer's state directory)."""
    global _kept_file
    _kept_file = f"{state_dir}/kuwo-account.json" if state_dir else ""
    if not _kept_file:
        return
    try:
        with open(_kept_file, "r", encoding="utf-8") as kept:
            saved = json.load(kept)
    except (OSError, ValueError):
        return
    if not isinstance(saved, dict):
        return
    for name, value in (saved.get("cookies") or {}).items():
        _inject(str(name), str(value))
    with _lock:
        _account.update(
            {
                "nickname": str(saved.get("nickname") or ""),
                "avatar": str(saved.get("avatar") or ""),
                "userId": int(saved.get("userId") or 0),
            }
        )
        # 存档是扫码之前写的那些（名字/头像当时没读出来）：cookie 里其实有 `uname3`/`pic3`，从它们补上。
        if not _account["nickname"]:
            _account["nickname"] = _text(_value("uname3") or _value("uname") or _value("nickname"))
        if not _account["avatar"]:
            _account["avatar"] = _cover(_value("pic3") or _value("pic") or _value("avatar"), "300")
        # 早先存档里写进去的那条头像可能是拼坏的（前缀 + 带引号的整条地址）：cookie 里还有一份好的就用它的。
        if _value("pic3"):
            _account["avatar"] = _cover(_value("pic3"), "300")


def _keep() -> None:
    if not _kept_file:
        return
    try:
        with open(_kept_file, "w", encoding="utf-8") as out:
            json.dump({"cookies": dict(_cookies), **_account}, out, ensure_ascii=False)
    except OSError:
        pass


def forget() -> None:
    """Signs out: the account's cookies dropped, the site's own session kept."""
    with _lock:
        for name in list(_cookies):
            if name == COOKIE_NAME:
                continue
            value = _cookies.pop(name, "")
            try:
                _jar.clear(".kuwo.cn", "/", name)
            except KeyError:
                pass
        _account.update({"nickname": "", "avatar": "", "userId": 0})
        session = _value(COOKIE_NAME)
    if session:
        _inject(COOKIE_NAME, session)
    _keep()


def _refresh_session() -> str:
    """换一条干净的访客会话（账号的 cookie 一个都不动），并把站点给的新 `Hm_Iuvt…` 收下。"""
    _drop(COOKIE_NAME)
    _cookies.pop(COOKIE_NAME, None)
    try:
        _get(HOME, {"Referer": HOME})
    except KuwoError:
        return ""
    return _value(COOKIE_NAME)


def take_cookies(text: str) -> dict:
    """Another browser's cookies, taken as this layer's account (the sign-in window's, after a scan).

    2026-12-11：酷我网页端没有自己的二维码接口（只有短信和密码），它的「微信登录」是接的第三方 OAuth：
    二维码在它自己的页面里，扫完码账号的 cookie 落在**那个窗口**的 profile 上（`i.kuwo.cn` 的回调页先写，
    再跳回 `www.kuwo.cn/callback`）。播放用的是这一层，所以把窗口里的 cookie 原样塞进来。
    """
    pairs: dict = {}
    for part in (text or "").split(";"):
        if "=" in part:
            name, value = part.split("=", 1)
            name, value = name.strip(), value.strip()
            if name and value:
                pairs[name] = value
    if not pairs:
        raise KuwoError("Kuwo: no cookie from the sign-in window")
    with _lock:
        for name, value in pairs.items():
            _inject(name, value)
        _account.update(
            {
                # 酷我自己的名字在 `uname3`、头像在 `pic3`（微信登录时 `pic3` 是 `thirdwx.qlogo.cn` 的整条地址）。
                "nickname": _text(
                    _value("nickname") or _value("uname3") or _value("uname") or _value("username") or _value("nick")
                ),
                "avatar": _cover(
                    _value("pic3") or _value("pic") or _value("userpic") or _value("avatar") or _value("uPic"), "300"
                ),
                "userId": int(float(_value("userid") or 0)),
            }
        )
        if not _account["userId"]:
            _account["userId"] = int(float(_value("uid") or 0))
    _keep()
    return account_public()


# --- 分享链接：在 Windows 自己的窗口里贴，整张歌单收进来 ---------------------------------------------
# 2026-12-11 玩家两次要：车机里那个输入框不好粘贴，「应该在 Windows 系统弹出个界面粘贴」。所以这一层自己
# 起一个 Windows 对话框（PowerShell + WinForms：这一层的 python 没带 tkinter），里头 Ctrl+V 完点「收进歌单」，
# 窗口把链接打回这一层，这一层去取歌，页面轮询取走结果（`/kuwo/import/{window,link,pending,cancel}`）。

IMPORT_DIALOG = r'''
param([int]$Port)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$form = New-Object System.Windows.Forms.Form
$form.Text = '导入酷我歌单 - WestPlay'
$form.ClientSize = New-Object System.Drawing.Size(780, 232)
$form.StartPosition = 'CenterScreen'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.MinimizeBox = $false
$form.TopMost = $true
$form.Font = New-Object System.Drawing.Font('Microsoft YaHei UI', 11)

$tip = New-Object System.Windows.Forms.Label
$tip.Text = '在酷我 App 里打开歌单（或一首歌）→ 分享 → 复制链接，粘到下面（Ctrl+V）。'
$tip.SetBounds(26, 20, 730, 26)

$box = New-Object System.Windows.Forms.TextBox
$box.SetBounds(26, 52, 728, 34)
$box.Font = New-Object System.Drawing.Font('Consolas', 12)
try {
  $clip = [System.Windows.Forms.Clipboard]::GetText()
  if ($clip) { $box.Text = $clip.Trim() }
} catch {}

$said = New-Object System.Windows.Forms.Label
$said.SetBounds(26, 96, 728, 26)
$said.ForeColor = [System.Drawing.Color]::DimGray
$said.Text = '粘好之后点「收进歌单」，窗口会自己关掉。'

$ok = New-Object System.Windows.Forms.Button
$ok.Text = '收进歌单'
$ok.SetBounds(578, 162, 176, 44)
$ok.Add_Click({ $form.Tag = 'ok'; $form.Close() })

$cancel = New-Object System.Windows.Forms.Button
$cancel.Text = '取消'
$cancel.SetBounds(430, 162, 132, 44)
$cancel.Add_Click({ $form.Close() })

$box.Add_KeyDown({ param($sender, $event) if ($event.KeyCode -eq 'Enter') { $form.Tag = 'ok'; $form.Close() } })

$form.Controls.Add($tip)
$form.Controls.Add($box)
$form.Controls.Add($said)
$form.Controls.Add($ok)
$form.Controls.Add($cancel)
$form.AcceptButton = $ok
$form.CancelButton = $cancel
$form.Add_Shown({ $box.Focus(); $box.SelectAll() })

[void]$form.ShowDialog()

$here = 'http://127.0.0.1:__PORT__'
if ($form.Tag -eq 'ok') {
  $link = $box.Text.Trim()
  if ($link) {
    try {
      Invoke-RestMethod -Method Get -Uri ($here + '/kuwo/import/link?link=' + [uri]::EscapeDataString($link)) -TimeoutSec 12 | Out-Null
    } catch {
      try { Invoke-RestMethod -Method Get -Uri ($here + '/kuwo/import/cancel') -TimeoutSec 6 | Out-Null } catch {}
    }
  } else {
    try { Invoke-RestMethod -Method Get -Uri ($here + '/kuwo/import/cancel') -TimeoutSec 6 | Out-Null } catch {}
  }
} else {
  try { Invoke-RestMethod -Method Get -Uri ($here + '/kuwo/import/cancel') -TimeoutSec 6 | Out-Null } catch {}
}
'''

# 一次导入的结果：窗口贴回来的链接取歌是异步的（歌单几十上百首，要翻页），页面轮询这一格。
_IMPORT = {"state": "idle", "link": "", "name": "", "songs": [], "total": 0, "error": "", "at": 0.0}
_IMPORT_LOCK = threading.Lock()
_IMPORT_TTL = 600.0


def share_target(link: str):
    """分享链接里的东西：一张歌单的 pid，或者一首单曲的 rid（`None` 是认不出）。"""
    trimmed = (link or "").strip()
    if not trimmed:
        return None
    found = re.search(r"playlist(?:_detail)?/(\d{5,})", trimmed, re.I) or re.search(
        r"[?&](?:pid|playlistId)=(\d{5,})", trimmed, re.I
    )
    if found:
        return {"kind": "playlist", "id": found.group(1)}
    found = re.search(r"play_detail/(\d{5,})", trimmed, re.I) or re.search(
        r"[?&](?:mid|musicId|rid)=(\d{5,})", trimmed, re.I
    )
    if found:
        return {"kind": "song", "id": found.group(1)}
    if re.fullmatch(r"\d{5,}", trimmed):
        return {"kind": "playlist", "id": trimmed}
    digits = re.findall(r"\d{7,}", trimmed)
    if not digits:
        return None
    digits.sort(key=len, reverse=True)
    return {"kind": "playlist", "id": digits[0]}


def _import_plan(target) -> dict:
    """取一个分享目标的全部歌（歌单翻页取全，单曲就一首）。"""
    if target.get("kind") == "song":
        song = song_info(target["id"])
        return {"name": song.get("name") or "", "songs": [song] if song.get("id") else [], "total": 1}
    songs = []
    name = ""
    total = 0
    for page in range(1, 41):
        answer = playlist_songs(target["id"], page, 100)
        if not name:
            name = answer.get("name") or ""
        total = max(total, int(answer.get("total") or 0))
        rows = answer.get("songs") or []
        if not rows:
            break
        for each in rows:
            if each.get("id") and all(old.get("id") != each["id"] for old in songs):
                songs.append(each)
        if not answer.get("more"):
            break
    return {"name": name, "songs": songs, "total": total or len(songs)}


def import_window(port: int) -> dict:
    """起一个 Windows 自己的对话框贴链接：`{"ok": …}`，开不起来就说开不起来（页面退回自己那个输入框）。"""
    with _IMPORT_LOCK:
        _IMPORT.update(
            {"state": "waiting", "link": "", "name": "", "songs": [], "total": 0, "error": "", "at": time.time()}
        )
    try:
        script = os.path.join(tempfile.gettempdir(), "westplay-kuwo-import.ps1")
        with open(script, "w", encoding="utf-8-sig") as handle:
            handle.write(IMPORT_DIALOG.replace("__PORT__", str(int(port))))
        shell = os.path.join(
            os.environ.get("SystemRoot", r"C:\Windows"),
            "System32",
            "WindowsPowerShell",
            "v1.0",
            "powershell.exe",
        )
        if not os.path.exists(shell):
            shell = "powershell"
        # WebView2 那一侧的窗口是宿主自己的；这个对话框是这一层起的 PowerShell + WinForms。要两件事：
        # 没有自己的控制台窗口（`CREATE_NO_WINDOW`），以及三条标准流都指到空设备——不接流的时候
        # PowerShell 会在 `Add-Type` 之后立刻退出去（试过：不带 DEVNULL 时进程 0 ms 就没了，窗口看不见）。
        flags = 0x08000000 if hasattr(subprocess, "CREATE_NO_WINDOW") else 0
        subprocess.Popen(
            [
                shell,
                "-NoProfile",
                "-NoLogo",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                script,
                "-Port",
                str(int(port)),
            ],
            close_fds=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=flags,
        )
        return {"ok": True}
    except Exception as error:  # noqa: BLE001
        with _IMPORT_LOCK:
            _IMPORT.update({"state": "idle", "error": str(error), "at": time.time()})
        return {"ok": False, "error": str(error)}


def import_link(link: str) -> dict:
    """窗口里贴回来的链接：认 id，后台去取歌，结果留给页面轮询。"""
    target = share_target(link)
    if not target:
        with _IMPORT_LOCK:
            _IMPORT.update({"state": "done", "error": "没认出链接里的歌单 id", "link": link, "at": time.time()})
        return {"ok": False, "error": "没认出链接里的歌单 id"}
    with _IMPORT_LOCK:
        _IMPORT.update({"state": "working", "link": link, "error": "", "at": time.time()})

    def work():
        try:
            found = _import_plan(target)
            with _IMPORT_LOCK:
                _IMPORT.update(
                    {
                        "state": "done",
                        "name": found["name"],
                        "songs": found["songs"],
                        "total": found["total"],
                        "error": "",
                        "at": time.time(),
                    }
                )
        except Exception as error:  # noqa: BLE001 - 取不到就照实说，页面提示一句
            with _IMPORT_LOCK:
                _IMPORT.update({"state": "done", "error": str(error) or "歌单没有取到", "at": time.time()})

    threading.Thread(target=work, daemon=True).start()
    return {"ok": True}


def import_pending() -> dict:
    """页面轮询的那一格：等着 / 取着 / 取好了（连歌一起给）。"""
    with _IMPORT_LOCK:
        if _IMPORT["state"] in ("working", "waiting") and time.time() - _IMPORT["at"] > _IMPORT_TTL:
            _IMPORT.update({"state": "idle", "at": time.time()})
        return {
            "state": _IMPORT["state"],
            "name": _IMPORT["name"],
            "songs": _IMPORT["songs"],
            "total": _IMPORT["total"],
            "error": _IMPORT["error"],
        }


def import_cancel() -> dict:
    """窗口被关掉（取消）：页面不用再等了。"""
    with _IMPORT_LOCK:
        if _IMPORT["state"] in ("waiting", "working"):
            _IMPORT.update({"state": "idle", "songs": [], "at": time.time()})
    return {"ok": True}
