use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use peekwire_engine::{CaError, CertAuthority};
use tempfile::NamedTempFile;

use crate::private::{read, write_new};

const CERT_FILE: &str = "ca.pem";
const KEY_FILE: &str = "ca-key.pem";
const TOKEN_FILE: &str = "ai-token";
const TOKEN_BYTES: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum CaFileError {
    #[error("cannot read or write the root certificate: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Ca(#[from] CaError),
    /// Making a new one silently would leave the old one trusted.
    #[error("only one of {CERT_FILE} and {KEY_FILE} is present")]
    Incomplete,
}

/// Load the root certificate from `dir`, or make one on the first start.
pub fn load_or_create_ca(dir: &Path) -> Result<CertAuthority, CaFileError> {
    let (cert, key) = (dir.join(CERT_FILE), dir.join(KEY_FILE));
    match (read(&cert)?, read(&key)?) {
        (Some(cert), Some(key)) => Ok(CertAuthority::from_pem(&cert, &key)?),
        // Of a first start that was cut short: the certificate comes last, so
        // nobody can trust it yet.
        (None, Some(_)) => {
            fs::remove_file(&key)?;
            make_ca(&cert, &key, dir)
        }
        (None, None) => make_ca(&cert, &key, dir),
        (Some(_), None) => Err(CaFileError::Incomplete),
    }
}

/// Both files are complete on the disk before either gets its name.
fn make_ca(cert: &Path, key: &Path, dir: &Path) -> Result<CertAuthority, CaFileError> {
    let ca = CertAuthority::generate()?;
    fs::create_dir_all(dir)?;
    // Only the user can read such files.
    let mut new_key = NamedTempFile::new_in(dir)?;
    #[cfg_attr(windows, allow(unused_mut))]
    let mut everyone = tempfile::Builder::new();
    #[cfg(unix)]
    everyone.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644));
    let mut new_cert = everyone.tempfile_in(dir)?;
    for (file, text) in [
        (&mut new_key, ca.key_pem().as_str()),
        (&mut new_cert, ca.cert_pem()),
    ] {
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
    }
    new_key.persist_noclobber(key).map_err(|e| e.error)?;
    if let Err(error) = new_cert.persist_noclobber(cert) {
        let _ = fs::remove_file(key);
        return Err(error.error.into());
    }
    Ok(ca)
}

/// Load the token that AI clients must send, or make one on first use.
pub fn load_or_create_token(dir: &Path) -> io::Result<String> {
    match read(&dir.join(TOKEN_FILE))? {
        Some(token) if token.len() == 2 * TOKEN_BYTES => Ok(token),
        _ => replace_token(dir),
    }
}

/// Make a new token. The old one is worthless from the next start of the server.
pub fn replace_token(dir: &Path) -> io::Result<String> {
    let mut random = [0; TOKEN_BYTES];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    fs::create_dir_all(dir)?;
    let path = dir.join(TOKEN_FILE);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => write_new(&path, &token)?,
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_stays_until_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_token(dir.path()).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(load_or_create_token(dir.path()).unwrap(), first);
        let second = replace_token(dir.path()).unwrap();
        assert_ne!(first, second);
        assert_eq!(load_or_create_token(dir.path()).unwrap(), second);
    }

    #[test]
    fn the_root_is_made_once() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("new/folder");
        let first = load_or_create_ca(&dir).unwrap();
        let second = load_or_create_ca(&dir).unwrap();
        assert_eq!(first.cert_pem(), second.cert_pem());
        assert_eq!(first.key_pem(), second.key_pem());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_file(dir.join(KEY_FILE)).unwrap();
        assert!(matches!(
            load_or_create_ca(&dir),
            Err(CaFileError::Incomplete)
        ));
    }

    #[test]
    fn a_first_start_that_was_cut_short_is_made_up_for() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["", "-----BEGIN PRIV"] {
            fs::write(dir.path().join(KEY_FILE), text).unwrap();
            let ca = load_or_create_ca(dir.path()).unwrap();
            let again = load_or_create_ca(dir.path()).unwrap();
            assert_eq!(ca.cert_pem(), again.cert_pem());
            assert_eq!(dir.path().read_dir().unwrap().count(), 2);
            fs::remove_file(dir.path().join(CERT_FILE)).unwrap();
        }
    }
}
