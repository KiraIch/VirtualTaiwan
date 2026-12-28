"""TWD97 / TM2 zone 121 projection, mirroring `crates/tw_core/src/geo.rs` (Krueger series)."""

from __future__ import annotations

import numpy as np

A = 6_378_137.0
F = 1.0 / 298.257_222_101
K0 = 0.9999
FALSE_EASTING = 250_000.0
LON0 = np.radians(121.0)

# World origin of the game (south-west corner of tile 0,0) in TM2 meters.
WORLD_ORIGIN = (76_800.0, 2_411_520.0)

_N = F / (2.0 - F)
_AA = A / (1.0 + _N) * (1.0 + _N**2 / 4.0 + _N**4 / 64.0)
_ALPHA = (
    _N / 2.0 - 2.0 * _N**2 / 3.0 + 5.0 * _N**3 / 16.0,
    13.0 * _N**2 / 48.0 - 3.0 * _N**3 / 5.0,
    61.0 * _N**3 / 240.0,
)


def latlon_to_tm2(lat, lon):
    """Degrees to (easting, northing); accepts scalars or arrays."""
    phi = np.radians(np.asarray(lat, dtype=np.float64))
    lam = np.radians(np.asarray(lon, dtype=np.float64)) - LON0
    e = 2.0 * np.sqrt(_N) / (1.0 + _N)
    t = np.sinh(np.arctanh(np.sin(phi)) - e * np.arctanh(e * np.sin(phi)))
    xi = np.arctan2(t, np.cos(lam))
    eta = np.arctanh(np.sin(lam) / np.sqrt(1.0 + t * t))
    x, y = eta.copy() if hasattr(eta, "copy") else eta, xi.copy() if hasattr(xi, "copy") else xi
    for j, a in enumerate(_ALPHA, start=1):
        x = x + a * np.cos(2 * j * xi) * np.sinh(2 * j * eta)
        y = y + a * np.sin(2 * j * xi) * np.cosh(2 * j * eta)
    return FALSE_EASTING + K0 * _AA * x, K0 * _AA * y


def latlon_to_world(lat, lon):
    e, n = latlon_to_tm2(lat, lon)
    return e - WORLD_ORIGIN[0], n - WORLD_ORIGIN[1]
