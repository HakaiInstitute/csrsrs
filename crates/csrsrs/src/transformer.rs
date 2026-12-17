use std::path::PathBuf;

use crate::error::GRID_HINT;
use crate::order;
use crate::pipeline::Step;
use crate::pipeline::{self, DEFAULT_EPOCH_SHIFT_GRID};
use crate::proj::Operation;
use crate::{CrsSpec, Error, Result};

/// Transforms coordinates between two [`CrsSpec`]s using one PROJ pipeline.
///
/// A transformer owns its own PROJ context, so it is [`Send`] but not [`Sync`].
/// To transform in parallel, build one transformer per thread.
///
/// ```no_run
/// use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, VerticalDatum};
///
/// let t = CsrsTransformer::new(
///     CrsSpec::new(Reference::Itrf14, CoordType::Geog, 2023.58),
///     CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2002.0)
///         .vd(VerticalDatum::Cgg2013a),
/// )?;
/// let mut pts = [[-123.365646, 48.428421, 0.0]];
/// t.transform(&mut pts)?;
/// # Ok::<(), csrsrs::Error>(())
/// ```
pub struct CsrsTransformer {
    source: CrsSpec,
    target: CrsSpec,
    pipeline: String,
    op: Operation,
    /// Whether the pipeline reads a grid, so point order affects speed.
    reads_grids: bool,
}

impl std::fmt::Debug for CsrsTransformer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CsrsTransformer")
            .field("source", &self.source)
            .field("target", &self.target)
            .field("pipeline", &self.pipeline)
            .finish_non_exhaustive()
    }
}

impl CsrsTransformer {
    /// Create a transformer with default options.
    ///
    /// # Errors
    /// Returns an error if either spec is invalid or PROJ can't create the
    /// pipeline (usually because a grid file is missing).
    pub fn new(source: CrsSpec, target: CrsSpec) -> Result<Self> {
        Self::builder(source, target).build()
    }

    /// Start building a transformer with non-default options.
    pub fn builder(source: CrsSpec, target: CrsSpec) -> TransformerBuilder {
        TransformerBuilder {
            source,
            target,
            epoch_shift_grid: DEFAULT_EPOCH_SHIFT_GRID.to_owned(),
            search_paths: Vec::new(),
            network: false,
        }
    }

    #[must_use]
    pub const fn source(&self) -> &CrsSpec {
        &self.source
    }

    #[must_use]
    pub const fn target(&self) -> &CrsSpec {
        &self.target
    }

    /// The PROJ pipeline definition this transformer runs. Can be passed to `cct`.
    #[must_use]
    pub fn pipeline(&self) -> &str {
        &self.pipeline
    }

    /// Transform `[x, y, z]` points in place.
    ///
    /// For geographic coordinates, `x` is longitude and `y` is latitude, in degrees.
    ///
    /// # Errors
    /// Returns [`Error::Transform`] if any point fails (e.g. it is outside a
    /// grid). Every point is still processed, and failed points are set to
    /// `f64::INFINITY`.
    pub fn transform(&self, pts: &mut [[f64; 3]]) -> Result<()> {
        let t = self.source.epoch;
        let err = if self.reads_grids {
            order::trans_xyz(&self.op, pts, t, self.source.coords)
        } else {
            self.op.trans_xyz(pts, t)
        };
        match err {
            None => Ok(()),
            Some(message) => Err(Error::Transform {
                index: first_failure(pts.iter().map(|p| p[0])),
                message,
            }),
        }
    }

    /// Transform separate x, y, z columns in place (e.g. LAS point data).
    ///
    /// # Errors
    /// Returns [`Error::LengthMismatch`] if the columns differ in length, and
    /// [`Error::Transform`] as for [`transform`](Self::transform).
    pub fn transform_columns(&self, x: &mut [f64], y: &mut [f64], z: &mut [f64]) -> Result<()> {
        if x.len() != y.len() || y.len() != z.len() {
            return Err(Error::LengthMismatch {
                x: x.len(),
                y: y.len(),
                z: z.len(),
            });
        }
        let t = self.source.epoch;
        let err = if self.reads_grids {
            order::trans_columns(&self.op, x, y, z, t, self.source.coords)
        } else {
            self.op.trans_columns(x, y, z, t)
        };
        match err {
            None => Ok(()),
            Some(message) => Err(Error::Transform {
                index: first_failure(x.iter().copied()),
                message,
            }),
        }
    }
}

fn first_failure(xs: impl Iterator<Item = f64>) -> usize {
    xs.into_iter().position(|v| !v.is_finite()).unwrap_or(0)
}

/// Configures and builds a [`CsrsTransformer`].
#[derive(Debug, Clone)]
#[must_use]
pub struct TransformerBuilder {
    source: CrsSpec,
    target: CrsSpec,
    epoch_shift_grid: String,
    search_paths: Vec<PathBuf>,
    network: bool,
}

impl TransformerBuilder {
    /// PROJ grid used for NAD83(CSRS) epoch shifts. Default `ca_nrc_NAD83v70VG.tif`.
    pub fn epoch_shift_grid(mut self, grid: impl Into<String>) -> Self {
        self.epoch_shift_grid = grid.into();
        self
    }

    /// Search this directory for grid files before PROJ's default locations.
    pub fn search_path(mut self, dir: impl Into<PathBuf>) -> Self {
        self.search_paths.push(dir.into());
        self
    }

    /// Let PROJ download missing grid data on demand from the PROJ CDN.
    ///
    /// Requires a libproj built with network support. Build with the `network`
    /// feature to get this when using the bundled PROJ.
    pub fn network(mut self, enabled: bool) -> Self {
        self.network = enabled;
        self
    }

    /// The pipeline that [`build`](Self::build) would create, without touching PROJ.
    ///
    /// # Errors
    /// Returns an error if either spec is invalid.
    pub fn pipeline(&self) -> Result<String> {
        Ok(pipeline::to_proj_string(&self.steps()?))
    }

    fn steps(&self) -> Result<Vec<Step>> {
        self.source.validate()?;
        self.target.validate()?;
        Ok(pipeline::build_steps(
            &self.source,
            &self.target,
            &self.epoch_shift_grid,
        ))
    }

    /// # Errors
    /// Returns an error if either spec is invalid or PROJ can't create the pipeline.
    pub fn build(self) -> Result<CsrsTransformer> {
        let steps = self.steps()?;
        let reads_grids = steps.iter().any(Step::reads_grid);
        let pipeline = pipeline::to_proj_string(&steps);
        let op = Operation::new(&pipeline, &self.search_paths, self.network).map_err(|e| {
            Error::Create {
                message: e.message,
                pipeline: pipeline.clone(),
                hint: if e.grid_related { GRID_HINT } else { "" },
            }
        })?;
        Ok(CsrsTransformer {
            source: self.source,
            target: self.target,
            pipeline,
            op,
            reads_grids,
        })
    }
}
