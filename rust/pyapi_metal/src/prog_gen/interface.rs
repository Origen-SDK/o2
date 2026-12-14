use super::flow_options;
use super::src_caller_meta;
use super::tester_apis::IGXL;
use super::{Condition, Group, Loop, Resources, Test, TestInvocation};
use origen_metal::prog_gen::{
    flow_api, BinType, FlowCondition, FlowID, GroupType, LoopCount, ResourcesType, SupportedTester,
};
use origen_metal::Result;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyDict, PyLong, PyString, PyTuple};
use std::collections::HashSet;
use std::str::FromStr;

pub fn define(py: Python, m: &PyModule) -> PyResult<()> {
    let subm = PyModule::new(py, "interface")?;
    subm.add_class::<PyInterface>()?;
    m.add_submodule(subm)?;
    Ok(())
}

#[pyclass(subclass)]
#[derive(Debug)]
pub struct PyInterface {
    //python_testers: HashMap<String, PyObject>,
    //instantiated_testers: HashMap<String, PyObject>,
    //metadata: Vec<PyObject>,
}

#[pymethods]
impl PyInterface {
    #[new]
    fn new() -> Self {
        PyInterface {}
    }

    #[setter]
    fn set_description(&self, desc: String) -> PyResult<()> {
        flow_api::flow_description(desc.trim().to_string(), None)?;
        Ok(())
    }

    #[setter]
    fn set_name_override(&self, name: String) -> PyResult<()> {
        flow_api::flow_name_override(name.trim().to_string(), None)?;
        Ok(())
    }

    #[setter(resources_filename)]
    fn _set_resources_filename(&self, path: String) -> PyResult<()> {
        Err(PyTypeError::new_err(format!(
            "The resources filename should be set like this: flow.set_resources_filename(\"{}\")",
            path
        )))
    }

    fn set_resources_filename(&mut self, path: String, kind: Option<String>) -> PyResult<()> {
        let kind = match kind {
            None => ResourcesType::All,
            Some(n) => match ResourcesType::from_str(&n) {
                Ok(n) => n,
                Err(e) => {
                    return Err(PyTypeError::new_err(format!(
                        "Illegal resources filename kind: {}",
                        e
                    )))
                }
            },
        };
        flow_api::set_resources_filename(path, kind, None)?;
        Ok(())
    }

    /// Add a test to the flow
    #[pyo3(signature=(test_obj, allow_missing=false, **kwargs))]
    fn add_test(
        &self,
        test_obj: &PyAny,
        allow_missing: bool,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        self.add_test_impl(test_obj, allow_missing, kwargs, false)
    }

    /// Re-execute an already-declared test suite in the current flow without emitting a
    /// duplicate suite declaration on testers with flow-scoped suite blocks (e.g. V93K SMT8).
    /// On other testers, executes the test normally.
    #[pyo3(signature=(test_obj, allow_missing=false, **kwargs))]
    fn repeat_test(
        &self,
        test_obj: &PyAny,
        allow_missing: bool,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        self.add_test_impl(test_obj, allow_missing, kwargs, true)
    }

    /// Add a cz test to the flow
    #[pyo3(signature=(test_obj, cz_setup, **kwargs))]
    fn add_cz_test(
        &self,
        test_obj: &PyAny,
        cz_setup: String,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        let id = flow_options::get_flow_id(kwargs)?;

        if let Ok(t) = test_obj.extract::<TestInvocation>() {
            flow_api::execute_cz_test(t.id, cz_setup, id, src_caller_meta())?;
        } else if let Ok(t) = test_obj.extract::<Test>() {
            flow_api::execute_cz_test(t.id, cz_setup, id, src_caller_meta())?;
        } else {
            return Err(PyTypeError::new_err(format!(
                "add_cz_test must be given a valid test object, this is something else: {:?}",
                test_obj
            )));
        }
        Ok(())
    }

    /// Render the given string directly to the current flow
    fn render_str(&self, text: String) -> PyResult<()> {
        flow_api::render(text, None)?;
        Ok(())
    }

    fn log(&self, text: String) -> PyResult<()> {
        flow_api::log(text, None)?;
        Ok(())
    }

    #[pyo3(signature=(name, **kwargs))]
    fn group(&mut self, name: String, kwargs: Option<&PyDict>) -> PyResult<Group> {
        let file_beside_caller = flow_options::get_bool_option("file_beside_caller", kwargs)?;
        let file_name = flow_options::get_optional_string_option("file_name", kwargs)?;
        if let Some(ref custom) = file_name {
            flow_api::validate_flow_file_name(custom)
                .map_err(|e| PyValueError::new_err(e.to_string()))?;
        }
        if flow_options::get_bool_option("repeat", kwargs)? {
            if name.trim().is_empty() || name.contains('\n') || name.contains('\r') {
                return Err(PyValueError::new_err(format!(
                    "Repeated sub-flow name '{}' is invalid; expected a non-empty single-line name",
                    name
                )));
            }
            if file_beside_caller {
                return Err(PyValueError::new_err(
                    "group(..., repeat=True) does not accept file_beside_caller=True; \
                     a repeated group re-executes the declared sub-flow without writing a file",
                ));
            }
            if file_name.is_some() {
                return Err(PyValueError::new_err(
                    "group(..., repeat=True) does not accept file_name; \
                     a repeated group re-executes the declared sub-flow without writing a file",
                ));
            }
            if flow_options::get_bool_option("bypass", kwargs)? {
                return Err(PyValueError::new_err(
                    "group(..., repeat=True) does not accept bypass=True; bypass is inherited from the declared sub-flow",
                ));
            }
            let result_options = flow_options::extract_result_options(kwargs)?;
            let flow_id = if flow_options::has_explicit_id(kwargs)? || result_options.has_any() {
                Some(flow_options::get_flow_id(kwargs)?)
            } else {
                None
            };
            let (mut g, ref_ids) = flow_options::wrap_in_conditions(kwargs, true, || {
                Ok(Group::new_repeat(name, flow_id, result_options))
            })?;
            g.open_conditions = ref_ids;
            return Ok(g);
        }
        let id = flow_options::get_flow_id(kwargs)?;
        let (mut g, ref_ids) = flow_options::wrap_in_conditions(kwargs, true, || {
            let g = Group::new_with_file_options(
                name,
                None,
                GroupType::Flow,
                Some(id),
                file_beside_caller,
                file_name,
            );
            Ok(g)
        })?;
        let mut ref_ids = ref_ids.unwrap_or_default();
        let mut bypass = false;
        if let Some(kwargs) = kwargs {
            if let Some(v) = kwargs.get_item("bypass")? {
                bypass = v.is_truthy()?;
            }
        }
        if bypass {
            // Opened inside any conditions, so it is closed first (ref_ids is innermost first)
            ref_ids.insert(0, flow_api::start_bypass_sub_flows(src_caller_meta())?);
        }
        g.open_conditions = if ref_ids.is_empty() {
            None
        } else {
            Some(ref_ids)
        };
        Ok(g)
    }

    /// Call an external flow, one that the program has but doesn't generate, without generating
    /// a child flow file. For V93K SMT8, the path is the flow's qualified dotted path, e.g.
    /// `pkg.flows.POWERDOWN`, and params are its inputs. For UltraFLEX, it is the name of the
    /// flow sheet that a `call` line calls, e.g. `Flow_powerdown`, which takes no params. Other
    /// testers reject it.
    #[pyo3(signature=(path, name=None, params=None, bypass=false, **kwargs))]
    fn call_external_flow(
        &self,
        path: &str,
        name: Option<&str>,
        params: Option<&PyAny>,
        bypass: bool,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        super::call_external_flow_impl(path, name, params, bypass, kwargs)
    }

    /// Re-execute an already-declared sub-flow or flow-group instance in the same flow without
    /// emitting a duplicate child flow file or duplicate setup declaration.
    #[pyo3(signature=(name, **kwargs))]
    fn repeat_sub_flow(&self, name: &str, kwargs: Option<&PyDict>) -> PyResult<()> {
        super::repeat_sub_flow_impl(name, kwargs)
    }

    /// Repeats the flow content generated within the returned context manager count times.
    /// The count is a number from 1, or the name of a flow variable which holds it when the loop
    /// starts. Like a hand-written V93K SMT8 for loop, a loop to a variable is not guarded, the
    /// variable must be at least 1 when the loop starts.
    /// The iteration number, counting up from start through count values (or down to start when
    /// descending), is available within the loop as the given flow variable.
    /// Flow options, e.g. if_enable, are applied to the whole loop.
    #[pyo3(signature=(count, variable="index".to_string(), descending=false, start=1, **kwargs))]
    fn r#loop(
        &mut self,
        count: &PyAny,
        variable: String,
        descending: bool,
        start: i64,
        kwargs: Option<&PyDict>,
    ) -> PyResult<Loop> {
        let count = loop_count(count)?;
        let (mut l, ref_ids) = flow_options::wrap_in_conditions(kwargs, true, || {
            Ok(Loop::new(count, variable, descending, start))
        })?;
        l.open_conditions = ref_ids;
        Ok(l)
    }

    /// Set the given flow flag, or clear it when state is false
    #[pyo3(signature=(name, state=true))]
    fn set_flag(&mut self, name: String, state: bool) -> PyResult<()> {
        flow_api::set_flag(name, state, src_caller_meta())?;
        Ok(())
    }

    /// Assign a value, a number or a tester expression, to the given flow variable
    fn set_variable(&mut self, name: String, value: String) -> PyResult<()> {
        flow_api::set_variable(name, value, src_caller_meta())?;
        Ok(())
    }

    /// Declare the given flow variable, keeping the case of its name, as an output of the
    /// current flow without assigning it, e.g. a variable which a test method sets natively.
    /// Must be called at flow level, not within a condition or loop.
    fn declare_output_variable(&mut self, name: String) -> PyResult<()> {
        flow_api::declare_output_variable(name, src_caller_meta())?;
        Ok(())
    }

    /// Declare the given flow variable, keeping the case of its name, as an input of the
    /// current flow without reading it, e.g. a value which the flow only passes down to its
    /// sub-flows. A sub-flow receives it only if it reads or declares it too.
    /// Must be called at flow level, not within a condition or loop.
    fn declare_input_variable(&mut self, name: String) -> PyResult<()> {
        flow_api::declare_input_variable(name, src_caller_meta())?;
        Ok(())
    }

    /// Declare that the given flag, when set in the current flow or in any of its sub-flows,
    /// is local to the flows which read it: it is passed out of the flow which sets it only as
    /// far as the highest enclosing flow in which another flow reads it, rather than to every
    /// enclosing flow. Must be called at flow level, not within a condition or loop.
    fn declare_local_flag(&mut self, name: String) -> PyResult<()> {
        flow_api::declare_local_flag(name, src_caller_meta())?;
        Ok(())
    }

    /// Declare that the given flow variable (case kept), when assigned with set_variable in the
    /// current flow or in any of its sub-flows, is local to the flows which read it, as a flag
    /// declared with declare_local_flag is: it is an output of the flow which assigns it, rather
    /// than an input, and it is passed out only as far as the highest enclosing flow in which
    /// another flow reads it. Must be called at flow level, not within a condition or loop.
    fn declare_local_variable(&mut self, name: String) -> PyResult<()> {
        flow_api::declare_local_variable(name, src_caller_meta())?;
        Ok(())
    }

    /// Returns a context manager for a block of resources: the tests within it are defined in the
    /// test program but are not executed by the flow.
    ///
    /// With keep_flows=True, on V93K SMT8, the flow-type groups and sub-flows within the block
    /// are kept as flow definitions: each one is written to its own flow file and declared by the
    /// enclosing flow, but is not executed by it. The variables which the block's content would
    /// make inputs or outputs of the enclosing flow, if it were executed, are declared by it too.
    /// On other testers, keep_flows has no effect.
    #[pyo3(signature=(keep_flows=false))]
    fn resources(&mut self, keep_flows: bool) -> PyResult<Resources> {
        let r = Resources::new_with_options(keep_flows);
        Ok(r)
    }

    #[pyo3(signature=(*jobs, **_kwargs))]
    fn if_job(&mut self, jobs: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(jobs) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(jobs),
                FlowCondition::IfJob(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*jobs, **_kwargs))]
    fn unless_job(&mut self, jobs: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(jobs) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(jobs),
                FlowCondition::UnlessJob(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    /// [IG-XL only] Gate the flow lines of the block by the part that the program is run for,
    /// any of the given parts, written to their Gate Part column
    #[pyo3(signature=(*parts, **_kwargs))]
    fn if_part(&mut self, parts: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(parts) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(parts),
                FlowCondition::IfPart(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    /// [IG-XL only] Gate the flow lines of the block by the part that the program is run for,
    /// none of the given parts
    #[pyo3(signature=(*parts, **_kwargs))]
    fn unless_part(&mut self, parts: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(parts) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(parts),
                FlowCondition::UnlessPart(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*flags, **_kwargs))]
    fn if_enable(&mut self, flags: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(flags) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(flags),
                FlowCondition::IfEnable(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*flags, **_kwargs))]
    fn unless_enable(&mut self, flags: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(flags) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(flags),
                FlowCondition::UnlessEnable(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*flags, **_kwargs))]
    fn if_enabled(&mut self, flags: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(flags) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(flags),
                FlowCondition::IfEnable(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*flags, **_kwargs))]
    fn unless_enabled(&mut self, flags: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(flags) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(flags),
                FlowCondition::UnlessEnable(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn if_passed(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfPassed(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn unless_passed(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfFailed(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn if_failed(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfFailed(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn unless_failed(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfPassed(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn if_ran(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfRan(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn unless_ran(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::UnlessRan(v.iter().map(|id| FlowID::from_str(id)).collect()),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn if_flag(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::IfFlag(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*ids, **_kwargs))]
    fn unless_flag(&mut self, ids: &PyTuple, _kwargs: Option<&PyDict>) -> PyResult<Condition> {
        match extract_to_string_vec(ids) {
            Ok(v) => Ok(Condition::new_listed(
                has_list(ids),
                FlowCondition::UnlessFlag(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    /// Generates the content of the returned context manager only when the given tester
    /// expression is true. With whenever=True it is given as Origen 1's `whenever`, which the
    /// V93K SMT8 flow, formatted as Origen 1 does, lays out as Origen 1 lays out a `whenever`
    /// block, with its braces on their own lines.
    #[pyo3(signature=(expression, whenever=false, **_kwargs))]
    fn if_expr(
        &mut self,
        expression: &PyAny,
        whenever: bool,
        _kwargs: Option<&PyDict>,
    ) -> PyResult<Condition> {
        match flow_options::to_expression("if_expr", expression) {
            Ok(v) => Ok(Condition::new_whenever(whenever, FlowCondition::IfExpr(v))),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    /// Generates the content of the returned context manager only when the given tester
    /// expression is false, see if_expr() for whenever
    #[pyo3(signature=(expression, whenever=false, **_kwargs))]
    fn unless_expr(
        &mut self,
        expression: &PyAny,
        whenever: bool,
        _kwargs: Option<&PyDict>,
    ) -> PyResult<Condition> {
        match flow_options::to_expression("unless_expr", expression) {
            Ok(v) => Ok(Condition::new_whenever(
                whenever,
                FlowCondition::UnlessExpr(v),
            )),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(*flags))]
    fn volatile(&mut self, flags: &PyTuple) -> PyResult<()> {
        match extract_to_string_vec(flags) {
            Ok(v) => Ok(flow_api::set_volatile_flags(v, None)?),
            Err(e) => Err(PyTypeError::new_err(e.to_string())),
        }
    }

    #[pyo3(signature=(tester))]
    /// Returns a list of valid test invocation options for the given tester type.
    fn test_invocation_options(&self, tester: String) -> PyResult<HashSet<String>> {
        let tester = SupportedTester::from_str(&tester)
            .map_err(|e| PyTypeError::new_err(format!("Invalid tester type: {}", e)))?;
        let opts = origen_metal::prog_gen::test_invocation_options(tester)?;
        Ok(opts.into_iter().collect())
    }

    /// Bin out
    #[pyo3(signature=(hard_bin, soft_bin=None, softbin=None, good=false, description=None, priority=None, **kwargs))]
    fn bin(
        &self,
        hard_bin: usize,
        soft_bin: Option<usize>,
        softbin: Option<usize>,
        good: bool,
        description: Option<String>,
        priority: Option<usize>,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        let sbin = match soft_bin {
            Some(n) => Some(n),
            None => match softbin {
                Some(n) => Some(n),
                None => None,
            },
        };
        let kind = match good {
            true => BinType::Good,
            false => BinType::Bad,
        };
        if description.is_some() || priority.is_some() {
            if let Some(sbin) = sbin {
                flow_api::define_bin(
                    sbin,
                    true,
                    kind.clone(),
                    description.clone(),
                    priority,
                    None,
                )?;
            }
            flow_api::define_bin(hard_bin, false, kind.clone(), description, priority, None)?;
        }
        Ok(flow_options::wrap_in_conditions(kwargs, false, || {
            flow_api::bin(hard_bin, sbin, kind, None)?;
            Ok(())
        })?
        .0)
    }

    #[pyo3(signature=(hard_bin, soft_bin=None, softbin=None, description=None, priority=None, **kwargs))]
    fn good_die(
        &self,
        hard_bin: usize,
        soft_bin: Option<usize>,
        softbin: Option<usize>,
        description: Option<String>,
        priority: Option<usize>,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        self.bin(
            hard_bin,
            soft_bin,
            softbin,
            true,
            description,
            priority,
            kwargs,
        )
    }

    #[pyo3(signature=(hard_bin, soft_bin=None, softbin=None, description=None, priority=None, **kwargs))]
    fn bad_die(
        &self,
        hard_bin: usize,
        soft_bin: Option<usize>,
        softbin: Option<usize>,
        description: Option<String>,
        priority: Option<usize>,
        kwargs: Option<&PyDict>,
    ) -> PyResult<()> {
        self.bin(
            hard_bin,
            soft_bin,
            softbin,
            false,
            description,
            priority,
            kwargs,
        )
    }
}

impl PyInterface {
    fn add_test_impl(
        &self,
        test_obj: &PyAny,
        allow_missing: bool,
        kwargs: Option<&PyDict>,
        repeat: bool,
    ) -> PyResult<()> {
        let id = flow_options::get_flow_id(kwargs)?;
        let bin = flow_options::get_bin(kwargs)?;
        let softbin = flow_options::get_softbin(kwargs)?;
        let number = flow_options::get_number(kwargs)?;
        // Validate repeat result payloads before entering condition wrappers or mutating the flow
        // AST so an invalid dict never leaves an open block behind.
        let repeat_on_pass_flags = if repeat {
            let _ = parse_repeat_result_dict(kwargs, "on_fail")?;
            parse_repeat_result_dict(kwargs, "on_pass")?
        } else {
            None
        };

        Ok(flow_options::wrap_in_conditions(kwargs, false, || {
            if let Ok(t) = test_obj.extract::<TestInvocation>() {
                if repeat {
                    flow_api::repeat_test_with_overrides(
                        t.id,
                        id.clone(),
                        softbin,
                        number,
                        src_caller_meta(),
                    )?;
                } else {
                    flow_api::execute_test(t.id, id.clone(), src_caller_meta())?;
                }
            } else if let Ok(t) = test_obj.extract::<Test>() {
                match t.tester {
                    SupportedTester::IGXL | SupportedTester::J750 | SupportedTester::ULTRAFLEX => {
                        let mut flow_line = IGXL::new(Some(t.tester.to_string()))?
                            .new_flow_line(allow_missing, kwargs)?;
                        flow_line.set_test_obj(t)?;
                        if let Some(number) = number {
                            flow_line.set_attr(
                                "number",
                                Some(origen_metal::prog_gen::ParamValue::UInt(number as u64)),
                                false,
                            )?;
                        }
                        if repeat {
                            flow_api::repeat_test_with_overrides(
                                flow_line.id,
                                id.clone(),
                                softbin,
                                number,
                                src_caller_meta(),
                            )?;
                        } else {
                            flow_api::execute_test(flow_line.id, id.clone(), src_caller_meta())?;
                        }
                    }
                    SupportedTester::V93K
                    | SupportedTester::V93KSMT7
                    | SupportedTester::V93KSMT8 => {
                        bail!("expected a Test Suite but was given a Test Method");
                    }
                    _ => {
                        let method = if repeat { "repeat_test" } else { "add_test" };
                        bail!(
                            "{} doesn't yet know how to handle a test object for '{}'",
                            method,
                            t.tester
                        );
                    }
                }
            } else if let Ok(t) = test_obj.extract::<String>() {
                if repeat {
                    flow_api::repeat_test_str(
                        t,
                        id.clone(),
                        bin,
                        softbin,
                        number,
                        src_caller_meta(),
                    )?;
                } else {
                    flow_api::execute_test_str(
                        t,
                        id.clone(),
                        bin,
                        softbin,
                        number,
                        src_caller_meta(),
                    )?;
                }
            } else {
                let method = if repeat { "repeat_test" } else { "add_test" };
                bail!(
                    "{} must be given a valid test object, or a String, this is neither: {:?}",
                    method,
                    test_obj
                );
            }

            if let Some(bin) = bin {
                let ref_id = flow_api::start_on_failed(id.clone(), None)?;
                self.bin(bin, softbin, None, false, None, None, None)?;
                flow_api::end_block(ref_id)?;
            }
            flow_options::on_fail(&id, kwargs)?;
            if repeat {
                if let Some(set_flags) = repeat_on_pass_flags {
                    let ref_id = flow_api::start_on_passed(id.clone(), None)?;
                    for flag in set_flags {
                        flow_api::set_flag(flag, true, src_caller_meta())?;
                    }
                    flow_api::end_block(ref_id)?;
                }
            } else {
                flow_options::on_pass(&id, kwargs)?;
            }
            Ok(())
        })?
        .0)
    }
}

fn parse_repeat_result_dict(
    kwargs: Option<&PyDict>,
    option_name: &str,
) -> origen_metal::Result<Option<Vec<String>>> {
    if let Some(kwargs) = kwargs {
        if let Some(actions) = kwargs.get_item(option_name)? {
            if let Ok(actions) = actions.downcast::<PyDict>() {
                let mut set_flags = vec![];
                for (k, v) in actions {
                    if let Ok(k) = k.extract::<String>() {
                        match k.as_str() {
                            "set_flag" => {
                                if let Ok(v) = v.extract::<String>() {
                                    set_flags.push(v);
                                } else {
                                    bail!(
                                        "Illegal value for set_flag, expected a String, got: '{}'",
                                        v
                                    );
                                }
                            }
                            _ => {
                                bail!("Illegal key in '{}' Dict '{}'", option_name, k);
                            }
                        }
                    } else {
                        bail!(
                            "Illegal key in '{}' Dict, expected a String, got: '{}'",
                            option_name,
                            k
                        );
                    }
                }
                return Ok(Some(set_flags));
            } else {
                bail!(
                    "Illegal '{}' value, expected a Dict, got: '{}'",
                    option_name,
                    actions
                );
            }
        }
    }
    Ok(None)
}

/// Returns the count of a loop given as a number, or as the name of a flow variable
fn loop_count(count: &PyAny) -> PyResult<LoopCount> {
    if let Ok(name) = count.downcast::<PyString>() {
        let name = name.to_str()?;
        // Checked here as well as when the loop starts, so that an invalid count doesn't
        // leave the conditions of the loop's flow options open
        if !flow_api::is_identifier(name) {
            return Err(PyValueError::new_err(format!(
                "loop count '{}' must be the name of a flow variable (letters, digits and \
                 underscores, not starting with a digit)",
                name
            )));
        }
        return Ok(LoopCount::Variable(name.to_string()));
    }
    // A bool is also an int in Python
    if count.downcast::<PyLong>().is_ok() && count.downcast::<PyBool>().is_err() {
        return match count.extract::<u32>() {
            Ok(n) if n > 0 => Ok(LoopCount::Fixed(n)),
            _ => Err(PyValueError::new_err(format!(
                "loop count {} must be an integer from 1 to {}, or the name of a flow variable",
                count,
                u32::MAX
            ))),
        };
    }
    Err(PyTypeError::new_err(format!(
        "loop count must be an int or the name of a flow variable (str), not '{}'",
        count.get_type().name()?
    )))
}

fn extract_to_string_vec(args: &PyTuple) -> Result<Vec<String>> {
    let mut clean: Vec<String> = vec![];
    for arg in args {
        if let Ok(a) = arg.extract::<String>() {
            clean.push(a);
        } else if let Ok(items) = arg.extract::<Vec<String>>() {
            for item in items {
                clean.push(item);
            }
        } else {
            bail!("Expected a string or a list of strings, got '{}'", arg);
        }
    }
    Ok(clean)
}

/// Returns true if any of the given arguments is a list (or tuple) rather than a single string,
/// e.g. `if_flag(["A"])` rather than `if_flag("A")`
fn has_list(args: &PyTuple) -> bool {
    args.iter().any(|arg| arg.extract::<String>().is_err())
}
