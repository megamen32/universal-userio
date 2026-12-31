"""What the owner's voice may do on a call, and what it must ask for first.

Ordinary commands run at once. Root and irreversible actions need a code typed on
the phone keypad; irreversible ones are also said aloud and wait for a spoken yes,
because recognition makes mistakes. Whatever cannot be told for certain to be
ordinary counts as root. The owner picks the level in the access file:
`none` (no code), `sudo` (the above), `all` (a code before any action).

The bridge owns the call and the keypad; the SDK worker only sees the state file.
"""
from __future__ import annotations

import hashlib
import fcntl
import stat
from contextlib import contextmanager
import hmac
import json
import math
import os
import re
import shlex
import struct
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

LEVELS = ("none", "sudo", "all")
CODE_TRIES = 3
READ, PLAIN, ROOT, IRREVERSIBLE = "read", "plain", "root", "irreversible"
JOURNAL = "/var/lib/agentcall/voice-journal.jsonl"

# Programs that read, or change only files of the ordinary user.
ORDINARY = frozenset("""
[ awk basename cat cd column comm cp curl cut date df diff dig dirname du echo env false file find free git
grep egrep fgrep head host hostname id ifconfig iostat ip jobs journalctl jq ls lsblk lscpu lsof md5sum mkdir
mpstat mv nl nproc nslookup nvidia-smi pgrep ping printf ps pwd readlink realpath rg sensors seq sha256sum sleep
sed sort ss stat systemctl tail test touch tr tree true type uname uniq uptime vmstat w wc whereis which who whoami
docker timeout nohup nice time xargs omniroute-k3s opencode codex claude gh make cargo npm pnpm pytest uv
""".split())
WRAPPERS = frozenset("env nice nohup time timeout xargs".split())
READ_ONLY_PARTS = {
    "docker": {"ps", "logs", "inspect", "stats", "images", "version", "info", "top", "port"},
    "systemctl": {"status", "is-active", "is-enabled", "is-failed", "list-units", "list-timers", "show", "cat"},
    "git": {"status", "log", "diff", "show", "branch", "fetch", "pull", "add", "commit", "push", "checkout",
            "switch", "clone", "remote", "stash", "rev-parse", "worktree", "merge", "blame", "describe"},
    "ip": {"a", "addr", "address", "r", "route", "link", "neigh", "-br", "-4", "-6"},
}
DESTROYS = re.compile(
    r"(?ix) (?:^|[\s;|&(`/'\"]) (?: rm|rmdir|unlink|shred|truncate|wipefs|mkfs(?:\.\w+)?|parted|fdisk|sgdisk|dd|"
    r"reboot|shutdown|poweroff|halt|dropdb|userdel ) (?:$|[\s;|&)`'\"])"
    r"| \b drop \s+ (?:table|database|schema|index|user|role) \b | \b delete \s+ from \b | \b truncate \s+ table \b"
    r"| \b kubectl \s+ (?:\S+\s+)*? (?:delete|drain|replace) \b | \b helm \s+ (?:uninstall|delete) \b"
    r"| \b docker \s+ (?:\w+\s+)? (?:rm|rmi|prune|down|kill) \b | \b systemctl \s+ (?:reboot|poweroff|halt) \b"
    r"| \b git \s+ (?: push \s .*? (?:--force|\s-f\b|--delete|--mirror) | reset \s+ --hard | clean \b"
    r"| branch \s+ -D | stash \s+ (?:drop|clear) ) | \s -delete \b | \b revoke \b | \b bcachefs \s+ device \b"
    r"| --rmi\b | \b rsync \b .* --delete")
ROOTS = re.compile(r"(?i)\b(?:sudo|su|doas|pkexec|runuser|setpriv|nsenter|chroot|visudo|run_as_user|k3s|kubectl|crictl)\b")
SPOKEN_DANGER = re.compile(
    r"(?i)\b(?:удал\w*|сотр\w*|стер\w*|стир\w*|уничтож\w*|отформат\w*|перезагруз\w*|выключ\w* сервер|отзов\w*|отозв\w*|"
    r"оплат\w*|перевед\w* деньг\w*|отправ\w* (?:письм|сообщен|ответ)\w*|напиш\w* (?:ему|ей|им|клиент)\w*)")
READS = re.compile(r"(?i)(?:^|[._-])(?:get|list|read|search|status|find|discover|schema|show|query|messages|context|"
                   r"inventory|details|info|history|transcripts|quotas|models|nodes|projects|instances|result|expand|"
                   r"job|calls_recent|ro|last_assistant|pending_questions|incidents)(?:$|[._-])")
CHANGES = re.compile(r"(?i)(?:send|reply|post|forward|publish|delete|remove|revoke|drop|purge|erase|pay|refund|transfer|"
                     r"archive_delete|call_start|start_call)")
# These write to the owner himself or to his own incident cards.
NOTICE_PLACE_TOOLS = frozenset(prefix + name for prefix in ("", "noticeplace_") for name in (
    "send_message ask_human call set_mute answer work_finished incident_progress attach_pid attach_query "
    "kill_job").split())
YES = re.compile(r"(?i)^\W*(?:да|ага|угу|давай|подтверждаю|верно|правильно|точно|делай|выполняй|конечно|окей|ок|хорошо)\b")
# Programs of ORDINARY that change something, and the git words that only read.
WRITES = frozenset("cp mkdir mv touch make cargo npm pnpm uv opencode codex claude gh omniroute-k3s".split())
GIT_READS = frozenset("status log diff show remote rev-parse blame describe".split())
SERVERS = ("44", "88", "100")
SERVER_NUMBER = re.compile(r"(?i)\b(\d+)(?:-?[а-яё]{1,3})?\s+сервер|\bсервер[а-яё]*\s+(?:номер\s+)?(\d+)\b")
# A round number right before «сервер»; «восемьдесят восьмом сервере» ends in another word.
SERVER_WORDS = re.compile(r"(?i)\b(?:сороков|восьмидесят|девяност|пятидесят|шестидесят|семидесят|тридцат|двадцат)[а-яё]*\s+сервер")
NO = re.compile(r"(?i)\b(?:нет|не надо|не нужно|не делай|не стоит|стой|стоп|отмен\w*|подожди|погоди|передумал\w*)\b")


def agrees(utterance: str) -> bool:
    text = " ".join(str(utterance or "").split())
    return bool(YES.search(text)) and not NO.search(text) and len(text) <= 80


def unknown_server(utterance: str) -> bool:
    """He named a server by a number that no server of his has: most likely it was misheard."""
    text = str(utterance or "")
    named = [first or second for first, second in SERVER_NUMBER.findall(text)]
    # «все 3 сервера» counts them and names none.
    wrong = [number for number in named if number not in SERVERS and int(number) > len(SERVERS)]
    return bool(wrong or SERVER_WORDS.search(text)) and not any(number in SERVERS for number in named)


def command_reads(command: str) -> bool:
    """True only when every program of the line is known to read and nothing else."""
    text = re.sub(r"\bsudo\s+(?:-n\s+)?", "", str(command or ""))
    if classify_command(text) != PLAIN or re.search(r">\s*/tmp/", text):
        return False
    for words in _command_parts(text) or [["?"]]:
        if WRITES.intersection(word.rsplit("/", 1)[-1] for word in words):
            return False
        if "git" in words and next((word for word in words[words.index("git") + 1:] if not word.startswith("-")), "") not in GIT_READS:
            return False
    return True


def _command_parts(text: str) -> list[list[str]] | None:
    """Words of every program in the line; None when the line cannot be vouched for."""
    if "`" in text or "$(" in text:
        # Runs inside double quotes too, so quotes must not hide it.
        text = re.sub(r"\$\(|[`)]", "\n", text).replace('"', " ")
    lexer = shlex.shlex(text, posix=True, punctuation_chars=";|&()<>\n")
    lexer.whitespace, lexer.whitespace_split, lexer.commenters = " \t\r", True, "#"
    try:
        tokens = list(lexer)
    except ValueError:
        return None
    parts, target = [[]], False
    for token in tokens:
        if target:
            if not re.fullmatch(r"\d|/dev/null|/tmp/[^\s$]+", token) or "/../" in token:
                return None
            target = False
        elif token and not token.strip(";|&()<>\n"):
            if ">" in token:
                if token not in (">", ">>", ">&", "&>"):
                    return None
                if parts[-1] and parts[-1][-1] in ("1", "2"):
                    parts[-1].pop()
                target = True
            elif token != "<":
                parts.append([])
        else:
            parts[-1].append(token)
    return None if target else parts


def classify_command(command: str) -> str:
    """ROOT unless every program in the command line is known to be ordinary."""
    text = str(command or "")
    if DESTROYS.search(text):
        return IRREVERSIBLE
    if ROOTS.search(text) or "<<" in text or "<(" in text or ">(" in text:
        return ROOT
    parts = _command_parts(text)
    if parts is None:
        return ROOT
    for words in parts:
        while words:
            while words and re.fullmatch(r"[A-Za-z_]\w*=.*", words[0], re.DOTALL):
                words = words[1:]
            if not words:
                break
            program, words = words[0].rsplit("/", 1)[-1] if words[0].startswith(("/usr/", "/bin/")) else words[0], words[1:]
            if program not in ORDINARY:
                return ROOT
            if program in WRAPPERS:
                while words and (words[0].startswith("-") or re.fullmatch(r"[\d.]+[smhd]?", words[0])):
                    words = words[1:]
                continue
            allowed = READ_ONLY_PARTS.get(program)
            verb = next((word for word in words if not word.startswith("-") or word in (allowed or ())), "")
            if allowed is not None and verb and verb not in allowed:
                return ROOT
            if program == "find" and any(word in ("-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fls") for word in words):
                return ROOT
            if program == "curl" and re.search(r"\s(?:-X|--request|-d|--data\S*|-F|--form\S*|-T|--upload-file|-K|--config|--json)",
                                               " " + " ".join(words)):
                return ROOT
            if program == "sed" and not (words[:1] == ["-n"] and len(words) > 1 and re.fullmatch(r"[\d,$]+p", words[1])
                                         and not any(word.startswith("-") for word in words[2:])):
                return ROOT
            if program == "awk" and re.search(r"system|getline|(?<!\|)\|(?!\|)|>\s*(?![\d$=\s])", " ".join(words)):
                return ROOT
            break
    return PLAIN


def classify(tool: str, arguments: dict | None) -> str:
    """READ, PLAIN, ROOT or IRREVERSIBLE for one tool call of the model."""
    arguments = arguments if isinstance(arguments, dict) else {}
    server, _, name = str(tool).rpartition("__")
    if name == "noticeplace" and arguments.get("action"):
        name = str(arguments["action"])
    body = json.dumps(arguments, ensure_ascii=False)
    if arguments.get("run_as_user") not in (None, ""):
        return IRREVERSIBLE if DESTROYS.search(body) else ROOT
    command = next((arguments[key] for key in ("command", "cmd", "script") if isinstance(arguments.get(key), str)), None)
    if command is not None:
        return classify_command(command)
    if name == "config_set":
        return ROOT
    if name in ("deliver_message", "session_create", "session_create_cloud", "session_resume", "workflow_run"):
        # An agent has root itself, so a task that asks for it is judged by its words.
        if DESTROYS.search(body) or SPOKEN_DANGER.search(body):
            return IRREVERSIBLE
        return ROOT if ROOTS.search(body) or re.search(r"(?i)\b(?:судо|рут|root)\b", body) else PLAIN
    if server == "NoticePlace" and name in NOTICE_PLACE_TOOLS:
        return PLAIN
    if CHANGES.search(name):
        return IRREVERSIBLE
    if READS.search(name):
        return READ
    if name in ("incident_close", "close_incident", "resolve_incident", "mute", "unmute", "noticeplace_answer",
                "acknowledge_incident", "acknowledge_current_notice", "switch_to_secretary", "session_stop",
                "session_archive", "session_unarchive", "human_request_resolve", "wait_await"):
        return PLAIN
    return ROOT


# --- the code -------------------------------------------------------------

def hash_code(code: str, *, salt: bytes | None = None, rounds: int = 600_000) -> str:
    if not re.fullmatch(r"[0-9]{4,8}", code):
        raise ValueError("the code is 4 to 8 digits")
    salt = salt or os.urandom(16)
    return f"pbkdf2${rounds}${salt.hex()}${hashlib.pbkdf2_hmac('sha256', code.encode(), salt, rounds).hex()}"


def code_matches(code: str, stored: str) -> bool:
    try:
        kind, rounds, salt, digest = stored.split("$")
        actual = hashlib.pbkdf2_hmac("sha256", code.encode(), bytes.fromhex(salt), int(rounds)).hex()
        return kind == "pbkdf2" and hmac.compare_digest(actual, digest)
    except (ValueError, AttributeError):
        return False


def load_policy(path: str | None = None) -> dict:
    """The owner's choice; without the file root stays closed and the rest works."""
    path = path or os.environ.get("AGENTCALL_ACCESS_FILE", "/etc/userio-voice-access/access.json")
    if not Path(path).is_file():
        return {"level": "sudo", "code_hash": ""}
    data = json.loads(Path(path).read_text())
    if data.get("level") not in LEVELS:
        raise ValueError("unknown access level")
    return {"level": data["level"], "code_hash": str(data.get("code_hash") or "")}


class CallAccess:
    """State of one call: is the code accepted, what waits for a yes, what still runs."""

    def __init__(self, path: Path, policy: dict | None = None):
        self.path = Path(path)
        self.policy = policy

    @classmethod
    def create(cls, policy: dict, *, keypad: bool) -> "CallAccess":
        descriptor, path = tempfile.mkstemp(prefix="voice-access-", suffix=".json")
        os.close(descriptor)
        access = cls(Path(path), policy)
        code = "open" if policy["level"] == "none" else ("ask" if policy["code_hash"] and keypad else "unavailable")
        access.write({"level": policy["level"], "code": code, "keypad": keypad, "wrong": 0, "turn": 0,
                      "wanted": False, "pending": None, "jobs": [], "rough": False})
        return access

    def read(self) -> dict:
        return json.loads(self.path.read_text())

    @property
    def lock_path(self):
        return self.path.with_name(self.path.name+".lock")

    @contextmanager
    def _locked(self):
        # The state is replaced atomically, so lock a stable private sibling
        # shared by the existing SDK hook and the call-owning gateway.
        descriptor=os.open(self.lock_path,os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW,0o600)
        try:
            observed=os.fstat(descriptor)
            if (not stat.S_ISREG(observed.st_mode) or observed.st_nlink!=1
                    or observed.st_uid!=os.geteuid() or stat.S_IMODE(observed.st_mode)!=0o600):
                raise PermissionError("voice access lock identity mismatch")
            deadline=time.monotonic()+.25
            while True:
                try:fcntl.flock(descriptor,fcntl.LOCK_EX|fcntl.LOCK_NB);break
                except BlockingIOError:
                    if time.monotonic()>=deadline:raise RuntimeError("voice access lock busy")
                    time.sleep(.005)
            yield
        finally:os.close(descriptor)

    def _write_locked(self,state):
        descriptor,temporary=tempfile.mkstemp(prefix=self.path.name+".",suffix=".new",dir=self.path.parent)
        try:
            with os.fdopen(descriptor,"w") as handle:
                json.dump(state,handle,ensure_ascii=False)
                handle.flush();os.fsync(handle.fileno())
            os.replace(temporary,self.path)
        finally:Path(temporary).unlink(missing_ok=True)

    def write(self, state: dict) -> None:
        with self._locked():self._write_locked(state)

    def update(self, **changes) -> dict:
        with self._locked():
            state=dict(self.read(),**changes)
            self._write_locked(state)
            return state

    def next_turn(self) -> None:
        with self._locked():
            state=self.read()
            state.update(turn=state["turn"]+1,wanted=False)
            self._write_locked(state)

    def close_state(self):
        # Called after the existing call-owned SDK worker has closed.
        with self._locked():self.path.unlink(missing_ok=True)
        self.lock_path.unlink(missing_ok=True)

    def check(self, tool: str, arguments: dict | None, utterance: str) -> tuple[str, str]:
        """(kind, refusal). An empty refusal lets the call through."""
        kind, state = classify(tool, arguments), self.read()
        given = arguments if isinstance(arguments, dict) else {}
        on_server = str(tool).rpartition("__")[2] == "run_command"
        if on_server and (unknown_server(utterance) or re.sub(r"\D", "", str(given.get("server", ""))) not in SERVERS):
            return kind, ("Не выполнено: сервера с таким номером нет, есть 44, 88 и 100. Не угадывай: коротко переспроси, "
                          "на каком из них.")
        needs_code = state["code"] != "open" and (
            kind in (ROOT, IRREVERSIBLE) or state["level"] == "all" and kind != READ)
        if needs_code:
            if state["code"] == "ask":
                self.update(wanted=True)
                return kind, ("Не выполнено: нужен код с клавиатуры телефона. Скажи одной короткой фразой, что для этого "
                              "нужен код, и закончи ответ. Код спросит телефон, тебе его знать нельзя.")
            why = {"locked": "код трижды набран неверно, до конца звонка это закрыто",
                   "unavailable": ("код ещё не задан" if state["keypad"] else "в этом звонке нет клавиатуры для кода")
                   }.get(state["code"], "код не принят")
            return kind, f"Не выполнено: {why}. Скажи об этом и не ищи другого пути."
        # The small recognition model mishears numbers, so a change of a server is said back first.
        misheard = state.get("rough") and on_server and not command_reads(given.get("command", ""))
        if kind == IRREVERSIBLE or misheard:
            digest = hashlib.sha256((tool + json.dumps(arguments or {}, sort_keys=True, ensure_ascii=False)).encode()).hexdigest()
            pending = state["pending"] or {}
            if pending.get("digest") == digest and state["turn"] == pending["turn"] + 1 and agrees(utterance):
                self.update(pending=None)
                return kind, ""
            self.update(pending={"digest": digest, "turn": state["turn"]})
            if kind != IRREVERSIBLE:
                return kind, ("Не выполнено: речь сейчас распознаётся менее точно. Одной короткой фразой назови сервер и что на нём сделаешь, "
                              "и спроси, верно ли. После «да» повтори этот же вызов с теми же аргументами, ничего в них не меняя.")
            return kind, ("Не выполнено: это нельзя отменить. Скажи вслух, что именно сделаешь и с чем, и спроси, "
                          "выполнять ли. После «да» повтори этот же вызов с теми же аргументами, ничего в них не меняя.")
        return kind, ""

    def add_job(self, job: dict) -> None:
        from universal_userio.voice.agentcall_command_queue import command_queue_operations
        append,_=command_queue_operations()
        with self._locked():
            state=self.read()
            state["jobs"]=append(state["jobs"],job)
            self._write_locked(state)
            if self.read()["jobs"]!=state["jobs"]:raise ValueError("voice command queue readback mismatch")

    def complete_job(self,job):
        from universal_userio.voice.agentcall_command_queue import command_queue_operations
        _,complete=command_queue_operations()
        with self._locked():
            state=self.read()
            jobs=complete(state["jobs"],job)
            if jobs is None:return False
            state["jobs"]=jobs
            self._write_locked(state)
            if self.read()["jobs"]!=jobs:raise ValueError("voice command queue readback mismatch")
            return True


class CodeEntry:
    """Digits from the keypad while the recording and recognition hear silence."""

    def __init__(self):
        self.active = False
        self.digits = ""
        self.finished = False
        self.last_at = 0.0
        self.by_event = False  # the phone itself reports the keys: the same key heard as a tone is not counted twice
        self.detector = ToneDetector()

    def begin(self) -> None:
        self.detector, self.digits, self.finished = ToneDetector(), "", False
        self.last_at, self.active = time.monotonic(), True

    def hear(self, pcm: bytes) -> None:
        for key in self.detector.feed(pcm):
            if not self.by_event:
                self.press(key)

    def event(self, key: str) -> None:
        """A key reported by the phone, not heard."""
        if self.active:
            if not self.by_event:
                self.by_event, self.digits = True, ""  # a tone of this very key may have come first
            self.press(key)

    def press(self, key: str) -> None:
        self.last_at = time.monotonic()
        if key == "#":
            self.finished = bool(self.digits)  # the tail of the last # must not end the next try
        elif key == "*":
            self.digits = ""
        elif key.isdigit() and len(self.digits) < 12:
            self.digits += key

    def ready(self, *, quiet: float = 4.0) -> bool:
        return self.finished or len(self.digits) >= 4 and time.monotonic() - self.last_at >= quiet


class ToneDetector:
    """Keypad tones inside 8 kHz speech: two pure tones, one from each group, held for 40 ms or longer."""

    ROWS, COLUMNS = (697, 770, 852, 941), (1209, 1336, 1477, 1633)
    KEYS = ("123A", "456B", "789C", "*0#D")
    SIZE = 160

    def __init__(self, *, blocks: int = 2):
        self.blocks = blocks
        self.pending = b""
        self.current, self.held, self.gap, self.told = None, 0, 0, False
        self.factors = [2 * math.cos(2 * math.pi * f / 8000) for f in self.ROWS + self.COLUMNS]

    def feed(self, pcm: bytes) -> list[str]:
        self.pending += pcm
        found = []
        while len(self.pending) >= self.SIZE * 2:
            block, self.pending = self.pending[:self.SIZE * 2], self.pending[self.SIZE * 2:]
            key = self._key(struct.unpack(f"<{self.SIZE}h", block))
            if key and key == self.current:
                self.held, self.gap = self.held + 1, 0
                if self.held >= self.blocks and not self.told:
                    self.told = True
                    found.append(key)
            elif key:
                self.current, self.held, self.gap, self.told = key, 1, 0, False
            else:
                self.gap += 1
                if self.gap >= 2:
                    self.current, self.held, self.told = None, 0, False
        return found

    def _key(self, samples) -> str | None:
        energy = sum(value * value for value in samples)
        if energy < self.SIZE * 150 * 150:
            return None
        power = []
        for factor in self.factors:
            first = second = 0.0
            for value in samples:
                first, second = value + factor * first - second, first
            power.append(2 * (first * first + second * second - factor * first * second) / (self.SIZE * energy))
        rows, columns = power[:4], power[4:]
        row, column = max(rows), max(columns)
        if row + column < 0.6 or not 0.05 < row / (column or 1e-9) < 20:
            return None
        if any(value > row * 0.35 for value in rows if value != row) or any(
                value > column * 0.35 for value in columns if value != column):
            return None
        return self.KEYS[rows.index(row)][columns.index(column)]


# --- the journal ----------------------------------------------------------

def _clean(value, limit: int) -> str:
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    text = re.sub(r"\b(?:Bearer\s+\S+|sk-[\w-]{10,}|eyJ[\w-]+\.[\w-]+\.[\w-]+|gh[pousr]_\w{20,})", "[redacted]", text)
    text = re.sub(r"(?i)((?:api[_-]?key|password|passwd|secret|token)\\?[\"']?\s*[=:]\s*\\?[\"']?)[^\s,;\"'\\]+", r"\1[redacted]", text)
    return text[:limit]


def journal(**record) -> None:
    """What was heard, what was asked for, what came of it."""
    path = Path(os.environ.get("AGENTCALL_VOICE_JOURNAL", JOURNAL))
    line = {"at": datetime.now(timezone.utc).isoformat(timespec="seconds")}
    line.update({key: _clean(value, 4000 if key == "arguments" else 600) for key, value in record.items()})
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(descriptor, "w") as handle:
        handle.write(json.dumps(line, ensure_ascii=False) + "\n")
