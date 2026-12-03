use pyo3::basic::CompareOp;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// A first-class typed setup reference value for test program attributes.
///
/// On V93K SMT8, an attribute assigned a `SetupRef` renders directly as
/// `<attr> = setupRef(<reference>);` without quoting or prepending
/// `patterns.` / `specs.`.
#[pyclass(frozen, module = "origen_metal._origen_metal.prog_gen")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SetupRef {
    #[pyo3(get)]
    pub reference: String,
}

#[pymethods]
impl SetupRef {
    #[new]
    pub fn new(reference: &str) -> PyResult<Self> {
        if !origen_metal::prog_gen::is_dotted_identifier(reference) {
            return Err(PyValueError::new_err(format!(
                "Invalid setupRef target '{}': must be a dotted identifier",
                reference
            )));
        }
        Ok(Self {
            reference: reference.to_owned(),
        })
    }

    fn __str__(&self) -> String {
        format!("setupRef({})", self.reference)
    }

    fn __repr__(&self) -> String {
        format!("SetupRef({:?})", self.reference)
    }

    fn __richcmp__(&self, py: Python<'_>, other: &PyAny, op: CompareOp) -> PyResult<PyObject> {
        let other = match other.extract::<PyRef<Self>>() {
            Ok(o) => o,
            Err(_) => return Ok(py.NotImplemented()),
        };
        match op {
            CompareOp::Eq => Ok((self.reference == other.reference).to_object(py)),
            CompareOp::Ne => Ok((self.reference != other.reference).to_object(py)),
            _ => Ok(py.NotImplemented()),
        }
    }

    fn __hash__(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.reference.hash(&mut hasher);
        hasher.finish()
    }
}

/// Convenience constructor returning a `SetupRef` for the given dotted reference string.
#[pyfunction]
pub fn setup_ref(reference: &str) -> PyResult<SetupRef> {
    SetupRef::new(reference)
}
