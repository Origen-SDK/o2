use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyString};
use std::path::PathBuf;

/// Writes `(dest_path, content)` items in parallel using Rayon while releasing the Python GIL,
/// creating parent directories as needed, and returns `(dest_path, sha256_hex)` pairs in the
/// same order as `items`.
///
/// Validation (empty paths, duplicate/aliased destinations) and parent directory creation run
/// before any file write. During parallel writes, all workers finish and the first error in input
/// order is raised, so successful sibling files may remain on disk on partial failure.
#[pyfunction]
pub(crate) fn write_files_with_digests(
    py: Python<'_>,
    items: &PyAny,
) -> PyResult<Vec<(PathBuf, String)>> {
    let iter = items.iter()?;
    let mut prepared: Vec<(PathBuf, Vec<u8>)> = Vec::new();

    for (index, entry) in iter.enumerate() {
        let entry = entry?;
        let (dest_obj, content_obj): (&PyAny, &PyAny) = entry.extract().map_err(|_| {
            PyTypeError::new_err(format!(
                "Item at index {} must be a (dest_path, content) pair",
                index
            ))
        })?;
        let dest_path: PathBuf = dest_obj.extract().map_err(|_| {
            PyTypeError::new_err(format!(
                "Destination path at index {} must be a str or PathLike, got '{}'",
                index,
                dest_obj
                    .get_type()
                    .name()
                    .unwrap_or_else(|_| std::borrow::Cow::Borrowed("unknown"))
            ))
        })?;
        if dest_path.as_os_str().is_empty() {
            return Err(PyValueError::new_err(format!(
                "Destination path at index {} must not be empty",
                index
            )));
        }
        let bytes = if let Ok(text) = content_obj.downcast::<PyString>() {
            text.to_str()?.as_bytes().to_vec()
        } else if let Ok(raw) = content_obj.downcast::<PyBytes>() {
            raw.as_bytes().to_vec()
        } else {
            return Err(PyTypeError::new_err(format!(
                "Content at index {} must be str or bytes, got '{}'",
                index,
                content_obj
                    .get_type()
                    .name()
                    .unwrap_or_else(|_| std::borrow::Cow::Borrowed("unknown"))
            )));
        };
        prepared.push((dest_path, bytes));
    }

    if prepared.is_empty() {
        return Ok(vec![]);
    }

    let base_dir = if prepared.iter().any(|(path, _)| !path.is_absolute()) {
        Some(std::env::current_dir().map_err(|e| {
            origen_metal::Error::new(&format!("Failed to determine current directory: {}", e))
        })?)
    } else {
        None
    };

    let results = py.allow_threads(|| {
        origen_metal::utils::file::write_files_with_digests_with_base(prepared, base_dir.as_deref())
    })?;
    Ok(results)
}
