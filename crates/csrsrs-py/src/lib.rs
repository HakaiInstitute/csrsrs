//! Python bindings for csrsrs. The public Python API lives in `python/csrsrs`.
#![allow(clippy::needless_pass_by_value)] // PyO3 passes arguments by value

use pyo3::prelude::*;

pyo3::create_exception!(
    csrsrs,
    ProjError,
    pyo3::exceptions::PyRuntimeError,
    "PROJ could not create or run a transformation (often a missing grid file)."
);

#[pymodule]
mod _csrsrs {
    use std::sync::Mutex;

    use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Error, Reference, VerticalDatum};
    use numpy::{PyArray2, PyArrayMethods, PyReadonlyArray2};
    use pyo3::exceptions::{PyKeyError, PyValueError};
    use pyo3::prelude::*;
    use pyo3::types::PyString;

    #[pymodule_export]
    use super::ProjError;

    #[pymodule_export]
    const REQUIRED_GRIDS: [&str; 4] = csrsrs::REQUIRED_GRIDS;

    fn shape_error(shape: &[usize]) -> PyErr {
        PyValueError::new_err(format!("expected an array of shape (N, 3), got {shape:?}"))
    }

    /// Read one point from a tuple (fast path) or any iterable of three numbers.
    fn extract_point(c: &Bound<'_, PyAny>) -> PyResult<[f64; 3]> {
        if let Ok((x, y, z)) = c.extract::<(f64, f64, f64)>() {
            return Ok([x, y, z]);
        }
        let vals: Vec<f64> = c
            .try_iter()?
            .map(|v| v?.extract::<f64>())
            .collect::<PyResult<_>>()?;
        <[f64; 3]>::try_from(vals.as_slice()).map_err(|_| {
            PyValueError::new_err(format!(
                "each point must have 3 components (x, y, z), got {}",
                vals.len()
            ))
        })
    }

    fn to_py_err(e: Error) -> PyErr {
        match e {
            Error::Parse { .. } => PyKeyError::new_err(e.to_string()),
            Error::UtmZone(_) | Error::IncompatibleVerticalDatum { .. } => {
                PyValueError::new_err(e.to_string())
            }
            _ => ProjError::new_err(e.to_string()),
        }
    }

    /// Accept either a plain string or a `str` Enum member (e.g. `Reference.ITRF14`).
    fn parse<T>(obj: &Bound<'_, PyAny>) -> PyResult<T>
    where
        T: std::str::FromStr<Err = Error>,
    {
        let s = obj.cast::<PyString>()?.to_cow()?;
        s.parse().map_err(to_py_err)
    }

    fn parse_opt<T>(obj: Option<&Bound<'_, PyAny>>) -> PyResult<Option<T>>
    where
        T: std::str::FromStr<Err = Error>,
    {
        obj.filter(|o| !o.is_none()).map(parse).transpose()
    }

    /// Transform coordinates between ITRF realizations and NAD83(CSRS), across
    /// epochs and vertical datums.
    ///
    /// Target coordinate type and epoch default to the source values. Vertical
    /// datums default to GRS80 (source) and the source datum (target).
    #[pyclass(name = "CSRSTransformer", module = "csrsrs", frozen)]
    struct PyCsrsTransformer {
        // PROJ operations aren't thread-safe; the Mutex makes the frozen class Sync.
        inner: Mutex<CsrsTransformer>,
        pipeline: String,
        source: CrsSpec,
        target: CrsSpec,
    }

    #[pymethods]
    impl PyCsrsTransformer {
        #[new]
        #[pyo3(signature = (
            *, s_ref_frame, s_coords, s_epoch, s_vd=None,
            t_ref_frame, t_coords=None, t_epoch=None, t_vd=None,
            epoch_shift_grid=csrsrs::pipeline::DEFAULT_EPOCH_SHIFT_GRID.to_owned(),
            network=false,
        ))]
        #[allow(clippy::too_many_arguments)]
        fn new(
            s_ref_frame: &Bound<'_, PyAny>,
            s_coords: &Bound<'_, PyAny>,
            s_epoch: f64,
            s_vd: Option<&Bound<'_, PyAny>>,
            t_ref_frame: &Bound<'_, PyAny>,
            t_coords: Option<&Bound<'_, PyAny>>,
            t_epoch: Option<f64>,
            t_vd: Option<&Bound<'_, PyAny>>,
            epoch_shift_grid: String,
            network: bool,
        ) -> PyResult<Self> {
            let s_coords: CoordType = parse(s_coords)?;
            let s_vd: VerticalDatum = parse_opt(s_vd)?.unwrap_or(VerticalDatum::Grs80);
            let source = CrsSpec::new(parse::<Reference>(s_ref_frame)?, s_coords, s_epoch).vd(s_vd);
            let target = CrsSpec::new(
                parse::<Reference>(t_ref_frame)?,
                parse_opt(t_coords)?.unwrap_or(s_coords),
                t_epoch.unwrap_or(s_epoch),
            )
            .vd(parse_opt(t_vd)?.unwrap_or(s_vd));

            let inner = CsrsTransformer::builder(source, target)
                .epoch_shift_grid(epoch_shift_grid)
                .network(network)
                .build()
                .map_err(to_py_err)?;
            Ok(Self {
                pipeline: inner.pipeline().to_owned(),
                inner: Mutex::new(inner),
                source,
                target,
            })
        }

        /// The PROJ pipeline definition this transformer runs.
        #[getter]
        fn pipeline(&self) -> &str {
            &self.pipeline
        }

        #[getter]
        fn s_ref_frame(&self) -> &'static str {
            self.source.frame.as_str()
        }
        #[getter]
        fn t_ref_frame(&self) -> &'static str {
            self.target.frame.as_str()
        }
        #[getter]
        fn s_coords(&self) -> String {
            self.source.coords.to_string()
        }
        #[getter]
        fn t_coords(&self) -> String {
            self.target.coords.to_string()
        }
        #[getter]
        fn s_epoch(&self) -> f64 {
            self.source.epoch
        }
        #[getter]
        fn t_epoch(&self) -> f64 {
            self.target.epoch
        }
        #[getter]
        fn s_vd(&self) -> &'static str {
            self.source.vd.as_str()
        }
        #[getter]
        fn t_vd(&self) -> &'static str {
            self.target.vd.as_str()
        }

        /// Transform an iterable of `(x, y, z)` points.
        ///
        /// Each point can be any iterable of three numbers (tuple, list, NumPy row),
        /// and an `(N, 3)` NumPy array works too, as with `csrspy`. Returns a list of
        /// tuples. Points that can't be transformed (e.g. outside a grid) come back
        /// as `inf`, as with pyproj.
        fn __call__(
            &self,
            py: Python<'_>,
            coords: &Bound<'_, PyAny>,
        ) -> PyResult<Vec<(f64, f64, f64)>> {
            let mut pts: Vec<[f64; 3]> = match coords.extract::<PyReadonlyArray2<'_, f64>>() {
                Ok(arr) => {
                    let arr = arr.as_array();
                    if arr.ncols() != 3 {
                        return Err(shape_error(arr.shape()));
                    }
                    arr.rows().into_iter().map(|r| [r[0], r[1], r[2]]).collect()
                }
                Err(_) => coords
                    .try_iter()?
                    .map(|c| extract_point(&c?))
                    .collect::<PyResult<_>>()?,
            };
            py.detach(|| self.run(&mut pts));
            Ok(pts.into_iter().map(|[x, y, z]| (x, y, z)).collect())
        }

        /// Transform an `(N, 3)` float64 NumPy array and return a new array.
        ///
        /// Much faster than calling the transformer on tuples. Failed points are `inf`.
        fn transform_array<'py>(
            &self,
            py: Python<'py>,
            coords: PyReadonlyArray2<'py, f64>,
        ) -> PyResult<Bound<'py, PyArray2<f64>>> {
            let arr = coords.as_array();
            if arr.ncols() != 3 {
                return Err(shape_error(arr.shape()));
            }
            let rows = arr.nrows();
            let mut pts: Vec<[f64; 3]> =
                arr.rows().into_iter().map(|r| [r[0], r[1], r[2]]).collect();
            py.detach(|| self.run(&mut pts));
            let flat: Vec<f64> = pts.into_iter().flatten().collect();
            numpy::PyArray1::from_vec(py, flat).reshape([rows, 3])
        }

        fn __repr__(&self) -> String {
            format!(
                "CSRSTransformer(s_ref_frame={:?}, s_coords={:?}, s_epoch={}, s_vd={:?}, \
                 t_ref_frame={:?}, t_coords={:?}, t_epoch={}, t_vd={:?})",
                self.s_ref_frame(),
                self.s_coords(),
                self.source.epoch,
                self.s_vd(),
                self.t_ref_frame(),
                self.t_coords(),
                self.target.epoch,
                self.t_vd(),
            )
        }
    }

    impl PyCsrsTransformer {
        fn run(&self, pts: &mut [[f64; 3]]) {
            let t = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Failed points are already set to inf; match pyproj and don't raise.
            let _ = t.transform(pts);
        }
    }

    /// PROJ's per-user data directory, where grid files can be installed.
    #[pyfunction]
    fn user_writable_directory() -> Option<std::path::PathBuf> {
        csrsrs::user_writable_directory()
    }
}
