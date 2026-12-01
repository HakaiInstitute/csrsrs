//! Coordinate types and vertical datums.

use std::fmt;
use std::str::FromStr;

use crate::Error;

/// How a coordinate triple is expressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoordType {
    /// Longitude, latitude (degrees), height (metres).
    Geog,
    /// Earth-centred, earth-fixed X, Y, Z (metres).
    Cart,
    /// UTM easting, northing, height (metres) in the given zone (3..=23).
    Utm(u8),
}

impl CoordType {
    /// Create a UTM coordinate type, validating the zone.
    ///
    /// # Errors
    /// Returns [`Error::UtmZone`] if `zone` is outside 3..=23.
    pub fn utm(zone: u8) -> Result<Self, Error> {
        if (3..=23).contains(&zone) {
            Ok(Self::Utm(zone))
        } else {
            Err(Error::UtmZone(zone))
        }
    }
}

impl fmt::Display for CoordType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Geog => f.write_str("geog"),
            Self::Cart => f.write_str("cart"),
            Self::Utm(z) => write!(f, "utm{z}"),
        }
    }
}

impl FromStr for CoordType {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "geog" => Ok(Self::Geog),
            "cart" => Ok(Self::Cart),
            _ => {
                let zone = s
                    .strip_prefix("utm")
                    .and_then(|z| z.parse::<u8>().ok())
                    .ok_or_else(|| Error::Parse {
                        kind: "coordinate type",
                        value: s.clone(),
                    })?;
                Self::utm(zone)
            }
        }
    }
}

/// Height reference: an ellipsoid (ellipsoidal heights) or a geoid model
/// (orthometric heights).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerticalDatum {
    /// WGS84 ellipsoidal heights (only valid with the WGS84 frame).
    Wgs84,
    /// GRS80 ellipsoidal heights.
    Grs80,
    /// CGVD2013 heights from the CGG2013a geoid model.
    Cgg2013a,
    /// CGVD2013 heights from the CGG2013 geoid model.
    Cgg2013,
    /// CGVD28 heights from the HT2_2010v70 hybrid model.
    Ht2_2010v70,
}

impl VerticalDatum {
    pub const ALL: [VerticalDatum; 5] = [
        Self::Wgs84,
        Self::Grs80,
        Self::Cgg2013a,
        Self::Cgg2013,
        Self::Ht2_2010v70,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wgs84 => "wgs84",
            Self::Grs80 => "grs80",
            Self::Cgg2013a => "cgg2013a",
            Self::Cgg2013 => "cgg2013",
            Self::Ht2_2010v70 => "ht2_2010v70",
        }
    }

    /// The PROJ grid used to convert ellipsoidal heights to this datum, or
    /// `None` for ellipsoidal datums.
    #[must_use]
    pub const fn geoid_grid(self) -> Option<&'static str> {
        match self {
            Self::Wgs84 | Self::Grs80 => None,
            Self::Cgg2013a => Some("ca_nrc_CGG2013an83.tif"),
            Self::Cgg2013 => Some("ca_nrc_CGG2013n83.tif"),
            Self::Ht2_2010v70 => Some("ca_nrc_HT2_2010v70.tif"),
        }
    }
}

impl fmt::Display for VerticalDatum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for VerticalDatum {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or(Error::Parse {
                kind: "vertical datum",
                value: s,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_coord_type() {
        assert_eq!("geog".parse::<CoordType>().unwrap(), CoordType::Geog);
        assert_eq!("CART".parse::<CoordType>().unwrap(), CoordType::Cart);
        assert_eq!("utm10".parse::<CoordType>().unwrap(), CoordType::Utm(10));
        assert!(matches!(
            "utm2".parse::<CoordType>(),
            Err(Error::UtmZone(2))
        ));
        assert!(matches!(
            "utm24".parse::<CoordType>(),
            Err(Error::UtmZone(24))
        ));
        assert!("utm".parse::<CoordType>().is_err());
        assert!("lonlat".parse::<CoordType>().is_err());
        for z in 3..=23 {
            let c = CoordType::Utm(z);
            assert_eq!(c.to_string().parse::<CoordType>().unwrap(), c);
        }
    }

    #[test]
    fn parse_vd() {
        for v in VerticalDatum::ALL {
            assert_eq!(v.as_str().parse::<VerticalDatum>().unwrap(), v);
        }
        assert!("cgvd28".parse::<VerticalDatum>().is_err());
    }
}
