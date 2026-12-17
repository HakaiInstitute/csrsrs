use crate::{CoordType, Error, Reference, VerticalDatum};

/// A fully-specified coordinate reference: frame, coordinate type, epoch and
/// height reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrsSpec {
    pub frame: Reference,
    pub coords: CoordType,
    /// Epoch in decimal years (e.g. `2010.5`).
    pub epoch: f64,
    pub vd: VerticalDatum,
}

impl CrsSpec {
    /// Create a spec with GRS80 ellipsoidal heights.
    #[must_use]
    pub const fn new(frame: Reference, coords: CoordType, epoch: f64) -> Self {
        Self {
            frame,
            coords,
            epoch,
            vd: VerticalDatum::Grs80,
        }
    }

    /// Set the vertical datum.
    #[must_use]
    pub const fn vd(mut self, vd: VerticalDatum) -> Self {
        self.vd = vd;
        self
    }

    /// Check that the frame and vertical datum can be combined.
    ///
    /// # Errors
    /// Returns [`Error::IncompatibleVerticalDatum`] if:
    /// - an ITRF frame is not paired with GRS80,
    /// - WGS84 is paired with anything other than WGS84 or GRS80,
    /// - NAD83(CSRS) is paired with the WGS84 ellipsoid.
    pub fn validate(&self) -> Result<(), Error> {
        use VerticalDatum as V;
        let reason = match (self.frame, self.vd) {
            (f, vd) if f.is_itrf() && vd != V::Grs80 => "ITRF frames must use GRS80",
            (Reference::Wgs84, vd) if !matches!(vd, V::Wgs84 | V::Grs80) => {
                "WGS84 must use the WGS84 or GRS80 ellipsoid"
            }
            (Reference::Nad83Csrs, V::Wgs84) => "NAD83(CSRS) must not use the WGS84 ellipsoid",
            _ => return Ok(()),
        };
        Err(Error::IncompatibleVerticalDatum {
            frame: self.frame,
            vd: self.vd,
            reason,
        })
    }
}

/// A transformation target where everything but the frame may be left out.
///
/// Fields left as `None` take the source's value when [resolved](Self::resolve),
/// so by default a transformation keeps the coordinate type, epoch and vertical
/// datum unchanged.
///
// Doctests can't link the bundled PROJ on Windows (rustdoc misses the bundled
// zlib's search path); `target_defaults_to_source` covers this there.
/// ```ignore-windows
/// use csrsrs::{CoordType, CrsSpec, Reference, TargetSpec, VerticalDatum};
///
/// let source = CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2010.0)
///     .vd(VerticalDatum::Cgg2013a);
/// let target = TargetSpec::new(Reference::Nad83Csrs).epoch(2002.0).resolve(&source);
/// assert_eq!(target.coords, CoordType::Utm(10));
/// assert_eq!(target.vd, VerticalDatum::Cgg2013a);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetSpec {
    pub frame: Reference,
    pub coords: Option<CoordType>,
    /// Epoch in decimal years.
    pub epoch: Option<f64>,
    pub vd: Option<VerticalDatum>,
}

impl TargetSpec {
    /// A target in `frame` that keeps everything else from the source.
    #[must_use]
    pub const fn new(frame: Reference) -> Self {
        Self {
            frame,
            coords: None,
            epoch: None,
            vd: None,
        }
    }

    #[must_use]
    pub const fn coords(mut self, coords: CoordType) -> Self {
        self.coords = Some(coords);
        self
    }

    #[must_use]
    pub const fn epoch(mut self, epoch: f64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    #[must_use]
    pub const fn vd(mut self, vd: VerticalDatum) -> Self {
        self.vd = Some(vd);
        self
    }

    /// Fill unset fields from `source`.
    #[must_use]
    pub fn resolve(&self, source: &CrsSpec) -> CrsSpec {
        CrsSpec {
            frame: self.frame,
            coords: self.coords.unwrap_or(source.coords),
            epoch: self.epoch.unwrap_or(source.epoch),
            vd: self.vd.unwrap_or(source.vd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CoordType::Geog;
    use Reference as R;
    use VerticalDatum as V;

    #[test]
    fn target_defaults_to_source() {
        let source = CrsSpec::new(R::Nad83Csrs, CoordType::Utm(9), 2010.0).vd(V::Cgg2013a);
        assert_eq!(
            TargetSpec::new(R::Wgs84).resolve(&source),
            CrsSpec::new(R::Wgs84, CoordType::Utm(9), 2010.0).vd(V::Cgg2013a)
        );
        let full = TargetSpec::new(R::Itrf20)
            .coords(Geog)
            .epoch(2024.5)
            .vd(V::Grs80);
        assert_eq!(full.resolve(&source), CrsSpec::new(R::Itrf20, Geog, 2024.5));
    }

    fn ok(frame: R, vd: V) -> bool {
        CrsSpec::new(frame, Geog, 2010.0).vd(vd).validate().is_ok()
    }

    #[test]
    fn validation_rules() {
        assert!(ok(R::Itrf14, V::Grs80));
        assert!(!ok(R::Itrf14, V::Wgs84));
        assert!(!ok(R::Itrf14, V::Cgg2013a));
        assert!(ok(R::Wgs84, V::Wgs84));
        assert!(ok(R::Wgs84, V::Grs80));
        assert!(!ok(R::Wgs84, V::Cgg2013));
        assert!(ok(R::Nad83Csrs, V::Grs80));
        assert!(ok(R::Nad83Csrs, V::Ht2_2010v70));
        assert!(!ok(R::Nad83Csrs, V::Wgs84));
    }
}
