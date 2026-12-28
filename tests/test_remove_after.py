"""Code kept only for a while carries "REMOVE_AFTER YYYY-MM-DD: what to remove". Past that day this check
fails and names it. The image build runs it too: python3 tests/test_remove_after.py"""
import datetime
import pathlib
import re

SOURCES = pathlib.Path(__file__).resolve().parents[1] / "src"


def overdue(today: datetime.date) -> list[str]:
    return [f"{path.relative_to(SOURCES)}:{number}: {line.strip()}"
            for path in sorted(SOURCES.rglob("*.py"))
            for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1)
            for day in re.findall(r"REMOVE_AFTER (\d{4}-\d{2}-\d{2})", line)
            if datetime.date.fromisoformat(day) < today]


def test_nothing_is_kept_past_its_day():
    assert not overdue(datetime.date.today())


def test_an_old_mark_is_found():
    assert any("semantic_index.py" in line for line in overdue(datetime.date(2100, 1, 1)))


if __name__ == "__main__":
    late = overdue(datetime.date.today())
    raise SystemExit("Time to remove:\n" + "\n".join(late) if late else 0)
