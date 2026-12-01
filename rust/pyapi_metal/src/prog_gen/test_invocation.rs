use super::Test;
use super::{extract_mapping_entries, src_caller_meta};
use super::{to_limit_param_value, to_param_value};
use crate::prog_gen::flow_options;
use origen_metal::ast::Node;
use origen_metal::prog_gen::{flow_api, Limit, LimitSelector, ParamValue, SupportedTester, PGM};
use origen_metal::Result;
use pyo3::exceptions::PyAttributeError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// A test invocation models a particular call (or invocation) of a test from a test flow,
/// on the V93K a TestInvocation maps to a TestSuite, while a Test maps to a TestMethod.
/// See the Test description for comments on the multiple ID fields.
#[pyclass]
#[derive(Debug, Clone)]
pub struct TestInvocation {
    #[pyo3(get)]
    pub name: String,
    pub tester: SupportedTester,
    pub id: usize,
}

#[pymethods]
impl TestInvocation {
    pub fn set_test_obj(&mut self, test: Test) -> PyResult<()> {
        if !test.tester.is_compatible_with(&self.tester) {
            return Err(PyAttributeError::new_err(format!(
                "Attempted to associate a test for '{}' with an invocation for '{}'",
                test.tester, self.tester
            )));
        }
        flow_api::assign_test_to_invocation(self.id, test.id, src_caller_meta())?;
        Ok(())
    }

    pub fn set_lo_limit(&self, value: &PyAny) -> PyResult<()> {
        let value = match to_limit_param_value(value)? {
            None => None,
            Some(x) => Some(Limit {
                kind: origen_metal::prog_gen::LimitType::GTE,
                value: x,
                unit: None,
            }),
        };
        flow_api::set_test_limit(
            None,
            Some(self.id),
            LimitSelector::Lo,
            value,
            src_caller_meta(),
        )?;
        Ok(())
    }

    pub fn set_hi_limit(&self, value: &PyAny) -> PyResult<()> {
        let value = match to_limit_param_value(value)? {
            None => None,
            Some(x) => Some(Limit {
                kind: origen_metal::prog_gen::LimitType::LTE,
                value: x,
                unit: None,
            }),
        };
        flow_api::set_test_limit(
            None,
            Some(self.id),
            LimitSelector::Hi,
            value,
            src_caller_meta(),
        )?;
        Ok(())
    }

    fn __setattr__(&mut self, name: &str, value: &PyAny) -> PyResult<()> {
        // Specials for platform specific attributes
        if name == "test_method" && self.is_v93k() {
            let test = value.extract::<Test>()?;
            return self.set_test_obj(test);
        }
        self.set_attr(name, to_param_value(value)?, false)?;
        Ok(())
    }

    #[pyo3(name = "set_attr", signature=(name, value=None, allow_missing=false))]
    pub fn py_set_attr(
        &mut self,
        name: &str,
        value: Option<&PyAny>,
        allow_missing: bool,
    ) -> PyResult<()> {
        if name == "test_method" && self.is_v93k() {
            if let Some(v) = value {
                if let Ok(test) = v.extract::<Test>() {
                    return self.set_test_obj(test);
                }
            }
        }
        let value = match value {
            Some(x) if !x.is_none() => to_param_value(x)?,
            _ => None,
        };
        flow_api::set_test_attr(self.id, name, value, allow_missing, src_caller_meta())?;
        Ok(())
    }

    /// Sets multiple attributes from a mapping in a single call, matching `set_attr` semantics.
    #[pyo3(signature=(attrs, allow_missing=false))]
    pub fn set_attrs(&mut self, attrs: &PyAny, allow_missing: bool) -> PyResult<()> {
        let entries = extract_mapping_entries(attrs)?;
        if entries.is_empty() {
            return Ok(());
        }
        let meta = src_caller_meta();
        let mut nodes: Vec<Node<PGM>> = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            if name == "test_method" && self.is_v93k() {
                if let Ok(test) = value.extract::<Test>() {
                    if !test.tester.is_compatible_with(&self.tester) {
                        return Err(PyAttributeError::new_err(format!(
                            "Attempted to associate a test for '{}' with an invocation for '{}'",
                            test.tester, self.tester
                        )));
                    }
                    nodes.push(Node::new_with_meta(
                        PGM::AssignTestToInv(self.id, test.id),
                        meta.clone(),
                    ));
                    continue;
                }
            }
            let param = if value.is_none() {
                None
            } else {
                to_param_value(value)?
            };
            nodes.push(Node::new_with_meta(
                PGM::SetAttr(self.id, name, param, allow_missing),
                meta.clone(),
            ));
        }
        flow_api::push_nodes(nodes)?;
        Ok(())
    }
}

impl TestInvocation {
    fn is_v93k(&self) -> bool {
        matches!(
            self.tester,
            SupportedTester::V93KSMT7 | SupportedTester::V93KSMT8 | SupportedTester::V93K
        )
    }

    pub fn new(
        name: String,
        tester: SupportedTester,
        allow_missing: bool,
        kwargs: Option<&PyDict>,
    ) -> Result<TestInvocation> {
        let id = flow_api::define_test_invocation(&name, &tester, src_caller_meta())?;

        let t = TestInvocation {
            name: name,
            tester: tester,
            id: id,
        };

        if let Some(kwargs) = kwargs {
            for (k, v) in kwargs {
                if let Ok(name) = k.extract::<String>() {
                    if !flow_options::is_flow_option(&name) {
                        if name == "lo_limit" {
                            t.set_lo_limit(v)?;
                        } else if name == "hi_limit" {
                            t.set_hi_limit(v)?;
                        } else {
                            t.set_attr(&name, to_param_value(v)?, allow_missing)?;
                        }
                    }
                } else {
                    bail!("Illegal attribute name type '{}', should be a String", k);
                }
            }
        }
        Ok(t)
    }

    pub fn set_attr(
        &self,
        name: &str,
        value: Option<ParamValue>,
        allow_missing: bool,
    ) -> Result<()> {
        flow_api::set_test_attr(self.id, name, value, allow_missing, src_caller_meta())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prog_gen::tester_apis::IGXL;

    #[test]
    fn rust_set_attr_api_remains_available() -> Result<()> {
        origen_metal::FLOW.reset();
        origen_metal::FLOW.start("rust_set_attr_test")?;
        let inv = IGXL::new(Some("ULTRAFLEX".to_string()))?.new_flow_line(false, None)?;
        inv.set_attr("number", Some(ParamValue::UInt(42)), false)?;
        origen_metal::FLOW.reset();
        Ok(())
    }
}
