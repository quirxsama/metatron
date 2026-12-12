//! `metatron measure FILE`: one offline telemetry measurement report.
//!
//! The report is data only. It carries no authority and never starts a host,
//! reads a ledger or touches the network.

use std::path::PathBuf;

use metatron_host_opencode::measure;

use super::{Error, USAGE, operand};

const UNREADABLE: Error = Error(
    "measure.unreadable",
    "Expected a readable regular telemetry JSONL file.",
);

pub(super) fn command(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<super::Response, super::Failure> {
    let path = PathBuf::from(operand(args.next())?);
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    let measurement = measure::measure_file(&path).map_err(|_| UNREADABLE)?;
    let report = serde_json::to_value(measurement).map_err(|_| super::OUTPUT)?;
    Ok(super::Response::Json(report))
}
