# CSRSRS

[![tests](https://github.com/HakaiInstitute/csrsrs/actions/workflows/tests.yml/badge.svg)](https://github.com/HakaiInstitute/csrsrs/actions/workflows/tests.yml)

*ITRF/NAD83(CSRS) coordinate transforms in Rust and Python, built on PROJ.*

CSRSRS transforms coordinates between ITRF realizations (ITRF88–ITRF2020, and
WGS84) and NAD83(CSRS). It also handles epoch shifts and conversions between GRS80
ellipsoidal heights and orthometric heights in CGG2013, CGG2013a and HT2_2010v70.

Results are checked against official Natural Resources Canada tools:
[TRX](https://webapp.csrs-scrs.nrcan-rncan.gc.ca/geod/tools-outils/trx.php) and
[GPS-H](https://webapp.csrs-scrs.nrcan-rncan.gc.ca/geod/tools-outils/gpsh.php).

> **Renamed from `csrspy`.** This is the Rust rewrite of
> [csrspy](https://github.com/HakaiInstitute/csrspy). The Python API is unchanged
> apart from the import name: replace `from csrspy import ...` with
> `from csrsrs import ...`.

If you want to transform LAS/LAZ files, see
[LAS-TRX](https://github.com/HakaiInstitute/LAS-TRX).

The project contains:

| Path                  | What                                                       |
|-----------------------|------------------------------------------------------------|
| `crates/csrsrs`       | Rust library (the transformation engine)                   |
| `crates/csrsrs-cli`   | `csrsrs` command-line tool                                 |
| `crates/ras-trx`      | `ras-trx` command-line tool for GeoTIFF orthomosaics and DEMs |
| `crates/csrsrs-py`    | PyO3 bindings, published to PyPI as `csrsrs`               |
| `python/csrsrs`       | Python package (enums, utils, type stubs)                  |
| `tests/fixtures`      | TRX/GPS-H reference cases shared by the Rust and Python tests |

## Grid files

Transformations need NRCan grid files. PROJ must be able to find them:

```bash
scripts/fetch-grids.sh                 # into PROJ's per-user data directory
# or: projsync --area-of-use Canada
# or, from Python: csrsrs.utils.sync_missing_grid_files()
```

You can also let PROJ download grid data on demand by passing `network=True`
(Python), `--network` (CLI), or `.network(true)` (Rust).

## Python

```bash
pip install csrsrs
```

```python
from csrsrs import CSRSTransformer
from csrsrs.enums import CoordType, Reference, VerticalDatum

transformer = CSRSTransformer(
    s_ref_frame=Reference.ITRF14, t_ref_frame=Reference.NAD83CSRS,
    s_coords=CoordType.GEOG, t_coords=CoordType.UTM10,
    s_epoch=2023.58, t_epoch=2002.0,
    s_vd=VerticalDatum.GRS80, t_vd=VerticalDatum.CGG2013A,
)

print(transformer([(-123.365646, 48.428421, 0)]))
# [(472952.4352551397, 5363983.416933558, 18.968752884299903)]
```

Enum members and plain strings (`"itrf14"`, `"utm10"`, `"cgg2013a"`) can be used interchangeably.
If not given, `t_coords` and `t_epoch` default to the source values. `s_vd`
defaults to GRS80, and `t_vd` defaults to `s_vd`.

For large point sets, pass an `(N, 3)` NumPy array. This is much faster and
releases the GIL:

```python
import numpy as np
out = transformer.transform_array(np.array([[-123.365646, 48.428421, 0.0]]))
```

Other things worth knowing:

- `transformer.pipeline` is the PROJ pipeline being run. You can paste it into `cct` to debug.
- Points that can't be transformed (e.g. outside a grid) come back as `inf`.
- An incompatible frame/vertical-datum pair raises `ValueError`. A PROJ setup
  problem, such as a missing grid, raises `csrsrs.ProjError`.
- `csrsrs.utils.date_to_decimal_year(date)` converts a `datetime.date` to a decimal year.

## Command line

```bash
cargo install --path crates/csrsrs-cli

echo "-123.365646 48.428421 0" | csrsrs \
  --s-ref itrf14 --s-coords geog --s-epoch 2023.58 \
  --t-ref nad83csrs --t-coords utm10 --t-epoch 2002 --t-vd cgg2013a
# 472952.4353 5363983.4169 18.9688
```

Input is one point per line, either whitespace- or comma-separated. Extra columns
and a header row are passed through unchanged. Use `-i`/`-o` for files and
`--print-pipeline` to see the PROJ pipeline. Run `csrsrs --help` for all options.

## Rasters (`ras-trx`)

`ras-trx` transforms GeoTIFF orthomosaics and DEMs between ITRF/WGS84 and
NAD83(CSRS). It handles epoch shifts and, for DEMs, vertical datum changes. It
uses the same engine as `csrsrs`, so the results match TRX and GPS-H.

### Installing

`ras-trx` is not on crates.io or PyPI; build it from source. It needs:

- a Rust toolchain (stable),
- **GDAL >= 3.13 linked against PROJ >= 9.9**, found through `pkg-config`,
- `libclang`, which is used to generate the GDAL bindings at build time,
- the NRCan grid files (see [Grid files](#grid-files)), or `--network`.

GDAL and `ras-trx` must use the same PROJ. Don't build it with the
`csrsrs/bundled` feature, which would load a second PROJ into the process.

**macOS (Homebrew)**

```bash
brew install gdal pkg-config        # Xcode's command-line tools provide libclang
cargo install --locked --git https://github.com/HakaiInstitute/csrsrs ras-trx
```

**Linux (conda-forge)**

Most distributions ship a GDAL built against an older PROJ. Use conda-forge
instead:

```bash
micromamba create -n gdal -c conda-forge "libgdal-core>=3.13" "proj>=9.9" pkg-config
micromamba activate gdal
sudo apt install libclang-dev       # or your distribution's equivalent
cargo install --locked --git https://github.com/HakaiInstitute/csrsrs ras-trx
export LD_LIBRARY_PATH="$CONDA_PREFIX/lib"   # needed at run time too
```

From a checkout, use `cargo install --locked --path crates/ras-trx` instead.
Run `ras-trx --version` to check the install.

### Usage

```text
ras-trx <INPUT> [OUTPUT] --s-ref <FRAME> --s-epoch <YEAR> --t-ref <FRAME> [options]
```

`OUTPUT` is required unless you pass `--dry-run`. The source coordinate type
(`utm<zone>` or `geog`) is read from the raster's CRS. If ras-trx can't
detect it, pass `--s-coords`.

```bash
# Orthomosaic: NAD83(CSRS) epoch 2010 → WGS84 epoch 2024.5 (UTM zone read from the file)
ras-trx ortho.tif ortho_wgs84.tif \
  --s-ref nad83csrs --s-epoch 2010 --t-ref wgs84 --t-epoch 2024.5

# DEM: also convert CGVD2013 heights to WGS84 ellipsoidal heights, write a COG
ras-trx dem.tif dem_wgs84.tif --dem --cog \
  --s-ref nad83csrs --s-epoch 2010 --s-vd cgg2013a \
  --t-ref wgs84 --t-epoch 2024.5 --t-vd wgs84

# Preview the shift and fit without writing anything
ras-trx ortho.tif --dry-run \
  --s-ref nad83csrs --s-epoch 2010 --t-ref itrf20 --t-epoch 2024.5

# Move a DEM from UTM zone 10 to zone 9 while changing frames (resamples)
ras-trx dem.tif dem_z9.tif --dem --t-coords utm9 \
  --s-ref nad83csrs --s-epoch 2010 --s-vd cgg2013a --t-ref wgs84 --t-epoch 2024.5 --t-vd wgs84
```

| Option | Meaning |
|--------|---------|
| `--s-ref`, `--t-ref` | Reference frame: `nad83csrs`, `wgs84`, `itrf88` … `itrf20` (required) |
| `--s-epoch` | Source epoch as a decimal year (required) |
| `--t-epoch` | Target epoch (default: the source epoch) |
| `--s-coords`, `--t-coords` | `utm<zone>` or `geog` (default: read from the raster; target defaults to source) |
| `--s-vd`, `--t-vd` | Vertical datum for DEMs: `grs80`, `wgs84`, `cgg2013a`, `cgg2013`, `ht2_2010v70` (source default `grs80`; target defaults to source) |
| `--dem` | Treat pixel values as heights and apply the height change |
| `--cog` | Write a Cloud Optimized GeoTIFF |
| `--max-error <PX>` | Largest departure from a pure translation before resampling (default 0.1 px) |
| `--force-warp` | Always resample |
| `--resample <K>` | `nearest`, `bilinear` (default) or `cubic`, when resampling |
| `--resolution <SIZE>` | Output pixel size when resampling (default: the source's) |
| `--grid-dir <DIR>` | Extra directory to search for PROJ grids (repeatable) |
| `--network` | Let PROJ download missing grid data from cdn.proj.org |
| `--dry-run` | Print the report without writing output |
| `-q`, `--quiet` | Don't print the report |

Run `ras-trx --help` for the full list.

### How it works

Within one UTM zone, the horizontal change across a raster is a translation to
well under a millimetre. `ras-trx` transforms a grid of tie points with csrsrs,
checks that a single translation fits them (to `--max-error` pixels, default
0.1), and only rewrites the georeferencing. Pixels are not resampled; GeoTIFF
inputs are copied byte for byte. With `--dem`, the height change is computed at
the tie points and bilinearly interpolated into every valid pixel (float bands
only). The output CRS carries the target epoch, and the source and target specs
and the PROJ pipeline are stored as `CSRSRS_*` metadata. Use `--dry-run` to see
the shift and fit without writing anything.

When a translation isn't enough (a change of UTM zone or coordinate type, a fit
outside `--max-error`, or `--force-warp`), the raster is resampled onto a new grid
snapped to whole pixels: `--resample nearest|bilinear|cubic` (default bilinear),
and `--resolution` sets the pixel size (default: the source's). A tie grid in
output space is transformed back to the source with csrsrs, so the mapping is
exact to about 1e-5 px. Nodata, alpha bands and masks are respected; images with
neither nodata nor alpha get an output mask band.

Rotated geotransforms are not supported.

## Rust

```rust
use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, VerticalDatum};

let t = CsrsTransformer::new(
    CrsSpec::new(Reference::Itrf14, CoordType::Geog, 2023.58),
    CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2002.0)
        .vd(VerticalDatum::Cgg2013a),
)?;
let mut pts = [[-123.365646, 48.428421, 0.0]];
t.transform(&mut pts)?;          // or t.transform_columns(&mut xs, &mut ys, &mut zs)
```

By default the crate links the system libproj (>= 9.9) through pkg-config.
Enable the `bundled` feature to build PROJ from source instead (needs cmake and
libtiff).

## How it works

Each transformer compiles the request into **one PROJ pipeline**, with NAD83(CSRS)
in the middle:

```text
+proj=pipeline
  +step +proj=unitconvert +xy_in=deg +xy_out=rad          # input → geodetic
  +step +proj=cart +ellps=GRS80                           # → ECEF
  +step +proj=helmert +convention=position_vector ...     # ITRF2014 → NAD83(CSRS)
  +step +proj=set +v_4=2002 +omit_inv                     # time → target epoch
  +step +proj=deformation +t_epoch=2023.58 +grids=ca_nrc_NAD83v70VG.tif  # 2023.58 → 2002
  +step +inv +proj=cart +ellps=GRS80                      # → geodetic
  +step +inv +proj=vgridshift +grids=ca_nrc_CGG2013an83.tif +multiplier=1
  +step +proj=utm +zone=10 +ellps=GRS80                   # → output
```

The source epoch is passed in as each point's time coordinate, which the
time-dependent Helmert uses. For the epoch shift, the time is set to the target
epoch and a forward `deformation` step anchored at the source epoch applies
NRCan's linear velocity model, `x + (t_target - t_source) * v(x)`, in one
evaluation. (PROJ's `+inv +proj=deformation` solves the same model iteratively and
is about 0.1 mm off over a decade, so csrsrs doesn't use it.) Helmert parameters are
NRCan's published values (`crates/csrsrs/src/frame.rs`). Adjacent steps that
undo each other are removed, so transforms with nothing to do (e.g. ECEF→ECEF in
the same frame and epoch) become `+proj=noop`.

## Development

```bash
scripts/fetch-grids.sh            # once
cargo test --workspace            # Rust: unit, reference, snapshot, CLI tests
cargo clippy --workspace --all-targets -- -D warnings
uv sync --extra test --extra dev  # builds the extension module with maturin
uv run pytest                     # Python tests
```

- **Reference cases** live in `tests/fixtures/trx_cases.toml` and are used by both
  test suites. To add a case, add a `[[case]]` entry.
- **Pipeline snapshots** (`crates/csrsrs/tests/snapshots`) record the PROJ
  pipeline for each reference case. If you change the pipeline on purpose, review
  and accept the new snapshots with `cargo insta review`.
- After changing Rust code, run `uv sync --reinstall-package csrsrs` to rebuild the
  Python extension.

### Releasing

Push a `vX.Y.Z` tag. CI sets the workspace version from the tag, builds abi3
wheels for Linux and macOS with bundled PROJ, plus an sdist, and publishes them to PyPI.

## License

CSRSRS is released under the [MIT License](https://opensource.org/licenses/MIT).
