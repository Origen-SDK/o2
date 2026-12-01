use crate::{Context, Error, Result};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};

cfg_if! {
    if #[cfg(unix)] {
        use std::fs::File;
        use std::os::unix::fs::PermissionsExt;
    }
}

const MAX_PERMISSIONS: u16 = 0x1FF;

/// See search_backwards_for()
pub fn search_backwards_for_from_pwd(files: Vec<&str>) -> (bool, PathBuf) {
    let base = env::current_dir();
    let base = match base {
        Ok(p) => p,
        Err(_e) => {
            return (false, PathBuf::new());
        }
    };
    search_backwards_for(files, &base)
}

/// Searches backwards (i.e. up towards the file system root) from the given base path for any of the
/// given file(s).
///
/// The directory containing the first one to be found will be returned like (true, dir).
///
/// If they haven't been found by the time the root of the file system is reached then (false, dir) will
/// be returned, where dir is an empty PathBuf.
pub fn search_backwards_for(files: Vec<&str>, base: &Path) -> (bool, PathBuf) {
    let mut aborted = false;
    let mut base = base.to_path_buf();

    log_debug!(
        "Searching backwards from '{}' for '{:?}'",
        base.display(),
        &files
    );

    while !files
        .iter()
        .fold(base.clone(), |acc, p| acc.join(p))
        .is_file()
        && !aborted
    {
        if !base.pop() {
            aborted = true;
        }
    }

    if aborted {
        log_debug!("Not found");
        (false, PathBuf::new())
    } else {
        log_debug!("Found at '{}'", base.display());
        (true, base)
    }
}

/// Similar to `search_backwards_for` but takes a function returning `Result<Some<T>>` if found, `None` otherwise.
/// Returns `Ok(Some<T>)` for the first result and ceases running. If no results are found, returns `Ok(None)`.
pub fn search_backwards_for_first<T, F>(mut start_path: PathBuf, mut func: F) -> Result<Option<T>>
where
    F: FnMut(&Path) -> Result<Option<T>>,
{
    if let Some(res) = func(&start_path)? {
        return Ok(Some(res));
    }

    while start_path.pop() {
        if let Some(res) = func(&start_path)? {
            return Ok(Some(res));
        }
    }
    Ok(None)
}

/// Change the current directory to the given one
pub fn cd(dir: &Path) -> Result<()> {
    env::set_current_dir(&dir).context(&format!("When cd'ing to '{}'", dir.display()))?;
    Ok(())
}

/// Create a symlink, works on Linux or Windows.
/// The dst path will be a symbolic link pointing to the src path.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use origen_metal::utils::file::symlink;
///
/// // Create a symlink at my_file.rs pointing to proj/files/my_file.rs
/// symlink(Path::new("proj/files/my_file.rs"), Path::new("my_file.rs"));
/// ```
pub fn symlink<P: AsRef<Path>, Q: AsRef<Path>>(src: P, dst: Q) -> Result<()> {
    #[cfg(windows)]
    {
        if src.as_ref().is_dir() {
            Ok(std::os::windows::fs::symlink_dir(src, dst)?)
        } else {
            Ok(std::os::windows::fs::symlink_file(src, dst)?)
        }
    }
    #[cfg(unix)]
    {
        Ok(std::os::unix::fs::symlink(src, dst)?)
    }
}

/// Temporarily sets the current dir to the given dir for the duration of the given
/// function and then restores it at the end.
/// An error will be returned if there is a problem switching to the given directory,
/// e.g. if it doesn't exist, otherwise the result from the given function is returned.
///
/// # Examples
///
/// ```no_run
/// use std::path::Path;
/// use origen_metal::utils::file::with_dir;
///
/// let result = with_dir(Path::new("path/to/some/dir"), || {
///   // Do something in that dir
///   Ok(())
/// });
/// ```
pub fn with_dir<T, F>(path: &Path, mut f: F) -> Result<T>
where
    F: FnMut() -> Result<T>,
{
    log_trace!("Changing directory to '{}'", path.display());
    let orig = env::current_dir()?;
    env::set_current_dir(path)?;
    let result = f();
    log_trace!("Restoring directory to '{}'", orig.display());
    env::set_current_dir(&orig)?;
    result
}

#[derive(Debug, Clone, PartialEq)]
pub enum FilePermissions {
    Private,
    Group,
    GroupWritable,
    PublicWithGroupWritable,
    Public,
    WorldWritable,
    Custom(u16),
}

impl FilePermissions {
    pub fn to_str(&self) -> String {
        match self {
            Self::Private => "private".to_string(),
            Self::Group => "group".to_string(),
            Self::GroupWritable => "group_writable".to_string(),
            Self::PublicWithGroupWritable => "public_with_group_writable".to_string(),
            Self::Public => "public".to_string(),
            Self::WorldWritable => "world_writable".to_string(),
            Self::Custom(perms) => format!("custom({:#05o})", perms),
        }
    }

    pub fn to_i(&self) -> u16 {
        match self {
            Self::Private => 0o700,
            Self::Group => 0o750,
            Self::GroupWritable => 0o770,
            Self::PublicWithGroupWritable => 0o775,
            Self::Public => 0o755,
            Self::WorldWritable => 0o777,
            Self::Custom(perms) => *perms,
        }
    }

    pub fn from_str(perms: &str) -> Result<Self> {
        match perms.to_lowercase().as_str() {
            "private" => Ok(Self::Private),
            "group" => Ok(Self::Group),
            "group_writable" => Ok(Self::GroupWritable),
            "public_with_group_writable" => Ok(Self::PublicWithGroupWritable),
            "public" => Ok(Self::Public),
            "world_writable" => Ok(Self::WorldWritable),
            _ => Err(error!("Cannot infer permissions from input '{}'", perms)),
        }
    }

    pub fn from_i(perms: u16) -> Result<Self> {
        match perms {
            0o700 => Ok(Self::Private),
            0o750 => Ok(Self::Group),
            0o770 => Ok(Self::GroupWritable),
            0o775 => Ok(Self::PublicWithGroupWritable),
            0o755 => Ok(Self::Public),
            0o777 => Ok(Self::WorldWritable),
            _ => {
                if perms > MAX_PERMISSIONS {
                    // given value exceeds max Unix permissions. Very likely this is a mistake
                    bail!(
                        "Given permissions {:#o} exceeds maximum supported Unix permissions {:#o}",
                        perms,
                        MAX_PERMISSIONS
                    )
                } else {
                    Ok(Self::Custom(perms))
                }
            }
        }
    }

    #[allow(unused_variables)]
    pub fn apply_to(&self, path: &Path, warn_when_unsupported: bool) -> Result<()> {
        cfg_if! {
            if #[cfg(unix)] {
                let f = File::open(path)?;
                let m = f.metadata()?;
                let mut permissions = m.permissions();
                permissions.set_mode(self.to_i().into());
                f.set_permissions(permissions)?;
                Ok(())
            } else {
                let message = format!(
                    "Changing file permissions to {} is not supported on OS {}",
                    self.to_str(),
                    std::env::consts::OS
                );
                if warn_when_unsupported {
                    // Generate a warning instead of throwing an error
                    crate::LOGGER.warning(&message);
                    Ok(())
                } else {
                    bail!("{}", message)
                }
            }
        }
    }
}

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex_lower(&digest)
}

pub(crate) fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Writer wrapper that hashes every byte written to the underlying writer with SHA-256.
pub(crate) struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> HashingWriter<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    pub(crate) fn finish(mut self) -> std::io::Result<String> {
        self.inner.flush()?;
        Ok(encode_hex_lower(&self.hasher.finalize()))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Normalizes a path lexically for duplicate-destination detection.
pub(crate) fn normalize_dest_path_key(path: &Path) -> String {
    let normalized: PathBuf = path.components().collect();
    let key = normalized.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        key.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        key
    }
}

/// Creates parent directories for the given paths if they do not already exist.
/// Directories are deduplicated and processed in sorted order for deterministic error reporting.
pub(crate) fn create_parent_dirs<'a, I>(paths: I) -> Result<()>
where
    I: IntoIterator<Item = &'a Path>,
{
    let mut dirs = BTreeSet::new();
    for path in paths {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                dirs.insert(parent.to_path_buf());
            }
        }
    }
    for dir in dirs {
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir).map_err(|e| {
                Error::new(&format!(
                    "Failed to create directory '{}': {}",
                    dir.display(),
                    e
                ))
            })?;
        }
    }
    Ok(())
}

/// Writes files in parallel using Rayon, creating parent directories as needed.
///
/// Preserves the input order of `items`. When `compute_digests` is true, hashes the exact bytes
/// written to each file with SHA-256 in the same worker task.
pub(crate) fn write_files_parallel(
    items: Vec<(PathBuf, Vec<u8>)>,
    compute_digests: bool,
) -> Result<Vec<(PathBuf, Option<String>)>> {
    if items.is_empty() {
        return Ok(vec![]);
    }

    let mut seen = HashSet::with_capacity(items.len());
    for (path, _) in &items {
        if path.as_os_str().is_empty() {
            bail!("Destination path must not be empty");
        }
        let key = normalize_dest_path_key(path);
        if !seen.insert(key) {
            bail!("Duplicate destination path '{}'", path.display());
        }
    }

    create_parent_dirs(items.iter().map(|(path, _)| path.as_path()))?;

    let outcomes: Vec<Result<(PathBuf, Option<String>)>> = items
        .into_par_iter()
        .map(|(path, bytes)| {
            std::fs::write(&path, &bytes).map_err(|e| {
                Error::new(&format!("Failed to write file '{}': {}", path.display(), e))
            })?;
            let digest = if compute_digests {
                Some(sha256_hex(&bytes))
            } else {
                None
            };
            Ok((path, digest))
        })
        .collect();

    let mut results = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        results.push(outcome?);
    }
    Ok(results)
}

/// Writes `(dest_path, content)` items in parallel using Rayon, creating parent directories as
/// needed, and returns `(dest_path, sha256_hex)` pairs in the same order as `items`.
pub fn write_files_with_digests(items: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<(PathBuf, String)>> {
    let results = write_files_parallel(items, true)?;
    Ok(results
        .into_iter()
        .map(|(path, digest)| (path, digest.expect("digest computed when requested")))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn sha256_hex_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(&[0x00, 0xff, 0x10, 0xab]),
            "3aa8386c7c29825083f8fdb9d16dbe1720b26a53d6cdcc792f2cb7abbb793428"
        );
    }

    #[test]
    fn hashing_writer_matches_sha256_hex() -> Result<()> {
        let mut buf = Vec::new();
        let mut writer = HashingWriter::new(&mut buf);
        writer.write_all(b"hel")?;
        writer.write_all(b"lo")?;
        let digest = writer.finish()?;
        assert_eq!(buf, b"hello");
        assert_eq!(digest, sha256_hex(b"hello"));
        Ok(())
    }

    #[test]
    fn write_files_with_digests_writes_in_parallel_and_preserves_order() -> Result<()> {
        let dir = tempdir()?;
        let items: Vec<(PathBuf, Vec<u8>)> = (0..32)
            .rev()
            .map(|i| {
                let path = dir
                    .path()
                    .join(format!("group_{}", i % 4))
                    .join(format!("nested_{}", i % 3))
                    .join(format!("file_{:02}.txt", i));
                let content = format!("content for file {}\n", i).into_bytes();
                (path, content)
            })
            .collect();

        let expected_paths: Vec<PathBuf> = items.iter().map(|(p, _)| p.clone()).collect();
        let expected_digests: Vec<String> = items.iter().map(|(_, b)| sha256_hex(b)).collect();

        let result = write_files_with_digests(items)?;
        assert_eq!(result.len(), 32);
        for (idx, (path, digest)) in result.iter().enumerate() {
            assert_eq!(path, &expected_paths[idx]);
            assert_eq!(digest, &expected_digests[idx]);
            let on_disk = std::fs::read(path)?;
            assert_eq!(sha256_hex(&on_disk), *digest);
        }
        Ok(())
    }

    #[test]
    fn write_files_with_digests_handles_empty_input() -> Result<()> {
        assert!(write_files_with_digests(vec![])?.is_empty());
        Ok(())
    }

    #[test]
    fn write_files_with_digests_rejects_duplicate_and_empty_paths() -> Result<()> {
        let dir = tempdir()?;
        let dup_err = write_files_with_digests(vec![
            (dir.path().join("a.txt"), b"1".to_vec()),
            (dir.path().join(".").join("a.txt"), b"2".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(
            dup_err.contains("Duplicate destination path"),
            "{}",
            dup_err
        );

        let empty_err = write_files_with_digests(vec![(PathBuf::new(), b"1".to_vec())])
            .unwrap_err()
            .to_string();
        assert!(
            empty_err.contains("Destination path must not be empty"),
            "{}",
            empty_err
        );
        Ok(())
    }

    #[test]
    fn write_files_with_digests_reports_directory_and_write_errors() -> Result<()> {
        let dir = tempdir()?;
        let blocking_file = dir.path().join("not_a_dir");
        std::fs::write(&blocking_file, b"x")?;
        let err = write_files_with_digests(vec![(blocking_file.join("out.txt"), b"data".to_vec())])
            .unwrap_err()
            .to_string();
        assert!(err.contains("Failed to create directory"), "{}", err);

        let subdir = dir.path().join("existing_dir");
        std::fs::create_dir(&subdir)?;
        let err = write_files_with_digests(vec![(subdir, b"data".to_vec())])
            .unwrap_err()
            .to_string();
        assert!(err.contains("Failed to write file"), "{}", err);
        Ok(())
    }
}
