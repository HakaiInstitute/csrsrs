//! Output CRS construction and input CRS inspection.

use std::ffi::CString;

use anyhow::{Context, Result, bail};
use csrsrs::{CoordType, CrsSpec, Reference, VerticalDatum};
use gdal::spatial_ref::SpatialRef;
use gdal_sys::OGRErr;

/// EPSG code of the 2D geographic CRS for a frame.
fn geog2d_epsg(frame: Reference) -> u32 {
    use Reference as R;
    match frame {
        R::Wgs84 => 4326,
        R::Nad83Csrs => 4617,
        R::Itrf88 => 8988,
        R::Itrf89 => 8989,
        R::Itrf90 => 8990,
        R::Itrf91 => 8991,
        R::Itrf92 => 8992,
        R::Itrf93 => 8993,
        R::Itrf94 => 8994,
        R::Itrf96 => 8995,
        R::Itrf97 => 8996,
        R::Itrf00 => 8997,
        R::Itrf05 => 8998,
        R::Itrf08 => 8999,
        R::Itrf14 => 9000,
        R::Itrf20 => 9990,
    }
}

/// EPSG code of the projected UTM (north) CRS, where EPSG defines one.
fn utm_epsg(frame: Reference, zone: u8) -> Option<u32> {
    match frame {
        Reference::Wgs84 => Some(32600 + u32::from(zone)),
        Reference::Nad83Csrs => match zone {
            7..=10 => Some(3154 + u32::from(zone) - 7),
            11..=13 => Some(2955 + u32::from(zone) - 11),
            14..=16 => Some(3158 + u32::from(zone) - 14),
            17..=21 => Some(2958 + u32::from(zone) - 17),
            22 => Some(3761),
            23 => Some(9709),
            _ => None,
        },
        _ => None,
    }
}

/// EPSG code of the vertical CRS for an orthometric datum.
fn vertical_epsg(vd: VerticalDatum) -> Option<u32> {
    match vd {
        VerticalDatum::Cgg2013a => Some(9245), // CGVD2013a(2010) height
        VerticalDatum::Cgg2013 => Some(6647),  // CGVD2013(CGG2013) height
        VerticalDatum::Ht2_2010v70 => Some(5713), // CGVD28 height
        VerticalDatum::Grs80 | VerticalDatum::Wgs84 => None,
    }
}

fn check(err: OGRErr::Type, what: &str) -> Result<()> {
    if err == OGRErr::OGRERR_NONE {
        Ok(())
    } else {
        bail!("{what} failed (OGRErr {err})")
    }
}

/// Build the CRS for a spec: horizontal, plus the vertical datum when
/// `with_vertical` is set and the datum is orthometric. Dynamic frames (WGS84,
/// ITRF) get the spec's epoch as their coordinate epoch.
///
/// # Errors
/// Fails for ECEF coordinates or if GDAL rejects the definition.
pub fn build(spec: &CrsSpec, with_vertical: bool) -> Result<SpatialRef> {
    let horiz = match spec.coords {
        CoordType::Cart => bail!("rasters can't be in ECEF (cart) coordinates"),
        CoordType::Geog => SpatialRef::from_epsg(geog2d_epsg(spec.frame))?,
        CoordType::Utm(zone) => {
            if let Some(code) = utm_epsg(spec.frame, zone) {
                SpatialRef::from_epsg(code)?
            } else {
                let srs = SpatialRef::from_epsg(geog2d_epsg(spec.frame))?;
                let base = srs.name().unwrap_or_else(|| spec.frame.to_string());
                let name = CString::new(format!("{base} / UTM zone {zone}N"))?;
                // SAFETY: `srs` owns a valid handle for the duration of these calls.
                unsafe {
                    check(
                        gdal_sys::OSRSetUTM(srs.to_c_hsrs(), i32::from(zone), 1),
                        "OSRSetUTM",
                    )?;
                    check(
                        gdal_sys::OSRSetProjCS(srs.to_c_hsrs(), name.as_ptr()),
                        "OSRSetProjCS",
                    )?;
                }
                srs
            }
        }
    };

    let srs = match vertical_epsg(spec.vd).filter(|_| with_vertical) {
        None => horiz,
        Some(code) => {
            let vert = SpatialRef::from_epsg(code)?;
            let name = CString::new(format!(
                "{} + {}",
                horiz.name().unwrap_or_default(),
                vert.name().unwrap_or_default()
            ))?;
            let compound = SpatialRef::new()?;
            // SAFETY: all three handles are valid; OSRSetCompoundCS clones its inputs.
            unsafe {
                check(
                    gdal_sys::OSRSetCompoundCS(
                        compound.to_c_hsrs(),
                        name.as_ptr(),
                        horiz.to_c_hsrs(),
                        vert.to_c_hsrs(),
                    ),
                    "OSRSetCompoundCS",
                )?;
            }
            compound
        }
    };

    if !spec.frame.is_nad83() {
        // SAFETY: valid handle.
        unsafe { gdal_sys::OSRSetCoordinateEpoch(srs.to_c_hsrs(), spec.epoch) };
    }
    Ok(srs)
}

/// What the input file's CRS says about its coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detected {
    pub coords: Option<CoordType>,
    /// The frame the CRS name suggests (only NAD83(CSRS) vs WGS84 are told apart).
    pub frame_hint: Option<Reference>,
}

/// Inspect a dataset CRS.
///
/// # Errors
/// Fails if GDAL can't report the CRS name.
pub fn detect(srs: &SpatialRef) -> Result<Detected> {
    let h = srs.to_c_hsrs();
    // SAFETY: valid handle; `north` is a valid out pointer.
    let (zone, geographic) = unsafe {
        let mut north = 0;
        let zone = gdal_sys::OSRGetUTMZone(h, &raw mut north);
        let zone = if north == 1 { zone } else { 0 };
        (zone, gdal_sys::OSRIsGeographic(h) == 1)
    };
    let coords = if geographic {
        Some(CoordType::Geog)
    } else {
        u8::try_from(zone).ok().and_then(|z| CoordType::utm(z).ok())
    };
    let name = srs.name().context("reading CRS name")?.to_ascii_uppercase();
    let frame_hint = if name.contains("NAD83(CSRS)") {
        Some(Reference::Nad83Csrs)
    } else if name.contains("WGS 84") || name.contains("WGS84") {
        Some(Reference::Wgs84)
    } else {
        None
    };
    Ok(Detected { coords, frame_hint })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epsg_tables() {
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 7), Some(3154));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 10), Some(3157));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 11), Some(2955));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 13), Some(2957));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 14), Some(3158));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 16), Some(3160));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 17), Some(2958));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 21), Some(2962));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 22), Some(3761));
        assert_eq!(utm_epsg(Reference::Nad83Csrs, 5), None);
        assert_eq!(utm_epsg(Reference::Wgs84, 9), Some(32609));
        assert_eq!(utm_epsg(Reference::Itrf20, 9), None);
    }

    fn name(spec: CrsSpec, vertical: bool) -> String {
        build(&spec, vertical).unwrap().name().unwrap()
    }

    #[test]
    fn builds_named_crs() {
        let nad = CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2010.0);
        assert_eq!(name(nad, false), "NAD83(CSRS) / UTM zone 10N");
        assert_eq!(
            name(nad.vd(VerticalDatum::Cgg2013a), true),
            "NAD83(CSRS) / UTM zone 10N + CGVD2013a(2010) height"
        );
        // Without --dem the vertical datum is not written.
        assert_eq!(
            name(nad.vd(VerticalDatum::Cgg2013a), false),
            "NAD83(CSRS) / UTM zone 10N"
        );
        let itrf = CrsSpec::new(Reference::Itrf20, CoordType::Utm(9), 2024.5);
        assert_eq!(name(itrf, false), "ITRF2020 / UTM zone 9N");
        let wgs = CrsSpec::new(Reference::Wgs84, CoordType::Utm(9), 2024.5);
        let srs = build(&wgs, false).unwrap();
        assert_eq!(srs.auth_code().unwrap(), 32609);
        let epoch = unsafe { gdal_sys::OSRGetCoordinateEpoch(srs.to_c_hsrs()) };
        assert!((epoch - 2024.5).abs() < 1e-9);
    }

    #[test]
    fn detects_zone_and_frame() {
        let d = detect(&SpatialRef::from_epsg(3157).unwrap()).unwrap();
        assert_eq!(d.coords, Some(CoordType::Utm(10)));
        assert_eq!(d.frame_hint, Some(Reference::Nad83Csrs));
        let d = detect(&SpatialRef::from_epsg(32609).unwrap()).unwrap();
        assert_eq!(d.coords, Some(CoordType::Utm(9)));
        assert_eq!(d.frame_hint, Some(Reference::Wgs84));
        let d = detect(&SpatialRef::from_epsg(4617).unwrap()).unwrap();
        assert_eq!(d.coords, Some(CoordType::Geog));
    }
}
