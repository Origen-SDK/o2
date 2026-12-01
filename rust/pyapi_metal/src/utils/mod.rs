mod differ;
pub mod file;
pub mod ldap;
pub mod mailer;
pub mod param_str;
pub mod revision_control;
pub mod version;

use pyo3::prelude::*;
use version::Version;

pub(crate) fn define(py: Python, parent: &PyModule) -> PyResult<()> {
    let subm = PyModule::new(py, "utils")?;
    revision_control::define(py, subm)?;
    ldap::define(py, subm)?;
    differ::define(py, subm)?;
    mailer::define(py, subm)?;
    param_str::define(py, subm)?;
    subm.add_class::<Version>()?;
    subm.add_wrapped(wrap_pyfunction!(file::write_files_with_digests))?;
    parent.add_submodule(subm)?;
    Ok(())
}
