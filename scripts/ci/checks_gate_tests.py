#!/usr/bin/env python3
"""Tests of `proved_places.py`, without a compiler."""

from __future__ import annotations

import json
import unittest

import proved_places


def place(kind: str, number: int, answer: str) -> dict:
    return {"kind": kind, "number": number, "answer": answer}


class ProvedPlaces(unittest.TestCase):
    def test_the_list_has_the_numbers_of_the_proved_places(self) -> None:
        places = [
            place("index", 1, "proved"),
            place("index", 2, "open"),
            place("index", 3, "not_reached"),
            place("overflow", 1, "counter"),
            place("overflow", 2, "proved_with_invariant"),
        ]
        function = {"key": "shop::total", "places": places}
        report = {"programs": [{"functions": [function, function]}]}
        kinds = {"index": "1 3 of 3", "overflow": "+ 2 of 2"}
        expected = {"shop::total": kinds, "shop::total (2)": kinds}
        self.assertEqual(proved_places.functions_of(report), expected)

    def test_a_lost_proof_is_a_failure_and_a_new_one_is_not(self) -> None:
        before = {"f": {"index": "1 2 of 3"}}
        lost, new = proved_places.compared("p", before, {"f": {"index": "1 3 of 3"}})
        self.assertEqual(lost, ["p: f: index: number 2 is not proved any more"])
        self.assertEqual(new, ["p: f: index: number 3 is proved now"])

    def test_a_proof_with_an_invariant_is_less_than_one_without(self) -> None:
        before = {"f": {"index": "1 + 2 of 3"}}
        lost, new = proved_places.compared("p", before, {"f": {"index": "2 + 1 3 of 3"}})
        self.assertEqual(lost, ["p: f: index: the proof of number 1 needs an invariant now"])
        texts = ["number 2 is proved now", "number 3 is proved with an invariant now"]
        self.assertEqual(new, [f"p: f: index: {text}" for text in texts])
        lost, new = proved_places.compared("p", before, {"f": {"index": "1 of 3"}})
        self.assertEqual((lost, new), (["p: f: index: number 2 is not proved any more"], []))
        lost, new = proved_places.compared("p", before, {"f": {"index": "+ 1 2 of 4"}})
        self.assertEqual((len(lost), new), (1, []))
        found = proved_places.all_places({"p": before, "q": before})
        self.assertEqual(found, (2, 2, 6))

    def test_another_number_of_places_compares_only_how_many_are_proved(self) -> None:
        before = {"f": {"index": "1 2 of 3"}}
        lost, new = proved_places.compared("p", before, {"f": {"index": "2 3 of 4"}})
        self.assertEqual((lost, len(new)), ([], 1))
        lost, new = proved_places.compared("p", before, {"f": {"index": "2 of 4"}})
        self.assertEqual((len(lost), new), (1, []))

    def test_a_function_or_a_kind_that_is_gone_is_a_note(self) -> None:
        for now in ({}, {"f": {}}):
            lost, notes = proved_places.compared("p", {"f": {"index": "1 of 1"}}, now)
            self.assertEqual((lost, len(notes)), ([], 1))

    def test_the_file_reads_as_it_was_written(self) -> None:
        programs = {"b.aic": {"g": {"panic": "of 1"}}, "a.aic": {"f": {"index": "1 of 1"}}}
        self.assertEqual(json.loads(proved_places.written(programs)), programs)


if __name__ == "__main__":
    unittest.main()
