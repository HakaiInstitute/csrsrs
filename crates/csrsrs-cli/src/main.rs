//! `csrsrs`: transform coordinates between ITRF realizations and NAD83(CSRS).
//!
//! Reads one point per line (`x y z` or `x,y,z`, with optional extra columns
//! that are copied through unchanged) and writes the transformed points in the
//! same format.

use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Parser;
use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, TargetSpec, VerticalDatum};
use fixed::push_fixed;

mod fixed;

const CHUNK: usize = 65_536;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
#[allow(clippy::struct_excessive_bools)]
struct Args {
    /// Source reference frame (e.g. itrf14, itrf20, nad83csrs, wgs84)
    #[arg(long)]
    s_ref: Reference,
    /// Source coordinate type: geog, cart or utm<zone> (e.g. utm10)
    #[arg(long)]
    s_coords: CoordType,
    /// Source epoch as a decimal year (e.g. 2010.5)
    #[arg(long)]
    s_epoch: f64,
    /// Source vertical datum: grs80, wgs84, cgg2013a, cgg2013, ht2_2010v70
    #[arg(long, default_value = "grs80")]
    s_vd: VerticalDatum,

    /// Target reference frame
    #[arg(long)]
    t_ref: Reference,
    /// Target coordinate type [default: same as --s-coords]
    #[arg(long)]
    t_coords: Option<CoordType>,
    /// Target epoch [default: same as --s-epoch]
    #[arg(long)]
    t_epoch: Option<f64>,
    /// Target vertical datum [default: same as --s-vd]
    #[arg(long)]
    t_vd: Option<VerticalDatum>,

    /// PROJ grid used for NAD83(CSRS) epoch shifts
    #[arg(long, default_value = csrsrs::DEFAULT_EPOCH_SHIFT_GRID)]
    epoch_shift_grid: String,
    /// Extra directory to search for PROJ grid files (repeatable)
    #[arg(long = "grid-dir")]
    grid_dirs: Vec<PathBuf>,
    /// Let PROJ download missing grid data from cdn.proj.org
    #[arg(long)]
    network: bool,

    /// Input file [default: stdin]
    #[arg(short, long)]
    input: Option<PathBuf>,
    /// Output file [default: stdout]
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Decimal places for x and y [default: 9 for geog output, 4 otherwise]
    #[arg(long)]
    xy_precision: Option<usize>,
    /// Decimal places for z
    #[arg(long, default_value_t = 4)]
    z_precision: usize,

    /// Print the PROJ pipeline and exit (pipe it to `cct` to debug)
    #[arg(long)]
    print_pipeline: bool,
}

impl Args {
    fn specs(&self) -> (CrsSpec, CrsSpec) {
        let source = CrsSpec::new(self.s_ref, self.s_coords, self.s_epoch).vd(self.s_vd);
        let target = TargetSpec {
            frame: self.t_ref,
            coords: self.t_coords,
            epoch: self.t_epoch,
            vd: self.t_vd,
        }
        .resolve(&source);
        (source, target)
    }
}

/// One input line: three coordinates plus the delimiter and any trailing columns.
struct Record {
    xyz: [f64; 3],
    delim: char,
    rest: String,
}

/// Parse a data line, returning `None` for lines that aren't numeric.
fn parse_line(line: &str) -> Option<Record> {
    if line.contains(',') {
        parse_fields(line.split(',').map(str::trim), ',')
    } else {
        parse_fields(line.split_whitespace(), ' ')
    }
}

fn parse_fields<'a>(mut fields: impl Iterator<Item = &'a str>, delim: char) -> Option<Record> {
    let mut xyz = [0.0; 3];
    for v in &mut xyz {
        *v = fields.next()?.parse().ok()?;
    }
    let mut rest = String::new();
    for (i, f) in fields.enumerate() {
        if i > 0 {
            rest.push(delim);
        }
        rest.push_str(f);
    }
    Some(Record { xyz, delim, rest })
}

fn main() -> ExitCode {
    match run(&Args::parse()) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(failed) => {
            eprintln!("csrsrs: {failed} point(s) could not be transformed (written as inf)");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("csrsrs: {e:#}");
            ExitCode::from(2)
        }
    }
}

/// Returns the number of points that failed to transform.
fn run(args: &Args) -> Result<usize> {
    let (source, target) = args.specs();
    let mut builder = CsrsTransformer::builder(source, target)
        .epoch_shift_grid(&args.epoch_shift_grid)
        .network(args.network);
    for dir in &args.grid_dirs {
        builder = builder.search_path(dir);
    }

    if args.print_pipeline {
        println!("{}", builder.pipeline()?);
        return Ok(0);
    }
    let transformer = builder.build()?;

    let reader: Box<dyn BufRead> = match &args.input {
        Some(p) => Box::new(BufReader::new(
            File::open(p).with_context(|| format!("opening {}", p.display()))?,
        )),
        None => Box::new(io::stdin().lock()),
    };
    let mut out: Box<dyn Write> = match &args.output {
        Some(p) => Box::new(BufWriter::new(
            File::create(p).with_context(|| format!("creating {}", p.display()))?,
        )),
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };
    let xy_prec = args.xy_precision.unwrap_or(match target.coords {
        CoordType::Geog => 9,
        _ => 4,
    });
    let z_prec = args.z_precision;

    let mut failed = 0;
    let mut records: Vec<Record> = Vec::with_capacity(CHUNK);
    let mut pts: Vec<[f64; 3]> = Vec::with_capacity(CHUNK);
    let mut text = String::new();
    let mut flush = |records: &mut Vec<Record>, out: &mut dyn Write| -> Result<()> {
        pts.clear();
        pts.extend(records.iter().map(|r| r.xyz));
        if transformer.transform(&mut pts).is_err() {
            failed += pts.iter().filter(|p| !p[0].is_finite()).count();
        }
        text.clear();
        for (r, [x, y, z]) in records.iter().zip(&pts) {
            let d = r.delim;
            push_fixed(&mut text, *x, xy_prec);
            text.push(d);
            push_fixed(&mut text, *y, xy_prec);
            text.push(d);
            push_fixed(&mut text, *z, z_prec);
            if !r.rest.is_empty() {
                text.push(d);
                text.push_str(&r.rest);
            }
            text.push('\n');
        }
        out.write_all(text.as_bytes())?;
        records.clear();
        Ok(())
    };

    let mut reader = reader;
    let mut buf = String::new();
    for i in 0.. {
        buf.clear();
        if reader.read_line(&mut buf)? == 0 {
            break;
        }
        // Same line splitting as `BufRead::lines`.
        let line = buf
            .strip_suffix('\n')
            .map_or(buf.as_str(), |l| l.strip_suffix('\r').unwrap_or(l));
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rec) = parse_line(trimmed) {
            records.push(rec);
        } else if i == 0 {
            // Header row: pass through untouched.
            writeln!(out, "{line}")?;
            continue;
        } else {
            bail!(
                "line {}: expected at least 3 numeric columns: {line:?}",
                i + 1
            );
        }
        if records.len() == CHUNK {
            flush(&mut records, &mut out)?;
        }
    }
    flush(&mut records, &mut out)?;
    out.flush()?;
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whitespace_and_csv() {
        let r = parse_line("1 2.5  -3 a b").unwrap();
        assert_eq!(r.xyz, [1.0, 2.5, -3.0]);
        assert_eq!((r.delim, r.rest.as_str()), (' ', "a b"));

        let r = parse_line("1, 2,3,id-7").unwrap();
        assert_eq!(r.xyz, [1.0, 2.0, 3.0]);
        assert_eq!((r.delim, r.rest.as_str()), (',', "id-7"));

        assert!(parse_line("x,y,z").is_none());
        assert!(parse_line("1 2").is_none());
    }
}
