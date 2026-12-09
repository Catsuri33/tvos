//! Each service's output, to its log file and the console.

use super::*;

/// A service's log file grows to this, then moves to `<name>.log.1` (one
/// older generation kept): /run is a small tmpfs that also holds the
/// sockets, and a chatty service must not fill it.
pub(super) const LOG_MAX_BYTES: u64 = 1 << 20;

/// Longest line kept whole; a longer one is cut into pieces.
pub(super) const MAX_LINE: u64 = 8192;

/// Copy a child's output (stdout and stderr: one pipe) to its log file and
/// the console. One thread per service owns the file, so rotation can't
/// leave another writer behind in the renamed file. Fails only if no
/// thread can be made.
pub(super) fn pump(
    name: String,
    pipe: File,
    log_dir: PathBuf,
    console: Arc<Console>,
) -> std::io::Result<()> {
    let thread = format!("log-{name}");
    std::thread::Builder::new().name(thread).spawn(move || {
        // On a development build this directory is on the data partition;
        // devlog's syncer thread makes it durable.
        let path = log_dir.join(format!("{name}.log"));
        let mut file = devlog::SyncedFile::create(&path);
        let mut size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut reader = std::io::BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            // Bytes, not `lines()`: output that isn't UTF-8 must not stop
            // the pump (the pipe would fill and block the service).
            match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            let line = String::from_utf8_lossy(&buf);
            console.line(&line);
            if size >= LOG_MAX_BYTES {
                let _ = std::fs::rename(&path, path.with_extension("log.1"));
                file = devlog::SyncedFile::create(&path);
                size = 0;
            }
            if let Some(f) = &mut file {
                f.line(&line);
                size += line.len() as u64 + 1;
            }
        }
    })?;
    Ok(())
}

/// A pipe for a child's stdout and stderr, both ends close-on-exec (the
/// child gets its end as fd 1 and 2, where close-on-exec is cleared).
pub(super) fn log_pipe() -> std::io::Result<(File, OwnedFd)> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { (File::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// The child's stdout and stderr: one pipe, read by a pump thread. Without
/// a pipe or a thread, /dev/null (the service still runs, unlogged).
pub(super) fn log_output(name: &str, log_dir: &Path, console: &Arc<Console>) -> (Stdio, Stdio) {
    let made = log_pipe().and_then(|(r, w)| {
        let w2 = w.try_clone()?;
        pump(name.to_string(), r, log_dir.into(), console.clone())?;
        Ok((Stdio::from(w), Stdio::from(w2)))
    });
    made.unwrap_or_else(|e| {
        log::error!("{name}: no log pipe ({e}); its output is lost");
        (Stdio::null(), Stdio::null())
    })
}
