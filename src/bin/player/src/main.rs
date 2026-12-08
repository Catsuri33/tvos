//! matte-player: the Video Playback API as a service.
//!
//! Everything that plays goes through this process and the shell's player
//! screen (the Video Player API). It runs apart from the shell so a bad file
//! can never take the launcher down. The engine is `matte-playback`; this
//! only carries its commands and events over the socket.

use std::sync::{Arc, Mutex};
use matte_ipc::{Connection, PlayerCommand, PlayerEvent, Server};
use matte_playback::Playback;

fn handle(conn: Connection) {
    // The shell takes the decoder's surfaces (DMA-BUFs) from this process
    // for its video plane (pidfd_getfd): with Yama's ptrace restrictions,
    // only a process named here may.
    if let Some(pid) = conn.peer_pid() {
        let r = unsafe { libc::prctl(libc::PR_SET_PTRACER, pid as libc::c_ulong, 0, 0, 0) };
        if r != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINVAL) {
            log::warn!(
                "can't let the shell (pid {pid}) take video surfaces: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    let writer = Arc::new(Mutex::new(match conn.try_clone() {
        Ok(w) => w,
        Err(e) => return log::error!("{e}"),
    }));
    let playback = Playback::new(move |ev: PlayerEvent| {
        let _ = writer.lock().unwrap().send(&ev);
    });
    let mut conn = conn;
    while let Ok(Some(cmd)) = conn.recv::<PlayerCommand>() {
        playback.submit(cmd);
    }
    // Dropping it closes the title and stops its threads.
    drop(playback);
    log::info!("client disconnected");
}

fn main() {
    matte_ipc::logger::init("player");
    let server = match Server::bind("player") {
        Ok(s) => s,
        Err(e) => {
            log::error!("cannot bind socket: {e}");
            std::process::exit(1);
        }
    };
    matte_playback::remove_stale_covers();
    log::info!("listening on {}", server.path().display());
    server.serve(handle);
}
