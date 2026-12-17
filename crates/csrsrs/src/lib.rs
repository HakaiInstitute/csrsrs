//! Coordinate transformations between ITRF realizations and NAD83(CSRS), with
//! epoch shifts and vertical datum (geoid) conversions for Canada.
//!
//! Results are checked against NRCan's TRX and GPS-H tools.
//!
//! Each [`CsrsTransformer`] compiles the source → target request into **one**
//! PROJ pipeline (see [`TransformerBuilder::pipeline`]), going through NAD83(CSRS):
//!
//! 1. Input coordinates (geographic, ECEF or UTM) → GRS80 ECEF
//! 2. Source frame → NAD83(CSRS) using NRCan's 14-parameter Helmert transform
//! 3. Source epoch → target epoch using the NAD83(CSRS) velocity grid
//! 4. NAD83(CSRS) → target frame
//! 5. Ellipsoidal ↔ orthometric heights (CGG2013, CGG2013a, HT2_2010v70)
//! 6. Output coordinates
//!
//! # Grid files
//! PROJ must be able to find the NRCan grids (`ca_nrc_NAD83v70VG.tif` and any
//! geoid used). Install them with `projsync --area-of-use Canada` or
//! `scripts/fetch-grids.sh`, or turn on [`TransformerBuilder::network`].

mod coords;
mod epoch;
mod error;
mod frame;
mod order;
mod pipeline;
mod proj;
mod spec;
mod transformer;

pub use coords::{CoordType, VerticalDatum};
pub use epoch::date_to_decimal_year;
pub use error::{Error, Result};
pub use frame::Reference;
pub use pipeline::DEFAULT_EPOCH_SHIFT_GRID;
pub use proj::user_writable_directory;
pub use spec::{CrsSpec, TargetSpec};
pub use transformer::{CsrsTransformer, TransformerBuilder};

/// Grid files needed for every supported transformation.
pub const REQUIRED_GRIDS: [&str; 4] = [
    DEFAULT_EPOCH_SHIFT_GRID,
    "ca_nrc_CGG2013an83.tif",
    "ca_nrc_CGG2013n83.tif",
    "ca_nrc_HT2_2010v70.tif",
];
