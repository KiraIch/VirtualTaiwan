#!/usr/bin/env python3
"""Unit tests for the map chunk rules in validate_baked.py and the TM2 projection (stdlib + numpy)."""

from __future__ import annotations

import copy
import json
import unittest
from pathlib import Path

import validate_baked as vb

SCHEMA = json.loads((Path(__file__).resolve().parents[2] / "contracts" / "map_chunk_v1.schema.json").read_text(encoding="utf-8"))

CHUNK = {
    "schema_version": "1.0",
    "level": "city",
    "chunk": [3, 4],
    "terrain": {"resolution": 2, "heights_dm": [10, 1, -1, 2]},
    "cover": {"resolution": 2, "rle": [5, 3, 2, 1]},
    "names": ["羅斯福路四段|Sec. 4, Roosevelt Rd."],
    "roads": [{"c": "arterial", "n": 0, "l": [4, 4], "w": 300, "s": 50, "f": 2, "p": [0, 0, 100, 50], "z": [120, 121]}],
    "rails": [{"k": "metro", "p": [0, 0, 100, 0], "z": [-100, 0]}],
    "buildings": [{"i": 7, "u": "commercial", "f": 5, "s": [["cafe", None], ["bakery", 0]], "p": [0, 0, 100, 0, 0, 100, -100, 0]}],
    "pois": [{"k": "bus_stop", "n": 0, "x": 5, "y": 6}],
}


class MapChunkRules(unittest.TestCase):
    def errors(self, change=None) -> list[str]:
        chunk = copy.deepcopy(CHUNK)
        if change:
            change(chunk)
        found = vb.validate_against_schema(chunk, SCHEMA, "chunk")
        return found or vb.check_chunk(chunk, "city", [3, 4])

    def test_valid_chunk_passes(self) -> None:
        self.assertEqual(self.errors(), [])

    def test_broken_chunks_are_rejected(self) -> None:
        cases = {
            "wrong id": lambda c: c.update(chunk=[3, 5]),
            "short terrain": lambda c: c["terrain"]["heights_dm"].pop(),
            "cover gap": lambda c: c["cover"].update(rle=[5, 3]),
            "name index": lambda c: c["roads"][0].update(n=1),
            "shop name index": lambda c: c["buildings"][0].update(s=[["cafe", 9]]),
            "elevation count": lambda c: c["roads"][0].update(z=[1]),
            "unknown road class": lambda c: c["roads"][0].update(c="runway"),
            "unknown field": lambda c: c.update(extra=1),
            "bow-tie footprint": lambda c: c["buildings"][0].update(p=[0, 0, 100, 100, 0, -100, -100, 100]),
        }
        for label, change in cases.items():
            with self.subTest(label):
                self.assertTrue(self.errors(change))


class Projection(unittest.TestCase):
    def test_world_coordinates_are_meters_east_and_north(self) -> None:
        try:
            import twgeo
        except ImportError as exc:
            self.skipTest(f"numpy is not installed: {exc}")
        e0, n0 = twgeo.latlon_to_world(25.0, 121.0)
        # On the central meridian: false easting 250 km minus the world origin.
        self.assertAlmostEqual(float(e0), 250_000 - twgeo.WORLD_ORIGIN[0], places=2)
        _, n1 = twgeo.latlon_to_world(25.01, 121.0)
        self.assertAlmostEqual(float(n1 - n0), 1107.7, delta=1.0)


if __name__ == "__main__":
    unittest.main()
