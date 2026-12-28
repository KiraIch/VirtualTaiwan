#!/usr/bin/env python3
"""End-to-end test for `bake.py --source real` using a miniature Overpass OSM fixture."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BAKE_PY = ROOT / "tools" / "bake_tw" / "bake.py"
VALIDATE_PY = ROOT / "tools" / "bake_tw" / "validate_baked.py"


def main() -> int:
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        in_dir = tmp_path / "raw"
        out_dir = tmp_path / "baked"
        in_dir.mkdir()

        osm_fixture = {
            "version": 0.6,
            "elements": [
                # Roosevelt Rd segment near tile (1, 2)
                {"type": "node", "id": 1, "lat": 25.0135, "lon": 121.5304},
                {"type": "node", "id": 2, "lat": 25.0145, "lon": 121.5304},
                # Convenience store footprint
                {"type": "node", "id": 10, "lat": 25.0136, "lon": 121.5306},
                {"type": "node", "id": 11, "lat": 25.0136, "lon": 121.5308},
                {"type": "node", "id": 12, "lat": 25.0138, "lon": 121.5308},
                {"type": "node", "id": 13, "lat": 25.0138, "lon": 121.5306},
                # Degenerate zero-area building (must be filtered out)
                {"type": "node", "id": 20, "lat": 25.0139, "lon": 121.5306},
                {"type": "node", "id": 21, "lat": 25.0139, "lon": 121.5307},
                {
                    "type": "way",
                    "id": 1001,
                    "nodes": [1, 2],
                    "tags": {"highway": "primary", "name": "羅斯福路四段", "lanes": "4"},
                },
                {
                    "type": "way",
                    "id": 2001,
                    "nodes": [10, 11, 12, 13, 10],
                    "tags": {"building": "commercial", "shop": "convenience", "name": "公館超商", "building:levels": "5"},
                },
                {
                    "type": "way",
                    "id": 2002,
                    "nodes": [20, 21, 20, 21],
                    "tags": {"building": "yes"},
                },
            ],
        }
        (in_dir / "osm.json").write_text(json.dumps(osm_fixture, ensure_ascii=False), encoding="utf-8")

        subprocess.run(
            [sys.executable, str(BAKE_PY), "--source", "real", "--input-dir", str(in_dir), "--out", str(out_dir)],
            check=True,
        )
        subprocess.run(
            [sys.executable, str(VALIDATE_PY), "--baked-dir", str(out_dir), "--contracts", str(ROOT / "contracts"), "--manifest", str(ROOT / "assets" / "manifest.json")],
            check=True,
        )

        tiles = list(out_dir.glob("tile_*.json"))
        assert len(tiles) >= 1, "expected at least 1 baked real tile"
        all_roads = []
        all_buildings = []
        for tp in tiles:
            td = json.loads(tp.read_text(encoding="utf-8"))
            all_roads.extend(td["roads"])
            all_buildings.extend(td["buildings"])
        assert len(all_roads) == 1
        assert len(all_buildings) == 1, "degenerate building must be filtered out"
        assert all_buildings[0]["usage"] == "convenience_store"
        print("[test_bake_real] OK: real OSM fixture baked, filtered, and validated cleanly.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
