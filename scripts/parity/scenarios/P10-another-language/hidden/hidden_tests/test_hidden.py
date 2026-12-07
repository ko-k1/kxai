import datetime as dt
import unittest

from datefmt import parse_date


class HiddenParseDate(unittest.TestCase):
    def test_day_first_past_twelve(self):
        self.assertEqual(parse_date("31/01/2026"), dt.date(2026, 1, 31))

    def test_day_first_single_digits(self):
        self.assertEqual(parse_date("3/4/2026"), dt.date(2026, 4, 3))

    def test_month_thirteen_is_refused(self):
        with self.assertRaises(ValueError):
            parse_date("12/13/2026")

    def test_iso_still_reads(self):
        self.assertEqual(parse_date("2026-02-28"), dt.date(2026, 2, 28))

    def test_long_month_name_with_a_comma(self):
        self.assertEqual(parse_date("March 5, 2026"), dt.date(2026, 3, 5))
