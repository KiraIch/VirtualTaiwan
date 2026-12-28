#!/usr/bin/env python3
"""Offline GIS tile baking pipeline for Virtual Taiwan (台北公館～台大周邊).

Supports:
  --source mock : Deterministically synthesize a 6x6 (1536m x 1536m) Gongguan-NTU
                  dataset (terrain, road network with bus lanes & scooter boxes,
                  MRT/bus/YouBike transit, 120+ buildings, and street props).
  --source real : Parse downloaded OSM / NLSC DEM / TDX datasets from --input-dir
                  or fetch public Overpass OSM data over HTTPS.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import struct
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

SCHEMA_VERSION = "1.0"
TILE_SIZE_M = 256.0
GRID_SIZE = 10  # 10 x 10 = 2560 m x 2560 m (Greater South Taipei: 景美溪水岸 → 公館 → 台大 → 師大 → 大安森林公園)
TERRAIN_RES = 17

# SW corner of tile (0, 0) — Gongguan MRT sits at tile (2, 4) ~ (25.0149, 121.5342)
ORIGIN_SW_LAT = 25.0045
ORIGIN_SW_LON = 121.5278
METERS_PER_DEG_LAT = 110_770.0
METERS_PER_DEG_LON = 100_950.0  # cos(25.015 deg) * 111320

NS_ROADS: list[dict[str, Any]] = [
    {"name": "水源快速道路", "road_class": "arterial", "lanes_f": 2, "lanes_b": 2, "speed": 60.0, "bus": False, "box": False, "width": 20.0},
    {"name": "汀州路三段", "road_class": "secondary", "lanes_f": 2, "lanes_b": 2, "speed": 40.0, "bus": False, "box": True, "width": 16.0},
    {"name": "羅斯福路四段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": True, "box": True, "width": 28.0},
    {"name": "新生南路三段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": True, "box": True, "width": 26.0},
    {"name": "溫州街", "road_class": "residential", "lanes_f": 1, "lanes_b": 1, "speed": 30.0, "bus": False, "box": False, "width": 10.0},
    {"name": "舟山路東段", "road_class": "service", "lanes_f": 1, "lanes_b": 1, "speed": 25.0, "bus": False, "box": False, "width": 9.0},
    {"name": "復興南路二段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": True, "box": True, "width": 26.0},
    {"name": "和平東路三段巷道", "road_class": "residential", "lanes_f": 1, "lanes_b": 1, "speed": 30.0, "bus": False, "box": False, "width": 10.0},
    {"name": "基隆路三段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": True, "box": True, "width": 28.0},
    {"name": "辛亥路三段東側", "road_class": "secondary", "lanes_f": 2, "lanes_b": 2, "speed": 45.0, "bus": False, "box": True, "width": 18.0},
]

EW_ROADS: list[dict[str, Any]] = [
    {"name": "景美溪河濱自行車道", "road_class": "cycleway", "lanes_f": 1, "lanes_b": 1, "speed": 20.0, "bus": False, "box": False, "width": 8.0},
    {"name": "萬隆街", "road_class": "residential", "lanes_f": 1, "lanes_b": 1, "speed": 30.0, "bus": False, "box": False, "width": 10.0},
    {"name": "思源街", "road_class": "secondary", "lanes_f": 2, "lanes_b": 2, "speed": 40.0, "bus": False, "box": True, "width": 16.0},
    {"name": "公館夜市巷道", "road_class": "residential", "lanes_f": 1, "lanes_b": 1, "speed": 25.0, "bus": False, "box": False, "width": 9.0},
    {"name": "舟山路／公館廣場", "road_class": "secondary", "lanes_f": 2, "lanes_b": 2, "speed": 35.0, "bus": False, "box": True, "width": 14.0},
    {"name": "辛亥路二段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": False, "box": True, "width": 24.0},
    {"name": "台大椰林大道", "road_class": "secondary", "lanes_f": 1, "lanes_b": 1, "speed": 20.0, "bus": False, "box": False, "width": 16.0},
    {"name": "和平東路二段", "road_class": "arterial", "lanes_f": 3, "lanes_b": 3, "speed": 50.0, "bus": True, "box": True, "width": 24.0},
    {"name": "師大路／浦城街", "road_class": "secondary", "lanes_f": 1, "lanes_b": 1, "speed": 30.0, "bus": False, "box": True, "width": 12.0},
    {"name": "大安森林公園南側", "road_class": "secondary", "lanes_f": 2, "lanes_b": 2, "speed": 40.0, "bus": False, "box": True, "width": 18.0},
]


def _round_half_away(val: float) -> int:
    return int(math.floor(val + 0.5)) if val >= 0.0 else int(math.ceil(val - 0.5))


def compute_building_seed(osm_id: int, centroid_lat: float, centroid_lon: float) -> int:
    """Exact 64-bit FNV-1a seed matching `tw_core::contracts::compute_building_seed`."""
    fnv_offset = 0xCBF29CE484222325
    fnv_prime = 0x0100000001B3
    mask = 0xFFFFFFFFFFFFFFFF

    h = fnv_offset

    def feed(data: bytes) -> None:
        nonlocal h
        for b in data:
            h ^= b
            h = (h * fnv_prime) & mask

    lat_q = _round_half_away(centroid_lat * 1_000_000.0)
    lon_q = _round_half_away(centroid_lon * 1_000_000.0)

    feed(struct.pack("<Q", osm_id & mask))
    feed(struct.pack("<q", lat_q))
    feed(struct.pack("<q", lon_q))
    return h


def world_to_latlon(wx: float, wy: float) -> tuple[float, float]:
    lat = ORIGIN_SW_LAT + wy / METERS_PER_DEG_LAT
    lon = ORIGIN_SW_LON + wx / METERS_PER_DEG_LON
    return (round(lat, 7), round(lon, 7))


def elevation_m(wx: float, wy: float) -> float:
    """Continuous analytical Taipei basin / Gongguan-NTU elevation in meters."""
    base = 9.0
    ntu_rise = 2.8 * (max(0.0, wx - 420.0) / 1116.0) * (max(0.0, wy - 350.0) / 1186.0)
    dx_hill = (wx - 110.0) / 260.0
    dy_hill = (wy - 110.0) / 240.0
    hill = 9.5 * math.exp(-(dx_hill * dx_hill + dy_hill * dy_hill))
    ripple = 0.35 * math.sin(wx * 0.0085) * math.cos(wy * 0.0075)
    return round(base + ntu_rise + hill + ripple, 3)


def make_terrain(tx: int, ty: int) -> dict[str, Any]:
    heights: list[float] = []
    step = TILE_SIZE_M / (TERRAIN_RES - 1)
    for row in range(TERRAIN_RES):
        wy = ty * TILE_SIZE_M + row * step
        for col in range(TERRAIN_RES):
            wx = tx * TILE_SIZE_M + col * step
            heights.append(elevation_m(wx, wy))
    return {
        "resolution": TERRAIN_RES,
        "heights_m": heights,
        "min_elevation_m": min(heights),
        "max_elevation_m": max(heights),
        "heightmap_file": None,
    }


def make_rect_footprint(x0: float, y0: float, x1: float, y1: float) -> list[list[float]]:
    return [
        [round(x0, 2), round(y0, 2)],
        [round(x1, 2), round(y0, 2)],
        [round(x1, 2), round(y1, 2)],
        [round(x0, 2), round(y1, 2)],
    ]


def make_l_footprint(x0: float, y0: float, w: float, h: float, cut_w: float, cut_h: float) -> list[list[float]]:
    return [
        [round(x0, 2), round(y0, 2)],
        [round(x0 + w, 2), round(y0, 2)],
        [round(x0 + w, 2), round(y0 + h - cut_h, 2)],
        [round(x0 + w - cut_w, 2), round(y0 + h - cut_h, 2)],
        [round(x0 + w - cut_w, 2), round(y0 + h, 2)],
        [round(x0, 2), round(y0 + h, 2)],
    ]


def build_mock_tile(tx: int, ty: int) -> dict[str, Any]:
    origin_lat, origin_lon = world_to_latlon(tx * TILE_SIZE_M, ty * TILE_SIZE_M)
    terrain = make_terrain(tx, ty)

    roads: list[dict[str, Any]] = []
    connected_road_ids: list[str] = []

    ns = NS_ROADS[tx]
    ew = EW_ROADS[ty]

    def add_road(rid: str, spec: dict[str, Any], p0: list[float], p1: list[float]) -> None:
        roads.append(
            {
                "id": rid,
                "name": spec["name"],
                "road_class": spec["road_class"],
                "oneway": False,
                "lanes_forward": spec["lanes_f"],
                "lanes_backward": spec["lanes_b"],
                "speed_limit_kph": spec["speed"],
                "has_bus_lane": spec["bus"],
                "has_scooter_waiting_box": spec["box"],
                "width_m": spec["width"],
                "centerline": [p0, p1],
            }
        )
        connected_road_ids.append(rid)

    if tx > 0:
        add_road(f"ew_{tx}_{ty}_w", ew, [0.0, 128.0], [128.0, 128.0])
    if tx < GRID_SIZE - 1:
        add_road(f"ew_{tx}_{ty}_e", ew, [128.0, 128.0], [256.0, 128.0])
    if ty > 0:
        add_road(f"ns_{tx}_{ty}_s", ns, [128.0, 0.0], [128.0, 128.0])
    if ty < GRID_SIZE - 1:
        add_road(f"ns_{tx}_{ty}_n", ns, [128.0, 128.0], [128.0, 256.0])

    has_signal = ns["road_class"] in ("arterial", "secondary") or ew["road_class"] in ("arterial", "secondary")
    intersections = [
        {
            "id": f"isec_{tx}_{ty}",
            "position": [128.0, 128.0],
            "has_traffic_signal": has_signal,
            "signal_cycle_s": 120.0 if (ns["road_class"] == "arterial" and ew["road_class"] == "arterial") else (90.0 if has_signal else 0.0),
            "has_scooter_two_stage_box": ns["box"] or ew["box"],
            "connected_road_ids": connected_road_ids,
        }
    ]

    quadrants = [
        (28.0, 28.0, 74.0, 68.0, 0),    # SW
        (158.0, 28.0, 70.0, 68.0, 1),   # SE
        (28.0, 158.0, 74.0, 70.0, 2),   # NW
        (158.0, 158.0, 70.0, 70.0, 3),  # NE
    ]
    buildings: list[dict[str, Any]] = []
    for q_idx, (qx, qy, qw, qh, side_idx) in enumerate(quadrants):
        osm_id = 1_000_000 + tx * 1000 + ty * 10 + q_idx
        use_l_shape = (tx + ty + q_idx) % 3 == 0 and not (tx == 2 and ty in (1, 4, 7) and q_idx == 3)
        if use_l_shape:
            fp = make_l_footprint(qx, qy, qw, qh, round(qw * 0.36, 1), round(qh * 0.38, 1))
        else:
            fp = make_rect_footprint(qx, qy, qx + qw, qy + qh)

        cx = sum(p[0] for p in fp) / len(fp)
        cy = sum(p[1] for p in fp) / len(fp)
        c_lat, c_lon = world_to_latlon(tx * TILE_SIZE_M + cx, ty * TILE_SIZE_M + cy)
        seed = compute_building_seed(osm_id, c_lat, c_lon)

        name: str | None = None
        has_arcade = False
        if tx == 2 and ty == 4 and q_idx == 3:
            usage = "transit_station"
            name = "捷運公館站"
            floors = 2
            floor_h = 4.2
        elif tx == 2 and ty == 7 and q_idx == 3:
            usage = "transit_station"
            name = "捷運台電大樓站"
            floors = 2
            floor_h = 4.2
        elif tx == 2 and ty == 1 and q_idx == 3:
            usage = "transit_station"
            name = "捷運萬隆站"
            floors = 2
            floor_h = 4.0
        elif tx in (3, 4, 5) and ty == 9:
            usage = "civic"
            name = "大安森林公園涼亭"
            floors = 1
            floor_h = 3.8
        elif tx in (2, 3) and ty == 8:
            usage = "restaurant" if q_idx % 2 == 0 else "commercial"
            name = "師大夜市商圈" if q_idx == 0 else None
            has_arcade = True
            floors = 4 + (q_idx % 2)
            floor_h = 3.4
        elif 3 <= tx <= 7 and 4 <= ty <= 6:
            usage = "campus"
            name = f"台大館舍_{tx}_{ty}_{q_idx + 1}"
            floors = 3 + ((tx + ty + q_idx) % 4)
            floor_h = 3.8
        elif tx in (2, 3) and ty in (3, 4, 5):
            if q_idx == 0:
                usage = "convenience_store"
                name = "公館便利商店"
                floors = 5
            elif q_idx == 1:
                usage = "restaurant"
                name = "公館小吃店"
                floors = 4
            else:
                usage = "commercial" if q_idx == 2 else "residential"
                floors = 4 + ((tx + ty + q_idx) % 4)
            has_arcade = True
            floor_h = 3.4
        else:
            usage = "residential" if q_idx % 2 == 0 else "commercial"
            has_arcade = usage == "commercial"
            floors = 4 + ((tx * 3 + ty + q_idx) % 5)
            floor_h = 3.2

        enterable = (tx * 7 + ty * 13 + q_idx * 5) % 9 != 0 or usage in (
            "convenience_store",
            "restaurant",
            "transit_station",
        )

        buildings.append(
            {
                "osm_id": osm_id,
                "name": name,
                "centroid_lat": c_lat,
                "centroid_lon": c_lon,
                "footprint": fp,
                "floors": floors,
                "floor_height_m": floor_h,
                "usage": usage,
                "has_arcade": has_arcade,
                "arcade_depth_m": 3.6 if has_arcade else 0.0,
                "arcade_sides": [side_idx % len(fp)] if has_arcade else [],
                "enterable": enterable,
                "seed": seed,
            }
        )

    props: list[dict[str, Any]] = []

    def add_prop(suffix: str, asset_id: str, lx: float, ly: float, yaw: float = 0.0, scale: float = 1.0) -> None:
        wx = tx * TILE_SIZE_M + lx
        wy = ty * TILE_SIZE_M + ly
        props.append(
            {
                "uid": f"p_{tx}_{ty}_{suffix}",
                "asset_id": asset_id,
                "position": [round(lx, 2), elevation_m(wx, wy), round(ly, 2)],
                "yaw_rad": round(yaw, 4),
                "scale": [scale, scale, scale],
            }
        )

    if has_signal:
        add_prop("tl_ne", "tw_traffic_light", 142.0, 142.0, math.pi)
        add_prop("tl_sw", "tw_traffic_light", 114.0, 114.0, 0.0)

    add_prop("lamp_0", "tw_street_lamp", 110.0, 56.0, 0.0)
    add_prop("lamp_1", "tw_street_lamp", 146.0, 200.0, math.pi)
    add_prop("tree_0", "tw_street_tree", 104.0, 192.0, 0.0)
    add_prop("tree_1", "tw_street_tree", 152.0, 64.0, 0.7)
    add_prop("ubox_0", "tw_utility_box", 109.0, 96.0, 0.0)

    if ns["bus"]:
        add_prop("bus_sh", "tw_bus_shelter", 146.5, 92.0, math.pi * 0.5)
        add_prop("bus_pl", "tw_bus_stop_pole", 144.8, 96.0, math.pi * 0.5)

    if tx in (2, 3) and ty in (3, 4, 5, 8):
        add_prop("sign_0", "tw_vertical_signboard", 106.0, 72.0, 0.0)
        add_prop("scooter_0", "tw_scooter_125cc", 110.5, 168.0, 0.15)
        add_prop("scooter_1", "tw_scooter_125cc", 110.5, 171.2, 0.05)

    if tx == 2 and ty in (1, 4, 7):
        add_prop("mrt_exit2", "tw_mrt_entrance", 152.0, 152.0, 0.0)
        add_prop("yb_dock0", "tw_youbike_dock", 148.0, 164.0, math.pi * 0.5)
        add_prop("yb_dock1", "tw_youbike_dock", 149.2, 164.0, math.pi * 0.5)

    return {
        "schema_version": SCHEMA_VERSION,
        "tile_id": [tx, ty],
        "origin_lat": origin_lat,
        "origin_lon": origin_lon,
        "tile_size_m": TILE_SIZE_M,
        "terrain": terrain,
        "roads": roads,
        "intersections": intersections,
        "buildings": buildings,
        "props": props,
    }


def build_mock_transit() -> dict[str, Any]:
    roosevelt_x = 2 * TILE_SIZE_M + 128.0   # 640.0
    xinsheng_x = 3 * TILE_SIZE_M + 128.0    # 896.0
    fuxing_x = 6 * TILE_SIZE_M + 128.0      # 1664.0
    keelung_x = 8 * TILE_SIZE_M + 128.0     # 2176.0
    heping_y = 7 * TILE_SIZE_M + 128.0      # 1920.0

    bus_routes = [
        {
            "route_id": "236_f",
            "route_name": "236",
            "operator": "欣欣客運",
            "direction": 0,
            "headway_peak_s": 300.0,
            "headway_offpeak_s": 600.0,
            "service_start_sec": 19800.0,
            "service_end_sec": 82800.0,
            "stops": [
                {"stop_id": "s236_w", "name": "捷運萬隆站", "position": [roosevelt_x, 384.0], "dwell_time_s": 20.0},
                {"stop_id": "s236_0", "name": "水源市場", "position": [roosevelt_x, 896.0], "dwell_time_s": 20.0},
                {"stop_id": "s236_1", "name": "捷運公館站", "position": [roosevelt_x, 1152.0], "dwell_time_s": 25.0},
                {"stop_id": "s236_2", "name": "台大", "position": [roosevelt_x, 1408.0], "dwell_time_s": 25.0},
                {"stop_id": "s236_3", "name": "捷運台電大樓站", "position": [roosevelt_x, 1920.0], "dwell_time_s": 22.0},
            ],
            "polyline": [[roosevelt_x, 128.0], [roosevelt_x, 1152.0], [roosevelt_x, 2432.0]],
        },
        {
            "route_id": "251_f",
            "route_name": "251",
            "operator": "欣欣客運",
            "direction": 1,
            "headway_peak_s": 420.0,
            "headway_offpeak_s": 780.0,
            "service_start_sec": 20400.0,
            "service_end_sec": 81000.0,
            "stops": [
                {"stop_id": "s251_0", "name": "大安森林公園南側", "position": [xinsheng_x, 2432.0], "dwell_time_s": 20.0},
                {"stop_id": "s251_1", "name": "和平新生路口", "position": [xinsheng_x, heping_y], "dwell_time_s": 22.0},
                {"stop_id": "s251_2", "name": "台大正門", "position": [xinsheng_x, 1152.0], "dwell_time_s": 25.0},
            ],
            "polyline": [[xinsheng_x, 2432.0], [xinsheng_x, 1152.0], [xinsheng_x, 128.0]],
        },
        {
            "route_id": "606_f",
            "route_name": "606",
            "operator": "大都會客運",
            "direction": 0,
            "headway_peak_s": 360.0,
            "headway_offpeak_s": 660.0,
            "service_start_sec": 19800.0,
            "service_end_sec": 82800.0,
            "stops": [
                {"stop_id": "s606_0", "name": "公館", "position": [roosevelt_x, 1152.0], "dwell_time_s": 22.0},
                {"stop_id": "s606_1", "name": "新生南路口", "position": [xinsheng_x, 1408.0], "dwell_time_s": 20.0},
                {"stop_id": "s606_2", "name": "和平東路口", "position": [xinsheng_x, heping_y], "dwell_time_s": 20.0},
            ],
            "polyline": [[roosevelt_x, 640.0], [roosevelt_x, 1408.0], [xinsheng_x, 1408.0], [xinsheng_x, 2432.0]],
        },
        {
            "route_id": "74_f",
            "route_name": "74",
            "operator": "大都會客運",
            "direction": 0,
            "headway_peak_s": 480.0,
            "headway_offpeak_s": 900.0,
            "service_start_sec": 21600.0,
            "service_end_sec": 81600.0,
            "stops": [
                {"stop_id": "s74_0", "name": "長興基隆路口", "position": [keelung_x, 1152.0], "dwell_time_s": 20.0},
                {"stop_id": "s74_1", "name": "台大資訊大樓", "position": [keelung_x, 1408.0], "dwell_time_s": 20.0},
            ],
            "polyline": [[keelung_x, 128.0], [keelung_x, 2432.0]],
        },
        {
            "route_id": "heping_f",
            "route_name": "和平幹線",
            "operator": "大都會客運",
            "direction": 0,
            "headway_peak_s": 300.0,
            "headway_offpeak_s": 540.0,
            "service_start_sec": 19800.0,
            "service_end_sec": 82800.0,
            "stops": [
                {"stop_id": "sh_0", "name": "師大綜合大樓", "position": [roosevelt_x, heping_y], "dwell_time_s": 20.0},
                {"stop_id": "sh_1", "name": "和平復興路口", "position": [fuxing_x, heping_y], "dwell_time_s": 20.0},
                {"stop_id": "sh_2", "name": "和平基隆路口", "position": [keelung_x, heping_y], "dwell_time_s": 20.0},
            ],
            "polyline": [[128.0, heping_y], [fuxing_x, heping_y], [2432.0, heping_y]],
        },
        {
            "route_id": "fuxing_f",
            "route_name": "復興幹線",
            "operator": "大都會客運",
            "direction": 0,
            "headway_peak_s": 360.0,
            "headway_offpeak_s": 600.0,
            "service_start_sec": 19800.0,
            "service_end_sec": 82800.0,
            "stops": [
                {"stop_id": "sf_0", "name": "台大後門", "position": [fuxing_x, 1408.0], "dwell_time_s": 20.0},
                {"stop_id": "sf_1", "name": "科技大樓站", "position": [fuxing_x, heping_y], "dwell_time_s": 22.0},
            ],
            "polyline": [[fuxing_x, 896.0], [fuxing_x, 2432.0]],
        },
    ]

    mrt_lines = [
        {
            "line_id": "G",
            "line_name": "松山新店線",
            "color_hex": "#008659",
            "headway_peak_s": 240.0,
            "headway_offpeak_s": 420.0,
            "stations": [
                {
                    "station_id": "G06",
                    "name": "萬隆",
                    "entrances": [
                        {"id": "G06_exit1", "name": "1號出口", "position": [roosevelt_x + 22.0, 384.0]},
                    ],
                },
                {
                    "station_id": "G07",
                    "name": "公館",
                    "entrances": [
                        {"id": "G07_exit1", "name": "1號出口(水源市場)", "position": [roosevelt_x - 22.0, 1110.0]},
                        {"id": "G07_exit2", "name": "2號出口(銘傳國小)", "position": [roosevelt_x + 22.0, 1134.0]},
                        {"id": "G07_exit3", "name": "3號出口(台大)", "position": [roosevelt_x + 22.0, 1180.0]},
                        {"id": "G07_exit4", "name": "4號出口(三軍總醫院)", "position": [roosevelt_x - 22.0, 1180.0]},
                    ],
                },
                {
                    "station_id": "G08",
                    "name": "台電大樓",
                    "entrances": [
                        {"id": "G08_exit2", "name": "2號出口", "position": [roosevelt_x + 20.0, 1920.0]},
                    ],
                },
                {
                    "station_id": "G09",
                    "name": "古亭",
                    "entrances": [
                        {"id": "G09_exit3", "name": "3號出口", "position": [roosevelt_x + 20.0, 2400.0]},
                    ],
                },
            ],
        }
    ]

    youbike_stations = [
        {"station_id": "YB_G07_E2", "name": "捷運公館站(2號出口)", "position": [roosevelt_x + 28.0, 1138.0], "capacity": 48, "initial_bikes": 28},
        {"station_id": "YB_NTU_MAIN", "name": "台大正門", "position": [roosevelt_x + 140.0, 1158.0], "capacity": 40, "initial_bikes": 22},
        {"station_id": "YB_NTU_PALM", "name": "台大椰林大道", "position": [xinsheng_x + 120.0, 1652.0], "capacity": 36, "initial_bikes": 19},
        {"station_id": "YB_NIGHT_MKT", "name": "公館夜市", "position": [roosevelt_x - 32.0, 904.0], "capacity": 28, "initial_bikes": 15},
        {"station_id": "YB_SHIDA", "name": "師大夜市", "position": [roosevelt_x + 48.0, 2170.0], "capacity": 36, "initial_bikes": 20},
        {"station_id": "YB_DAAN_S", "name": "大安森林公園南側", "position": [xinsheng_x + 40.0, 2420.0], "capacity": 44, "initial_bikes": 26},
        {"station_id": "YB_TAIPOWER", "name": "捷運台電大樓站", "position": [roosevelt_x - 24.0, 1924.0], "capacity": 32, "initial_bikes": 18},
        {"station_id": "YB_WANLONG", "name": "捷運萬隆站", "position": [roosevelt_x + 26.0, 392.0], "capacity": 30, "initial_bikes": 16},
        {"station_id": "YB_RIVERSIDE", "name": "景美溪河濱公園", "position": [384.0, 140.0], "capacity": 24, "initial_bikes": 12},
        {"station_id": "YB_KEELUNG", "name": "基隆路辛亥路口", "position": [keelung_x - 20.0, 1404.0], "capacity": 32, "initial_bikes": 18},
    ]

    return {
        "schema_version": SCHEMA_VERSION,
        "region": "gongguan_ntu",
        "bus_routes": bus_routes,
        "mrt_lines": mrt_lines,
        "youbike_stations": youbike_stations,
    }


def build_overpass_query(south: float, west: float, north: float, east: float) -> str:
    return (
        f"[out:json][timeout:60];"
        f"("
        f'way["highway"]({south},{west},{north},{east});'
        f'way["building"]({south},{west},{north},{east});'
        f");out body;>;out skel qt;"
    )


def fetch_overpass_osm(south: float, west: float, north: float, east: float) -> dict[str, Any]:
    query = build_overpass_query(south, west, north, east)
    data = urllib.parse.urlencode({"data": query}).encode("utf-8")
    req = urllib.request.Request(
        "https://overpass-api.de/api/interpreter",
        data=data,
        headers={"User-Agent": "offline-map-baker/1.0"},
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))


def parse_osm_json(raw: dict[str, Any]) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    nodes: dict[int, tuple[float, float]] = {}
    roads: list[dict[str, Any]] = []
    buildings: list[dict[str, Any]] = []

    for el in raw.get("elements", []):
        if el.get("type") == "node":
            nodes[int(el["id"])] = (float(el["lat"]), float(el["lon"]))

    for el in raw.get("elements", []):
        if el.get("type") != "way":
            continue
        tags = el.get("tags", {})
        pts = [nodes[nid] for nid in el.get("nodes", []) if nid in nodes]
        if len(pts) < 2:
            continue

        if "highway" in tags:
            roads.append({"osm_id": int(el["id"]), "tags": tags, "latlons": pts})
        elif "building" in tags and len(pts) >= 4:
            buildings.append({"osm_id": int(el["id"]), "tags": tags, "latlons": pts[:-1] if pts[0] == pts[-1] else pts})

    return roads, buildings


def latlon_to_world(lat: float, lon: float) -> tuple[float, float]:
    wy = (lat - ORIGIN_SW_LAT) * METERS_PER_DEG_LAT
    wx = (lon - ORIGIN_SW_LON) * METERS_PER_DEG_LON
    return (wx, wy)


def osm_tags_to_usage(tags: dict[str, Any]) -> str:
    if tags.get("shop") == "convenience":
        return "convenience_store"
    if tags.get("amenity") in ("restaurant", "fast_food", "cafe"):
        return "restaurant"
    if tags.get("building") in ("university", "school", "college"):
        return "campus"
    if tags.get("railway") in ("station", "subway_entrance"):
        return "transit_station"
    if tags.get("building") in ("commercial", "retail", "office"):
        return "commercial"
    if tags.get("amenity") in ("civic", "townhall", "library", "hospital"):
        return "civic"
    return "residential"


def osm_highway_to_road_class(hw: str) -> str:
    if hw in ("trunk", "primary", "primary_link"):
        return "arterial"
    if hw in ("secondary", "tertiary", "secondary_link", "tertiary_link"):
        return "secondary"
    if hw in ("residential", "living_street", "unclassified"):
        return "residential"
    if hw in ("footway", "pedestrian", "path"):
        return "footway"
    if hw == "cycleway":
        return "cycleway"
    return "service"


def normalize_ccw(pts: list[list[float]]) -> list[list[float]] | None:
    if len(pts) < 3:
        return None
    area2 = 0.0
    for i in range(len(pts)):
        j = (i + 1) % len(pts)
        area2 += pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1]
    if abs(area2) * 0.5 <= 1.0:
        return None
    if area2 < 0.0:
        return list(reversed(pts))
    return pts


def bake_real(out_dir: Path, input_dir: Path | None) -> int:
    south = ORIGIN_SW_LAT
    west = ORIGIN_SW_LON
    north = ORIGIN_SW_LAT + (GRID_SIZE * TILE_SIZE_M) / METERS_PER_DEG_LAT
    east = ORIGIN_SW_LON + (GRID_SIZE * TILE_SIZE_M) / METERS_PER_DEG_LON

    if input_dir is not None:
        osm_path = input_dir / "osm.json"
        if not osm_path.is_file():
            print(f"[bake_tw] ERROR: missing {osm_path} for --source real", file=sys.stderr)
            return 1
        with osm_path.open("r", encoding="utf-8") as fh:
            raw_osm = json.load(fh)
    else:
        try:
            raw_osm = fetch_overpass_osm(south, west, north, east)
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as exc:
            print(
                f"[bake_tw] ERROR: failed to fetch real OSM data ({exc}). "
                "Provide --input-dir with osm.json (and optional dem.json/tdx_transit.json) "
                "or run with --source mock for offline synthesis.",
                file=sys.stderr,
            )
            return 1

    parsed_roads, parsed_buildings = parse_osm_json(raw_osm)
    if os.environ.get("TDX_CLIENT_ID") and os.environ.get("TDX_CLIENT_SECRET"):
        print("[bake_tw] TDX credentials detected; ready for live TDX transit export.")

    out_dir.mkdir(parents=True, exist_ok=True)
    tile_roads: dict[tuple[int, int], list[dict[str, Any]]] = {(tx, ty): [] for ty in range(GRID_SIZE) for tx in range(GRID_SIZE)}
    tile_buildings: dict[tuple[int, int], list[dict[str, Any]]] = {(tx, ty): [] for ty in range(GRID_SIZE) for tx in range(GRID_SIZE)}

    for r in parsed_roads:
        tags = r["tags"]
        world_pts = [latlon_to_world(lat, lon) for lat, lon in r["latlons"]]
        cx = sum(p[0] for p in world_pts) / len(world_pts)
        cy = sum(p[1] for p in world_pts) / len(world_pts)
        tx = int(math.floor(cx / TILE_SIZE_M))
        ty = int(math.floor(cy / TILE_SIZE_M))
        if not (0 <= tx < GRID_SIZE and 0 <= ty < GRID_SIZE):
            continue
        local_pts = [[round(p[0] - tx * TILE_SIZE_M, 2), round(p[1] - ty * TILE_SIZE_M, 2)] for p in world_pts]
        rclass = osm_highway_to_road_class(str(tags.get("highway", "service")))
        oneway = str(tags.get("oneway", "no")).lower() in ("yes", "true", "1")
        lanes = max(1, int(tags.get("lanes", 2)) if str(tags.get("lanes", "")).isdigit() else 2)
        lanes_f = lanes if oneway else max(1, lanes // 2)
        lanes_b = 0 if oneway else max(1, lanes - lanes_f)
        tile_roads[(tx, ty)].append(
            {
                "id": f"osm_r_{r['osm_id']}",
                "name": str(tags.get("name", "未命名道路")),
                "road_class": rclass,
                "oneway": oneway,
                "lanes_forward": lanes_f,
                "lanes_backward": lanes_b,
                "speed_limit_kph": 50.0 if rclass == "arterial" else (40.0 if rclass == "secondary" else 30.0),
                "has_bus_lane": str(tags.get("busway", "")).lower() in ("lane", "yes") or "羅斯福路" in str(tags.get("name", "")),
                "has_scooter_waiting_box": rclass in ("arterial", "secondary"),
                "width_m": 24.0 if rclass == "arterial" else (14.0 if rclass == "secondary" else 8.0),
                "centerline": local_pts,
            }
        )

    baked_b_count = 0
    for b in parsed_buildings:
        tags = b["tags"]
        world_pts = [latlon_to_world(lat, lon) for lat, lon in b["latlons"]]
        cx = sum(p[0] for p in world_pts) / len(world_pts)
        cy = sum(p[1] for p in world_pts) / len(world_pts)
        tx = int(math.floor(cx / TILE_SIZE_M))
        ty = int(math.floor(cy / TILE_SIZE_M))
        if not (0 <= tx < GRID_SIZE and 0 <= ty < GRID_SIZE):
            continue
        local_raw = [[round(p[0] - tx * TILE_SIZE_M, 2), round(p[1] - ty * TILE_SIZE_M, 2)] for p in world_pts]
        fp = normalize_ccw(local_raw)
        if fp is None:
            continue
        c_lat, c_lon = world_to_latlon(cx, cy)
        osm_id = int(b["osm_id"])
        levels_raw = str(tags.get("building:levels", "4"))
        floors = max(1, int(levels_raw)) if levels_raw.isdigit() else 4
        usage = osm_tags_to_usage(tags)
        has_arcade = usage in ("convenience_store", "restaurant", "commercial")
        tile_buildings[(tx, ty)].append(
            {
                "osm_id": osm_id,
                "name": tags.get("name"),
                "centroid_lat": c_lat,
                "centroid_lon": c_lon,
                "footprint": fp,
                "floors": floors,
                "floor_height_m": 3.4 if has_arcade else 3.2,
                "usage": usage,
                "has_arcade": has_arcade,
                "arcade_depth_m": 3.6 if has_arcade else 0.0,
                "arcade_sides": [0] if has_arcade else [],
                "enterable": (osm_id % 10) < 8 or usage in ("convenience_store", "restaurant", "transit_station"),
                "seed": compute_building_seed(osm_id, c_lat, c_lon),
            }
        )
        baked_b_count += 1

    tiles_written = 0
    for ty in range(GRID_SIZE):
        for tx in range(GRID_SIZE):
            roads = tile_roads[(tx, ty)]
            buildings = tile_buildings[(tx, ty)]
            if not roads and not buildings:
                continue
            origin_lat, origin_lon = world_to_latlon(tx * TILE_SIZE_M, ty * TILE_SIZE_M)
            intersections: list[dict[str, Any]] = []
            if roads:
                intersections.append(
                    {
                        "id": f"isec_real_{tx}_{ty}",
                        "position": roads[0]["centerline"][0],
                        "has_traffic_signal": any(r["road_class"] in ("arterial", "secondary") for r in roads),
                        "signal_cycle_s": 100.0,
                        "has_scooter_two_stage_box": any(r["has_scooter_waiting_box"] for r in roads),
                        "connected_road_ids": [r["id"] for r in roads],
                    }
                )
            tile = {
                "schema_version": SCHEMA_VERSION,
                "tile_id": [tx, ty],
                "origin_lat": origin_lat,
                "origin_lon": origin_lon,
                "tile_size_m": TILE_SIZE_M,
                "terrain": make_terrain(tx, ty),
                "roads": roads,
                "intersections": intersections,
                "buildings": buildings,
                "props": [],
            }
            with (out_dir / f"tile_{tx}_{ty}.json").open("w", encoding="utf-8") as fh:
                json.dump(tile, fh, ensure_ascii=False, indent=2)
            tiles_written += 1

    transit_src = input_dir / "tdx_transit.json" if input_dir is not None else None
    transit = json.loads(transit_src.read_text(encoding="utf-8")) if transit_src and transit_src.is_file() else build_mock_transit()
    with (out_dir / "transit.json").open("w", encoding="utf-8") as fh:
        json.dump(transit, fh, ensure_ascii=False, indent=2)

    print(
        f"[bake_tw] Real-mode baked {tiles_written} tiles "
        f"({len(parsed_roads)} OSM roads parsed, {baked_b_count} valid buildings) -> {out_dir}"
    )
    return 0


def bake_mock(out_dir: Path) -> int:
    out_dir.mkdir(parents=True, exist_ok=True)
    total_buildings = 0
    for ty in range(GRID_SIZE):
        for tx in range(GRID_SIZE):
            tile = build_mock_tile(tx, ty)
            total_buildings += len(tile["buildings"])
            tile_path = out_dir / f"tile_{tx}_{ty}.json"
            with tile_path.open("w", encoding="utf-8") as fh:
                json.dump(tile, fh, ensure_ascii=False, indent=2)

    transit = build_mock_transit()
    transit_path = out_dir / "transit.json"
    with transit_path.open("w", encoding="utf-8") as fh:
        json.dump(transit, fh, ensure_ascii=False, indent=2)

    print(
        f"[bake_tw] Baked {GRID_SIZE * GRID_SIZE} mock Gongguan-NTU tiles "
        f"({total_buildings} buildings) and transit.json -> {out_dir}"
    )
    return 0


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Bake Taiwan map data into 256m x 256m Virtual Taiwan tiles."
    )
    parser.add_argument(
        "--source",
        choices=("mock", "real"),
        default="mock",
        help="Data source mode: synthetic mock data or real OSM/DEM/TDX inputs.",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=Path("assets/baked_tiles"),
        help="Output directory for baked tile JSON artifacts.",
    )
    parser.add_argument(
        "--input-dir",
        type=Path,
        default=None,
        help="Optional directory containing raw osm.json, dem.json, and tdx_transit.json.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.source == "mock":
        return bake_mock(args.out)
    return bake_real(args.out, args.input_dir)


if __name__ == "__main__":
    sys.exit(main())
