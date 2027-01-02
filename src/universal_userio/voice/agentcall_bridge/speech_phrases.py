"""Streaming speech phrase segmentation."""

from __future__ import annotations

import re

from .speech_text import text_for_speech


class SpokenProgress(str):
    """A spoken activity update, kept separate from answer latency/history."""


class SpeechPhrases:
    """One early word-boundary fragment, then ordinary sentence-sized chunks."""
    def __init__(self):
        self.pending = ''
        self.fence = ''
        self.fence_tail = ''
        self.first_phrase = True

    def reset(self):
        self.pending = self.fence = self.fence_tail = ''
        self.first_phrase = True

    def first_word_boundary(self):
        # Never cut inside a complete inline-markup span or URL/identifier
        # token. An unfinished last word is held until its delimiter arrives.
        protected = list(re.finditer(r'!?\[[^\]]+\]\([^\n]*?\)|`+[^`]+`+|'
            r'\*\*.+?\*\*|__.+?__|\*[^*]+\*|<[^>]+>.*?</[^>]+>', self.pending, re.DOTALL))
        for count, word in enumerate(re.finditer(r'\S+\s+', self.pending), 1):
            cut = word.start() + len(word[0].rstrip())
            if count > 6 or cut > 45:
                break
            if count >= 3 and cut >= 20 and not any(span.start() < cut < span.end() for span in protected):
                return cut
        return 0

    def push(self, text, final=False):
        if self.fence:
            source = self.fence_tail + text
            closing = source.find(self.fence)
            if closing < 0:
                self.fence_tail = source[-2:]
                return []
            text = ' ' + source[closing+3:]
            self.fence = self.fence_tail = ''
        self.pending += text
        while True:
            opening = re.search(r'```|~~~', self.pending)
            if opening is None:
                break
            closing = self.pending.find(opening[0], opening.end())
            if closing < 0:
                self.fence = opening[0]
                self.fence_tail = self.pending[-2:]
                self.pending = self.pending[:opening.start()]
                break
            self.pending = self.pending[:opening.start()] + ' ' + self.pending[closing+3:]
        if len(self.pending) > 4096:
            raise RuntimeError('assistant speech buffer saturated')
        result = []
        self.pending = re.sub(r'<think>.*?</think>', '', self.pending, flags=re.DOTALL)
        if '<think>' in self.pending:
            return result
        if re.search(r'!?\[[^\]]*$|\]\([^)]*$|<[^>]*$|<code>(?!.*</code>)', self.pending, re.DOTALL):
            if not final:
                return result
            self.pending = re.sub(r'!?\[[^\]]*$|\]\([^)]*$|<[^>]*$', '', self.pending)
        single_stars = re.sub(r'\*\*|(?<=\d)\s*\*\s*(?=\d)|(?m:^\s*\*\s+)', '', self.pending)
        single_underscores = re.findall(r'(?<!\w)_(?!_)|(?<=\w)_(?!\w)', self.pending.replace('__', ''))
        if (self.pending.count('`') % 2 or self.pending.count('**') % 2
                or self.pending.count('__') % 2 or self.pending.count('~~') % 2
                or single_stars.count('*') % 2 or len(single_underscores) % 2):
            if not final:
                return result
        while self.pending:
            boundary = re.search(r'[.!?](?=\s)', self.pending)
            cut = boundary.end() if boundary else 0
            early = self.first_word_boundary() if self.first_phrase and not final else 0
            if early and (not cut or early < cut):
                cut = early
            if (not cut or cut > 160) and len(self.pending) > 120:
                clause = re.search(r'[,;](?=\s)', self.pending[60:160])
                cut = clause.end()+60 if clause else self.pending.rfind(' ', 60, 120)
            if not cut:
                break
            phrase, self.pending = self.pending[:cut], self.pending[cut:].lstrip()
            spoken = text_for_speech(phrase)
            if spoken:
                result.append(spoken)
                self.first_phrase = False
        if final and self.pending:
            spoken = text_for_speech(self.pending)
            self.pending = ''
            if spoken:
                result.append(spoken)
                self.first_phrase = False
        return result


def short_opening(text: str) -> str:
    """Keep the first voice turn brief; full context remains in PreparedCall."""
    sentences = re.split(r"(?<=[.!?])\s+", text_for_speech(text))
    result = []
    for sentence in sentences[:2]:
        room = 120 - len(" ".join(result)) - bool(result)
        if len(sentence) > room:
            if room >= 30:
                fragment = sentence[:room - 1].rsplit(" ", 1)[0].rstrip(",;: .!?")
                result.append(fragment + ".")
            break
        result.append(sentence)
    return " ".join(result)
