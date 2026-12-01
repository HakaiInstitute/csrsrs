"""Utility functions: decimal-year conversion and grid file download."""

from __future__ import annotations

import logging
import shutil
import urllib.request
from datetime import date
from pathlib import Path

from csrsrs._csrsrs import REQUIRED_GRIDS, user_writable_directory

logger = logging.getLogger(__name__)

PROJ_CDN = "https://cdn.proj.org"


def date_to_decimal_year(d: date) -> float:
    """Convert a date object to a decimal year representation.

    Args:
        d (date): The date to convert.

    Returns:
        float: The decimal year representation of the input date.

    """
    year_part = d - date(d.year, 1, 1)
    year_length = date(d.year + 1, 1, 1) - date(d.year, 1, 1)
    return d.year + year_part / year_length


def sync_missing_grid_files(
    directory: str | Path | None = None, endpoint: str = PROJ_CDN
) -> list[Path]:
    """Download any missing NRCan grid files that csrsrs needs.

    Files go into PROJ's per-user data directory (the same place `projsync`
    and `pyproj sync` use), which PROJ always searches.

    Args:
        directory: Where to put the files. Defaults to PROJ's user data directory.
        endpoint: Base URL of the PROJ CDN.

    Returns:
        Paths of the files that were downloaded.

    """
    target = Path(directory) if directory else user_writable_directory()
    if target is None:
        msg = "Could not determine the PROJ user data directory"
        raise RuntimeError(msg)
    target.mkdir(parents=True, exist_ok=True)

    downloaded = []
    for name in REQUIRED_GRIDS:
        path = target / name
        if path.exists():
            continue
        logger.info("Downloading PROJ grid %s", name)
        tmp = path.with_suffix(".part")
        with urllib.request.urlopen(f"{endpoint}/{name}") as r, tmp.open("wb") as f:  # noqa: S310
            shutil.copyfileobj(r, f)
        tmp.replace(path)
        downloaded.append(path)
    return downloaded
