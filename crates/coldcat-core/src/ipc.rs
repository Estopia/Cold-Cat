use std::io;
use std::mem::{size_of, MaybeUninit};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut credentials = MaybeUninit::<libc::ucred>::uninit();
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SO_PEERCRED fills the supplied ucred buffer with kernel-authenticated credentials.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length as usize != size_of::<libc::ucred>() {
        return Err(io::Error::other("invalid peer credential length"));
    }
    // The successful call and exact length check ensure the buffer is initialised.
    Ok(unsafe { credentials.assume_init() }.uid)
}

pub fn authorise_peer(stream: &UnixStream, owner_uid: u32) -> io::Result<()> {
    let uid = peer_uid(stream)?;
    if uid == 0 || uid == owner_uid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("daemon access denied for UID {uid}"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;

    #[test]
    fn authenticates_socket_peer() {
        let (stream, _) = UnixStream::pair().unwrap();
        // geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        assert_eq!(peer_uid(&stream).unwrap(), uid);
        authorise_peer(&stream, uid).unwrap();
        if uid != 0 {
            assert_eq!(
                authorise_peer(&stream, uid + 1).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        } else {
            authorise_peer(&stream, 65534).unwrap();
        }
    }

    #[test]
    fn connect_as_test_client() {
        let Some(path) = std::env::var_os("COLDCAT_TEST_SOCKET") else {
            return;
        };
        let mut stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        assert!(response.is_empty());
    }

    #[test]
    fn authorises_owner_and_rejects_another_uid_before_reading() {
        // UID switching is confined to child processes, never the test runner.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o711)).unwrap();
        let path = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        for uid in [65534, 65533] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "ipc::tests::connect_as_test_client"])
                .env("COLDCAT_TEST_SOCKET", &path)
                .uid(uid)
                .gid(uid)
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "client did not connect"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("accepting test client: {err}"),
                }
            };
            assert_eq!(peer_uid(&stream).unwrap(), uid);
            let result = authorise_peer(&stream, 65534);
            if uid == 65534 {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            }
            drop(stream);
            assert!(child.wait().unwrap().success());
        }
    }
}
