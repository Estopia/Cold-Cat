use std::io::{BufRead, BufReader, Write};
#[cfg(not(target_os = "linux"))]
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::protocol::{CommandRequest, CommandResponse};
use crate::{ColdCatError, Result, DEFAULT_DAEMON_ADDR};

pub fn send_command(request: CommandRequest) -> Result<CommandResponse> {
    send_command_to(DEFAULT_DAEMON_ADDR, request, Duration::from_secs(2))
}

pub fn send_command_to(
    address: &str,
    request: CommandRequest,
    timeout: Duration,
) -> Result<CommandResponse> {
    #[cfg(not(target_os = "linux"))]
    let addr = address.to_socket_addrs()?.next().ok_or_else(|| {
        ColdCatError::Protocol(format!("no daemon address resolved for {address}"))
    })?;

    #[cfg(not(target_os = "linux"))]
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|err| ColdCatError::Io(format!("connecting to daemon at {address}: {err}")))?;
    #[cfg(target_os = "linux")]
    let mut stream = {
        let stream = UnixStream::connect(address)
            .map_err(|err| ColdCatError::Io(format!("connecting to daemon at {address}: {err}")))?;
        if crate::ipc::peer_uid(&stream)? != 0 {
            return Err(ColdCatError::Protocol(
                "refusing a daemon that is not running as root".to_string(),
            ));
        }
        stream
    };
    #[cfg(target_os = "linux")]
    {
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
    }
    serde_json::to_writer(&mut stream, &request)?;
    stream.write_all(b"\n")?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        return Err(ColdCatError::Protocol(
            "daemon returned an empty response".to_string(),
        ));
    }

    Ok(serde_json::from_str(&line)?)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixListener;

    #[test]
    fn sends_commands_over_authenticated_unix_socket() {
        let dir = tempfile::tempdir().unwrap();
        if dir.path().metadata().unwrap().uid() != 0 {
            return;
        }
        let path = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert!(matches!(
                serde_json::from_str::<CommandRequest>(&line).unwrap(),
                CommandRequest::Status
            ));
            serde_json::to_writer(&mut stream, &CommandResponse::ok("status", None)).unwrap();
            stream.write_all(b"\n").unwrap();
        });
        let response = send_command_to(
            path.to_str().unwrap(),
            CommandRequest::Status,
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(response.ok);
        server.join().unwrap();
    }
}
