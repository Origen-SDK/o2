use super::flow_options::ResultOptions;
use origen_metal::prog_gen::SupportedTester;
use origen_metal::prog_gen::{flow_api, FlowID, GroupType};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyType};

#[pyclass]
#[derive(Debug, Clone)]
pub struct Group {
    #[pyo3(get, set)]
    pub name: String,
    pub tester: Option<SupportedTester>,
    pub kind: GroupType,
    ref_id: usize,
    flow_id: Option<FlowID>,
    pub open_conditions: Option<Vec<usize>>,
    repeat: bool,
    result_options: Option<ResultOptions>,
    file_beside_caller: bool,
    file_name: Option<String>,
}

impl Group {
    pub fn new(
        name: String,
        tester: Option<SupportedTester>,
        kind: GroupType,
        flow_id: Option<FlowID>,
    ) -> Group {
        Self::new_with_file_options(name, tester, kind, flow_id, false, None)
    }

    pub fn new_with_file_options(
        name: String,
        tester: Option<SupportedTester>,
        kind: GroupType,
        flow_id: Option<FlowID>,
        file_beside_caller: bool,
        file_name: Option<String>,
    ) -> Group {
        Group {
            name: name,
            tester: tester,
            kind: kind,
            flow_id: flow_id,
            ref_id: 0,
            open_conditions: None,
            repeat: false,
            result_options: None,
            file_beside_caller,
            file_name,
        }
    }

    pub fn new_repeat(
        name: String,
        flow_id: Option<FlowID>,
        result_options: ResultOptions,
    ) -> Group {
        Group {
            name,
            tester: None,
            kind: GroupType::Flow,
            flow_id,
            ref_id: 0,
            open_conditions: None,
            repeat: true,
            result_options: Some(result_options),
            file_beside_caller: false,
            file_name: None,
        }
    }
}

#[pymethods]
impl Group {
    fn __enter__(&mut self) -> PyResult<Group> {
        if self.repeat {
            self.ref_id = flow_api::start_repeat_sub_flow(&self.name, self.flow_id.clone(), None)?;
        } else {
            self.ref_id = flow_api::start_group_with_options(
                self.name.clone(),
                self.tester.clone(),
                self.kind.clone(),
                self.flow_id.clone(),
                self.file_beside_caller,
                self.file_name.clone(),
                None,
            )?;
        }
        Ok(self.clone())
    }

    fn __exit__(
        &mut self,
        _ty: Option<&PyType>,
        _value: Option<&PyAny>,
        _traceback: Option<&PyAny>,
    ) -> PyResult<bool> {
        let close_self = flow_api::end_block(self.ref_id);
        let apply_results = if close_self.is_ok() && self.repeat && _ty.is_none() {
            match (&self.flow_id, &self.result_options) {
                (Some(fid), Some(opts)) if opts.has_any() => opts.apply(fid),
                _ => Ok(()),
            }
        } else {
            Ok(())
        };
        let mut close_cond_err = None;
        if let Some(ref_ids) = &self.open_conditions {
            for id in ref_ids {
                if let Err(e) = flow_api::end_block(*id) {
                    if close_cond_err.is_none() {
                        close_cond_err = Some(e);
                    }
                }
            }
        }
        close_self?;
        apply_results?;
        if let Some(e) = close_cond_err {
            return Err(e.into());
        }
        Ok(false)
    }
}
