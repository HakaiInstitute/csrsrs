//! Reference frames and the NRCan Helmert parameters relating them to NAD83(CSRS).

use std::fmt;
use std::str::FromStr;

use crate::Error;

/// A terrestrial reference frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reference {
    /// WGS84, treated as equivalent to ITRF2014 (as NRCan TRX does).
    Wgs84,
    Nad83Csrs,
    Itrf88,
    Itrf89,
    Itrf90,
    Itrf91,
    Itrf92,
    Itrf93,
    Itrf94,
    Itrf96,
    Itrf97,
    Itrf00,
    Itrf05,
    Itrf08,
    Itrf14,
    Itrf20,
}

impl Reference {
    pub const ALL: [Reference; 16] = [
        Self::Wgs84,
        Self::Nad83Csrs,
        Self::Itrf88,
        Self::Itrf89,
        Self::Itrf90,
        Self::Itrf91,
        Self::Itrf92,
        Self::Itrf93,
        Self::Itrf94,
        Self::Itrf96,
        Self::Itrf97,
        Self::Itrf00,
        Self::Itrf05,
        Self::Itrf08,
        Self::Itrf14,
        Self::Itrf20,
    ];

    /// The lowercase identifier used by the Python API and CLI (e.g. `"itrf14"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wgs84 => "wgs84",
            Self::Nad83Csrs => "nad83csrs",
            Self::Itrf88 => "itrf88",
            Self::Itrf89 => "itrf89",
            Self::Itrf90 => "itrf90",
            Self::Itrf91 => "itrf91",
            Self::Itrf92 => "itrf92",
            Self::Itrf93 => "itrf93",
            Self::Itrf94 => "itrf94",
            Self::Itrf96 => "itrf96",
            Self::Itrf97 => "itrf97",
            Self::Itrf00 => "itrf00",
            Self::Itrf05 => "itrf05",
            Self::Itrf08 => "itrf08",
            Self::Itrf14 => "itrf14",
            Self::Itrf20 => "itrf20",
        }
    }

    #[must_use]
    pub const fn is_nad83(self) -> bool {
        matches!(self, Self::Nad83Csrs)
    }

    #[must_use]
    pub const fn is_wgs84(self) -> bool {
        matches!(self, Self::Wgs84)
    }

    #[must_use]
    pub const fn is_itrf(self) -> bool {
        !self.is_nad83() && !self.is_wgs84()
    }

    /// The Helmert transformation from this frame to NAD83(CSRS), or `None` for
    /// NAD83(CSRS) itself.
    #[must_use]
    pub(crate) const fn helmert_to_nad83(self) -> Option<&'static Helmert> {
        Some(match self {
            Self::Nad83Csrs => return None,
            Self::Itrf88 => &ITRF88,
            Self::Itrf89 => &ITRF89,
            Self::Itrf90 => &ITRF90,
            Self::Itrf91 => &ITRF91,
            Self::Itrf92 => &ITRF92,
            Self::Itrf93 => &ITRF93,
            Self::Itrf94 => &ITRF94,
            Self::Itrf96 => &ITRF96,
            Self::Itrf97 => &ITRF97,
            Self::Itrf00 => &ITRF00,
            Self::Itrf05 => &ITRF05,
            Self::Itrf08 => &ITRF08,
            Self::Itrf14 | Self::Wgs84 => &ITRF14,
            Self::Itrf20 => &ITRF20,
        })
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Reference {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or(Error::Parse {
                kind: "reference frame",
                value: s,
            })
    }
}

/// 14-parameter (time-dependent) Helmert transformation to NAD83(CSRS).
///
/// Values are stored in the units published by NRCan: translations in metres,
/// rotations in milliarcseconds, scale in parts per billion, and rates per year.
/// Uses the `position_vector` convention.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Helmert {
    pub x: f64,
    pub dx: f64,
    pub y: f64,
    pub dy: f64,
    pub z: f64,
    pub dz: f64,
    pub rx: f64,
    pub drx: f64,
    pub ry: f64,
    pub dry: f64,
    pub rz: f64,
    pub drz: f64,
    pub s: f64,
    pub ds: f64,
    /// Reference epoch of the parameters (decimal year).
    pub epoch: f64,
}

impl Helmert {
    /// PROJ `helmert` operation parameters (rotations in arcsec, scale in ppm).
    #[must_use]
    pub fn to_proj(self) -> String {
        format!(
            "+proj=helmert +convention=position_vector +t_epoch={:.3} \
             +x={:.8} +dx={:.8} +y={:.8} +dy={:.8} +z={:.8} +dz={:.8} \
             +rx={:.8} +drx={:.8} +ry={:.8} +dry={:.8} +rz={:.8} +drz={:.8} \
             +s={:.8} +ds={:.8}",
            self.epoch,
            self.x,
            self.dx,
            self.y,
            self.dy,
            self.z,
            self.dz,
            self.rx * 1e-3,
            self.drx * 1e-3,
            self.ry * 1e-3,
            self.dry * 1e-3,
            self.rz * 1e-3,
            self.drz * 1e-3,
            self.s * 1e-3,
            self.ds * 1e-3,
        )
    }
}

macro_rules! helmert {
    ($x:expr, $dx:expr, $y:expr, $dy:expr, $z:expr, $dz:expr,
     $rx:expr, $drx:expr, $ry:expr, $dry:expr, $rz:expr, $drz:expr,
     $s:expr, $ds:expr) => {
        Helmert {
            x: $x,
            dx: $dx,
            y: $y,
            dy: $dy,
            z: $z,
            dz: $dz,
            rx: $rx,
            drx: $drx,
            ry: $ry,
            dry: $dry,
            rz: $rz,
            drz: $drz,
            s: $s,
            ds: $ds,
            epoch: 2010.0,
        }
    };
}

// NRCan parameters, ITRFxx -> NAD83(CSRS), reference epoch 2010.0.
#[rustfmt::skip]
mod params {
    use super::Helmert;
    //                                x        dx        y         dy        z         dz        rx         drx       ry        dry      rz         drz      s         ds
    pub const ITRF88: Helmert = helmert!(0.97300, 0.00000, -1.90720, 0.00000, -0.42090, 0.00000, -26.58160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, -7.40000, 0.00000);
    pub const ITRF89: Helmert = helmert!(0.96800, 0.00000, -1.94320, 0.00000, -0.44490, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, -4.30000, 0.00000);
    pub const ITRF90: Helmert = helmert!(0.97300, 0.00000, -1.91920, 0.00000, -0.48290, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, -0.90000, 0.00000);
    pub const ITRF91: Helmert = helmert!(0.97100, 0.00000, -1.92320, 0.00000, -0.49890, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, -0.60000, 0.00000);
    pub const ITRF92: Helmert = helmert!(0.98300, 0.00000, -1.90920, 0.00000, -0.50490, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, 0.80000, 0.00000);
    pub const ITRF93: Helmert = helmert!(1.04880, 0.00290, -1.91100, -0.00040, -0.51550, -0.00080, -23.67160, 0.05680, 3.37990, 0.93230, -11.38920, -0.01840, -0.40000, 0.00000);
    pub const ITRF94: Helmert = helmert!(0.99100, 0.00000, -1.90720, 0.00000, -0.51290, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, 0.00000, 0.00000);
    pub const ITRF96: Helmert = helmert!(0.99100, 0.00000, -1.90720, 0.00000, -0.51290, 0.00000, -26.48160, -0.05320, -0.00010, 0.74230, -11.24920, 0.03160, 0.00000, 0.00000);
    pub const ITRF97: Helmert = helmert!(0.99790, 0.00069, -1.90871, -0.00010, -0.47877, 0.00186, -26.78138, -0.06667, 0.42027, 0.75744, -11.19206, 0.03133, -3.43109, -0.19201);
    pub const ITRF00: Helmert = helmert!(1.00460, 0.00069, -1.91041, -0.00070, -0.51547, 0.00046, -26.78138, -0.06667, 0.42027, 0.75744, -10.93206, 0.05133, -1.75109, -0.18201);
    pub const ITRF05: Helmert = helmert!(1.00270, 0.00049, -1.91021, -0.00060, -0.53927, -0.00134, -26.78138, -0.06667, 0.42027, 0.75744, -10.93206, 0.05133, -0.55109, -0.10201);
    pub const ITRF08: Helmert = helmert!(1.00370, 0.00079, -1.91111, -0.00060, -0.54397, -0.00134, -26.78138, -0.06667, 0.42027, 0.75744, -10.93206, 0.05133, 0.38891, -0.10201);
    pub const ITRF14: Helmert = helmert!(1.00530, 0.00079, -1.90921, -0.00060, -0.54157, -0.00144, -26.78138, -0.06667, 0.42027, 0.75744, -10.93206, 0.05133, 0.36891, -0.07201);
    pub const ITRF20: Helmert = helmert!(1.00390, 0.00079, -1.90961, -0.00070, -0.54117, -0.00124, -26.78138, -0.06667, 0.42027, 0.75744, -10.93206, 0.05133, -0.05109, -0.07201);
}
use params::{
    ITRF00, ITRF05, ITRF08, ITRF14, ITRF20, ITRF88, ITRF89, ITRF90, ITRF91, ITRF92, ITRF93, ITRF94,
    ITRF96, ITRF97,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_roundtrip() {
        for r in Reference::ALL {
            assert_eq!(r.as_str().parse::<Reference>().unwrap(), r);
        }
        assert_eq!(" ITRF14 ".parse::<Reference>().unwrap(), Reference::Itrf14);
        assert!("itrf15".parse::<Reference>().is_err());
    }

    #[test]
    fn wgs84_uses_itrf14_params() {
        assert_eq!(
            Reference::Wgs84.helmert_to_nad83(),
            Reference::Itrf14.helmert_to_nad83()
        );
        assert!(Reference::Nad83Csrs.helmert_to_nad83().is_none());
    }

    #[test]
    fn helmert_proj_units() {
        // rotations mas -> arcsec, scale ppb -> ppm
        let s = ITRF14.to_proj();
        assert!(s.contains("+rx=-0.02678138"), "{s}");
        assert!(s.contains("+s=0.00036891"), "{s}");
        assert!(s.contains("+t_epoch=2010.000"), "{s}");
    }
}
