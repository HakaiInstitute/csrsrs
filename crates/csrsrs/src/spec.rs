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

#[cfg(test)]
mod tests {
    use super::*;
    use CoordType::Geog;
    use Reference as R;
    use VerticalDatum as V;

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
