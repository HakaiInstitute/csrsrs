use crate::{Reference, VerticalDatum};

/// Errors produced by csrsrs.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A string could not be parsed into one of the csrsrs enums.
    #[error("unknown {kind}: {value:?}")]
    Parse { kind: &'static str, value: String },

    /// A UTM zone outside the range supported for Canada (3..=23).
    #[error("UTM zone {0} is out of range (expected 3..=23)")]
    UtmZone(u8),

    /// The reference frame and vertical datum cannot be used together.
    #[error("{frame} cannot be used with vertical datum {vd}: {reason}")]
    IncompatibleVerticalDatum {
        frame: Reference,
        vd: VerticalDatum,
        reason: &'static str,
    },

    /// PROJ rejected the generated pipeline (often because a grid file is missing).
    #[error("PROJ could not create the pipeline: {message}\n  pipeline: {pipeline}{hint}")]
    Create {
        message: String,
        pipeline: String,
        hint: &'static str,
    },

    /// PROJ failed while transforming coordinates.
    #[error("PROJ failed to transform point {index}: {message}")]
    Transform { index: usize, message: String },

    /// Input slices passed to a columnar transform have different lengths.
    #[error("coordinate columns have different lengths ({x}, {y}, {z})")]
    LengthMismatch { x: usize, y: usize, z: usize },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) const GRID_HINT: &str = "\n  hint: the NRCan grid files may be missing. Run `scripts/fetch-grids.sh`, \
`projsync --area-of-use Canada`, or build with the `network` feature and call \
`TransformerBuilder::network(true)`.";
