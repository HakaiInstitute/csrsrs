# CLAUDE.md

Guidance for Claude Code when working in this repository.

## Project Overview

csrsrs transforms coordinates between ITRF realizations and NAD83(CSRS), including epoch shifts and
vertical datum (geoid) changes, for Canada. The engine is a Rust crate on PROJ (via `proj-sys`). A
CLI and PyO3 bindings (the `csrsrs` PyPI package) sit on top of it.

## Layout

- `crates/csrsrs`: core library
  - `pipeline.rs`: builds a single PROJ pipeline string per transformation. **Most logic is here.**
  - `frame.rs`: `Reference` enum + NRCan Helmert parameter table
  - `coords.rs`, `spec.rs`: `CoordType`, `VerticalDatum`, `CrsSpec` + validation rules
  - `proj.rs`: the only `unsafe` code: a thin wrapper over the PROJ C API (`proj_trans_generic`)
  - `transformer.rs`: `CsrsTransformer` / `TransformerBuilder`
- `crates/csrsrs-cli`: `csrsrs` binary (clap)
- `crates/ras-trx`: `ras-trx` binary for GeoTIFF rasters (orthos, DEMs). Links system GDAL via the `gdal`
  crate, pinned to a georust git rev (the crates.io release lacks GDAL 3.13 support). Shifts the
  geotransform by a tie-point translation (`ties.rs`) instead of resampling; adds dz to DEM pixels.
  Falls back to resampling (`warp.rs`: inverse-transformed tie grid + Rust kernels, rayon) for zone
  changes or poor fits.
- `crates/csrsrs-py`: PyO3 module `csrsrs._csrsrs`. Its Python API matches the old pure-Python `csrspy` package (only the import name changed).
- `python/csrsrs`: pure-Python parts (enums, utils, `.pyi` stubs)
- `tests/fixtures/trx_cases.toml`: TRX/GPS-H reference cases used by **both** Rust and Python tests
- `packaging/conda-forge`: conda-forge recipe for `ras-trx` (the binary is not on PyPI or crates.io).
  `/publish` updates its tag; build locally with the command in its header.

## Commands

- Fetch grids (needed before tests): `scripts/fetch-grids.sh`
- Rust tests: `cargo test --workspace`
- Lint: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all`
- Accept intended pipeline changes: `cargo insta review` (or `INSTA_UPDATE=always cargo test`)
- Python: `uv sync --extra test --extra dev`, then `uv run pytest`
- Rebuild the Python extension after Rust changes: `uv sync --reinstall-package csrsrs`
- Python lint: `uv run ruff check python tests`
- Release to PyPI + crates.io: pushing a version tag publishes. Follow the `/publish` skill
  (`.claude/skills/publish/SKILL.md`).
- ras-trx needs a GDAL linked against PROJ >= 9.9 (e.g. Homebrew) and libclang (bindgen). It cannot be
  built with `--features csrsrs/bundled` (two PROJs in one process). Without GDAL, use
  `cargo test --workspace --exclude ras-trx`.

## Notes

- The high-level `proj` crate is deliberately not used. It only supports 2D coordinates, and these
  transforms need z and a time coordinate.
- The time coordinate carries the source epoch; `+proj=set +v_4=<t_epoch>` updates it *before* a
  forward `+proj=deformation +t_epoch=<s_epoch>` step. Don't use `+inv +proj=deformation`: its
  iterative inverse is ~0.1 mm off over a decade and breaks round trips.
- WGS84 uses the ITRF2014 parameters. The WGS84 ellipsoid only matters for UTM coordinates.
- System libproj must be >= 9.9 (what `proj-sys` 0.28 needs). Otherwise use `--features bundled`
  (builds PROJ with TIFF support; needs cmake and libtiff).
- Validation of results: the reference fixture tolerances are 1 mm (or 1e-7° for geographic).
