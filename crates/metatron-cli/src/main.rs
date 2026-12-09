#![forbid(unsafe_code)]

use std::{env, process::ExitCode};

fn main() -> ExitCode {
    metatron_cli::run(env::args_os().skip(1))
}
