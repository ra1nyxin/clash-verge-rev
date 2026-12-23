//! Anyone who can read both the local key and the encrypted record can recover the credentials.
use super::{SyncCredentials, decrypt, encrypt};
use anyhow::{Context as _, Result, ensure};
use std::{
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const CONTEXT: &[u8] = b"clash-verge/subscription-sync/credentials/v1";

pub(crate) struct CredentialStore {
    key: PathBuf,
    record: PathBuf,
}

impl CredentialStore {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        let mut name = root
            .file_name()
            .context("Invalid application directory")?
            .to_os_string();
        name.push(".subscription-key");
        Ok(Self {
            key: root.with_file_name(name),
            record: root.join("subscription-sync/credentials.bin"),
        })
    }

    /// Explicit binding or reauthentication only. Loading never creates a key.
    pub(crate) fn save(&self, credentials: &SyncCredentials) -> Result<()> {
        fs::create_dir_all(self.record.parent().context("Invalid credential path")?)?;
        let key = if self.key.try_exists()? {
            self.read_key()?
        } else {
            let mut key = Zeroizing::new([0; 32]);
            getrandom::fill(&mut *key)?;
            write_private(&self.key, &*key)?;
            key
        };
        let mut data = Zeroizing::new(Vec::with_capacity(48 + credentials.token.len()));
        data.extend(credentials.salt);
        data.extend_from_slice(&*credentials.key);
        data.extend_from_slice(credentials.token.as_bytes());
        write_private(&self.record, &encrypt(&key, CONTEXT, &data)?)
    }

    fn read_key(&self) -> Result<Zeroizing<[u8; 32]>> {
        let mut file = open_private(&self.key)?;
        ensure!(file.metadata()?.len() == 32, "Invalid local key");
        let mut bytes = Zeroizing::new([0; 32]);
        file.read_exact(&mut *bytes)?;
        Ok(bytes)
    }

    pub(crate) fn load(&self) -> Result<SyncCredentials> {
        let key = self.read_key()?;
        let mut body = Vec::new();
        open_private(&self.record)?.read_to_end(&mut body)?;
        let data = decrypt(&key, CONTEXT, &body)?;
        ensure!(data.len() > 48, "Invalid credential record");
        Ok(SyncCredentials {
            salt: data[..16].try_into()?,
            key: Zeroizing::new(data[16..48].try_into()?),
            token: Zeroizing::new(std::str::from_utf8(&data[48..])?.to_owned()),
        })
    }

    /// The caller clears its binding and sync baseline after credential removal.
    pub(crate) fn clear(&self) -> Result<()> {
        for path in [&self.record, &self.key] {
            if let Err(err) = fs::remove_file(path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(err.into());
            }
        }
        Ok(())
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_file_name(format!(".subscription-{}.tmp", nanoid::nanoid!()));
    #[cfg(windows)]
    let mut file = crate::core::owner_identity::create_private_current_user_file(&tmp)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?
    };
    let guard = scopeguard::guard(tmp, |p| {
        let _ = fs::remove_file(p);
    });
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    fs::rename(guard.as_path(), path)?;
    let _ = scopeguard::ScopeGuard::into_inner(guard);
    Ok(())
}

#[cfg(windows)]
use crate::core::owner_identity::open_private_current_user_file as open_private;

#[cfg(unix)]
fn open_private(path: &Path) -> Result<fs::File> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0 && meta.uid() == unsafe { libc::geteuid() },
        "Unsafe credential file"
    );
    Ok(file)
}
