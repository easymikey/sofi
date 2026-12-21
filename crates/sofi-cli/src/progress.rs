use std::{
    io::{self, Write as _},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

const DELAY: Duration = Duration::from_millis(150);
const TICK: Duration = Duration::from_millis(100);

/// Shows a delayed spinner on stderr while `work` runs on the calling thread.
///
/// Use a short, single-line label and leave stderr unlocked and quiet until this returns.
pub(crate) fn during<T>(enabled: bool, label: &'static str, work: impl FnOnce() -> T) -> T {
    if !enabled {
        return work();
    }

    thread::scope(|scope| {
        // Returning or unwinding drops the sender and wakes the spinner before the scope joins it.
        let (_running, stop) = mpsc::sync_channel(0);
        let _spinner = thread::Builder::new().spawn_scoped(scope, move || spin(label, &stop));
        work()
    })
}

fn spin(label: &str, stop: &Receiver<()>) {
    if stop.recv_timeout(DELAY) == Err(RecvTimeoutError::Timeout) {
        let mut stderr = io::stderr();
        drop(animate(&mut stderr, label, stop));
        drop(stderr.write_all(b"\r\x1b[2K"));
    }
}

fn animate(stderr: &mut io::Stderr, label: &str, stop: &Receiver<()>) -> io::Result<()> {
    write!(stderr, "\r{label} |")?;
    let frames = [b"\x08/", b"\x08-", b"\x08\\", b"\x08|"].into_iter().cycle();
    for frame in frames.take_while(|_| stop.recv_timeout(TICK) == Err(RecvTimeoutError::Timeout)) {
        stderr.write_all(frame)?;
    }
    Ok(())
}
