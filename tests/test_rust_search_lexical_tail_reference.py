"""Existing Python normalization tail on entirely synthetic lexical text."""
import ast
import json
import re
import unicodedata
from pathlib import Path
from universal_userio.search import normalize

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/search_lexical_tail.json"


def old_tail():
    source = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    fn = next(n for n in source.body if isinstance(n, ast.FunctionDef) and n.name == "normalize")
    assert len(fn.body) == 3
    first, phone, words = fn.body
    assert isinstance(first, ast.Assign) and isinstance(phone, ast.Assign)
    assert isinstance(words, ast.Return)
    assert ast.unparse(first.value).endswith(".casefold().replace('ё', 'е')")
    assert ast.unparse(phone.value.func) == "re.sub"
    assert ast.unparse(words.value).startswith("' '.join(re.findall(")
    # Keep the actual .replace(), phone regex/greedy substitution and token
    # extraction AST, replacing only the earlier NFKC/casefold expression.
    first.value.func.value = ast.Name(id="value", ctx=ast.Load())
    words.value = ast.Tuple(elts=[ast.Name(id="text", ctx=ast.Load()), words.value], ctx=ast.Load())
    fn.returns = None
    fn.args.args[0].annotation = None
    namespace = {"re": re}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[])),
                 "<existing lexical tail>", "exec"), namespace)
    return namespace["normalize"]


def cases():
    seeds = {
        "empty": "", "whitespace_and_punct": "  !!! …  ", "yo": "Ёж ёлка",
        "word_marks": "e\u0301 a\u0345 e\u0338",
        "letter_number": "Ⅷ ² 中 ١ foo_bar", "joiner": "x\u200dy\u200cz",
        "short_failed": "0 0 0", "minimum_span": "0     0",
        "just_below_span": "0    0", "greedy_last_digit": "0 0 0 0---",
        "trailing_non_digits": "0-0-0-0 ()-- tail",
        "digits_only": "0000000", "optional_plus": "+0 (0) 0",
        "no_digit_after_plus": "+ foo 0   0",
        "plus_breaks_runs": "0 0 0 0+0 0 0 0",
        "two_nonoverlap": "+0--0--0; +0 0 0 0",
        "greedy_join_adjacent": "0-0-0-0 0 (0) 0",
        "failed_run_then_valid": "0--0 x 0-0-0-0",
        "parenthesis_balancing_irrelevant": "0( - )0",
        "decimal_unicode": "٠ (٠) ٠", "mixed_decimal": "٠-०-0-０",
        "non_decimal_numeric": "Ⅷ-Ⅷ-Ⅷ-Ⅷ", "superscript_nfkc": "²-²-²-²",
        "tab_breaks": "0-0\t0-0-0-0", "newline_breaks": "0-0\n0-0-0-0",
        "unicode_space_nfkc": "0\u00a0(0)\u20020", "emoji_breaks": "0-0😀0-0-0-0",
        "word_adjacent": "foo0-0-0-0bar", "leading_zeros": "+0 (00) 00",
        "all_separators": "- + ( ) --", "multi_word": "alpha__beta, gamma",
    }
    tail = old_tail()
    result = []
    for name, raw in seeds.items():
        input_text = unicodedata.normalize("NFKC", raw).casefold()
        phone, expected = tail(input_text)
        assert expected == normalize(raw)
        result.append({"name": name, "raw": raw, "nfkc_casefolded": input_text,
                       "phone_folded": phone, "expected": expected})
    return result


def test_native_lexical_tail_reference():
    assert json.loads(FIXTURE.read_text()) == cases()


if __name__ == "__main__":
    print(json.dumps(cases(), indent=2, ensure_ascii=False))
