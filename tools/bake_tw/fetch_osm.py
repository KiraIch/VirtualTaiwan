#!/usr/bin/env python3
"""Download the raw OpenStreetMap extracts used by `bake_taiwan.py` (offline step, run by hand).

* Source: public Overpass API. Data (c) OpenStreetMap contributors, ODbL 1.0.
* One request at a time, a pause after each request, exponential back-off on 429/5xx,
  and every response is cached so a re-run only fetches what is missing.
* `--out` must be a dedicated directory outside the repository; run this file with `python3 -I`.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import gzip
import http.client
import json
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ENDPOINT = "https://overpass-api.de/api/interpreter"
USER_AGENT = "offline-map-baker/1.0"
PAUSE_S = 3.0

# name -> (south, west, north, east): areas that get full street + building detail.
DETAIL_AREAS: dict[str, tuple[float, float, float, float]] = {
    "taipei_sw": (25.000, 121.495, 25.030, 121.540),
    "taipei_se": (25.000, 121.540, 25.030, 121.582),
    "taipei_cw": (25.030, 121.495, 25.060, 121.540),
    "taipei_ce": (25.030, 121.540, 25.060, 121.582),
    "taipei_nw": (25.060, 121.495, 25.100, 121.540),
    "taipei_ne": (25.060, 121.540, 25.100, 121.582),
    "banqiao": (25.000, 121.448, 25.030, 121.495),
    "tamsui": (25.158, 121.425, 25.188, 121.458),
    "jiufen": (25.100, 121.836, 25.118, 121.858),
    "keelung": (25.118, 121.728, 25.146, 121.762),
    "taoyuan_airport": (25.060, 121.208, 25.096, 121.250),
    "taoyuan": (24.978, 121.295, 25.002, 121.325),
    "hsinchu": (24.792, 120.955, 24.818, 120.988),
    "taichung": (24.130, 120.632, 24.172, 120.692),
    "changhua": (24.068, 120.528, 24.090, 120.552),
    "sun_moon_lake": (23.840, 120.895, 23.880, 120.938),
    "chiayi": (23.458, 120.425, 23.502, 120.472),
    "alishan": (23.494, 120.784, 23.532, 120.826),
    "tainan_w": (22.980, 120.152, 23.008, 120.185),
    "tainan_e": (22.970, 120.175, 23.018, 120.230),
    "kaohsiung_s": (22.602, 120.262, 22.628, 120.322),
    "kaohsiung_n": (22.618, 120.252, 22.664, 120.332),
    "zuoying": (22.662, 120.270, 22.704, 120.322),
    "kenting": (21.926, 120.774, 21.968, 120.818),
    "eluanbi": (21.884, 120.830, 21.922, 120.870),
    "hualien": (23.966, 121.592, 24.000, 121.630),
    "taroko": (24.142, 121.590, 24.188, 121.642),
    "taitung": (22.732, 121.126, 22.778, 121.170),
    "yilan": (24.732, 121.732, 24.774, 121.778),
    "jiaoxi": (24.808, 121.750, 24.848, 121.792),
    "luodong": (24.658, 121.748, 24.698, 121.788),
    "magong": (23.548, 119.550, 23.588, 119.594),
}

# Contiguous metropolitan coverage, (south, west, north, east, rows, columns). Each region is cut into
# cells so that one request stays small; neighbouring regions share edges and do not overlap.
METRO_REGIONS: tuple[tuple[float, float, float, float, int, int], ...] = (
    (24.92, 121.36, 25.20, 121.66, 4, 4),  # Taipei and New Taipei
    (24.88, 121.12, 25.12, 121.36, 3, 3),  # Taoyuan, Zhongli, Linkou, airport
    (25.04, 121.66, 25.16, 121.80, 2, 2),  # Xizhi - Keelung corridor
    (24.06, 120.54, 24.32, 120.76, 4, 3),  # Taichung and Changhua
    (22.56, 120.24, 22.80, 120.42, 3, 3),  # Kaohsiung
    (22.92, 120.14, 23.08, 120.30, 2, 2),  # Tainan
    (24.62, 121.70, 24.86, 121.84, 3, 2),  # Yilan plain
)


def metro_cells() -> dict[str, tuple[float, float, float, float]]:
    """Cells of `METRO_REGIONS`, named after their south-west corner (no dots: they mark split parts)."""
    out = {}
    for s, w, n, e, rows, cols in METRO_REGIONS:
        for r in range(rows):
            for c in range(cols):
                box = tuple(round(v, 4) for v in (s + (n - s) * r / rows, w + (e - w) * c / cols, s + (n - s) * (r + 1) / rows, w + (e - w) * (c + 1) / cols))
                out[f"g{round(box[0] * 1000)}_{round(box[1] * 1000)}"] = box
    return out


DETAIL_AREAS.update(metro_cells())

# National layers are fetched in small cells so one dropped connection costs little.
CELL_DEG = 0.3


def national_cells() -> list[tuple[str, tuple[float, float, float, float]]]:
    cells = [("ph", (23.15, 119.28, 23.85, 119.75))]
    lat = 21.85
    row = 0
    while lat < 25.35 - 1e-9:
        # Western coast / eastern coast longitude limits, generous enough for every offshore island.
        west = 120.60 if lat < 22.1 else (120.25 if lat < 22.7 else (119.95 if lat < 23.9 else (120.25 if lat < 24.4 else 120.55)))
        east = 121.65 if lat < 23.0 else (121.75 if lat < 24.0 else 122.10)
        lon = west
        col = 0
        while lon < east - 1e-9:
            box = (round(lat, 4), round(lon, 4), round(min(lat + CELL_DEG, 25.35), 4), round(min(lon + CELL_DEG, east), 4))
            cells.append((f"{row:02d}{col:02d}", box))
            lon += CELL_DEG
            col += 1
        lat += CELL_DEG
        row += 1
    return cells


def bbox(b: tuple[float, float, float, float]) -> str:
    return f"({b[0]},{b[1]},{b[2]},{b[3]})"


def build_jobs() -> list[tuple[str, str]]:
    jobs: list[tuple[str, str]] = []
    island = (21.80, 119.25, 25.40, 122.15)
    for i, box in national_cells():
        jobs.append(
            (
                f"nat_roads_{i}",
                "[out:json][timeout:240][maxsize:900000000];"
                'way["highway"~"^(motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary)$"]'
                f"{bbox(box)};out body qt;>;out skel qt;",
            )
        )
    jobs.append(
        (
            "nat_rail",
            "[out:json][timeout:240];("
            f'way["railway"~"^(rail|subway|light_rail|narrow_gauge|monorail)$"]["service"!~"."]{bbox(island)};'
            f'relation["type"="route"]["route"~"^(subway|light_rail|monorail)$"]{bbox(island)};'
            f'node["railway"~"^(station|halt)$"]{bbox(island)};'
            ");out body qt;way._;>;out skel qt;",
        )
    )
    jobs.append(
        ("nat_coast", f'[out:json][timeout:240];way["natural"="coastline"]{bbox(island)};out body qt;>;out skel qt;')
    )
    for i, box in national_cells():
        jobs.append(
            (
                f"nat_water_{i}",
                "[out:json][timeout:240][maxsize:900000000];("
                f'way["natural"="water"]["water"!~"^(pond|pool|fountain|wastewater|basin)$"]{bbox(box)};'
                f'relation["natural"="water"]{bbox(box)};'
                f'way["waterway"="riverbank"]{bbox(box)};relation["waterway"="riverbank"]{bbox(box)};'
                f'way["waterway"="river"]{bbox(box)};'
                ");out body qt;>;out skel qt;",
            )
        )
        jobs.append(
            (
                f"nat_land_{i}",
                "[out:json][timeout:240][maxsize:900000000];("
                f'way["landuse"~"^(residential|commercial|retail|industrial|farmland|orchard|aquaculture)$"]{bbox(box)};'
                f'way["natural"~"^(beach|sand|bare_rock|wetland)$"]{bbox(box)};'
                ");out body qt;>;out skel qt;",
            )
        )
    jobs.append(
        (
            "nat_places",
            "[out:json][timeout:180];("
            f'node["place"~"^(city|town|village|suburb|quarter|neighbourhood|hamlet)$"]{bbox(island)};'
            f'node["natural"="peak"]["name"]["ele"]{bbox(island)};'
            ");out body qt;",
        )
    )
    jobs.append(
        (
            "nat_counties",
            f'[out:json][timeout:240];relation["boundary"="administrative"]["admin_level"="4"]{bbox(island)};out body qt;>;out skel qt;',
        )
    )
    for name, box in DETAIL_AREAS.items():
        b = bbox(box)
        jobs.append(
            (
                f"area_{name}",
                "[out:json][timeout:240][maxsize:900000000];("
                f'way["highway"]["highway"!~"^(footway|path|steps|corridor|construction|proposed|elevator|bridleway|track|platform)$"]["area"!="yes"]{b};'
                f'way["building"]{b};relation["building"]["type"="multipolygon"]{b};'
                f'way["leisure"~"^(park|garden|pitch|golf_course|stadium|track)$"]{b};'
                f'way["landuse"~"^(forest|grass|recreation_ground|cemetery|farmland)$"]{b};'
                f'way["natural"~"^(wood|scrub|grassland|beach|sand|water)$"]{b};'
                f'node["shop"]{b};node["amenity"~"^(restaurant|cafe|fast_food|bank|pharmacy|clinic|hospital|school|post_office|police|bicycle_rental|place_of_worship|fuel|bar|cinema|library|parking)$"]{b};'
                f'node["highway"~"^(traffic_signals|bus_stop)$"]{b};node["railway"~"^(station|subway_entrance)$"]{b};'
                f'node["tourism"~"^(attraction|museum|hotel|viewpoint)$"]{b};node["natural"="tree"]{b};'
                f'way["tourism"~"^(attraction|museum)$"]{b};'
                ");out body qt;>;out skel qt;",
            )
        )
    for name in ("taipei_cw", "taichung", "tainan_e", "kaohsiung_n", "hualien", "hsinchu", "keelung", "chiayi"):
        jobs.append(
            (
                f"bus_{name}",
                f'[out:json][timeout:240][maxsize:900000000];relation["type"="route"]["route"="bus"]["ref"]{bbox(DETAIL_AREAS[name])}->.r;'
                ".r out body qt;(way(r.r);node(r.r););out body qt;way(r.r);node(w);out skel qt;",
            )
        )
    return jobs


def fetch(query: str, tries: int) -> bytes:
    data = urllib.parse.urlencode({"data": query}).encode("utf-8")
    req = urllib.request.Request(ENDPOINT, data=data, headers={"User-Agent": USER_AGENT, "Accept-Encoding": "gzip"})
    delay = 5.0
    failures = unreachable = limited = 0
    while failures < tries:
        try:
            with urllib.request.urlopen(req, timeout=250) as resp:
                raw = resp.read()
                if resp.headers.get("Content-Encoding") == "gzip":
                    raw = gzip.decompress(raw)
                doc = json.loads(raw)
                if "remark" in doc:
                    raise RuntimeError(f"overpass remark: {doc['remark']}")
                return raw
        except urllib.error.HTTPError as exc:
            if exc.code not in (429, 502, 503, 504):
                raise
            # 429 means no free slot for this client: back off for longer than for a dropped connection,
            # and do not count it towards splitting the query (that would only add requests).
            delay = max(delay, 20.0)
            if exc.code == 429:
                limited += 1
                if limited > 20:
                    raise ConnectionError("rate limited for too long") from exc
            else:
                failures += 1
            print(f"  HTTP {exc.code}, waiting {delay:.0f}s", flush=True)
        except urllib.error.URLError as exc:
            # The server is unreachable: a smaller query would not help, so keep waiting for it.
            unreachable += 1
            if unreachable > 12:
                raise ConnectionError("server unreachable") from exc
            print(f"  {exc}, waiting {delay:.0f}s", flush=True)
        except (RuntimeError, OSError, EOFError, http.client.HTTPException, ValueError) as exc:
            failures += 1
            print(f"  {exc}, waiting {delay:.0f}s", flush=True)
        time.sleep(delay)
        delay = min(delay * 1.5, 90.0)
    raise TimeoutError("gave up after repeated failures")


def split_query(query: str) -> list[str]:
    """Quarter the (single) bounding box of a query; merging the answers gives the same objects."""
    boxes = set(re.findall(r"\(-?[\d.]+,-?[\d.]+,-?[\d.]+,-?[\d.]+\)", query))
    if len(boxes) != 1:
        raise ValueError("query must use exactly one bounding box")
    text = boxes.pop()
    s, w, n, e = (float(v) for v in text[1:-1].split(","))
    ym, xm = round((s + n) / 2, 5), round((w + e) / 2, 5)
    return [query.replace(text, bbox(b)) for b in ((s, w, ym, xm), (s, xm, ym, e), (ym, w, n, xm), (ym, xm, n, e))]


def fetch_job(out: Path, name: str, query: str, depth: int = 0) -> None:
    """Fetch one job; answers the connection cannot deliver in one piece are split into quarters."""
    done = out / f"{name}.json.gz"
    if done.is_file():
        return
    marker = out / f"{name}.split"
    if not marker.is_file():
        t0 = time.time()
        try:
            raw = fetch(query, 2 if depth < 3 else 6)
        except TimeoutError:
            if depth >= 3:
                raise
            marker.touch()
        else:
            tmp = out / f"{name}.part"
            tmp.write_bytes(gzip.compress(raw, 6))
            tmp.replace(done)
            print(f"[fetch_osm] {name}: {len(raw) / 1e6:.2f} MB raw, {done.stat().st_size / 1e6:.2f} MB gz, {time.time() - t0:.0f}s", flush=True)
            time.sleep(PAUSE_S)
            return
    for i, sub in enumerate(split_query(query)):
        fetch_job(out, f"{name}.{i}", sub, depth + 1)


PRIORITY = ("area_taipei_sw", "area_taipei_cw", "area_taipei_ce", "nat_rail", "nat_coast", "nat_places", "nat_counties", "nat_roads",
            "area_taichung", "area_kaohsiung_s", "area_tainan_w", "area_hualien", "area_taipei_se", "nat_water", "bus_taipei", "area_", "bus_", "nat_land")


def main() -> int:
    parser = argparse.ArgumentParser(description="Fetch raw OSM extracts for the Taiwan bake.")
    parser.add_argument("--out", type=Path, required=True, help="Dedicated download directory (outside the repo).")
    parser.add_argument("--only", default="", help="Only run jobs whose name starts with this prefix.")
    parser.add_argument("--workers", type=int, default=2, choices=(1, 2), help="Parallel requests (Overpass allows two per client).")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    rank = lambda name: next(i for i, prefix in enumerate(PRIORITY) if name.startswith(prefix))
    jobs = sorted((j for j in build_jobs() if j[0].startswith(args.only)), key=lambda j: rank(j[0]))

    def run(job: tuple[str, str]) -> str | None:
        try:
            fetch_job(args.out, *job)
        except (TimeoutError, ConnectionError) as exc:
            print(f"[fetch_osm] {job[0]}: {exc}", flush=True)
            return job[0]
        return None

    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        missing = [name for name in pool.map(run, jobs) if name]
    if missing:
        print(f"[fetch_osm] ERROR: still missing {', '.join(missing)}; run again to resume", file=sys.stderr)
        return 1
    total = sum(p.stat().st_size for p in args.out.glob("*.json.gz"))
    print(f"[fetch_osm] done, {total / 1e6:.1f} MB cached in {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
