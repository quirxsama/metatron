//! Read-only view. Never render goals, paths, host messages or evidence bodies.
use super::{Binding, CHECKPOINT, Error, Failure, OUTPUT, Response, normal};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr},
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    time::Instant,
};

const TERMINAL: Error = Error(
    "tui.terminal_required",
    "Use a terminal for input and output, or use tui --once for JSON.",
);

fn view(binding: &Binding) -> Result<Value, Error> {
    let snapshot = normal::reopen(binding)?
        .runtime
        .snapshot()
        .map_err(|_| CHECKPOINT)?;
    let run = snapshot.run();
    let plan = run.validated_plan().plan();
    let mut tasks = Vec::new();
    for task in &plan.tasks {
        let state = run.state(&task.id).map_err(|_| CHECKPOINT)?;
        tasks.push(
            json!({"id":task.id,"role":task.role,"state":state,"depends_on":task.depends_on}),
        );
    }
    Ok(json!({
        "run_id":run.context().run_id, "revision":snapshot.revision(),
        "state":run.run_state(), "occupied":run.occupied_slots(), "dispatches":run.dispatches(),
        "limit":plan.max_dispatches, "reconcile":run.unreconciled().len(),
        "ready":run.ready(), "tasks":tasks
    }))
}

struct Screen(Termios);

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
        let _ = io::stdout().write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = io::stdout().flush();
    }
}

fn frame(data: &Value, index: usize, width: usize, height: usize) -> String {
    let mut out = String::from("\x1b[H\x1b[2J");
    let mut row = 0;
    let mut line = |text: String| {
        if row < height {
            if row != 0 {
                out.push_str("\r\n");
            }
            out.extend(
                text.chars()
                    .map(|c| {
                        if c.is_ascii_graphic() || c == ' ' {
                            c
                        } else {
                            '?'
                        }
                    })
                    .take(width.saturating_sub(1)),
            );
            row += 1;
        }
    };
    if height < 6 || width < 24 {
        line("q quit | enlarge window".into());
        return out;
    }
    let tasks = data["tasks"]
        .as_array()
        .expect("view always includes tasks");
    line(format!(
        "METATRON  rev {}  {}  {}",
        data["revision"],
        data["state"].as_str().unwrap(),
        data["run_id"].as_str().unwrap()
    ));
    line(format!(
        "Busy {}  Reconcile {}  Dispatch {}/{}",
        data["occupied"], data["reconcile"], data["dispatches"], data["limit"]
    ));
    let count = height - 4;
    let start = index
        .saturating_sub(count / 2)
        .min(tasks.len().saturating_sub(count));
    for (n, task) in tasks.iter().enumerate().skip(start).take(count) {
        line(format!(
            "{} {:<10} {:<10} {}",
            if n == index { ">" } else { " " },
            task["state"].as_str().unwrap(),
            task["role"].as_str().unwrap(),
            task["id"].as_str().unwrap()
        ));
    }
    if let Some(task) = tasks.get(index) {
        line(format!("Needs: {}", task["depends_on"]));
    }
    line("j/k move  r reload  q quit  |  read only".into());
    out
}

pub(super) fn command(args: impl Iterator<Item = OsString>) -> Result<Response, Failure> {
    let mut args = args.peekable();
    let once = args.next_if(|v| v == "--once").is_some();
    let binding = Binding::parse(args)?;
    let mut data = view(&binding)?;
    if once {
        return Ok(Response::Json(data));
    }
    let input = io::stdin();
    let mut output = io::stdout();
    if !input.is_terminal() || !output.is_terminal() {
        return Err(TERMINAL.into());
    }
    let screen = Screen(tcgetattr(&input).map_err(|_| TERMINAL)?);
    let mut raw = screen.0.clone();
    raw.make_raw();
    tcsetattr(&input, OptionalActions::Now, &raw).map_err(|_| TERMINAL)?;
    output
        .write_all(b"\x1b[?1049h\x1b[?25l")
        .map_err(|_| OUTPUT)?;
    let mut index = 0usize;
    let mut last = Instant::now();
    let mut drawn = None;
    loop {
        let size = tcgetwinsize(&output).map_err(|_| TERMINAL)?;
        let key = (index, size.ws_col, size.ws_row);
        if drawn != Some(key) {
            let text = frame(&data, index, size.ws_col.into(), size.ws_row.into());
            output
                .write_all(text.as_bytes())
                .and_then(|_| output.flush())
                .map_err(|_| OUTPUT)?;
            drawn = Some(key);
        }
        let mut refresh = false;
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        match poll(&mut [PollFd::new(&input, PollFlags::IN)], Some(&timeout)) {
            Ok(0) => (),
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => return Err(TERMINAL.into()),
            Ok(_) => {
                let mut b = [0];
                // Stdin's read-ahead buffer can hide queued keys from poll.
                if rustix::io::read(&input, &mut b).map_err(|_| TERMINAL)? == 0 {
                    break;
                }
                match b[0] {
                    b'q' | 3 | 4 => break,
                    b'j' => {
                        index = (index + 1)
                            .min(data["tasks"].as_array().unwrap().len().saturating_sub(1))
                    }
                    b'k' => index = index.saturating_sub(1),
                    b'r' => refresh = true,
                    _ => (),
                }
            }
        }
        if refresh || last.elapsed().as_secs() >= 2 {
            let next = view(&binding)?;
            if next != data || refresh {
                drawn = None;
            }
            data = next;
            last = Instant::now();
        }
    }
    Ok(Response::Interactive)
}
