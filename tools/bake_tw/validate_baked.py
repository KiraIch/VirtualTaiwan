#!/usr/bin/env python3
"""Validate baked Virtual Taiwan tiles, transit data, and manifest against contracts/.

Uses `jsonschema` when installed and falls back to a strict built-in Draft 2020-12
subset validator (stdlib-only) so validation always works offline on Python 3.9+.
Also checks DEM finiteness, building polygon non-self-intersection, and prop asset IDs.
The island-wide map (assets/map) is checked as well when it is present.
"""

from __future__ import annotations

import argparse
import json
import math
import re
import sys
from pathlib import Path
from typing import Any

try:
    import jsonschema  # type: ignore[import-not-found]
except ImportError:
    jsonschema = None


def _is_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool)


def _validate_subset(instance: Any, schema: dict[str, Any], root: dict[str, Any], path: str = "$") -> list[str]:
    """Minimal Draft 2020-12 validator covering all keywords used in contracts/."""
    errors: list[str] = []

    if "$ref" in schema:
        ref = schema["$ref"]
        if ref.startswith("#/"):
            target: Any = root
            for part in ref[2:].split("/"):
                target = target[part]
            return _validate_subset(instance, target, root, path)

    if "oneOf" in schema:
        matches = 0
        for branch in schema["oneOf"]:
            if not _validate_subset(instance, branch, root, path):
                matches += 1
        if matches != 1:
            errors.append(f"{path}: expected exactly one matching oneOf branch, got {matches}")
        return errors

    if "const" in schema and instance != schema["const"]:
        errors.append(f"{path}: expected const {schema['const']!r}, got {instance!r}")
        return errors

    if "enum" in schema and instance not in schema["enum"]:
        errors.append(f"{path}: value {instance!r} not in enum {schema['enum']!r}")
        return errors

    expected_type = schema.get("type")
    if expected_type is not None:
        types = expected_type if isinstance(expected_type, list) else [expected_type]
        ok = False
        for t in types:
            if t == "object" and isinstance(instance, dict):
                ok = True
            elif t == "array" and isinstance(instance, list):
                ok = True
            elif t == "string" and isinstance(instance, str):
                ok = True
            elif t == "boolean" and isinstance(instance, bool):
                ok = True
            elif t == "integer" and isinstance(instance, int) and not isinstance(instance, bool):
                ok = True
            elif t == "number" and _is_number(instance):
                ok = True
            elif t == "null" and instance is None:
                ok = True
        if not ok:
            errors.append(f"{path}: expected type {expected_type}, got {type(instance).__name__}")
            return errors

    if isinstance(instance, dict):
        for req in schema.get("required", []):
            if req not in instance:
                errors.append(f"{path}: missing required field {req!r}")
        props = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            for key in instance:
                if key not in props:
                    errors.append(f"{path}: unexpected field {key!r}")
        elif isinstance(schema.get("additionalProperties"), dict):
            ap = schema["additionalProperties"]
            for key, val in instance.items():
                if key not in props:
                    errors.extend(_validate_subset(val, ap, root, f"{path}.{key}"))
        for key, sub in props.items():
            if key in instance:
                errors.extend(_validate_subset(instance[key], sub, root, f"{path}.{key}"))

    elif isinstance(instance, list):
        if "minItems" in schema and len(instance) < schema["minItems"]:
            errors.append(f"{path}: array length {len(instance)} < minItems {schema['minItems']}")
        if "maxItems" in schema and len(instance) > schema["maxItems"]:
            errors.append(f"{path}: array length {len(instance)} > maxItems {schema['maxItems']}")
        prefix_items = schema.get("prefixItems", [])
        for idx, sub in enumerate(prefix_items):
            if idx < len(instance):
                errors.extend(_validate_subset(instance[idx], sub, root, f"{path}[{idx}]"))
        if "items" in schema and isinstance(schema["items"], dict):
            for idx, item in enumerate(instance):
                errors.extend(_validate_subset(item, schema["items"], root, f"{path}[{idx}]"))

    elif isinstance(instance, str):
        if "minLength" in schema and len(instance) < schema["minLength"]:
            errors.append(f"{path}: string length {len(instance)} < minLength {schema['minLength']}")
        if "pattern" in schema and re.search(schema["pattern"], instance) is None:
            errors.append(f"{path}: string {instance!r} does not match pattern {schema['pattern']!r}")

    elif _is_number(instance):
        if not math.isfinite(float(instance)):
            errors.append(f"{path}: non-finite number {instance!r}")
        if "minimum" in schema and instance < schema["minimum"]:
            errors.append(f"{path}: value {instance} < minimum {schema['minimum']}")
        if "exclusiveMinimum" in schema and instance <= schema["exclusiveMinimum"]:
            errors.append(f"{path}: value {instance} <= exclusiveMinimum {schema['exclusiveMinimum']}")
        if "maximum" in schema and instance > schema["maximum"]:
            errors.append(f"{path}: value {instance} > maximum {schema['maximum']}")
        if "exclusiveMaximum" in schema and instance >= schema["exclusiveMaximum"]:
            errors.append(f"{path}: value {instance} >= exclusiveMaximum {schema['exclusiveMaximum']}")

    return errors


def validate_against_schema(data: Any, schema: dict[str, Any], label: str) -> list[str]:
    if jsonschema is not None:
        validator = jsonschema.Draft202012Validator(schema)
        return [f"{label}: {err.message}" for err in validator.iter_errors(data)]
    return [f"{label}: {msg}" for msg in _validate_subset(data, schema, schema)]


def _cross(ax: float, ay: float, bx: float, by: float, cx: float, cy: float) -> float:
    return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)


def _on_segment(ax: float, ay: float, bx: float, by: float, px: float, py: float, eps: float = 1e-9) -> bool:
    return min(ax, bx) - eps <= px <= max(ax, bx) + eps and min(ay, by) - eps <= py <= max(ay, by) + eps


def _segments_intersect(p1: list[float], p2: list[float], p3: list[float], p4: list[float]) -> bool:
    d1 = _cross(p3[0], p3[1], p4[0], p4[1], p1[0], p1[1])
    d2 = _cross(p3[0], p3[1], p4[0], p4[1], p2[0], p2[1])
    d3 = _cross(p1[0], p1[1], p2[0], p2[1], p3[0], p3[1])
    d4 = _cross(p1[0], p1[1], p2[0], p2[1], p4[0], p4[1])

    if ((d1 > 0 and d2 < 0) or (d1 < 0 and d2 > 0)) and ((d3 > 0 and d4 < 0) or (d3 < 0 and d4 > 0)):
        return True
    if abs(d1) <= 1e-9 and _on_segment(p3[0], p3[1], p4[0], p4[1], p1[0], p1[1]):
        return True
    if abs(d2) <= 1e-9 and _on_segment(p3[0], p3[1], p4[0], p4[1], p2[0], p2[1]):
        return True
    if abs(d3) <= 1e-9 and _on_segment(p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]):
        return True
    if abs(d4) <= 1e-9 and _on_segment(p1[0], p1[1], p2[0], p2[1], p4[0], p4[1]):
        return True
    return False


def check_polygon_simple(pts: list[list[float]]) -> str | None:
    n = len(pts)
    if n < 3:
        return f"fewer than 3 vertices ({n})"
    area2 = 0.0
    for i in range(n):
        j = (i + 1) % n
        area2 += pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1]
    if abs(area2) * 0.5 <= 1e-4:
        return "degenerate zero-area polygon"
    for i in range(n):
        i2 = (i + 1) % n
        for j in range(i + 1, n):
            j2 = (j + 1) % n
            if i == j or i2 == j or j2 == i:
                continue
            if _segments_intersect(pts[i], pts[i2], pts[j], pts[j2]):
                return f"self-intersection between edges ({i}-{i2}) and ({j}-{j2})"
    return None


def _load_json(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as fh:
        return json.load(fh)


def check_chunk(chunk: dict[str, Any], level: str, cid: list[int]) -> list[str]:
    """Rules the schema cannot express: lengths, index ranges and geometry."""
    out: list[str] = []
    if chunk["level"] != level or chunk["chunk"] != cid:
        out.append("level or id does not match the file name")
    res, cres = chunk["terrain"]["resolution"], chunk["cover"]["resolution"]
    if len(chunk["terrain"]["heights_dm"]) != res * res:
        out.append("terrain length is not resolution²")
    height = low = high = 0
    for d in chunk["terrain"]["heights_dm"]:
        height += d
        low, high = min(low, height), max(high, height)
    if low < -1000 or high > 40000:
        out.append(f"elevation range {low / 10}..{high / 10} m is implausible")
    rle = chunk["cover"]["rle"]
    if len(rle) % 2 or sum(rle[1::2]) != cres * cres or max(rle[::2]) > 10:
        out.append("land cover runs do not fill the grid")
    names = len(chunk["names"])
    for kind in ("roads", "rails", "buildings", "pois"):
        for i, item in enumerate(chunk[kind]):
            refs = [item.get("n")] + ([s[1] for s in item.get("s", [])] if kind == "buildings" else [])
            if any(r is not None and r >= names for r in refs):
                out.append(f"{kind}[{i}]: name index out of range")
            if len(item.get("p", ())) % 2:
                out.append(f"{kind}[{i}]: odd coordinate count")
            if kind in ("roads", "rails") and item.get("z") and len(item["z"]) != len(item["p"]) // 2:
                out.append(f"{kind}[{i}]: one elevation per vertex expected")
    for i, b in enumerate(chunk["buildings"]):
        x = y = 0
        pts: list[list[float]] = []
        for k in range(0, len(b["p"]), 2):
            x, y = x + b["p"][k], y + b["p"][k + 1]
            pts.append([float(x), float(y)])
        err = check_polygon_simple(pts)
        if err is not None:
            out.append(f"buildings[{i}] (osm {b['i']}): {err}")
    return out


def validate_map(map_dir: Path, contracts: Path) -> tuple[list[str], str]:
    errors: list[str] = []
    chunk_schema = _load_json(contracts / "map_chunk_v1.schema.json")
    docs_schema = _load_json(contracts / "map_docs_v1.schema.json")
    for name, part in (("index.json", "index"), ("overview.map.json", "overview"), ("rail_lines.json", "rail_lines")):
        doc = _load_json(map_dir / name)
        errors.extend(validate_against_schema(doc, docs_schema["$defs"][part], str(map_dir / name)))
        if part == "overview" and len(doc["heights"]) != doc["size"][0] * doc["size"][1]:
            errors.append(f"{map_dir / name}: heights do not match size")
    transit = _load_json(map_dir / "transit.json")
    errors.extend(validate_against_schema(transit, _load_json(contracts / "transit_v1.schema.json"), str(map_dir / "transit.json")))
    index = _load_json(map_dir / "index.json")
    counts = {"roads": 0, "buildings": 0}
    for level in ("region", "city"):
        on_disk = {p.name for p in (map_dir / level).glob("*.chunk.json")}
        listed = {f"{cx}_{cy}.chunk.json": [cx, cy] for cx, cy in index[level]}
        for name in sorted(on_disk ^ set(listed)):
            errors.append(f"{map_dir / level / name}: index.json and the directory disagree")
        for name in sorted(on_disk & set(listed)):
            path = map_dir / level / name
            chunk = _load_json(path)
            schema_errors = validate_against_schema(chunk, chunk_schema, str(path))
            errors.extend(schema_errors)
            if not schema_errors:
                errors.extend(f"{path}: {e}" for e in check_chunk(chunk, level, listed[name]))
                for key in counts:
                    counts[key] += len(chunk[key])
    summary = f"{len(index['region'])} region + {len(index['city'])} city map chunks, {counts['roads']} road pieces, {counts['buildings']} buildings"
    return errors, summary


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Validate baked JSON files against Virtual Taiwan JSON Schemas."
    )
    parser.add_argument("--contracts", type=Path, default=Path("contracts"))
    parser.add_argument("--baked-dir", type=Path, default=Path("assets/baked_tiles"))
    parser.add_argument("--map-dir", type=Path, default=Path("assets/map"))
    parser.add_argument("--manifest", type=Path, default=Path("assets/manifest.json"))
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    errors: list[str] = []

    try:
        tile_schema = _load_json(args.contracts / "tile_v1.schema.json")
        transit_schema = _load_json(args.contracts / "transit_v1.schema.json")
        manifest_schema = _load_json(args.contracts / "manifest_v1.schema.json")
    except (OSError, json.JSONDecodeError) as exc:
        print(f"[validate_baked] ERROR loading schemas: {exc}", file=sys.stderr)
        return 1

    try:
        manifest = _load_json(args.manifest)
    except (OSError, json.JSONDecodeError) as exc:
        print(f"[validate_baked] ERROR loading manifest {args.manifest}: {exc}", file=sys.stderr)
        return 1
    errors.extend(validate_against_schema(manifest, manifest_schema, str(args.manifest)))
    valid_asset_ids = {entry["id"] for entry in manifest.get("assets", []) if isinstance(entry, dict) and "id" in entry}

    transit_path = args.baked_dir / "transit.json"
    if transit_path.is_file():
        transit = _load_json(transit_path)
        errors.extend(validate_against_schema(transit, transit_schema, str(transit_path)))
    else:
        errors.append(f"missing transit file: {transit_path}")

    tile_paths = sorted(args.baked_dir.glob("tile_*.json"))
    if not tile_paths:
        errors.append(f"no baked tile_*.json files found in {args.baked_dir}")

    total_buildings = 0
    total_props = 0
    for tp in tile_paths:
        tile = _load_json(tp)
        errors.extend(validate_against_schema(tile, tile_schema, str(tp)))

        terrain = tile.get("terrain", {})
        res = terrain.get("resolution", 0)
        heights = terrain.get("heights_m", [])
        if len(heights) != res * res:
            errors.append(f"{tp}: terrain.heights_m length {len(heights)} != {res}*{res}")
        if heights:
            if not all(_is_number(h) and math.isfinite(float(h)) for h in heights):
                errors.append(f"{tp}: terrain contains NaN/Inf elevation")
            else:
                if terrain.get("min_elevation_m", 0) > min(heights) + 1e-4:
                    errors.append(f"{tp}: min_elevation_m exceeds actual min height")
                if terrain.get("max_elevation_m", 0) < max(heights) - 1e-4:
                    errors.append(f"{tp}: max_elevation_m below actual max height")

        for idx, b in enumerate(tile.get("buildings", [])):
            total_buildings += 1
            poly_err = check_polygon_simple(b.get("footprint", []))
            if poly_err is not None:
                errors.append(f"{tp}: building[{idx}] (osm_id={b.get('osm_id')}) invalid polygon: {poly_err}")

        for idx, prop in enumerate(tile.get("props", [])):
            total_props += 1
            aid = prop.get("asset_id")
            if aid not in valid_asset_ids:
                errors.append(f"{tp}: props[{idx}] references unknown asset_id {aid!r}")

    map_summary = "no assets/map"
    if args.map_dir.is_dir():
        map_errors, map_summary = validate_map(args.map_dir, args.contracts)
        errors.extend(map_errors)

    if errors:
        for err in errors[:30]:
            print(f"[validate_baked] ERROR: {err}", file=sys.stderr)
        if len(errors) > 30:
            print(f"[validate_baked] ... and {len(errors) - 30} more errors", file=sys.stderr)
        return 1

    mode = "jsonschema" if jsonschema is not None else "stdlib-draft2020-12"
    print(
        f"[validate_baked] OK ({mode}): {len(tile_paths)} tiles, "
        f"{total_buildings} buildings (0 self-intersections), {total_props} props, "
        f"transit.json, and manifest.json passed all checks."
    )
    print(f"[validate_baked] OK: {map_summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
