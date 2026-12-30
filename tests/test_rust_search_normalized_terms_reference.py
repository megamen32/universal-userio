"""Exact existing Python post-normalization lexical query boundary, synthetic text."""
import json
from pathlib import Path
from universal_userio.search import normalize, _fts_terms

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_normalized_terms.json"


def cases():
    seeds = {
        "empty": "", "only_punctuation": "!?", "single_scalar": "É",
        "short_only": "AB cd", "single_underscore": "_", "two_underscores": "__",
        "mixed_short_long": "a ABC xy", "duplicate_order": "ZZZ alpha ZZZ alpha",
        "casefold_compatibility": "Straße ＴＥＳＴ ﬃ ЁЖ",
        "telephone": "call +7 (123) 456-78-90 now",
        "non_ascii_numeric": "Ⅷ ² ١٢٣",
        "combining_and_literal": "e\u0301 a\u0345 \"quoted\" [x:y]",
        "trigram_lengths": "ab abc abcde abcdef",
        "unicode_lexical": "日本語 русский café",
        "truncation_inside_word": "я"*260,
        "truncation_on_space": "a"*255 + " b",
        "truncation_at_word_end": "a"*253 + " bc de",
        "max_short_tokens": " ".join(["a"]*140),
    }
    result = []
    for name, raw in seeds.items():
        normalized = normalize(raw)
        text = normalized[:256]
        tokens = text.split()
        expected = None
        if tokens and len(text) >= 2:
            exact, fuzzy = _fts_terms(tokens)
            expected = {"text": text, "tokens": tokens, "exact": exact, "fuzzy": fuzzy,
                        "requires_unindexed": not exact}
        result.append({"name": name, "raw": raw, "normalized": normalized, "expected": expected})
    return result


def test_native_post_normalization_reference():
    assert json.loads(FIXTURE.read_text()) == cases()


if __name__ == "__main__":
    print(json.dumps(cases(), indent=2, ensure_ascii=False))
