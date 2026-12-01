use crate::{Context, Error, Result};
use parking_lot::{Condvar, Mutex};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

cfg_if! {
    if #[cfg(unix)] {
        use std::fs::File;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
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
    hasher: Option<Sha256>,
}

impl<W: Write> HashingWriter<W> {
    #[cfg(test)]
    pub(crate) fn new(inner: W) -> Self {
        Self::with_hashing(inner, true)
    }

    pub(crate) fn with_hashing(inner: W, compute_digest: bool) -> Self {
        Self {
            inner,
            hasher: if compute_digest {
                Some(Sha256::new())
            } else {
                None
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn finish(mut self) -> std::io::Result<String> {
        self.inner.flush()?;
        Ok(encode_hex_lower(
            &self
                .hasher
                .expect("HashingWriter::finish called with hashing disabled")
                .finalize(),
        ))
    }

    pub(crate) fn finish_optional(mut self) -> std::io::Result<Option<String>> {
        self.inner.flush()?;
        Ok(self.hasher.map(|h| encode_hex_lower(&h.finalize())))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        if let Some(hasher) = &mut self.hasher {
            hasher.update(&buf[..written]);
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum DestPathKey {
    #[cfg(unix)]
    ExistingInode(u64, u64),
    #[cfg(windows)]
    ExistingFileId(u32, u64),
    #[cfg(not(windows))]
    Path(PathBuf),
    #[cfg(windows)]
    Path(Vec<u16>),
}

#[cfg(not(windows))]
fn path_to_dest_key(path: PathBuf) -> DestPathKey {
    DestPathKey::Path(path)
}

#[cfg(windows)]
fn path_to_dest_key(path: PathBuf) -> DestPathKey {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|u| {
            if u < 128 {
                (u as u8).to_ascii_lowercase() as u16
            } else {
                u
            }
        })
        .collect();
    DestPathKey::Path(wide)
}

#[cfg(windows)]
fn windows_file_id(path: &Path) -> Option<(u32, u64)> {
    use std::ffi::c_void;
    use std::mem::MaybeUninit;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct ByHandleFileInformation {
        dw_file_attributes: u32,
        ft_creation_time: FileTime,
        ft_last_access_time: FileTime,
        ft_last_write_time: FileTime,
        dw_volume_serial_number: u32,
        n_file_size_high: u32,
        n_file_size_low: u32,
        n_number_of_links: u32,
        n_file_index_high: u32,
        n_file_index_low: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(
            h_file: *mut c_void,
            lp_file_information: *mut ByHandleFileInformation,
        ) -> i32;
    }

    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = MaybeUninit::<ByHandleFileInformation>::uninit();
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let file_index = ((info.n_file_index_high as u64) << 32) | (info.n_file_index_low as u64);
    if info.dw_volume_serial_number == 0 && file_index == 0 {
        return None;
    }
    Some((info.dw_volume_serial_number, file_index))
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|e| {
        Error::new(&format!(
            "Failed to resolve full path for '{}': {}",
            path.display(),
            e
        ))
    })
}

/// Anchors a relative path against `base_dir` (or `env::current_dir()` if `base_dir` is `None`).
/// Absolute and empty paths are returned unchanged.
/// On Windows, drive-relative paths (such as `C:report.txt`) are resolved using full-path
/// semantics rather than relying on `PathBuf::join`, which discards the base and leaves the path
/// drive-relative.
pub fn anchor_path(path: &Path, base_dir: Option<&Path>) -> Result<PathBuf> {
    if path.is_absolute() || path.as_os_str().is_empty() {
        return Ok(path.to_path_buf());
    }
    if let Some(base) = base_dir {
        let joined = base.join(path);
        if joined.is_absolute() {
            return Ok(joined);
        }
        return absolute_path(&joined);
    }
    absolute_path(path)
}

/// Anchors a render output directory against `base_dir` (or `env::current_dir()` if `base_dir` is
/// `None`). Unlike `anchor_path`, an empty relative directory `""` is also anchored to the base
/// directory so subsequent I/O does not depend on `current_dir()`.
pub fn anchor_output_dir(path: &Path, base_dir: Option<&Path>) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    if path.as_os_str().is_empty() {
        return match base_dir {
            Some(base) if base.is_absolute() => Ok(base.to_path_buf()),
            Some(base) if !base.as_os_str().is_empty() => absolute_path(base),
            _ => env::current_dir()
                .map_err(|e| Error::new(&format!("Failed to determine current directory: {}", e))),
        };
    }
    anchor_path(path, base_dir)
}

#[cfg(windows)]
fn windows_disk_drive(path: &Path) -> Option<u8> {
    use std::path::Prefix;
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(d.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(windows)]
fn capture_windows_drive_dirs() -> HashMap<u8, PathBuf> {
    let mut drive_dirs = HashMap::new();
    for (key, value) in env::vars_os() {
        if let Some(key_str) = key.to_str() {
            let bytes = key_str.as_bytes();
            if bytes.len() == 3
                && bytes[0] == b'='
                && bytes[2] == b':'
                && bytes[1].is_ascii_alphabetic()
            {
                let drive = bytes[1].to_ascii_uppercase();
                let dir = PathBuf::from(value);
                if dir.is_absolute() {
                    drive_dirs.insert(drive, dir);
                }
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        if let Some(drive) = windows_disk_drive(&cwd) {
            drive_dirs.insert(drive, cwd);
        }
    }
    drive_dirs
}

/// Snapshot of the render-entry directory context used to anchor output roots and Windows
/// drive-relative paths once (before releasing the Python GIL or entering background I/O).
#[derive(Debug, Clone)]
pub struct PathAnchorContext {
    io_output_dir: PathBuf,
    #[cfg(windows)]
    drive_dirs: HashMap<u8, PathBuf>,
}

impl PathAnchorContext {
    /// Captures the anchored output directory and (on Windows) the per-drive current directories
    /// at render entry.
    pub fn capture(output_dir: &Path, base_dir: Option<&Path>) -> Result<Self> {
        let io_output_dir = anchor_output_dir(output_dir, base_dir)?;
        Ok(Self::from_io_output_dir(io_output_dir))
    }

    /// Wraps a pre-anchored `io_output_dir` together with the current process drive-directory
    /// snapshot.
    pub fn from_io_output_dir(io_output_dir: PathBuf) -> Self {
        Self {
            io_output_dir,
            #[cfg(windows)]
            drive_dirs: capture_windows_drive_dirs(),
        }
    }

    /// Returns the anchored absolute output directory for I/O.
    pub fn io_output_dir(&self) -> &Path {
        &self.io_output_dir
    }

    /// Resolves a Windows drive-relative path (e.g. `C:specs.txt`) against the captured
    /// render-entry drive directory context without consulting the live process working directory.
    pub fn resolve_drive_relative(&self, path: &Path) -> Result<PathBuf> {
        if path.is_absolute() || path.as_os_str().is_empty() {
            return Ok(path.to_path_buf());
        }
        #[cfg(windows)]
        if let Some(drive) = windows_disk_drive(path) {
            let mut resolved = self
                .drive_dirs
                .get(&drive)
                .cloned()
                .unwrap_or_else(|| PathBuf::from(format!("{}:\\", drive as char)));
            for comp in path.components().skip(1) {
                resolved.push(comp.as_os_str());
            }
            return Ok(resolved);
        }
        anchor_path(path, None)
    }
}

/// Remaps an anchored I/O path back to the caller-supplied `display_root` prefix when `path`
/// resides under `io_root`. Paths outside `io_root` (such as explicit absolute paths) are
/// returned unchanged.
pub(crate) fn remap_anchored_path(path: PathBuf, io_root: &Path, display_root: &Path) -> PathBuf {
    if io_root == display_root {
        return path;
    }
    match path.strip_prefix(io_root) {
        Ok(rel) => display_root.join(rel),
        Err(_) => path,
    }
}

fn dest_path_key_inner(path: &Path, depth: u8) -> Result<DestPathKey> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        anchor_path(path, None)?
    };

    if let Ok(canon) = std::fs::canonicalize(&abs) {
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(&canon) {
            return Ok(DestPathKey::ExistingInode(meta.dev(), meta.ino()));
        }
        #[cfg(windows)]
        if let Some((vol, idx)) = windows_file_id(&canon) {
            return Ok(DestPathKey::ExistingFileId(vol, idx));
        }
        return Ok(path_to_dest_key(canon));
    }

    if depth < 16 {
        if let Ok(meta) = std::fs::symlink_metadata(&abs) {
            if meta.file_type().is_symlink() {
                if let Ok(target) = std::fs::read_link(&abs) {
                    let resolved_target = if target.is_absolute() {
                        target
                    } else {
                        abs.parent().unwrap_or_else(|| Path::new("")).join(target)
                    };
                    return dest_path_key_inner(&resolved_target, depth + 1);
                }
            }
        }
    }

    let mut existing_canon: Option<PathBuf> = None;
    let mut tail: Vec<Component<'_>> = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(canon) = std::fs::canonicalize(cur) {
            existing_canon = Some(canon);
            break;
        }
        match cur.parent() {
            Some(parent) => {
                if let Some(comp) = cur.components().next_back() {
                    tail.push(comp);
                }
                if parent == cur {
                    break;
                }
                cur = parent;
            }
            None => break,
        }
    }

    let mut resolved = existing_canon.unwrap_or_else(|| cur.to_path_buf());
    tail.reverse();
    for comp in tail {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(part) => {
                resolved.push(part);
            }
            Component::RootDir | Component::Prefix(_) => {
                resolved.push(comp.as_os_str());
            }
        }
    }

    if resolved != abs {
        if let Ok(canon) = std::fs::canonicalize(&resolved) {
            #[cfg(unix)]
            if let Ok(meta) = std::fs::metadata(&canon) {
                return Ok(DestPathKey::ExistingInode(meta.dev(), meta.ino()));
            }
            #[cfg(windows)]
            if let Some((vol, idx)) = windows_file_id(&canon) {
                return Ok(DestPathKey::ExistingFileId(vol, idx));
            }
            return Ok(path_to_dest_key(canon));
        }
        if depth < 16 {
            if let Ok(meta) = std::fs::symlink_metadata(&resolved) {
                if meta.file_type().is_symlink() {
                    if let Ok(target) = std::fs::read_link(&resolved) {
                        let resolved_target = if target.is_absolute() {
                            target
                        } else {
                            resolved
                                .parent()
                                .unwrap_or_else(|| Path::new(""))
                                .join(target)
                        };
                        return dest_path_key_inner(&resolved_target, depth + 1);
                    }
                }
            }
        }
    }

    Ok(path_to_dest_key(resolved))
}

/// Resolves a destination path to a native identity key for duplicate/collision detection.
pub(crate) fn dest_path_key(path: &Path) -> Result<DestPathKey> {
    dest_path_key_inner(path, 0)
}

fn dest_path_lock_keys_inner(path: &Path, depth: u8, keys: &mut Vec<DestPathKey>) -> Result<()> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|e| Error::new(&format!("Failed to determine current directory: {}", e)))?
            .join(path)
    };

    if let Ok(canon) = std::fs::canonicalize(&abs) {
        keys.push(path_to_dest_key(canon.clone()));
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(&canon) {
            keys.push(DestPathKey::ExistingInode(meta.dev(), meta.ino()));
        }
        #[cfg(windows)]
        if let Some((vol, idx)) = windows_file_id(&canon) {
            keys.push(DestPathKey::ExistingFileId(vol, idx));
        }
        return Ok(());
    }

    if depth < 16 {
        if let Ok(meta) = std::fs::symlink_metadata(&abs) {
            if meta.file_type().is_symlink() {
                if let Ok(target) = std::fs::read_link(&abs) {
                    let resolved_target = if target.is_absolute() {
                        target
                    } else {
                        abs.parent().unwrap_or_else(|| Path::new("")).join(target)
                    };
                    return dest_path_lock_keys_inner(&resolved_target, depth + 1, keys);
                }
            }
        }
    }

    let mut existing_canon: Option<PathBuf> = None;
    let mut tail: Vec<Component<'_>> = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(canon) = std::fs::canonicalize(cur) {
            existing_canon = Some(canon);
            break;
        }
        match cur.parent() {
            Some(parent) => {
                if let Some(comp) = cur.components().next_back() {
                    tail.push(comp);
                }
                if parent == cur {
                    break;
                }
                cur = parent;
            }
            None => break,
        }
    }

    let mut resolved = existing_canon.unwrap_or_else(|| cur.to_path_buf());
    tail.reverse();
    for comp in tail {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(part) => {
                resolved.push(part);
            }
            Component::RootDir | Component::Prefix(_) => {
                resolved.push(comp.as_os_str());
            }
        }
    }

    keys.push(path_to_dest_key(resolved.clone()));
    if resolved != abs {
        if let Ok(canon) = std::fs::canonicalize(&resolved) {
            keys.push(path_to_dest_key(canon.clone()));
            #[cfg(unix)]
            if let Ok(meta) = std::fs::metadata(&canon) {
                keys.push(DestPathKey::ExistingInode(meta.dev(), meta.ino()));
            }
            #[cfg(windows)]
            if let Some((vol, idx)) = windows_file_id(&canon) {
                keys.push(DestPathKey::ExistingFileId(vol, idx));
            }
            return Ok(());
        }
        if depth < 16 {
            if let Ok(meta) = std::fs::symlink_metadata(&resolved) {
                if meta.file_type().is_symlink() {
                    if let Ok(target) = std::fs::read_link(&resolved) {
                        let resolved_target = if target.is_absolute() {
                            target
                        } else {
                            resolved
                                .parent()
                                .unwrap_or_else(|| Path::new(""))
                                .join(target)
                        };
                        return dest_path_lock_keys_inner(&resolved_target, depth + 1, keys);
                    }
                }
            }
        }
    }

    Ok(())
}

struct DestinationLockTable {
    active: Mutex<HashSet<DestPathKey>>,
    available: Condvar,
}

lazy_static! {
    static ref DESTINATION_LOCKS: DestinationLockTable = DestinationLockTable {
        active: Mutex::new(HashSet::new()),
        available: Condvar::new(),
    };
    static ref PUBLICATION_IO_POOL: Option<rayon::ThreadPool> = rayon::ThreadPoolBuilder::new()
        .thread_name(|idx| format!("origen-pub-io-{}", idx))
        .build()
        .ok();
}

#[cfg(all(test, windows))]
pub(crate) static CWD_TEST_LOCK: Mutex<()> = Mutex::new(());

/// RAII guard that holds exclusive publication rights for a set of resolved destination keys
/// across concurrent renderers and batch writers.
pub(crate) struct PublicationLockGuard {
    keys: Vec<DestPathKey>,
}

impl Drop for PublicationLockGuard {
    fn drop(&mut self) {
        if self.keys.is_empty() {
            return;
        }
        let mut active = DESTINATION_LOCKS.active.lock();
        for key in &self.keys {
            active.remove(key);
        }
        DESTINATION_LOCKS.available.notify_all();
    }
}

/// Acquires exclusive publication locks for all destination paths atomically, blocking only when
/// another active writer overlaps on any resolved destination path or inode.
pub(crate) fn acquire_destination_locks<'a, I>(paths: I) -> Result<PublicationLockGuard>
where
    I: IntoIterator<Item = &'a Path>,
{
    let mut unique = HashSet::new();
    let mut keys = Vec::new();
    let mut per_path = Vec::with_capacity(2);
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        per_path.clear();
        dest_path_lock_keys_inner(path, 0, &mut per_path)?;
        for key in per_path.drain(..) {
            if unique.insert(key.clone()) {
                keys.push(key);
            }
        }
    }
    if keys.is_empty() {
        return Ok(PublicationLockGuard { keys });
    }

    let mut active = DESTINATION_LOCKS.active.lock();
    while keys.iter().any(|k| active.contains(k)) {
        DESTINATION_LOCKS.available.wait(&mut active);
    }
    for key in &keys {
        active.insert(key.clone());
    }
    Ok(PublicationLockGuard { keys })
}

/// Resolves destination path collisions in input order, keeping only the last write for each
/// distinct destination while preserving the emission order of surviving entries.
pub(crate) fn dedup_last_write(items: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    if items.len() <= 1 {
        return Ok(items);
    }
    let mut keys = Vec::with_capacity(items.len());
    let mut last_index: HashMap<DestPathKey, usize> = HashMap::with_capacity(items.len());
    for (idx, (path, _)) in items.iter().enumerate() {
        let key = dest_path_key(path)?;
        last_index.insert(key.clone(), idx);
        keys.push(key);
    }
    let mut deduped = Vec::with_capacity(last_index.len());
    for ((idx, item), key) in items.into_iter().enumerate().zip(keys.into_iter()) {
        if last_index.get(&key) == Some(&idx) {
            deduped.push(item);
        }
    }
    Ok(deduped)
}

/// Preflights destination paths in input order before writing so obvious destination errors
/// (such as an existing directory at a file path or a non-directory ancestor) fail before any
/// later files are written.
pub(crate) fn preflight_destinations<'a, I>(paths: I) -> Result<()>
where
    I: IntoIterator<Item = &'a Path>,
{
    for path in paths {
        if path.as_os_str().is_empty() {
            bail!("Destination path must not be empty");
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.is_dir() {
                bail!("Failed to write file '{}': Is a directory", path.display());
            }
        }
        let mut ancestor = path.parent();
        while let Some(dir) = ancestor {
            if dir.as_os_str().is_empty() {
                break;
            }
            if let Ok(meta) = std::fs::metadata(dir) {
                if !meta.is_dir() {
                    bail!(
                        "Failed to create directory '{}': Not a directory",
                        dir.display()
                    );
                }
                break;
            }
            ancestor = dir.parent();
        }
    }
    Ok(())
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

fn validate_unique_destinations(items: &[(PathBuf, Vec<u8>)]) -> Result<()> {
    let mut seen = HashSet::with_capacity(items.len());
    for (path, _) in items {
        if path.as_os_str().is_empty() {
            bail!("Destination path must not be empty");
        }
        let key = dest_path_key(path)?;
        if !seen.insert(key) {
            bail!("Duplicate destination path '{}'", path.display());
        }
    }
    Ok(())
}

fn validate_unique_anchored_destinations(items: &[(PathBuf, PathBuf, Vec<u8>)]) -> Result<()> {
    let mut seen = HashSet::with_capacity(items.len());
    for (display_path, io_path, _) in items {
        if display_path.as_os_str().is_empty() || io_path.as_os_str().is_empty() {
            bail!("Destination path must not be empty");
        }
        let key = dest_path_key(io_path)?;
        if !seen.insert(key) {
            bail!("Duplicate destination path '{}'", display_path.display());
        }
    }
    Ok(())
}

/// Runs `work` on the dedicated publication I/O Rayon pool and blocks the caller thread with a
/// non-cooperative OS wait (`mpsc::sync_channel`), never `ThreadPool::install`. This prevents a
/// caller Rayon worker that is already holding destination locks from cooperatively stealing and
/// executing queued caller-pool tasks that could block on those same destination locks.
fn run_on_publication_io_pool<T: Send + 'static>(
    pool: &rayon::ThreadPool,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    pool.spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        let _ = tx.send(outcome);
    });
    match rx.recv() {
        Ok(Ok(value)) => value,
        Ok(Err(payload)) => std::panic::resume_unwind(payload),
        Err(err) => panic!("Publication I/O pool task terminated unexpectedly: {}", err),
    }
}

fn write_anchored_items_parallel(
    items: Vec<(PathBuf, PathBuf, Vec<u8>)>,
    compute_digests: bool,
) -> Result<Vec<(PathBuf, Option<String>)>> {
    if items.is_empty() {
        return Ok(vec![]);
    }

    validate_unique_anchored_destinations(&items)?;
    create_parent_dirs(items.iter().map(|(_, io_path, _)| io_path.as_path()))?;
    // Re-verify destination identity after creating parent directories so aliases that only
    // become canonicalizable once intermediate directories exist are rejected before writing.
    validate_unique_anchored_destinations(&items)?;

    let write_one = move |(display_path, io_path, bytes): (PathBuf, PathBuf, Vec<u8>)| {
        std::fs::write(&io_path, &bytes).map_err(|e| {
            Error::new(&format!(
                "Failed to write file '{}': {}",
                display_path.display(),
                e
            ))
        })?;
        let digest = if compute_digests {
            Some(sha256_hex(&bytes))
        } else {
            None
        };
        Ok((display_path, digest))
    };

    let outcomes: Vec<Result<(PathBuf, Option<String>)>> = if items.len() <= 1 {
        items.into_iter().map(write_one).collect()
    } else if let Some(pool) = PUBLICATION_IO_POOL.as_ref() {
        run_on_publication_io_pool(pool, move || items.into_par_iter().map(write_one).collect())
    } else {
        items.into_iter().map(write_one).collect()
    };

    let mut results = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        results.push(outcome?);
    }
    Ok(results)
}

/// Writes files sequentially in exact input order, creating each parent directory just before
/// writing and stopping immediately on the first error. Preserves input order and multiplicity.
pub(crate) fn write_files_ordered(items: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<PathBuf>> {
    let mut directories: HashSet<PathBuf> = HashSet::new();
    let mut written = Vec::with_capacity(items.len());
    for (path, bytes) in items {
        if path.as_os_str().is_empty() {
            bail!("Destination path must not be empty");
        }
        if let Some(directory) = path.parent() {
            if !directory.as_os_str().is_empty() && !directories.contains(directory) {
                if !directory.is_dir() {
                    std::fs::create_dir_all(directory).map_err(|e| {
                        Error::new(&format!(
                            "Failed to create directory '{}': {}",
                            directory.display(),
                            e
                        ))
                    })?;
                }
                directories.insert(directory.to_owned());
            }
        }
        std::fs::write(&path, &bytes).map_err(|e| {
            Error::new(&format!("Failed to write file '{}': {}", path.display(), e))
        })?;
        written.push(path);
    }
    Ok(written)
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

    validate_unique_destinations(&items)?;
    create_parent_dirs(items.iter().map(|(path, _)| path.as_path()))?;
    // Re-verify destination identity after creating parent directories so aliases that only
    // become canonicalizable once intermediate directories exist are rejected before writing.
    validate_unique_destinations(&items)?;

    let write_one = move |(path, bytes): (PathBuf, Vec<u8>)| {
        std::fs::write(&path, &bytes).map_err(|e| {
            Error::new(&format!("Failed to write file '{}': {}", path.display(), e))
        })?;
        let digest = if compute_digests {
            Some(sha256_hex(&bytes))
        } else {
            None
        };
        Ok((path, digest))
    };

    let outcomes: Vec<Result<(PathBuf, Option<String>)>> = if items.len() <= 1 {
        items.into_iter().map(write_one).collect()
    } else if let Some(pool) = PUBLICATION_IO_POOL.as_ref() {
        run_on_publication_io_pool(pool, move || items.into_par_iter().map(write_one).collect())
    } else {
        items.into_iter().map(write_one).collect()
    };

    let mut results = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        results.push(outcome?);
    }
    Ok(results)
}

/// Writes `(dest_path, content)` items in parallel using Rayon, creating parent directories as
/// needed, and returns `(dest_path, sha256_hex)` pairs in the same order as `items`.
///
/// Destination validation (empty paths and duplicate or aliased destinations) and parent directory
/// creation run before any file write; if validation fails, no files are written. During the
/// parallel write stage, all worker tasks run to completion and the first error in input order is
/// returned, so sibling files that succeeded may remain on disk when a write error occurs.
pub fn write_files_with_digests(items: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<(PathBuf, String)>> {
    write_files_with_digests_with_base(items, None)
}

/// Writes `(dest_path, content)` items in parallel using a dedicated publication I/O thread pool,
/// anchoring any relative `dest_path` values once against `base_dir` (or `env::current_dir()` when
/// `base_dir` is `None`) for both lock/identity resolution and actual file I/O while preserving
/// the caller-supplied `dest_path` spelling in the returned pairs.
pub fn write_files_with_digests_with_base(
    items: Vec<(PathBuf, Vec<u8>)>,
    base_dir: Option<&Path>,
) -> Result<Vec<(PathBuf, String)>> {
    if items.is_empty() {
        return Ok(vec![]);
    }
    let mut anchored = Vec::with_capacity(items.len());
    for (display_path, bytes) in items {
        let io_path = anchor_path(&display_path, base_dir)?;
        anchored.push((display_path, io_path, bytes));
    }
    write_anchored_files_with_digests(anchored)
}

/// Writes pre-anchored `(display_path, io_path, content)` items in parallel using the dedicated
/// publication I/O thread pool, performing lock/identity resolution and file I/O against `io_path`
/// while preserving `display_path` in the returned `(dest_path, sha256_hex)` pairs.
pub fn write_anchored_files_with_digests(
    anchored: Vec<(PathBuf, PathBuf, Vec<u8>)>,
) -> Result<Vec<(PathBuf, String)>> {
    if anchored.is_empty() {
        return Ok(vec![]);
    }
    validate_unique_anchored_destinations(&anchored)?;
    let _guard =
        acquire_destination_locks(anchored.iter().map(|(_, io_path, _)| io_path.as_path()))?;
    let results = write_anchored_items_parallel(anchored, true)?;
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
    fn hashing_writer_skips_digest_when_disabled() -> Result<()> {
        let mut buf = Vec::new();
        let mut writer = HashingWriter::with_hashing(&mut buf, false);
        writer.write_all(b"hello world")?;
        let digest = writer.finish_optional()?;
        assert_eq!(buf, b"hello world");
        assert_eq!(digest, None);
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

    #[test]
    fn write_files_with_digests_rejects_aliased_destinations_without_writing() -> Result<()> {
        let dir = tempdir()?;
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub)?;
        let direct = dir.path().join("one.txt");
        let via_parent = sub.join("..").join("one.txt");

        let err = write_files_with_digests(vec![
            (direct.clone(), b"first".to_vec()),
            (via_parent, b"second".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("Duplicate destination path"), "{}", err);
        assert!(!direct.exists());

        #[cfg(unix)]
        {
            let real_dir = dir.path().join("real");
            std::fs::create_dir(&real_dir)?;
            let link_dir = dir.path().join("link");
            std::os::unix::fs::symlink(&real_dir, &link_dir)?;
            let err = write_files_with_digests(vec![
                (real_dir.join("a.txt"), b"1".to_vec()),
                (link_dir.join("a.txt"), b"2".to_vec()),
            ])
            .unwrap_err()
            .to_string();
            assert!(err.contains("Duplicate destination path"), "{}", err);
            assert!(!real_dir.join("a.txt").exists());
        }
        Ok(())
    }

    #[test]
    fn write_files_with_digests_mixed_success_and_failure_returns_first_error() -> Result<()> {
        let dir = tempdir()?;
        let ok_first = dir.path().join("ok_first.txt");
        let blocked = dir.path().join("blocked_dir");
        std::fs::create_dir(&blocked)?;
        let ok_second = dir.path().join("ok_second.txt");

        let err = write_files_with_digests(vec![
            (ok_first.clone(), b"first".to_vec()),
            (blocked.clone(), b"cannot-write".to_vec()),
            (ok_second.clone(), b"second".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("Failed to write file"), "{}", err);
        assert!(err.contains("blocked_dir"), "{}", err);
        assert_eq!(std::fs::read(&ok_first)?, b"first");
        assert_eq!(std::fs::read(&ok_second)?, b"second");
        Ok(())
    }

    #[test]
    fn write_files_with_digests_rejects_existing_file_aliased_via_missing_parent() -> Result<()> {
        let dir = tempdir()?;
        let existing = dir.path().join("one.txt");
        std::fs::write(&existing, b"original-bytes")?;
        let via_missing = dir.path().join("missing").join("..").join("one.txt");

        let err = write_files_with_digests(vec![
            (existing.clone(), b"overwrite-a".to_vec()),
            (via_missing.clone(), b"overwrite-b".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("Duplicate destination path"), "{}", err);
        assert_eq!(std::fs::read(&existing)?, b"original-bytes");

        let err_rev = write_files_with_digests(vec![
            (via_missing, b"overwrite-b".to_vec()),
            (existing.clone(), b"overwrite-a".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(
            err_rev.contains("Duplicate destination path"),
            "{}",
            err_rev
        );
        assert_eq!(std::fs::read(&existing)?, b"original-bytes");
        Ok(())
    }

    #[test]
    fn write_files_ordered_preserves_order_multiplicity_and_stops_on_first_error() -> Result<()> {
        let dir = tempdir()?;
        let first = dir.path().join("a.txt");
        let second = dir.path().join("b.txt");
        let paths = write_files_ordered(vec![
            (second.clone(), b"s1".to_vec()),
            (first.clone(), b"f1".to_vec()),
            (second.clone(), b"s2".to_vec()),
        ])?;
        assert_eq!(paths, vec![second.clone(), first.clone(), second.clone()]);
        assert_eq!(std::fs::read(&second)?, b"s2");

        let earlier = dir.path().join("earlier.txt");
        let blocked = dir.path().join("blocked.txt");
        let later = dir.path().join("later.txt");
        std::fs::create_dir(&blocked)?;
        let err = write_files_ordered(vec![
            (earlier.clone(), b"ok".to_vec()),
            (blocked, b"fail".to_vec()),
            (later.clone(), b"never".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("Failed to write file"), "{}", err);
        assert_eq!(std::fs::read(&earlier)?, b"ok");
        assert!(!later.exists());
        Ok(())
    }

    #[test]
    fn destination_locks_serialize_new_to_existing_file_transition() -> Result<()> {
        use std::sync::{Arc, Barrier};
        use std::thread;

        let dir = tempdir()?;
        let shared = dir.path().join("shared.txt");
        let entered_first = Arc::new(Barrier::new(2));
        let shared_c = shared.clone();
        let entered_c = Arc::clone(&entered_first);

        let t1 = thread::spawn(move || -> Result<()> {
            let _guard = acquire_destination_locks([shared_c.as_path()])?;
            std::fs::write(&shared_c, b"first-part-1")?;
            entered_c.wait();
            thread::sleep(std::time::Duration::from_millis(25));
            std::fs::write(&shared_c, b"first-complete")?;
            Ok(())
        });

        entered_first.wait();
        // `shared` now exists on disk while t1 still holds its lock; acquiring the lock here
        // must wait until t1 finishes writing "first-complete".
        let _guard2 = acquire_destination_locks([shared.as_path()])?;
        let seen = std::fs::read(&shared)?;
        assert_eq!(seen, b"first-complete");
        drop(_guard2);

        t1.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn write_files_with_digests_does_not_deadlock_with_rayon_callers() -> Result<()> {
        use std::sync::{mpsc, Arc, Barrier};
        use std::thread;
        use std::time::Duration;

        let dir = tempdir()?;
        let shared = dir.path().join("shared.txt");
        let batch_dir = dir.path().to_path_buf();

        // Scenario 1: All workers in a small 2-thread Rayon pool and an ordinary thread contend
        // on the same destination while writing multi-file batches.
        let (tx, rx) = mpsc::channel();
        let shared_small = shared.clone();
        let batch_dir_small = batch_dir.clone();
        thread::spawn(move || {
            let result: Result<()> = (|| {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(2)
                    .build()
                    .map_err(|e| Error::new(&format!("Failed to build Rayon pool: {}", e)))?;
                let start = Arc::new(Barrier::new(3));

                let s_ord = shared_small.clone();
                let d_ord = batch_dir_small.clone();
                let b_ord = Arc::clone(&start);
                let ord = thread::spawn(move || -> Result<()> {
                    b_ord.wait();
                    let mut items = Vec::with_capacity(32);
                    items.push((s_ord, b"ordinary-thread".to_vec()));
                    for i in 0..31 {
                        items.push((
                            d_ord.join(format!("ord_{:02}.txt", i)),
                            format!("ord-{}", i).into_bytes(),
                        ));
                    }
                    let res = write_files_with_digests(items)?;
                    assert_eq!(res.len(), 32);
                    Ok(())
                });

                let pool_res: Result<()> = pool.install(|| {
                    let outcomes: Vec<Result<()>> = (0..2)
                        .into_par_iter()
                        .map(|worker| {
                            start.wait();
                            let mut items = Vec::with_capacity(16);
                            items.push((
                                shared_small.clone(),
                                format!("worker-{}", worker).into_bytes(),
                            ));
                            for i in 0..15 {
                                items.push((
                                    batch_dir_small.join(format!("w{}_{:02}.txt", worker, i)),
                                    format!("w{}-{}", worker, i).into_bytes(),
                                ));
                            }
                            let res = write_files_with_digests(items)?;
                            assert_eq!(res.len(), 16);
                            Ok(())
                        })
                        .collect();
                    for outcome in outcomes {
                        outcome?;
                    }
                    Ok(())
                });
                pool_res?;
                ord.join().unwrap()?;
                Ok(())
            })();
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(15)).map_err(|_| {
            Error::new("Timed out waiting for small-pool overlapping batch writers")
        })??;

        // Scenario 2: Every worker on the global Rayon pool enters an overlapping call while an
        // ordinary thread holds the destination lock and runs a 32-file parallel batch.
        let (tx2, rx2) = mpsc::channel();
        let shared_global = dir.path().join("shared_global.txt");
        let batch_dir_global = dir.path().to_path_buf();
        thread::spawn(move || {
            let result: Result<()> = (|| {
                let global_threads = rayon::current_num_threads();
                let start = Arc::new(Barrier::new(global_threads + 1));

                let s_ord = shared_global.clone();
                let d_ord = batch_dir_global.clone();
                let b_ord = Arc::clone(&start);
                let ord = thread::spawn(move || -> Result<()> {
                    b_ord.wait();
                    let mut items = Vec::with_capacity(32);
                    items.push((s_ord, b"global-ordinary".to_vec()));
                    for i in 0..31 {
                        items.push((
                            d_ord.join(format!("gord_{:02}.txt", i)),
                            format!("gord-{}", i).into_bytes(),
                        ));
                    }
                    let res = write_files_with_digests(items)?;
                    assert_eq!(res.len(), 32);
                    Ok(())
                });

                let outcomes: Vec<Result<()>> = rayon::broadcast(|ctx| {
                    start.wait();
                    let res = write_files_with_digests(vec![(
                        shared_global.clone(),
                        format!("global-worker-{}", ctx.index()).into_bytes(),
                    )])?;
                    assert_eq!(res.len(), 1);
                    Ok(())
                });
                for outcome in outcomes {
                    outcome?;
                }
                ord.join().unwrap()?;
                Ok(())
            })();
            let _ = tx2.send(result);
        });
        rx2.recv_timeout(Duration::from_secs(15)).map_err(|_| {
            Error::new("Timed out waiting for global-pool overlapping batch writers")
        })??;
        Ok(())
    }

    #[test]
    fn write_files_with_digests_with_base_anchors_relative_paths() -> Result<()> {
        let dir = tempdir()?;
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        std::fs::create_dir_all(&dir_a)?;
        std::fs::create_dir_all(&dir_b)?;
        std::fs::write(dir_b.join("shared.txt"), b"keep-b")?;

        // Anchor relative paths against `dir_a` regardless of process current_dir.
        let rel_shared = PathBuf::from("shared.txt");
        let rel_nested = PathBuf::from("sub").join("extra.txt");
        let results = write_files_with_digests_with_base(
            vec![
                (rel_shared.clone(), b"anchored-a".to_vec()),
                (rel_nested.clone(), b"nested-a".to_vec()),
            ],
            Some(&dir_a),
        )?;

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, rel_shared);
        assert_eq!(results[0].1, sha256_hex(b"anchored-a"));
        assert_eq!(results[1].0, rel_nested);
        assert_eq!(results[1].1, sha256_hex(b"nested-a"));
        assert_eq!(std::fs::read(dir_a.join("shared.txt"))?, b"anchored-a");
        assert_eq!(
            std::fs::read(dir_a.join("sub").join("extra.txt"))?,
            b"nested-a"
        );
        assert_eq!(std::fs::read(dir_b.join("shared.txt"))?, b"keep-b");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn write_files_with_digests_rejects_windows_hard_link_aliases_and_shares_lock_key() -> Result<()>
    {
        let dir = tempdir()?;
        let original = dir.path().join("original.txt");
        let hard_link = dir.path().join("hard_link.txt");
        std::fs::write(&original, b"original-bytes")?;
        std::fs::hard_link(&original, &hard_link)?;

        let err = write_files_with_digests(vec![
            (original.clone(), b"first".to_vec()),
            (hard_link.clone(), b"second".to_vec()),
        ])
        .unwrap_err()
        .to_string();
        assert!(err.contains("Duplicate destination path"), "{}", err);
        assert_eq!(std::fs::read(&original)?, b"original-bytes");
        assert_eq!(std::fs::read(&hard_link)?, b"original-bytes");

        let mut keys_a = Vec::new();
        let mut keys_b = Vec::new();
        dest_path_lock_keys_inner(&original, 0, &mut keys_a)?;
        dest_path_lock_keys_inner(&hard_link, 0, &mut keys_b)?;
        let id_a = keys_a
            .iter()
            .find(|k| matches!(k, DestPathKey::ExistingFileId(_, _)));
        let id_b = keys_b
            .iter()
            .find(|k| matches!(k, DestPathKey::ExistingFileId(_, _)));
        assert!(id_a.is_some(), "expected ExistingFileId in {:?}", keys_a);
        assert_eq!(id_a, id_b);
        Ok(())
    }

    #[test]
    fn write_files_with_digests_does_not_deadlock_on_queued_overlapping_single_thread_pool(
    ) -> Result<()> {
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        let dir = tempdir()?;
        let shared = dir.path().join("shared.txt");
        let extra_a = dir.path().join("extra_a.txt");
        let extra_b = dir.path().join("extra_b.txt");
        let (tx, rx) = mpsc::channel();

        let shared_c = shared.clone();
        let extra_a_c = extra_a.clone();
        let extra_b_c = extra_b.clone();
        thread::spawn(move || {
            let result: Result<()> = (|| {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .map_err(|e| Error::new(&format!("Failed to build test pool: {}", e)))?;
                pool.scope(|s| {
                    let s1 = shared_c.clone();
                    let ea = extra_a_c.clone();
                    s.spawn(move |_| {
                        let res = write_files_with_digests(vec![
                            (s1, b"batch-1".to_vec()),
                            (ea, b"extra-a".to_vec()),
                        ])
                        .expect("first queued batch should succeed");
                        assert_eq!(res.len(), 2);
                    });

                    let s2 = shared_c.clone();
                    let eb = extra_b_c.clone();
                    s.spawn(move |_| {
                        let res = write_files_with_digests(vec![
                            (s2, b"batch-2".to_vec()),
                            (eb, b"extra-b".to_vec()),
                        ])
                        .expect("second queued batch should succeed");
                        assert_eq!(res.len(), 2);
                    });
                });
                Ok(())
            })();
            let _ = tx.send(result);
        });

        rx.recv_timeout(Duration::from_secs(10)).map_err(|_| {
            Error::new(
                "Timed out waiting for queued overlapping batch writes on 1-thread Rayon pool",
            )
        })??;
        assert_eq!(std::fs::read(&extra_a)?, b"extra-a");
        assert_eq!(std::fs::read(&extra_b)?, b"extra-b");
        let final_shared = std::fs::read(&shared)?;
        assert!(
            final_shared == b"batch-1" || final_shared == b"batch-2",
            "unexpected shared content: {:?}",
            final_shared
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn write_anchored_files_with_digests_keeps_windows_drive_relative_target_across_chdir(
    ) -> Result<()> {
        use std::path::Prefix;

        let _cwd_lock = CWD_TEST_LOCK.lock();
        struct CwdGuard(PathBuf);
        impl Drop for CwdGuard {
            fn drop(&mut self) {
                let _ = env::set_current_dir(&self.0);
            }
        }

        let orig_cwd = env::current_dir()?;
        let _cwd_guard = CwdGuard(orig_cwd);

        let dir = tempdir()?;
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        std::fs::create_dir_all(&dir_a)?;
        std::fs::create_dir_all(&dir_b)?;

        let drive_letter = match dir_a.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d as char,
                _ => bail!("Expected disk prefix on Windows tempdir"),
            },
            _ => bail!("Expected drive prefix on Windows tempdir"),
        };

        env::set_current_dir(&dir_a)?;
        let drive_rel = PathBuf::from(format!("{}:report.txt", drive_letter));
        assert!(
            !drive_rel.is_absolute(),
            "drive-relative path must not be absolute"
        );

        // Resolve to a full absolute I/O path before changing directories on the same drive.
        let anchored_io = anchor_path(&drive_rel, None)?;
        assert!(anchored_io.is_absolute());

        // Also verify anchor_path with an explicit base_dir resolves drive-relative paths to full
        // absolute paths rather than leaving them drive-relative.
        let anchored_with_base = anchor_path(&drive_rel, Some(&dir_b))?;
        assert!(anchored_with_base.is_absolute());

        env::set_current_dir(&dir_b)?;
        let results = write_anchored_files_with_digests(vec![(
            drive_rel.clone(),
            anchored_io,
            b"from-dir-a".to_vec(),
        )])?;

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, drive_rel);
        assert_eq!(results[0].1, sha256_hex(b"from-dir-a"));
        assert_eq!(std::fs::read(dir_a.join("report.txt"))?, b"from-dir-a");
        assert!(!dir_b.join("report.txt").exists());
        Ok(())
    }
}
