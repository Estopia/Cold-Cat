use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use anyhow::{bail, Context, Result};

pub fn load_owner(path: &Path) -> Result<u32> {
    let parent = path.parent().context("owner configuration has no parent")?;
    let directory = fs::symlink_metadata(parent)?;
    if !directory.is_dir() || directory.uid() != 0 || directory.mode() & 0o022 != 0 {
        bail!("owner configuration directory must be root-owned without group/other write access");
    }
    let metadata = fs::symlink_metadata(path).with_context(|| {
        format!(
            "reading {}; run the Linux installer to configure an owner",
            path.display()
        )
    })?;
    if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o777 != 0o600 {
        bail!(
            "{} must be a root-owned, mode-0600 regular file",
            path.display()
        );
    }
    fs::read_to_string(path)?
        .trim()
        .parse()
        .with_context(|| format!("invalid owner UID in {}", path.display()))
}

pub fn bind(path: &Path) -> Result<UnixListener> {
    let parent = path.parent().context("socket has no parent directory")?;
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        bail!(
            "{} must be a root-owned directory without group/other write access",
            parent.display()
        );
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.file_type().is_socket() || metadata.uid() != 0 {
                bail!("refusing to replace unsafe socket path {}", path.display());
            }
            match UnixStream::connect(path) {
                Ok(_) => bail!("a daemon is already listening at {}", path.display()),
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(path).context("removing stale daemon socket")?;
                }
                Err(err) => return Err(err).context("checking existing daemon socket"),
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).context("checking daemon socket path"),
    }
    let listener = UnixListener::bind(path).context("binding daemon Unix socket")?;
    // The directory prevents replacement; every connection is authorised by peer UID.
    fs::set_permissions(path, fs::Permissions::from_mode(0o666))?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn owner_configuration_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        if fs::metadata(dir.path()).unwrap().uid() != 0 {
            return;
        }
        let path = dir.path().join("owner.uid");
        assert!(load_owner(&path).is_err());
        fs::write(&path, "65534\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(load_owner(&path).unwrap(), 65534);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(load_owner(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, "not a UID").unwrap();
        assert!(load_owner(&path).is_err());
        let link = dir.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(load_owner(&link).is_err());
    }

    #[test]
    fn socket_binding_preserves_live_listener_and_replaces_stale_socket() {
        let dir = tempfile::tempdir().unwrap();
        if fs::metadata(dir.path()).unwrap().uid() != 0 {
            return;
        }
        let path = dir.path().join("daemon.sock");
        fs::write(&path, "do not replace").unwrap();
        assert!(bind(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "do not replace");
        fs::remove_file(&path).unwrap();
        let listener = bind(&path).unwrap();
        assert!(bind(&path).is_err());
        drop(listener);
        let listener = bind(&path).unwrap();
        drop(listener);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(bind(&path).is_err());
    }
}
