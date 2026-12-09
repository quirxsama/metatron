#![forbid(unsafe_code)]

mod control;
mod rpc;
mod strict_json;

use std::{
    env,
    io::{self, BufRead, Write},
    path::Path,
    process::ExitCode,
};

use metatron_core::lifecycle::{ObjectFormat, RunContext};

use control::{Control, Principal};

const MAX_FRAME: usize = 16 * 1024;

fn main() -> ExitCode {
    let Some(control) = launch() else {
        eprintln!(
            "Launch refused. Expected: metatron-mcp <checkpoint-directory> <observer|conductor> \
             <run-id> <backend> <worktree> <sha1|sha256>, matching an existing checkpoint."
        );
        return ExitCode::from(2);
    };
    if serve(
        rpc::Server::new(control),
        io::stdin().lock(),
        io::stdout().lock(),
    )
    .is_err()
    {
        eprintln!("Stdio connection failed.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn launch() -> Option<Control> {
    let mut args = env::args_os().skip(1);
    let directory = args.next()?;
    let principal = match args.next()?.to_str()? {
        "observer" => Principal::Observer,
        "conductor" => Principal::Conductor,
        _ => return None,
    };
    let context = RunContext {
        run_id: args.next()?.into_string().ok()?,
        backend: args.next()?.into_string().ok()?,
        worktree: args.next()?.into_string().ok()?,
    };
    let format = match args.next()?.to_str()? {
        "sha1" => ObjectFormat::Sha1,
        "sha256" => ObjectFormat::Sha256,
        _ => return None,
    };
    if args.next().is_some() {
        return None;
    }
    Control::open(Path::new(&directory), principal, context, format).ok()
}

fn serve(
    mut server: rpc::Server,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let mut frame = Vec::with_capacity(MAX_FRAME);
    let mut oversized = false;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            if oversized || !frame.is_empty() {
                reply(&mut output, &rpc::parse_error())?;
            }
            return Ok(());
        }
        let newline = buf.iter().position(|byte| *byte == b'\n');
        let end = newline.unwrap_or(buf.len());
        oversized |= end > MAX_FRAME - frame.len();
        if !oversized {
            frame.extend_from_slice(&buf[..end]);
        }
        input.consume(end + usize::from(newline.is_some()));
        if newline.is_some() {
            let response = if oversized {
                Some(rpc::parse_error())
            } else {
                server.handle(&frame)
            };
            if let Some(response) = response {
                reply(&mut output, &response)?;
            }
            frame.clear();
            oversized = false;
        }
    }
}

fn reply(output: &mut impl Write, response: &serde_json::Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, response)?;
    output.write_all(b"\n")?;
    output.flush()
}
