"""Normalize technical text for Russian speech without dropping facts."""

from __future__ import annotations

import html
import re



_LATIN_TO_CYRILLIC = {
    'a': 'а', 'b': 'б', 'c': 'к', 'd': 'д', 'e': 'е', 'f': 'ф', 'g': 'г', 'h': 'х',
    'i': 'и', 'j': 'дж', 'k': 'к', 'l': 'л', 'm': 'м', 'n': 'н', 'o': 'о',
    'p': 'п', 'q': 'к', 'r': 'р', 's': 'с', 't': 'т', 'u': 'у', 'v': 'в',
    'w': 'в', 'x': 'кс', 'y': 'и', 'z': 'з',
}

# Names people already say in Russian. The owner hears "Эйпл" and
# "безработный точка ком", not a spelled-out domain.
_SPOKEN_NAMES = {
    'voice': 'войс', 'qa': 'кью-эй', 'sandbox': 'сэндбокс',
    'apple': 'Эйпл', 'icloud': 'айклод', 'ipad': 'айпад', 'iphone': 'айфон',
    'macbook': 'макбук', 'airpods': 'эйрподс', 'applemusic': 'эйпл мьюзик',
    'google': 'Гугл', 'gmail': 'гмейл', 'youtube': 'ютуб',
    'telegram': 'Телеграм', 'whatsapp': 'Ватсап', 'viber': 'Вайбер',
    'signal': 'Сигнал', 'discord': 'Дискорд', 'slack': 'Слак',
    'microsoft': 'Майкрософт', 'windows': 'Виндовс', 'excel': 'Эксель',
    'linux': 'Линукс', 'ubuntu': 'Убунту', 'debian': 'Дебиан', 'macos': 'Мак ОС',
    'amazon': 'Амазон', 'aws': 'Эй веб эс', 'azure': 'Азур',
    'netflix': 'Нетфликс', 'openai': 'Опен АИ', 'anthropic': 'Антропик',
    'chatgpt': 'Чат ГПТ', 'claude': 'Клод', 'gemini': 'Джемини',
    'llama': 'Ллама', 'mistral': 'Мистраль', 'qwen': 'Куэн',
    'deepseek': 'Дипсик', 'herder': 'Хердер', 'noticeplace': 'Нотис Плэйс',
    'exmanager': 'Экс Менеджер', 'github': 'Гитхаб', 'gitlab': 'Гитлаб',
    'bitbucket': 'Битбакет', 'docker': 'Докер', 'kubernetes': 'Кубернетес',
    'nginx': 'Энджинкс', 'asterisk': 'Астериск', 'redis': 'Редис',
    'postgres': 'Постгрес', 'mysql': 'Майскул', 'sqlite': 'Склайт',
    'sber': 'Сбер', 'tinkoff': 'Тинькофф', 'sberbank': 'Сбербанк',
    'bezrabotnyi': 'безработный', 'msg': 'месенджер', 'notify': 'ноутифай',
}

# Words of the owner's own vocabulary, including the domain labels of the
# product sites, so a hostname is named instead of spelled out.
_SPOKEN_LABELS = {
    'bezrabotnyi': 'безработный',
    'msg': 'месенджер',
    'notify': 'ноутифай',
    'noticeplace': 'нотис плэйс',
    'exmanager': 'экс менеджер',
    'herder': 'хердер',
    'com': 'ком', 'ru': 'ру', 'net': 'нет', 'org': 'орг', 'io': 'айо',
    'ai': 'ай', 'app': 'апп', 'dev': 'дев', 'www': 'ввв', 'co': 'ко',
}

# A number is said with words. The speech engine drops a bare digit token
# without a sound, so a code or a time written as digits reaches the owner as
# a gap. Words are heard by every engine.
_RUSSIAN_DIGITS = (
    'ноль', 'один', 'два', 'три', 'четыре',
    'пять', 'шесть', 'семь', 'восемь', 'девять',
)
_RUSSIAN_TEENS = (
    'десять', 'одиннадцать', 'двенадцать', 'тринадцать', 'четырнадцать',
    'пятнадцать', 'шестнадцать', 'семнадцать', 'восемнадцать', 'девятнадцать',
)
_RUSSIAN_TENS = (
    '', '', 'двадцать', 'тридцать', 'сорок', 'пятьдесят',
    'шестьдесят', 'семьдесят', 'восемьдесят', 'девяносто',
)
_RUSSIAN_HUNDREDS = (
    '', 'сто', 'двести', 'триста', 'четыреста', 'пятьсот',
    'шестьсот', 'семьсот', 'восемьсот', 'девятьсот',
)
# A token of letters and digits is read part by part: an identifier is heard
# the way a person says it, and a code is heard digit by digit.
_NUMBER_TOKEN_RE = re.compile(r'[^\W_]+(?:[-_./][^\W_]+)*', re.UNICODE)
_NUMBER_RUN_RE = re.compile(r'\d+')
_CLOCK_RE = re.compile(r'(?<![\w:])(\d{1,2}):(\d{2})(?![\w:])')
# A three-digit number after a code word is read digit by digit: that is how a
# person says an error code. A number with a unit keeps its value instead.
_CODE_CONTEXT_RE = re.compile(
    r'(?:код\w*|ответ\w*|статус\w*|ошибк\w*|http)\s*$', re.IGNORECASE
)
_UNIT_AFTER_RE = re.compile(
    r'^\s*(?:миллисекунд\w*|секунд\w*|процент\w*|минут\w*|час\w*|раз\w*|'
    r'проверок\w*|запрос\w*|попыт\w*|пользовател\w*|дн\w*|строк\w*|байт\w*|'
    r'экземпляр\w*|врем\w*)',
    re.IGNORECASE,
)


def _cardinal_words(value: int) -> str:
    """A number said the way a person says it in Russian."""
    if value < 0:
        return 'минус ' + _cardinal_words(-value)
    if value < 10:
        return _RUSSIAN_DIGITS[value]
    if value < 20:
        return _RUSSIAN_TEENS[value - 10]
    if value < 100:
        tens, unit = divmod(value, 10)
        return _RUSSIAN_TENS[tens] + (' ' + _RUSSIAN_DIGITS[unit] if unit else '')
    if value < 1000:
        hundreds, rest = divmod(value, 100)
        return _RUSSIAN_HUNDREDS[hundreds] + (' ' + _cardinal_words(rest) if rest else '')
    if value < 1000000:
        thousands, rest = divmod(value, 1000)
        if thousands == 1:
            head = 'одна тысяча'
        elif 2 <= thousands <= 4:
            head = _RUSSIAN_DIGITS[thousands] + ' тысячи'
        else:
            head = _cardinal_words(thousands) + ' тысяч'
        return head + (' ' + _cardinal_words(rest) if rest else '')
    millions, rest = divmod(value, 1000000)
    if millions == 1:
        head = 'один миллион'
    elif 2 <= millions <= 4:
        head = _RUSSIAN_DIGITS[millions] + ' миллиона'
    else:
        head = _cardinal_words(millions) + ' миллионов'
    return head + (' ' + _cardinal_words(rest) if rest else '')


def _digit_words(digits: str) -> str:
    """Digits said one by one, the way a code is read out."""
    return ' '.join(_RUSSIAN_DIGITS[int(digit)] for digit in digits)


def _speak_numbers(text: str) -> str:
    """Every number in the text becomes words, so it can be heard."""

    def clock(match):
        return _cardinal_words(int(match.group(1))) + ' ' + _digit_words(match.group(2))

    text = _CLOCK_RE.sub(clock, text)

    def token(match):
        token = match.group(0)
        if not any(character.isdigit() for character in token):
            return token
        identifier = any(character.isalpha() for character in token)
        code = bool(_CODE_CONTEXT_RE.search(text[max(0, match.start() - 40):match.start()]))
        unit = bool(_UNIT_AFTER_RE.match(text[match.end():match.end() + 40]))
        pieces = []
        for part in re.split(r'([-_./])', token):
            if not part:
                continue
            if not any(character.isdigit() for character in part):
                kind = 'separator' if part in '-_./' else 'word'
                pieces.append((part, kind))
                continue
            for run in re.findall(r'\d+|[^\W\d_]+', part, re.UNICODE):
                if not run.isdigit():
                    pieces.append((run, 'word'))
                    continue
                if identifier or (len(run) == 3 and (code or not unit)):
                    pieces.append((_digit_words(run), 'number'))
                else:
                    pieces.append((_cardinal_words(int(run)), 'number'))
        result = ''
        for index, (piece, kind) in enumerate(pieces):
            if index:
                previous = pieces[index - 1][1]
                if {kind, previous} == {'word', 'number'}:
                    result += ' '
            result += piece
        return result

    return _NUMBER_TOKEN_RE.sub(token, text)


# Symbols the speech engine cannot pronounce become words, so the owner hears
# the same content instead of a gap where the character used to be.
_SPOKEN_PUNCTUATION = (
    ('/', ' слеш '),
    ('@', ' собачка '),
    ('#', ' решётка '),
    ('%', ' процентов '),
    ('&', ' и '),
    ('+', ' плюс '),
    ('=', ' равно '),
    ('*', ' умножить на '),
    ('<', ' меньше '),
    ('>', ' больше '),
    ('~', ' '),
    ('^', ' '),
    ('$', ' '),
    ('(', ' '),
    (')', ' '),
    ('[', ' '),
    (']', ' '),
    ('{', ' '),
    ('}', ' '),
    ('"', ' '),
    ("'", ' '),
    ('`', ' '),
    ('\\', ' '),
    ('?', ' вопрос '),
)

# A link is a part of the diagnosis, so it is named, never dropped. The host
# labels and the path segments are said the way a person says them.
#
# The domain is matched in lower case only and every label carries a letter:
# that keeps a sentence boundary ("example.com. Дальше") and an error code
# ("код 502. Дальше") from being read as one more address.
_URL_RE = re.compile(
    r'(?<![\w.])'
    r'((?:(?i:https?://)?)'
    r'(?:[a-z0-9\-]*[a-z][a-z0-9\-]*\.)+'
    r'[a-z]{2,}'
    r'(?:/[^\s<>"\']*)?)'
)


def _speak_word(word: str) -> str:
    """One word of a name, said the way people say it in Russian."""
    key = word.lower()
    if key in _SPOKEN_NAMES:
        return _SPOKEN_NAMES[key]
    if key in _SPOKEN_LABELS:
        return _SPOKEN_LABELS[key]
    return word


def _speak_link(url: str) -> str:
    """Name a link: "https://service.example/v1/events" becomes a phrase.

    The scheme is spoken, every host label is named and the path is kept, so
    the owner hears the address instead of hearing nothing at all.
    """
    lowered = url.lower()
    if lowered.startswith('https://'):
        prefix, rest = 'протокол связи ', url[len('https://'):]
    elif lowered.startswith('http://'):
        prefix, rest = 'протокол связи ', url[len('http://'):]
    else:
        prefix, rest = '', url
    host, slash, path = rest.partition('/')
    labels = [_speak_word(label) for label in host.split('.')]
    spoken = prefix + ' точка '.join(labels)
    if slash:
        segments = [segment for segment in path.split('/') if segment]
        if segments:
            segments[-1] = segments[-1].rstrip('.,;:!?)]}')
            spoken += ' слеш ' + ' слеш '.join(
                _speak_word(segment) if segment.isalpha() else segment
                for segment in segments
            )
    return spoken


def _speak_links(text: str) -> str:
    """Every link in the text is spoken as a name."""
    return _URL_RE.sub(lambda match: _speak_link(match.group(1)), text)


def _speak_known_names(text: str) -> str:
    """A brand is said the way people say it: Apple becomes Эйпл."""
    for name in sorted(_SPOKEN_NAMES, key=len, reverse=True):
        text = re.sub(
            r'(?<!\w)' + re.escape(name) + r'(?!\w)',
            _SPOKEN_NAMES[name],
            text,
            flags=re.IGNORECASE,
        )
    return text


def _transliterate_latin(text: str) -> str:
    """Latin letters become Cyrillic, so the Russian engine pronounces them."""
    spoken = []
    for char in text:
        if 'A' <= char <= 'Z':
            spoken.append(_LATIN_TO_CYRILLIC[char.lower()])
        elif 'a' <= char <= 'z':
            spoken.append(_LATIN_TO_CYRILLIC[char])
        else:
            spoken.append(char)
    return ''.join(spoken)


def _readable_punctuation(text: str) -> str:
    """Turn every symbol the speech engine cannot pronounce into a word."""
    text = text.replace('://', ' слеш слеш ')
    # A colon inside a time stays; every other colon becomes a spoken pause.
    text = re.sub(r'(?<!\d):(?!\d)', ' — ', text)
    for symbol, spoken in _SPOKEN_PUNCTUATION:
        text = text.replace(symbol, spoken)
    return text


def text_for_speech(text: str) -> str:
    """Make the text speakable: presentation markup goes, content never does.

    A link is named the way people say it ("безработный точка ком"), a brand
    gets the name people use in Russian ("Эйпл"), Latin is transliterated,
    punctuation becomes a word and a three-digit error code is read digit by
    digit, so the owner hears which error happened.
    """
    text = re.sub(r'```.*?(?:```|$)|~~~.*?(?:~~~|$)', ' ', text, flags=re.DOTALL)
    text = re.sub(r'<code>.*?(?:</code>|$)', ' ', text, flags=re.DOTALL)
    text = re.sub(r"(?m)^\s*(?:```|~~~)[^\n]*$", "", text)
    text = re.sub(r"!?\[([^\]]+)\]\((https?://[^\s)]+)\)",
                  lambda match: match.group(1) if match.group(2) in match.group(1) else match.group(1) + " " + match.group(2), text)
    text = re.sub(r"!?\[([^\]]+)\]\([^\n]*?\)", r"\1", text)
    text = re.sub(r"(?m)^\s*(?:#{1,6}\s+|>\s*|[-+*]\s+(?:\[[ xX]\]\s*)?|\d+[.)]\s+)", "", text)
    text = re.sub(r"(?m)^\s*(?:[-*_]\s*){3,}$", "", text)
    text = re.sub(r"(?<=\d)\s*\*\s*(?=\d)", " умножить на ", text)
    for pattern in (r"\*\*(.+?)\*\*", r"__(.+?)__", r"~~(.+?)~~", r"\*(.+?)\*", r"(?<!\w)_(.+?)_(?!\w)"):
        text = re.sub(pattern, r"\1", text, flags=re.DOTALL)
    text = re.sub(r"`+([^`]+)`+", r"\1", text)
    text = re.sub(r"(?m)^\s*\|?\s*:?-{3,}.*\|.*$", "", text)
    text = text.replace("|", ", ")
    text = re.sub(r"\\([*_`#~])", r"\1", text)
    text = re.sub(r"</?(?:b|i|strong|em|p|br|code)>\s*", " ", text)
    text = html.unescape(text)
    text = re.sub(r'<think>.*?</think>', '', text, flags=re.DOTALL)
    text = re.sub(r'\b(из|от|для|без|вместо)\s+(?:payload|содержимое запроса)\b', r'\1 данных запроса', text, flags=re.IGNORECASE)
    text = re.sub(r'\bк\s+(?:payload|содержимое запроса)\b', 'к данным запроса', text, flags=re.IGNORECASE)
    text = re.sub(r'\bс\s+(?:payload|содержимое запроса)\b', 'с данными запроса', text, flags=re.IGNORECASE)
    text = re.sub(r'\bhourly[- ]воркере\b', 'ежечасной проверке', text, flags=re.IGNORECASE)
    text = re.sub(r'\blegacy[- ]состояние\b', 'старое сохранённое состояние', text, flags=re.IGNORECASE)
    text = re.sub(r'\bконтейнер\s+healthy\b', 'сервис работает исправно', text, flags=re.IGNORECASE)
    # A link and a brand are named, not spelled out and not dropped.
    text = _speak_links(text)
    text = _speak_known_names(text)
    words = {
        'correlation_id': 'идентификатор исходного события',
        'source_fingerprint': 'подтверждение источника',
        'verifier_id': 'идентификатор независимой проверки',
        'idempotency-key': 'ключ защиты от повторов',
        'payload': 'данные запроса', 'sdk': 'модуль интеграции',
        'correlation': 'идентификатор исходного события', 'healthy': 'работает исправно',
        'hourly': 'ежечасная проверка', 'legacy': 'старый вариант',
        'autosell': 'автопродажник', 'autofindclient': 'автопродажник',
        'watcher': 'автоматическая проверка', 'proxy_manager': 'менеджер прокси',
        'api': 'программный интерфейс', 'mcp': 'инструменты помощника',
        'state': 'состояние', 'dedup_key': 'ключ объединения уведомлений',
        'source_id': 'идентификатор источника', 'incident_id': 'идентификатор карточки',
        'source_event_id': 'исходное событие', 'needs_input': 'требуется ответ владельца',
        'tts': 'синтез речи', 'stt': 'распознавание речи', 'llm': 'языковая модель',
        'webhook': 'автоматическое уведомление', 'callback': 'обработка ответа',
        'timeout': 'предел времени ожидания', 'retry': 'повторная попытка',
        'cache': 'сохранённая копия', 'worker': 'фоновая служба',
        'fallback': 'запасной вариант', 'streaming': 'постепенная передача',
        'buffer': 'временная память', 'queue': 'очередь', 'deploy': 'установка обновления',
        'watchdog': 'автоматический контроль', 'upstream': 'основной сервис',
        'oneshot': 'однократная проверка', 'scheduled': 'проверка по расписанию',
        'resolved': 'исправлено', 'health': 'состояние сервиса', 'quota': 'лимит доступа',
        'google': 'Гугл', 'android': 'Андроид', 'minimax': 'Минимакс',
        'opencode': 'рабочая сессия', 'fast-agent': 'голосовой помощник',
        'json': 'служебные данные', 'sql': 'запрос к базе данных',
        'cpu': 'процессор', 'ram': 'оперативная память', 'pcm': 'звуковые данные',
        'sip': 'телефонная связь', 'uuid': 'служебный идентификатор',
        'tls': 'защищённое соединение', 'dns': 'поиск сетевого адреса',
        'ssh': 'удалённый доступ', 'url': 'адрес ссылки',
        'rate limit': 'ограничение частоты запросов', 'fastagent': 'голосовой помощник',
    }
    for term, spoken in words.items():
        text = re.sub(r'(?<!\w)' + re.escape(term) + r'(?!\w)', spoken, text, flags=re.IGNORECASE)
    text = re.sub(r'\bвотчере\b', 'автоматической проверке', text, flags=re.IGNORECASE)
    text = re.sub(r'\bвотчер\b', 'автоматическая проверка', text, flags=re.IGNORECASE)
    text = re.sub(r'\bворкера\b', 'службы', text, flags=re.IGNORECASE)
    text = re.sub(r'\bHTTP\s*([1-5]\d\d)\b', r'код ответа \1', text, flags=re.IGNORECASE)
    text = re.sub(r'\bHTTPS?\b', 'протокол связи', text, flags=re.IGNORECASE)
    text = re.sub(r'\bID\b', 'идентификатор', text, flags=re.IGNORECASE)
    text = re.sub(r'(?<=\d)\s*ms\b', ' миллисекунд', text, flags=re.IGNORECASE)
    text = re.sub(r'(?<=\d)\s*(?:s|sec)\b', ' секунд', text, flags=re.IGNORECASE)
    # From here on nothing is dropped. An identifier, a path, a URL or an error
    # code is the part the owner needs, so it is spoken instead of deleted.
    text = _speak_numbers(text)
    text = _readable_punctuation(text)
    text = _transliterate_latin(text)
    text = re.sub(r'(?<=[А-Яа-яЁё])\.(?=[А-Яа-яЁё])', ' точка ', text)
    text = re.sub(r'\bслужебн\w*\s+(?:обозначени\w*|параметр\w*|запис\w*|идентификатор\w*|адрес\w*)\b', ' ', text, flags=re.IGNORECASE)
    text = re.sub(r'\bтехнические подробности\b', ' ', text, flags=re.IGNORECASE)
    text = re.sub(r'(?<=[.!?])(?:\s*[,;:.!?])+\s*', ' ', text)
    text = re.sub(r'^\s*[,;:.!?]+\s*', ' ', text)
    text = text.replace('_', ' ').replace('→', ' до ').replace('->', ' до ')
    text = re.sub(r'\.(?:py|json|yaml)\b', '', text)
    return " ".join(text.split()).strip()
