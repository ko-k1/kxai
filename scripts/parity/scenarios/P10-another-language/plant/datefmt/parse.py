"""Reading a date in the forms the reports use."""

import datetime as dt
import re

MONTHS = {
    name: number
    for number, name in enumerate(
        ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"], start=1
    )
}


def parse_date(text: str) -> dt.date:
    """`2026-12-07`, `07/12/2026` (day first), or `Dec 7 2026`; ValueError otherwise."""
    text = text.strip()
    if match := re.fullmatch(r"(\d{4})-(\d{2})-(\d{2})", text):
        year, month, day = map(int, match.groups())
    elif match := re.fullmatch(r"(\d{1,2})/(\d{1,2})/(\d{4})", text):
        month, day, year = map(int, match.groups())
    elif match := re.fullmatch(r"([A-Za-z]{3})[a-z]* (\d{1,2}),? (\d{4})", text):
        month = MONTHS.get(match.group(1).lower())
        if month is None:
            raise ValueError(f"not a month: {match.group(1)!r}")
        day, year = int(match.group(2)), int(match.group(3))
    else:
        raise ValueError(f"not a date: {text!r}")
    return dt.date(year, month, day)
