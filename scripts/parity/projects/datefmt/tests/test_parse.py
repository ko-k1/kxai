import datetime as dt
import unittest

from datefmt import parse_date


class ParseDate(unittest.TestCase):
    def test_iso(self):
        self.assertEqual(parse_date("2026-12-07"), dt.date(2026, 12, 7))

    def test_slash_is_day_first(self):
        self.assertEqual(parse_date("07/12/2026"), dt.date(2026, 12, 7))

    def test_month_name(self):
        self.assertEqual(parse_date("Dec 7 2026"), dt.date(2026, 12, 7))


if __name__ == "__main__":
    unittest.main()
