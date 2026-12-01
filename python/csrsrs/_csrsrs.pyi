from collections.abc import Iterable
from pathlib import Path

import numpy as np
import numpy.typing as npt

from csrsrs.enums import CoordType, Reference, VerticalDatum

REQUIRED_GRIDS: list[str]

class ProjError(RuntimeError): ...

class CSRSTransformer:
    def __init__(
        self,
        *,
        s_ref_frame: Reference | str,
        s_coords: CoordType | str,
        s_epoch: float,
        s_vd: VerticalDatum | str | None = None,
        t_ref_frame: Reference | str,
        t_coords: CoordType | str | None = None,
        t_epoch: float | None = None,
        t_vd: VerticalDatum | str | None = None,
        epoch_shift_grid: str = "ca_nrc_NAD83v70VG.tif",
        network: bool = False,
    ) -> None: ...
    @property
    def pipeline(self) -> str: ...
    @property
    def s_ref_frame(self) -> str: ...
    @property
    def t_ref_frame(self) -> str: ...
    @property
    def s_coords(self) -> str: ...
    @property
    def t_coords(self) -> str: ...
    @property
    def s_epoch(self) -> float: ...
    @property
    def t_epoch(self) -> float: ...
    @property
    def s_vd(self) -> str: ...
    @property
    def t_vd(self) -> str: ...
    def __call__(
        self, coords: Iterable[tuple[float, float, float]]
    ) -> list[tuple[float, float, float]]: ...
    def transform_array(
        self, coords: npt.NDArray[np.float64]
    ) -> npt.NDArray[np.float64]: ...

def user_writable_directory() -> Path | None: ...
