#!/usr/bin/env python3
"""Bake the Taiwan-wide map from real data: OpenStreetMap extracts plus the MOI 20 m terrain model.

Inputs (downloaded separately, never committed):
  --osm  directory filled by `fetch_osm.py`            (c) OpenStreetMap contributors, ODbL 1.0
  --dem  directory with `dem_20m.tif` / `phDEM_20m_121.tif` + world files
         內政部 20 公尺網格數值地形模型資料, 政府資料開放授權條款-第1版

Output: plain JSON under assets/map (see contracts/map_chunk_v1.schema.json).

Real: terrain, land cover polygons, roads, rail, water, building footprints, names, shops, stops.
Estimated here: lane widths without tags, floors without tags, bridge deck / tunnel elevations
(OSM only stores layers), urban discs around place nodes where no land use is mapped, bus headways.
"""

from __future__ import annotations

import argparse
import gzip
import heapq
import json
import math
import re
import sys
from collections import defaultdict
from pathlib import Path

import cv2
import numpy as np
from PIL import Image
from scipy import ndimage, sparse
from scipy.sparse.linalg import spsolve

sys.path.insert(0, str(Path(__file__).resolve().parent))
import twgeo  # noqa: E402
from validate_baked import check_polygon_simple  # noqa: E402

Image.MAX_IMAGE_PIXELS = None
TILE = 256
TILES_X, TILES_Y = 1120, 1536
W_M, H_M = TILE * TILES_X, TILE * TILES_Y
REGION, CITY = 4096, 1024
COVER_M = 16
OPEN, WATER, FOREST, PARK, FARM, URBAN, INDUSTRIAL, BEACH, ROCK, SEA, POND = range(11)
ONEWAY, BRIDGE, TUNNEL, BUS_LANE, LINK = 1, 2, 4, 8, 16
VERSION = "1.0"
ATTRIBUTION = (
    "© OpenStreetMap contributors (ODbL 1.0, openstreetmap.org/copyright)；"
    "地形：內政部 20 公尺網格數值地形模型資料（政府資料開放授權條款-第1版）"
)

# highway -> (class, lanes, speed, lane width, extra width)
ROADS = {
    "motorway": ("motorway", 3, 100, 3.6, 3.6),
    "trunk": ("motorway", 2, 80, 3.5, 2.4),
    "primary": ("arterial", 2, 60, 3.3, 1.6),
    "secondary": ("arterial", 2, 50, 3.2, 1.2),
    "tertiary": ("secondary", 1, 50, 3.4, 1.0),
    "unclassified": ("residential", 1, 40, 3.0, 0.4),
    "residential": ("residential", 1, 30, 3.0, 0.0),
    "living_street": ("residential", 1, 20, 2.6, 0.0),
    "road": ("residential", 1, 30, 2.8, 0.0),
    "service": ("service", 1, 20, 2.0, 0.0),
    "pedestrian": ("footway", 1, 5, 2.5, 0.0),
    "cycleway": ("cycleway", 1, 15, 1.3, 0.0),
}
RAILS = {"rail": "mainline", "subway": "metro", "light_rail": "light_rail", "monorail": "metro", "narrow_gauge": "narrow"}
SHOPS = {
    "convenience": "convenience", "beverages": "bubble_tea", "tea": "bubble_tea", "coffee": "cafe", "bakery": "bakery",
    "pastry": "bakery", "supermarket": "supermarket", "greengrocer": "supermarket", "chemist": "pharmacy", "medical_supply": "pharmacy",
    "clothes": "clothes", "shoes": "clothes", "boutique": "clothes", "fashion_accessories": "clothes", "electronics": "electronics",
    "mobile_phone": "electronics", "computer": "electronics", "optician": "optician", "hairdresser": "hair_salon", "beauty": "hair_salon",
    "motorcycle": "scooter_repair", "motorcycle_repair": "scooter_repair", "car_repair": "scooter_repair", "tyres": "scooter_repair",
    "hardware": "hardware", "doityourself": "hardware", "paint": "hardware", "books": "books", "stationery": "books", "copyshop": "books",
    "betel_nut": "betel_nut", "tobacco": "betel_nut", "alcohol": "betel_nut",
}
AMENITIES = {
    "restaurant": "restaurant", "fast_food": "restaurant", "cafe": "cafe", "bar": "restaurant", "bank": "bank", "pharmacy": "pharmacy",
    "clinic": "clinic", "hospital": "clinic", "school": "school", "post_office": "post", "place_of_worship": "temple", "fuel": "fuel",
}


def log(msg: str) -> None:
    print(f"[bake_taiwan] {msg}", flush=True)


# --------------------------------------------------------------------------------------------- OSM


class Osm:
    """All extracts merged; node positions are integer decimeters in world coordinates."""

    def __init__(self, raw: Path) -> None:
        ids: list[int] = []
        lat: list[float] = []
        lon: list[float] = []
        self.node_tags: dict[int, dict] = {}
        self.ways: dict[int, tuple[list[int], dict]] = {}
        self.rels: dict[int, tuple[list[dict], dict]] = {}
        self.files = sorted(raw.glob("*.json.gz"))
        self.groups: dict[str, set[int]] = defaultdict(set)
        for path in self.files:
            group = path.name.split(".")[0]
            with gzip.open(path, "rb") as fh:
                doc = json.load(fh)
            for el in doc["elements"]:
                kind, oid = el["type"], el["id"]
                if kind == "node":
                    ids.append(oid)
                    lat.append(el["lat"])
                    lon.append(el["lon"])
                    if "tags" in el:
                        self.node_tags[oid] = el["tags"]
                elif kind == "way":
                    if "nodes" in el and (el.get("tags") or oid not in self.ways):
                        self.ways[oid] = (el["nodes"], el.get("tags", {}))
                        self.groups[group].add(oid)
                elif kind == "relation" and "members" in el:
                    self.rels[oid] = (el["members"], el.get("tags", {}))
        e, n = twgeo.latlon_to_world(np.array(lat), np.array(lon))
        x = np.rint(e * 10).astype(np.int64)
        y = np.rint(n * 10).astype(np.int64)
        self.pos = dict(zip(ids, zip(x.tolist(), y.tolist())))
        log(f"{len(self.files)} extracts: {len(self.pos)} nodes, {len(self.ways)} ways, {len(self.rels)} relations")

    def line(self, nodes: list[int]) -> list[tuple[int, int]]:
        out: list[tuple[int, int]] = []
        for nid in nodes:
            p = self.pos.get(nid)
            if p is not None and (not out or out[-1] != p):
                out.append(p)
        return out

    def rings(self, members: list[dict], roles: tuple[str, ...]) -> list[list[tuple[int, int]]]:
        """Join multipolygon member ways into closed rings."""
        parts = [self.ways[m["ref"]][0] for m in members if m["type"] == "way" and m["role"] in roles and m["ref"] in self.ways]
        ends: dict[int, list[int]] = defaultdict(list)
        for i, p in enumerate(parts):
            ends[p[0]].append(i)
            ends[p[-1]].append(i)
        used = [False] * len(parts)
        out = []
        for i, p in enumerate(parts):
            if used[i]:
                continue
            used[i] = True
            ring = list(p)
            while ring[0] != ring[-1]:
                nxt = next((j for j in ends[ring[-1]] if not used[j]), None)
                if nxt is None:
                    break
                used[nxt] = True
                q = parts[nxt]
                ring.extend(q[1:] if q[0] == ring[-1] else q[-2::-1])
            if len(ring) >= 4:
                out.append(self.line(ring))
        return [r for r in out if len(r) >= 3]


def name_of(tags: dict) -> str | None:
    zh = tags.get("name:zh-Hant") or tags.get("name:zh") or tags.get("name")
    if not zh:
        return None
    zh = zh.replace("|", "/").strip()
    en = (tags.get("name:en") or "").replace("|", "/").strip()
    return f"{zh}|{en}" if en and en != zh else zh


# ----------------------------------------------------------------------------------------- terrain


class Raster:
    def __init__(self, path: Path) -> None:
        self.data = np.asarray(Image.open(path)).astype(np.float32)
        tfw = [float(v) for v in path.with_suffix(".tfw").read_text().split()]
        self.dx, self.dy, self.x0, self.y0 = tfw[0], tfw[3], tfw[4], tfw[5]
        self.data[(self.data < -100) | (self.data > 4000)] = np.nan

    def sample(self, e: np.ndarray, n: np.ndarray) -> np.ndarray:
        """Bilinear in TM2 meters; NaN outside or next to nodata."""
        fx, fy = (e - self.x0) / self.dx, (n - self.y0) / self.dy
        x0, y0 = np.floor(fx).astype(np.int64), np.floor(fy).astype(np.int64)
        ok = (x0 >= 0) & (y0 >= 0) & (x0 < self.data.shape[1] - 1) & (y0 < self.data.shape[0] - 1)
        xi, yi = np.where(ok, x0, 0), np.where(ok, y0, 0)
        tx, ty = fx - x0, fy - y0
        d = self.data
        a = d[yi, xi] * (1 - tx) + d[yi, xi + 1] * tx
        b = d[yi + 1, xi] * (1 - tx) + d[yi + 1, xi + 1] * tx
        return np.where(ok, a * (1 - ty) + b * ty, np.nan).astype(np.float32)


class Terrain:
    def __init__(self, dem_dir: Path, coast: list[list[tuple[int, int]]]) -> None:
        find = lambda name: next(iter(sorted(dem_dir.rglob(name))), None)
        main = find("dem_20m.tif")
        if main is None:
            raise SystemExit("[bake_taiwan] ERROR: dem_20m.tif not found under --dem")
        self.rasters = [Raster(main)]
        ph = find("phDEM_20m_121.tif")
        if ph is not None:
            self.rasters.append(Raster(ph))
        nx, ny = W_M // 64 + 1, H_M // 64 + 1
        grid = np.full((ny, nx), np.nan, dtype=np.float32)
        xs = np.arange(nx) * 64.0
        for y0 in range(0, ny, 512):
            ys = np.arange(y0, min(y0 + 512, ny)) * 64.0
            ee, nn = np.meshgrid(xs, ys)
            acc = np.stack([self.raw(ee + ox, nn + oy) for ox, oy in ((-14, -14), (14, -14), (-14, 14), (14, 14))])
            valid = np.isfinite(acc)
            total = np.where(valid, acc, 0).sum(0)
            count = valid.sum(0)
            grid[y0 : y0 + len(ys)] = np.where(count > 0, total / np.maximum(count, 1), np.nan)
        # The DEM stores 0 m for part of the sea, so the OSM coastline decides what is land: everything the
        # map corner can reach without crossing it is sea.
        barrier = np.zeros(grid.shape, np.uint8)
        for line in coast:
            cv2.polylines(barrier, [np.rint(np.array(line) * 0.1 / 64.0).astype(np.int32)], False, 1)
        labels, _ = ndimage.label(barrier == 0)
        self.sea64 = labels == labels[0, 0]
        if np.count_nonzero(~self.sea64) * 0.004096 < 30_000:
            log("WARNING: coastline missing or open; falling back to DEM zeros connected to the map edge")
            labels, _ = ndimage.label(~(grid > 0.05))
            self.sea64 = labels == labels[0, 0]
        gaps = np.isnan(grid) & ~self.sea64
        if gaps.any():
            idx = ndimage.distance_transform_edt(np.isnan(grid), return_distances=False, return_indices=True)
            grid[gaps] = grid[tuple(i[gaps] for i in idx)]
        self.h64 = np.where(self.sea64, -6.0, np.maximum(np.nan_to_num(grid, nan=-6.0), 0.6)).astype(np.float32)
        self.city: dict[tuple[int, int], np.ndarray] = {}

    def raw(self, e: np.ndarray, n: np.ndarray) -> np.ndarray:
        te, tn = e + twgeo.WORLD_ORIGIN[0], n + twgeo.WORLD_ORIGIN[1]
        out = self.rasters[0].sample(te, tn)
        for r in self.rasters[1:]:
            alt = r.sample(te, tn)
            out = np.where(np.isnan(out), alt, out)
        return out

    def region_at(self, e: np.ndarray, n: np.ndarray) -> np.ndarray:
        return ndimage.map_coordinates(self.h64, [np.asarray(n) / 64.0, np.asarray(e) / 64.0], order=1, mode="nearest")

    def add_city(self, chunks: set[tuple[int, int]]) -> None:
        ax = np.arange(65) * 16.0
        for cx, cy in chunks:
            ee, nn = np.meshgrid(cx * CITY + ax, cy * CITY + ax)
            reg = self.region_at(ee, nn)
            fine = self.raw(ee, nn)
            fine = np.where(np.isnan(fine) | ((reg < 0) & (fine < 1.0)), reg, np.maximum(fine, 0.6))
            # Ease into the coarse regional surface where no detailed neighbour follows.
            w = np.ones((65, 65))
            dist = {(-1, 0): ax[None, :], (1, 0): (1024 - ax)[None, :], (0, -1): ax[:, None], (0, 1): (1024 - ax)[:, None]}
            for (dx, dy), d in dist.items():
                if (cx + dx, cy + dy) not in chunks:
                    w = np.minimum(w, np.clip(d / 96.0, 0, 1))
            for dx in (-1, 1):
                for dy in (-1, 1):
                    if (cx + dx, cy + dy) not in chunks:
                        w = np.minimum(w, np.clip(np.hypot(dist[(dx, 0)], dist[(0, dy)]) / 96.0, 0, 1))
            self.city[(cx, cy)] = (reg + (fine - reg) * w).astype(np.float32)

    def ground(self, x_dm: int, y_dm: int) -> float:
        """Height of the baked surface (the one the game renders)."""
        e, n = x_dm * 0.1, y_dm * 0.1
        cx, cy = int(e // CITY), int(n // CITY)
        grid = self.city.get((cx, cy))
        if grid is not None:
            fx, fy, res = (e - cx * CITY) / 16.0, (n - cy * CITY) / 16.0, 65
        else:
            grid, fx, fy, res = self.h64, e / 64.0, n / 64.0, None
        h, w = grid.shape
        x0, y0 = min(max(int(fx), 0), w - 2), min(max(int(fy), 0), h - 2)
        tx, ty = min(max(fx - x0, 0.0), 1.0), min(max(fy - y0, 0.0), 1.0)
        _ = res
        a = grid[y0, x0] * (1 - tx) + grid[y0, x0 + 1] * tx
        b = grid[y0 + 1, x0] * (1 - tx) + grid[y0 + 1, x0 + 1] * tx
        return float(a * (1 - ty) + b * ty)


# -------------------------------------------------------------------------------------- land cover


def poly_px(points: list[tuple[int, int]], cell: float) -> np.ndarray:
    return np.rint(np.array(points, dtype=np.float64) * 0.1 / cell * 16 - 8).astype(np.int32)


def build_cover(osm: Osm, terrain: Terrain, city: set[tuple[int, int]], roads: list[dict]) -> np.ndarray:
    ny, nx = H_M // COVER_M, W_M // COVER_M
    h = terrain.h64[:-1, :-1]
    gy, gx = np.gradient(terrain.h64, 64.0)
    slope = np.hypot(gx, gy)[:-1, :-1]
    base = np.full(h.shape, OPEN, np.uint8)
    base[(slope < 0.035) & (h < 120)] = FARM
    base[(slope > 0.10) | (h > 250)] = FOREST
    base[(h > 3300) & (slope > 0.5)] = ROCK
    sea = terrain.sea64[:-1, :-1]
    flat = cv2.resize(((slope < 0.09) & ~sea).astype(np.uint8), (nx, ny), interpolation=cv2.INTER_NEAREST)
    cover = cv2.resize(base, (nx, ny), interpolation=cv2.INTER_NEAREST)
    sea16 = cv2.resize(sea.astype(np.uint8), (nx, ny), interpolation=cv2.INTER_NEAREST)
    del base

    # Settlement discs near roads; replaced by mapped land use wherever that exists.
    discs = np.zeros((ny, nx), np.uint8)
    radius = {"city": 2600, "town": 1300, "suburb": 1100, "quarter": 500, "neighbourhood": 350, "village": 380, "hamlet": 160}
    for nid, tags in osm.node_tags.items():
        r = radius.get(tags.get("place", ""))
        if r and nid in osm.pos:
            x, y = osm.pos[nid]
            cv2.circle(discs, (int(x * 0.1 / COVER_M), int(y * 0.1 / COVER_M)), max(1, r // COVER_M), 1, -1)
    near = np.zeros((ny, nx), np.uint8)
    for r in roads:
        if r["c"] in ("arterial", "secondary"):
            cv2.polylines(near, [poly_px(r["pts"], COVER_M)], False, 1, 22, cv2.LINE_8, 4)
    cover[(discs & near & flat) == 1] = URBAN
    del discs, near, flat

    def fill(rings: list[list[tuple[int, int]]], code: int) -> None:
        if rings:
            cv2.fillPoly(cover, [poly_px(r, COVER_M) for r in rings], code, cv2.LINE_8, 4)

    land = {
        "farmland": FARM, "orchard": FARM, "aquaculture": POND, "residential": URBAN, "commercial": URBAN, "retail": URBAN,
        "industrial": INDUSTRIAL, "forest": FOREST, "grass": PARK, "recreation_ground": PARK, "cemetery": PARK,
    }
    natural = {"beach": BEACH, "sand": BEACH, "bare_rock": ROCK, "wood": FOREST, "scrub": FOREST, "grassland": OPEN, "wetland": OPEN}
    layers: list[tuple[int, list, int]] = []
    for nodes, tags in osm.ways.values():
        if nodes[0] != nodes[-1]:
            continue
        code = land.get(tags.get("landuse", ""))
        rank = 0 if code in (FARM, POND) else 1
        if code is None:
            code, rank = natural.get(tags.get("natural", "")), 2
        if code is None and tags.get("leisure") in ("park", "garden", "golf_course", "pitch", "stadium", "track"):
            code, rank = PARK, 3
        if code is not None:
            layers.append((rank, nodes, code))
    for _, nodes, code in sorted(layers, key=lambda v: v[0]):
        ring = osm.line(nodes)
        if len(ring) >= 3:
            fill([ring], code)

    # Mapped buildings mark built-up land even where no land use polygon exists.
    built = np.zeros((ny, nx), np.uint8)
    for nodes, tags in osm.ways.values():
        if "building" in tags and nodes[0] in osm.pos:
            x, y = osm.pos[nodes[0]]
            built[min(max(int(y * 0.1 / COVER_M), 0), ny - 1), min(max(int(x * 0.1 / COVER_M), 0), nx - 1)] = 1
    built = cv2.dilate(built, np.ones((3, 3), np.uint8))
    cover[(built == 1) & np.isin(cover, (OPEN, FARM, FOREST))] = URBAN
    del built

    for nodes, tags in osm.ways.values():
        if tags.get("waterway") == "river":
            pts = osm.line(nodes)
            if len(pts) > 1:
                cv2.polylines(cover, [poly_px(pts, COVER_M)], False, WATER, 2, cv2.LINE_8, 4)
        elif (tags.get("natural") == "water" or tags.get("waterway") == "riverbank") and nodes[0] == nodes[-1]:
            fill([osm.line(nodes)], WATER)
    for members, tags in osm.rels.values():
        if tags.get("natural") == "water" or tags.get("waterway") == "riverbank":
            fill(osm.rings(members, ("outer", "inner", "")), WATER)
    cover[(sea16 == 1) & (cover != BEACH)] = SEA
    return cover


# ------------------------------------------------------------------------------------ roads & rail


def simplify(pts: list[tuple[int, int]], keep: set[tuple[int, int]], eps_dm: float) -> list[tuple[int, int]]:
    """Douglas-Peucker between vertices that must survive (junctions)."""
    cuts = [0] + [i for i in range(1, len(pts) - 1) if pts[i] in keep] + [len(pts) - 1]
    out = [pts[0]]
    for a, b in zip(cuts, cuts[1:]):
        if b - a > 1 and pts[a] != pts[b]:
            seg = cv2.approxPolyDP(np.array(pts[a : b + 1], dtype=np.int32).reshape(-1, 1, 2), eps_dm, False).reshape(-1, 2)
            out.extend((int(x), int(y)) for x, y in seg[1:])
        else:
            out.extend(pts[a + 1 : b + 1])
    return out


def densify(pts: list[tuple[int, int]], step_dm: float) -> list[tuple[int, int]]:
    out = [pts[0]]
    for a, b in zip(pts, pts[1:]):
        n = max(1, math.ceil(math.dist(a, b) / step_dm))
        out.extend((round(a[0] + (b[0] - a[0]) * i / n), round(a[1] + (b[1] - a[1]) * i / n)) for i in range(1, n + 1))
    return [p for i, p in enumerate(out) if i == 0 or p != out[i - 1]]


def number(tags: dict, key: str) -> float | None:
    m = re.match(r"\s*(\d+(?:\.\d+)?)", tags.get(key, ""))
    return float(m.group(1)) if m else None


def collect_lines(osm: Osm) -> tuple[list[dict], list[dict]]:
    roads, rails = [], []
    use: dict[tuple[int, int], int] = defaultdict(int)
    for wid in sorted(osm.ways):
        nodes, tags = osm.ways[wid]
        hw, rw = tags.get("highway"), tags.get("railway")
        if hw is None and rw is None:
            continue
        pts = osm.line(nodes)
        if len(pts) < 2:
            continue
        bridge = tags.get("bridge", "no") not in ("no", "") or tags.get("man_made") == "bridge"
        tunnel = tags.get("tunnel", "no") not in ("no", "building_passage", "")
        layer = number(tags, "layer") or 1.0
        flags = (BRIDGE if bridge and not tunnel else 0) | (TUNNEL if tunnel else 0)
        if hw is not None:
            link = hw.endswith("_link")
            spec = ROADS.get(hw.removesuffix("_link"))
            if spec is None or tags.get("area") == "yes" or tags.get("service") in ("parking_aisle", "driveway", "drive-through"):
                continue
            cls, per_dir, speed, lane_w, extra = spec
            oneway = tags.get("oneway") in ("yes", "1", "true", "-1") or hw == "motorway" or tags.get("junction") == "roundabout"
            if tags.get("oneway") == "-1":
                pts.reverse()
            lanes = number(tags, "lanes")
            if link:
                per_dir, speed, extra = 1, min(speed, 50), 1.4
            if lanes:
                lanes = int(min(max(lanes, 1), 10))
                fwd = int(min(number(tags, "lanes:forward") or (lanes if oneway else max(1, math.ceil(lanes / 2))), 10))
                back = 0 if oneway else max(1, lanes - fwd)
            else:
                fwd, back = per_dir, 0 if oneway else per_dir
            width = number(tags, "width")
            if not width or not 1.5 <= width <= 60:
                width = (fwd + back) * lane_w + extra
                if oneway and cls in ("residential", "service"):
                    width = max(width, 4.0)
            ref = (tags.get("ref") or "").split(";")[0].strip()
            if ref and hw.startswith("motorway") and re.fullmatch(r"\d+[甲乙]?", ref):
                ref = f"國道{ref}"
            flags |= (ONEWAY if oneway else 0) | (LINK if link else 0)
            if any(k.startswith(("busway", "lanes:bus", "bus:lanes")) for k in tags):
                flags |= BUS_LANE
            rec = {
                "id": wid, "c": cls, "name": name_of(tags), "ref": ref[:12], "l": [fwd, back], "w": round(width * 10),
                "s": int(min(max(number(tags, "maxspeed") or speed, 5), 110)), "f": flags, "pts": pts, "layer": layer,
                "grade": 0.045 if cls == "motorway" else 0.065,
            }
            roads.append(rec)
        else:
            kind = RAILS.get(rw)
            if kind is None or tags.get("service"):
                continue
            if tags.get("highspeed") == "yes" or "高鐵" in tags.get("name", "") or "高速鐵路" in tags.get("name", ""):
                kind = "high_speed"
            rec = {"id": wid, "k": kind, "name": name_of(tags), "f": flags, "pts": pts, "layer": layer, "grade": 0.03}
            rails.append(rec)
        for p in (pts[0], pts[-1]):
            use[p] += 2
        for p in pts[1:-1]:
            use[p] += 1
    keep = {p for p, c in use.items() if c > 1}
    for r in roads + rails:
        r["pts"] = simplify(r["pts"], keep, 5.0)
    roads = bridge_motorways(roads)
    for r in roads + rails:
        if r["f"] & (BRIDGE | TUNNEL):
            r["pts"] = densify(r["pts"], 240.0)
    return [r for r in roads if len(r["pts"]) > 1], [r for r in rails if len(r["pts"]) > 1]


def bridge_motorways(roads: list[dict]) -> list[dict]:
    """Lift motorways over the streets they cross at grade for want of a bridge tag.

    Only real crossings count: roads that share a vertex are connected, and parallel frontage roads never meet.
    The bridge reaches far enough on both sides for the ramps of `solve_elevations`.
    """
    cell = 500
    streets: dict[tuple[int, int], set] = defaultdict(set)
    spans = lambda a, b: ((x, y) for x in range(min(a[0], b[0]) // cell, max(a[0], b[0]) // cell + 1) for y in range(min(a[1], b[1]) // cell, max(a[1], b[1]) // cell + 1))
    for r in roads:
        if r["c"] != "motorway" and not r["f"] & (BRIDGE | TUNNEL | LINK):
            for a, b in zip(r["pts"], r["pts"][1:]):
                for c in spans(a, b):
                    streets[c].add((a, b))
    side = lambda a, b, p: (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    out, lifted = [], 0
    for r in roads:
        pts = r["pts"]
        if r["c"] != "motorway" or r["f"] & (BRIDGE | TUNNEL | LINK):
            out.append(r)
            continue
        at, hits = [0.0], []
        for a, b in zip(pts, pts[1:]):
            for q, t in sorted({s for c in spans(a, b) for s in streets.get(c, ())}):
                sq, st, sa, sb = side(a, b, q), side(a, b, t), side(q, t, a), side(q, t, b)
                if {a, b}.isdisjoint((q, t)) and sq * st < 0 and sa * sb < 0:
                    hits.append(at[-1] + math.dist(a, b) * sa / (sa - sb))
            at.append(at[-1] + math.dist(a, b))
        if not hits:
            out.append(r)
            continue
        lifted += len(hits)
        cuts: list[list[float]] = []
        for h in sorted(hits):
            lo, hi = max(h - 2000.0, 0.0), min(h + 2000.0, at[-1])
            if cuts and lo - cuts[-1][1] < 500.0:
                cuts[-1][1] = hi
            else:
                cuts.append([lo, hi])
        marks = [0.0] + [m for c in cuts for m in c] + [at[-1]]
        for k, (lo, hi) in enumerate(zip(marks, marks[1:])):
            part = [point_at(pts, at, lo)] + [p for p, d in zip(pts, at) if lo < d < hi] + [point_at(pts, at, hi)]
            part = [p for i, p in enumerate(part) if i == 0 or p != part[i - 1]]
            if len(part) > 1:
                out.append({**r, "pts": part, "f": r["f"] | (BRIDGE if k % 2 else 0), "layer": 1.0})
    log(f"{lifted} motorway crossings at grade bridged")
    return out


def point_at(pts: list[tuple[int, int]], at: list[float], d: float) -> tuple[int, int]:
    for a, b, da, db in zip(pts, pts[1:], at, at[1:]):
        if d <= db:
            t = (d - da) / max(db - da, 1e-6)
            return (round(a[0] + (b[0] - a[0]) * t), round(a[1] + (b[1] - a[1]) * t))
    return pts[-1]


def solve_elevations(lines: list[dict], terrain: Terrain) -> dict[tuple[int, int], float]:
    """Deck heights of bridges and tunnels: OSM has layers, not elevations, so ramps are estimated.

    Ends that meet ground-level ways are pinned to the terrain. In between, decks rise towards
    `2 + 6 * layer` meters clearance and tunnels sink, both limited by a maximum gradient, and never
    dip below (or above) the straight connection between their ends.
    """
    index: dict[tuple[int, int], int] = {}
    fixed: set[int] = set()
    edges: list[tuple[int, int, float, float]] = []
    layer: dict[int, float] = {}
    is_tunnel: dict[int, bool] = {}
    for r in lines:
        if r["f"] & (BRIDGE | TUNNEL):
            ids = [index.setdefault(p, len(index)) for p in r["pts"]]
            for a, b, p, q in zip(ids, ids[1:], r["pts"], r["pts"][1:]):
                edges.append((a, b, max(math.dist(p, q) * 0.1, 0.1), r["grade"]))
            for i in ids:
                layer[i] = max(layer.get(i, 0.0), min(abs(r["layer"]), 4.0))
                is_tunnel[i] = is_tunnel.get(i, True) and bool(r["f"] & TUNNEL)
    for r in lines:
        if not r["f"] & (BRIDGE | TUNNEL):
            fixed.update(index[p] for p in r["pts"] if p in index)
    n = len(index)
    if n == 0:
        return {}
    ground = np.array([terrain.ground(*p) for p in index])
    adj: list[list[tuple[int, float, float]]] = [[] for _ in range(n)]
    for a, b, d, g in edges:
        adj[a].append((b, d, g))
        adj[b].append((a, d, g))
    pinned = np.zeros(n, bool)
    pinned[list(fixed)] = True

    # Straight connection between pinned ends (weighted Laplace equation).
    e = np.array([(a, b, 1.0 / d) for a, b, d, _ in edges])
    ia, ib, w = e[:, 0].astype(int), e[:, 1].astype(int), e[:, 2]
    lap = sparse.coo_matrix((np.concatenate([-w, -w]), (np.concatenate([ia, ib]), np.concatenate([ib, ia]))), shape=(n, n)).tocsr()
    diag = -np.asarray(lap.sum(1)).ravel()
    soft = 1e-7
    clear = np.array([(-7.0 if is_tunnel[i] else 2.0 + 6.0 * layer[i]) for i in range(n)])
    a_mat = lap + sparse.diags(diag + soft + np.where(pinned, 1e7, 0.0))
    rhs = soft * (ground + clear) + np.where(pinned, 1e7 * ground, 0.0)
    lin = spsolve(a_mat.tocsc(), rhs)

    def reach(sign: float) -> np.ndarray:
        """Extreme height reachable from the pinned ends at the maximum gradient."""
        best = np.full(n, np.inf)
        heap = [(sign * ground[i], i) for i in fixed]
        for z, i in heap:
            best[i] = z
        heapq.heapify(heap)
        while heap:
            z, i = heapq.heappop(heap)
            if z > best[i]:
                continue
            for j, d, g in adj[i]:
                cand = z + d * g
                if cand < best[j]:
                    best[j] = cand
                    heapq.heappush(heap, (cand, j))
        return sign * best

    upper, lower = reach(1.0), reach(-1.0)
    target = ground + clear
    tun = np.array([is_tunnel[i] for i in range(n)])
    z = np.where(tun, np.minimum(lin, np.maximum(target, lower)), np.maximum(lin, np.minimum(target, upper)))
    z[pinned] = ground[pinned]
    norm = lap.copy()
    deg = np.maximum(diag, 1e-9)
    for _ in range(24):
        avg = -(norm @ z) / deg
        z = np.where(pinned, z, 0.5 * z + 0.5 * avg)
    return {p: float(z[i]) for p, i in index.items()}


# --------------------------------------------------------------------------------------- buildings


def hash01(v: int, salt: int = 0) -> float:
    x = (v * 0x9E3779B97F4A7C15 + salt * 0xD1B54A32D192ED03) & 0xFFFFFFFFFFFFFFFF
    x ^= x >> 31
    x = (x * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
    return ((x >> 40) & 0xFFFFFF) / float(1 << 24)


def building_info(oid: int, tags: dict, area: float) -> tuple[str, int]:
    kind, amenity = tags.get("building", "yes"), tags.get("amenity", "")
    if kind in ("train_station", "transportation", "station") or tags.get("railway") == "station" or tags.get("public_transport") == "station":
        usage = "transit_station"
    elif kind in ("university", "school", "college", "kindergarten", "dormitory") or amenity in ("school", "university", "college"):
        usage = "campus"
    elif kind in ("government", "public", "hospital", "temple", "church", "civic", "stadium", "museum", "fire_station") or amenity in (
        "townhall", "police", "hospital", "library", "place_of_worship", "fire_station"):
        usage = "civic"
    elif tags.get("shop") == "convenience":
        usage = "convenience_store"
    elif amenity in ("restaurant", "fast_food", "cafe"):
        usage = "restaurant"
    elif kind in ("commercial", "retail", "office", "hotel", "industrial", "warehouse", "supermarket") or "shop" in tags or "office" in tags or tags.get("tourism") == "hotel":
        usage = "commercial"
    else:
        usage = "residential"
    floors = number(tags, "building:levels")
    if not floors and (height := number(tags, "height")):
        floors = height / 3.3
    if not floors:
        r = hash01(oid)
        if kind in ("shed", "garage", "garages", "roof", "carport", "greenhouse", "industrial", "warehouse", "hangar", "kiosk", "hut"):
            floors = 1
        elif kind in ("house", "detached", "terrace", "farm") or area < 70:
            floors = 2 + int(r * 3)
        elif usage in ("campus", "civic"):
            floors = 2 + int(r * 4)
        elif usage == "commercial" and area > 500:
            floors = 6 + int(r * 9)
        elif kind == "apartments":
            floors = 5 + int(r * 8 if area > 400 else r * 3)
        else:
            floors = 3 + int(r * 3) if area < 400 else 4 + int(r * 8)
    return usage, int(min(max(round(floors), 1), 110))


def collect_buildings(osm: Osm) -> list[dict]:
    raw: list[tuple[int, dict, list]] = []
    in_relation: set[int] = set()
    for rid, (members, tags) in osm.rels.items():
        if "building" in tags:
            for ring in osm.rings(members, ("outer", "")):
                raw.append((rid, tags, ring))
            in_relation.update(m["ref"] for m in members if m["type"] == "way")
    for wid, (nodes, tags) in osm.ways.items():
        if tags.get("building", "no") != "no" and wid not in in_relation and nodes[0] == nodes[-1] and tags.get("location") != "underground":
            raw.append((wid, tags, osm.line(nodes)))
    out = []
    seen: set[int] = set()
    for oid, tags, ring in raw:
        if len(ring) < 4 or oid in seen:
            continue
        arr = np.array(ring[:-1] if ring[0] == ring[-1] else ring, dtype=np.int32)
        area = abs(cv2.contourArea(arr.astype(np.float32))) * 0.01
        if area < 14 or area > 90_000:
            continue
        for eps in (3.0, 6.0, 12.0, 25.0):
            poly = cv2.approxPolyDP(arr.reshape(-1, 1, 2), eps, True).reshape(-1, 2)
            if len(poly) <= 28:
                break
        if len(poly) < 3 or len(poly) > 60:
            continue
        # Simplified rings can touch themselves; repair by dropping one vertex, else use the hull.
        if check_polygon_simple(poly.tolist()):
            fixed = (np.delete(poly, i, 0) for i in range(len(poly)) if len(poly) > 3)
            poly = next((q for q in fixed if not check_polygon_simple(q.tolist())), None)
            if poly is None:
                poly = cv2.convexHull(arr.reshape(-1, 1, 2)).reshape(-1, 2)
                if check_polygon_simple(poly.tolist()):
                    continue
        seen.add(oid)
        usage, floors = building_info(oid, tags, area)
        c = poly.mean(0)
        shop = SHOPS.get(tags.get("shop", "")) or AMENITIES.get(tags.get("amenity", ""))
        out.append({"id": oid, "u": usage, "f": floors, "name": name_of(tags), "poly": poly, "c": (float(c[0]), float(c[1])), "s": []})
        if shop and usage in ("commercial", "restaurant", "convenience_store"):
            out[-1]["s"].append((shop, name_of(tags)))
    log(f"{len(out)} buildings")
    return out


def assign_shops(osm: Osm, buildings: list[dict]) -> None:
    cell = 600
    grid: dict[tuple[int, int], list[int]] = defaultdict(list)
    for i, b in enumerate(buildings):
        lo, hi = b["poly"].min(0) // cell, b["poly"].max(0) // cell
        for gx in range(int(lo[0]), int(hi[0]) + 1):
            for gy in range(int(lo[1]), int(hi[1]) + 1):
                grid[(gx, gy)].append(i)
    count = 0
    for nid in sorted(osm.node_tags):
        tags = osm.node_tags[nid]
        kind = SHOPS.get(tags.get("shop", "")) or AMENITIES.get(tags.get("amenity", "")) or ("other" if "shop" in tags else None)
        if tags.get("tourism") == "hotel":
            kind = "hotel"
        if kind is None or nid not in osm.pos:
            continue
        if kind == "restaurant" and re.search("早餐|豆漿|早點", tags.get("name", "")):
            kind = "breakfast"
        if kind in ("restaurant", "cafe") and re.search("茶|飲|50嵐|清心", tags.get("name", "")) and tags.get("amenity") != "restaurant":
            kind = "bubble_tea"
        p = osm.pos[nid]
        best = None
        for i in grid.get((p[0] // cell, p[1] // cell), ()):
            d = cv2.pointPolygonTest(buildings[i]["poly"].reshape(-1, 1, 2).astype(np.float32), (float(p[0]), float(p[1])), True)
            if d > -80 and (best is None or d > best[0]):
                best = (d, i)
        if best and len(buildings[best[1]]["s"]) < 6:
            b = buildings[best[1]]
            b["s"].append((kind, name_of(tags)))
            count += 1
            if b["u"] == "residential" and kind == "convenience" and len(b["poly"]) < 6:
                b["u"] = "residential"
    log(f"{count} shops placed in buildings")


def collect_pois(osm: Osm) -> list[tuple[str, str | None, tuple[int, int]]]:
    out = []
    for nid in sorted(osm.node_tags):
        tags, p = osm.node_tags[nid], osm.pos.get(nid)
        if p is None:
            continue
        kind = None
        if tags.get("highway") == "traffic_signals":
            kind = "traffic_signal"
        elif tags.get("highway") == "bus_stop":
            kind = "bus_stop"
        elif tags.get("amenity") == "bicycle_rental":
            kind = "bike_share"
        elif tags.get("railway") in ("station", "halt"):
            kind = "station"
        elif tags.get("railway") == "subway_entrance":
            kind = "station_exit"
        elif tags.get("natural") == "tree":
            kind = "tree"
        elif tags.get("tourism") in ("attraction", "museum", "viewpoint"):
            kind = "attraction"
        elif tags.get("place"):
            kind = "place"
        elif tags.get("natural") == "peak":
            kind = "peak"
        if kind is None:
            continue
        name = name_of(tags)
        if kind == "station_exit":
            name = name or (f"{tags['ref']} 號出口|Exit {tags['ref']}" if tags.get("ref") else None)
        if name is None and kind in ("station", "attraction", "place", "peak"):
            continue
        out.append((kind, name if kind not in ("traffic_signal", "tree") else None, p))
    return out


# ------------------------------------------------------------------------------------------ output


def delta(values) -> list[int]:
    out, prev = [], 0
    for v in values:
        out.append(int(v) - prev)
        prev = int(v)
    return out


def rle(cells: np.ndarray) -> list[int]:
    flat = cells.ravel()
    cut = np.flatnonzero(np.diff(flat)) + 1
    starts = np.concatenate([[0], cut])
    lengths = np.diff(np.concatenate([starts, [flat.size]]))
    out: list[int] = []
    for s, n in zip(starts.tolist(), lengths.tolist()):
        out += [int(flat[s]), int(n)]
    return out


def runs(pts: list[tuple[int, int]], box: tuple[int, int, int, int]) -> list[tuple[int, int]]:
    """Index ranges of consecutive segments touching the box. Vertices are never moved or added."""
    out, start = [], None
    for i, (a, b) in enumerate(zip(pts, pts[1:])):
        hit = min(a[0], b[0]) <= box[2] and max(a[0], b[0]) >= box[0] and min(a[1], b[1]) <= box[3] and max(a[1], b[1]) >= box[1]
        if hit and start is None:
            start = i
        elif not hit and start is not None:
            out.append((start, i))
            start = None
    if start is not None:
        out.append((start, len(pts) - 1))
    return out


def bucket(lines: list[dict], size_m: int) -> dict[tuple[int, int], list[int]]:
    s, m = size_m * 10, 400
    out: dict[tuple[int, int], list[int]] = defaultdict(list)
    for i, r in enumerate(lines):
        cells = set()
        for a, b in zip(r["pts"], r["pts"][1:]):
            for cx in range((min(a[0], b[0]) - m) // s, (max(a[0], b[0]) + m) // s + 1):
                for cy in range((min(a[1], b[1]) - m) // s, (max(a[1], b[1]) + m) // s + 1):
                    cells.add((cx, cy))
        for c in cells:
            out[c].append(i)
    return out


class Names:
    def __init__(self) -> None:
        self.index: dict[str, int] = {}

    def get(self, name: str | None) -> int | None:
        return None if not name else self.index.setdefault(name[:80], len(self.index))


def encode_points(pts: list[tuple[int, int]], ox: int, oy: int) -> list[int]:
    out, px, py = [], ox, oy
    for x, y in pts:
        out += [int(x - px), int(y - py)]
        px, py = x, y
    return out


def write_chunk(path: Path, level: str, chunk: tuple[int, int], heights: np.ndarray, cover: np.ndarray, roads, rails, buildings, pois, elev) -> int:
    size = REGION if level == "region" else CITY
    ox, oy = chunk[0] * size * 10, chunk[1] * size * 10
    box = (ox - 400, oy - 400, ox + size * 10 + 400, oy + size * 10 + 400)
    names = Names()
    doc = {
        "schema_version": VERSION, "level": level, "chunk": list(chunk),
        "terrain": {"resolution": heights.shape[0], "heights_dm": delta(np.rint(heights * 10).astype(int).ravel().tolist())},
        "cover": {"resolution": cover.shape[0], "rle": rle(cover)},
        "names": [], "roads": [], "rails": [], "buildings": [], "pois": [],
    }
    for r in roads:
        for a, b in runs(r["pts"], box):
            pts = r["pts"][a : b + 1]
            rec = {"c": r["c"], "l": r["l"], "w": r["w"], "s": r["s"], "f": r["f"], "p": encode_points(pts, ox, oy)}
            if (n := names.get(r["name"])) is not None:
                rec["n"] = n
            if r["ref"]:
                rec["r"] = r["ref"]
            if r["f"] & (BRIDGE | TUNNEL):
                rec["z"] = [round(elev[p] * 10) for p in pts]
            doc["roads"].append(rec)
    for r in rails:
        for a, b in runs(r["pts"], box):
            pts = r["pts"][a : b + 1]
            rec = {"k": r["k"], "f": r["f"], "p": encode_points(pts, ox, oy), "z": [round(r["zmap"][p] * 10) for p in pts]}
            if (n := names.get(r["name"])) is not None:
                rec["n"] = n
            doc["rails"].append(rec)
    for b in buildings:
        rec = {"i": b["id"], "u": b["u"], "f": b["f"], "p": encode_points([(int(x), int(y)) for x, y in b["poly"]], ox, oy)}
        if (n := names.get(b["name"])) is not None:
            rec["n"] = n
        if b["s"]:
            rec["s"] = [[k, names.get(nm)] for k, nm in b["s"]]
        doc["buildings"].append(rec)
    for kind, name, p in pois:
        rec = {"k": kind, "x": p[0] - ox, "y": p[1] - oy}
        if (n := names.get(name)) is not None:
            rec["n"] = n
        doc["pois"].append(rec)
    doc["names"] = list(names.index)
    text = json.dumps(doc, ensure_ascii=False, separators=(",", ":"))
    path.write_text(text, encoding="utf-8")
    return len(text.encode("utf-8"))


def rail_lines(rails: list[dict]) -> list[dict]:
    """Chain track ways into long directed lines for the train service."""
    out = []
    for kind in ("high_speed", "mainline", "metro", "light_rail", "narrow"):
        ways = [r for r in rails if r["k"] == kind]
        adj: dict[tuple[int, int], list[tuple[tuple[int, int], int]]] = defaultdict(list)
        zmap: dict[tuple[int, int], float] = {}
        used: set[tuple[int, int]] = set()
        for wi, r in enumerate(ways):
            zmap.update({p: r["zmap"][p] for p in r["pts"]})
            for a, b in zip(r["pts"], r["pts"][1:]):
                adj[a].append((b, wi))
                adj[b].append((a, wi))
        key = lambda a, b: (a, b) if a < b else (b, a)
        starts = sorted((p for p, v in adj.items() if len(v) == 1)) + sorted(adj)
        found = []
        for s in starts:
            line, names, prev = [s], defaultdict(int), None
            while True:
                cur = line[-1]
                best = None
                for q, wi in adj[cur]:
                    if key(cur, q) in used:
                        continue
                    d = math.dist(cur, q) or 1.0
                    turn = 0.0 if prev is None else ((cur[0] - prev[0]) * (q[0] - cur[0]) + (cur[1] - prev[1]) * (q[1] - cur[1])) / (d * (math.dist(prev, cur) or 1.0))
                    if prev is not None and turn < 0.6:
                        continue
                    if best is None or turn > best[0]:
                        best = (turn, q, wi)
                if best is None:
                    break
                used.add(key(cur, best[1]))
                names[ways[best[2]]["name"] or ""] += 1
                prev = cur
                line.append(best[1])
            length = sum(math.dist(a, b) for a, b in zip(line, line[1:])) * 0.1
            if length > (1500 if kind in ("light_rail", "narrow") else 3000):
                found.append({"kind": kind, "name": max(names, key=names.get).split("|")[0] or kind, "pts": line, "z": [zmap[p] for p in line]})
        # Pairs of tracks run in opposite directions: Taiwanese railways keep left, metros keep right.
        marks: dict[tuple[int, int], list[tuple[int, float, float]]] = defaultdict(list)
        samples = [densify(f["pts"], 400.0) for f in found]
        for i, pts in enumerate(samples):
            for p in pts:
                marks[(p[0] // 300, p[1] // 300)].append((i, p[0], p[1]))
        for i, pts in enumerate(samples):
            vote = 0
            for a, b in list(zip(pts, pts[1:]))[:: max(1, len(pts) // 60)]:
                dx, dy = b[0] - a[0], b[1] - a[1]
                for gx in (-1, 0, 1):
                    for gy in (-1, 0, 1):
                        for j, x, y in marks.get((a[0] // 300 + gx, a[1] // 300 + gy), ()):
                            if j != i and 15 < math.dist(a, (x, y)) < 280:
                                vote += 1 if dx * (y - a[1]) - dy * (x - a[0]) < 0 else -1
            keep_right = kind in ("metro", "light_rail")
            if (vote < 0) != keep_right and vote != 0:
                found[i]["pts"].reverse()
                found[i]["z"].reverse()
        out += found
    return out


def simplify3(pts: list[tuple[int, int]], z: list[float]) -> list[int]:
    p = np.array([(x * 0.1, y * 0.1, h * 4.0) for (x, y), h in zip(pts, z)])
    keep, stack = {0, len(p) - 1}, [(0, len(p) - 1)]
    while stack:
        a, b = stack.pop()
        if b - a < 2:
            continue
        d = p[b] - p[a]
        t = np.clip(((p[a + 1 : b] - p[a]) @ d) / max(d @ d, 1e-9), 0, 1)
        err = np.linalg.norm(p[a + 1 : b] - p[a] - t[:, None] * d, axis=1)
        i = int(err.argmax())
        if err[i] > 1.0:
            keep.add(a + 1 + i)
            stack += [(a, a + 1 + i), (a + 1 + i, b)]
    return sorted(keep)


def bake_transit(osm: Osm) -> dict:
    world = lambda p: [round(p[0] * 0.1, 1), round(p[1] * 0.1, 1)]
    lines: dict[str, dict] = {}
    buses = []
    for rid in sorted(osm.rels):
        members, tags = osm.rels[rid]
        route = tags.get("route")
        if route in ("subway", "light_rail", "monorail"):
            ref = tags.get("ref") or str(rid)
            stations, seen = [], set()
            for m in members:
                t = osm.node_tags.get(m["ref"], {}) if m["type"] == "node" else {}
                nm = (name_of(t) or "").split("|")[0]
                if nm and nm not in seen and m["ref"] in osm.pos:
                    seen.add(nm)
                    p = world(osm.pos[m["ref"]])
                    stations.append({"station_id": str(m["ref"]), "name": nm, "entrances": [{"id": f"{m['ref']}-0", "name": nm, "position": p}]})
            color = tags.get("colour", "")
            if len(stations) >= 2 and (ref not in lines or len(stations) > len(lines[ref]["stations"])):
                lines[ref] = {
                    "line_id": ref, "line_name": (name_of(tags) or ref).split("|")[0],
                    "color_hex": color if re.fullmatch(r"#[0-9a-fA-F]{6}", color) else "#808080",
                    "headway_peak_s": 240.0, "headway_offpeak_s": 420.0, "stations": stations,
                }
        elif route == "bus" and tags.get("ref"):
            pts: list[tuple[int, int]] = []
            stops = []
            for m in members:
                if m["type"] == "node" and m["ref"] in osm.pos:
                    nm = (name_of(osm.node_tags.get(m["ref"], {})) or "").split("|")[0]
                    if nm:
                        stops.append({"stop_id": str(m["ref"]), "name": nm, "position": world(osm.pos[m["ref"]]), "dwell_time_s": 18.0})
                elif m["type"] == "way" and m["ref"] in osm.ways and not m["role"].startswith(("platform", "stop")):
                    seg = osm.line(osm.ways[m["ref"]][0])
                    if len(seg) < 2:
                        continue
                    if pts:
                        d0, d1 = math.dist(pts[-1], seg[0]), math.dist(pts[-1], seg[-1])
                        if d1 < d0:
                            seg.reverse()
                        if min(d0, d1) > 500:
                            if len(pts) > 40:
                                break
                            pts = []
                    pts += seg
            if len(stops) >= 4 and len(pts) >= 10:
                poly = cv2.approxPolyDP(np.array(pts, np.int32).reshape(-1, 1, 2), 12.0, False).reshape(-1, 2)
                buses.append({
                    "route_id": str(rid), "route_name": tags["ref"], "operator": tags.get("operator") or tags.get("network") or "市區公車",
                    "direction": len(buses) % 2, "headway_peak_s": 720.0, "headway_offpeak_s": 1500.0,
                    "service_start_sec": 19800.0, "service_end_sec": 82800.0, "stops": stops, "polyline": [[round(p[0] * 0.1), round(p[1] * 0.1)] for p in poly.tolist()],
                })
    # A spread of routes per city keeps the simulation and the file small.
    per_city: dict[tuple[int, int], int] = defaultdict(int)
    chosen = []
    for b in sorted(buses, key=lambda b: (-len(b["stops"]), b["route_id"])):
        c = b["polyline"][len(b["polyline"]) // 2]
        cell = (int(c[0] // 30_000), int(c[1] // 30_000))
        if per_city[cell] < 12 and len(b["stops"]) <= 90:
            per_city[cell] += 1
            chosen.append(b)
    bikes = []
    for nid in sorted(osm.node_tags):
        tags = osm.node_tags[nid]
        if tags.get("amenity") == "bicycle_rental" and nid in osm.pos:
            cap = int(min(max(number(tags, "capacity") or 20, 1), 99))
            bikes.append({"station_id": str(nid), "name": (name_of(tags) or "公共自行車").split("|")[0], "position": world(osm.pos[nid]), "capacity": cap, "initial_bikes": cap // 2})
    return {"schema_version": VERSION, "region": "taiwan", "bus_routes": chosen, "mrt_lines": list(lines.values()), "youbike_stations": bikes}


def write_transit(osm: Osm, out: Path) -> None:
    doc = bake_transit(osm)
    n = {k: len(doc[k]) for k in ("bus_routes", "mrt_lines", "youbike_stations")}
    log(f"transit: {n['bus_routes']} bus routes, {n['mrt_lines']} metro lines, {n['youbike_stations']} bike stations")
    if not all(n.values()):
        raise SystemExit("[bake_taiwan] ERROR: empty transit data; fetch the bus_* and area_* extracts first (fetch_osm.py)")
    (out / "transit.json").write_text(json.dumps(doc, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")


def bake_overview(osm: Osm, terrain: Terrain) -> dict:
    step = 8
    smooth = cv2.blur(terrain.h64, (step - 1, step - 1))
    grid = smooth[::step, ::step]
    grid = np.where(terrain.sea64[::step, ::step], -6, np.maximum(np.rint(grid), 1)).astype(int)
    ny, nx = grid.shape
    # Four county samples per terrain sample and axis (128 m), so districts at a border get the right name.
    county = np.zeros(((ny - 1) * 4 + 1, (nx - 1) * 4 + 1), np.uint8)
    found = []
    for rid in sorted(osm.rels):
        members, tags = osm.rels[rid]
        if tags.get("boundary") == "administrative" and tags.get("admin_level") == "4":
            rings = osm.rings(members, ("outer", ""))
            if rings and (nm := name_of(tags)):
                area = sum(abs(cv2.contourArea(np.array(r, dtype=np.float32))) for r in rings)
                found.append((area, nm.split("|")[0], rings))
    # Largest first: Taipei and Chiayi City lie in holes of the county around them.
    found.sort(key=lambda f: -f[0])
    names = [f[1] for f in found]
    for code, (_, _, rings) in enumerate(found, 1):
        for r in rings:
            cv2.fillPoly(county, [np.rint(np.array(r) * 0.1 / 128 * 16).astype(np.int32)], code, cv2.LINE_8, 4)
    return {"schema_version": VERSION, "spacing_m": 512, "size": [nx, ny], "heights": delta(grid.ravel().tolist()), "counties": names, "county_rle": rle(county)}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--osm", type=Path, required=True)
    ap.add_argument("--dem", type=Path, help="DEM folder; needed unless --transit-only")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--transit-only", action="store_true", help="only rewrite transit.json")
    args = ap.parse_args()
    from fetch_osm import DETAIL_AREAS

    osm = Osm(args.osm)
    if args.transit_only:
        write_transit(osm, args.out)
        return 0
    terrain = Terrain(args.dem, [osm.line(nodes) for nodes, tags in osm.ways.values() if tags.get("natural") == "coastline"])
    log(f"terrain: max {terrain.h64.max():.0f} m, land {np.count_nonzero(~terrain.sea64) * 0.004096:.0f} km²")
    roads, rails = collect_lines(osm)
    log(f"{len(roads)} roads, {len(rails)} rail ways")

    buildings = collect_buildings(osm)
    have = {p.name.split(".")[0] for p in osm.files}
    boxes = []
    for name, (s, w, n, e) in DETAIL_AREAS.items():
        split = (args.osm / f"area_{name}.split").is_file()
        parts = {p.name for p in osm.files if p.name.startswith(f"area_{name}.")}
        whole = f"area_{name}.json.gz" in parts
        if f"area_{name}" in have and (whole or (split and all(any(q.startswith(f"area_{name}.{i}") for q in parts) for i in range(4)))):
            c = [twgeo.latlon_to_world(la, lo) for la, lo in ((s, w), (s, e), (n, w), (n, e))]
            # Latitude/longitude edges are slightly tilted on the TM2 grid; the margin closes the slit between
            # neighbouring areas.
            gap = 40.0
            boxes.append((max(c[0][0], c[2][0]) - gap, max(c[0][1], c[1][1]) - gap, min(c[1][0], c[3][0]) + gap, min(c[2][1], c[3][1]) + gap))
        else:
            log(f"no complete extract for {name}: baked at regional detail only")
    city: set[tuple[int, int]] = set()
    if boxes:
        lo = [int(min(b[i] for b in boxes) // CITY) for i in (0, 1)]
        hi = [int(max(b[i] for b in boxes) // CITY) for i in (2, 3)]
        offs = [(i + 0.5) * CITY / 5 for i in range(5)]
        arr = np.array(boxes)
        # A detailed chunk without a single street or building (summits, lakes, open sea) adds nothing.
        used = set(bucket(roads, CITY)) | {(int(b["c"][0] // (CITY * 10)), int(b["c"][1] // (CITY * 10))) for b in buildings}
        for cx in range(lo[0], hi[0] + 1):
            for cy in range(lo[1], hi[1] + 1):
                pts = [(cx * CITY + a, cy * CITY + b) for a in offs for b in offs]
                inside = sum(bool(((arr[:, 0] <= x) & (arr[:, 2] >= x) & (arr[:, 1] <= y) & (arr[:, 3] >= y)).any()) for x, y in pts)
                if inside >= 23 and (cx, cy) in used:
                    ee, nn = np.meshgrid(cx * CITY + np.arange(0, 1025, 64), cy * CITY + np.arange(0, 1025, 64))
                    if (terrain.region_at(ee, nn) > 0).any():
                        city.add((cx, cy))
    terrain.add_city(city)
    log(f"{len(city)} city chunks in {len(boxes)} detailed areas")

    elev = solve_elevations(roads + rails, terrain)
    for r in rails:
        r["zmap"] = {p: elev.get(p) if p in elev else terrain.ground(*p) + 0.3 for p in r["pts"]}
    log(f"{len(elev)} bridge/tunnel vertices solved")
    cover = build_cover(osm, terrain, city, roads)
    share = {n: int(c) for n, c in zip(*np.unique(cover, return_counts=True))}
    log(f"land cover cells: {share}")
    assign_shops(osm, buildings)
    pois = collect_pois(osm)

    for sub in ("region", "city"):
        (args.out / sub).mkdir(parents=True, exist_ok=True)
        for old in (args.out / sub).glob("*.chunk.json"):
            old.unlink()
    national = [r for r in roads if r["c"] in ("motorway", "arterial", "secondary")]
    by_region, rail_region = bucket(national, REGION), bucket(rails, REGION)
    poi_region: dict[tuple[int, int], list] = defaultdict(list)
    poi_city: dict[tuple[int, int], list] = defaultdict(list)
    for poi in pois:
        x, y = poi[2]
        poi_city[(x // (CITY * 10), y // (CITY * 10))].append(poi)
        if poi[0] in ("place", "peak", "station"):
            poi_region[(x // (REGION * 10), y // (REGION * 10))].append(poi)
    region_ids, total = [], 0
    for cx in range(W_M // REGION):
        for cy in range(H_M // REGION):
            grid = terrain.h64[cy * 64 : cy * 64 + 65, cx * 64 : cx * 64 + 65]
            if grid.max() <= 0:
                continue
            cells = cover[cy * 256 + 1 : cy * 256 + 256 : 2, cx * 256 + 1 : cx * 256 + 256 : 2]
            total += write_chunk(args.out / "region" / f"{cx}_{cy}.chunk.json", "region", (cx, cy), grid, cells,
                                 [national[i] for i in by_region.get((cx, cy), ())], [rails[i] for i in rail_region.get((cx, cy), ())], [], poi_region.get((cx, cy), []), elev)
            region_ids.append([cx, cy])
    log(f"{len(region_ids)} region chunks, {total / 1e6:.1f} MB")
    by_city, rail_city = bucket(roads, CITY), bucket(rails, CITY)
    b_city: dict[tuple[int, int], list] = defaultdict(list)
    for b in buildings:
        b_city[(int(b["c"][0] // (CITY * 10)), int(b["c"][1] // (CITY * 10)))].append(b)
    total = 0
    for cx, cy in sorted(city):
        cells = cover[cy * 64 : cy * 64 + 64, cx * 64 : cx * 64 + 64]
        total += write_chunk(args.out / "city" / f"{cx}_{cy}.chunk.json", "city", (cx, cy), terrain.city[(cx, cy)], cells,
                             [roads[i] for i in by_city.get((cx, cy), ())], [rails[i] for i in rail_city.get((cx, cy), ())], b_city.get((cx, cy), []), poi_city.get((cx, cy), []), elev)
    log(f"{len(city)} city chunks, {total / 1e6:.1f} MB")

    dump = lambda name, doc: (args.out / name).write_text(json.dumps(doc, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    dump("index.json", {"schema_version": VERSION, "attribution": ATTRIBUTION, "region": region_ids, "city": [list(c) for c in sorted(city)]})
    dump("overview.map.json", bake_overview(osm, terrain))
    write_transit(osm, args.out)
    lines = []
    for f in rail_lines(rails):
        idx = simplify3(f["pts"], f["z"])
        pts = [(round(f["pts"][i][0] / 10), round(f["pts"][i][1] / 10)) for i in idx]
        lines.append({"kind": f["kind"], "name": f["name"], "p": encode_points(pts, 0, 0), "z": delta([round(f["z"][i] * 10) for i in idx])})
    dump("rail_lines.json", {"schema_version": VERSION, "lines": lines})
    log(f"{len(lines)} train lines")
    return 0


if __name__ == "__main__":
    sys.exit(main())
