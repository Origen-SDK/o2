mod condition;
mod flow_loop;
mod flow_options;
mod group;
pub mod interface;
mod pattern_group;
mod resources;
mod setup_ref;
mod test;
mod test_collection_item;
mod test_invocation;
pub mod tester_apis;

use std::path::{Path, PathBuf};
use std::str::FromStr;

use condition::Condition;
use flow_loop::Loop;
use group::Group;
use pattern_group::PatternGroup;
use resources::Resources;
pub use setup_ref::SetupRef;
use test::Test;
use test_collection_item::TestCollectionItem;
use test_invocation::TestInvocation;

use origen_metal::ast::{Meta, Node};
use origen_metal::prog_gen::test_ids::define as define_test_ids;
use origen_metal::prog_gen::{flow_api, FlowCondition, SupportedTester};
use origen_metal::prog_gen::{ParamType, ParamValue, UniquenessOption, PGM};
use origen_metal::{Error, Result, FLOW};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyDict, PyFloat, PyList, PyLong, PyString, PyTuple};
use std::result::Result as StdResult;

#[derive(Debug)]
pub struct FrameInfo {
    filename: String,
    lineno: usize,
    #[allow(dead_code)]
    function: String,
    #[allow(dead_code)]
    code_context: Option<Vec<String>>,
    #[allow(dead_code)]
    index: Option<usize>,
}

impl FrameInfo {
    /// Turns the frame into an AST meta object, consuming self in the process
    pub fn to_meta(self) -> Meta {
        Meta {
            filename: Some(self.filename),
            lineno: Some(self.lineno),
        }
    }
}

enum Filter<'a> {
    None,
    #[allow(dead_code)]
    StartsWith(&'a str),
    Contains(&'a str),
}

pub fn define(py: Python, m: &PyModule) -> PyResult<()> {
    let subm = PyModule::new(py, "prog_gen")?;
    define_test_ids(py, subm)?;
    subm.add_wrapped(wrap_pyfunction!(start_new_flow))?;
    subm.add_wrapped(wrap_pyfunction!(end_flow))?;
    subm.add_wrapped(wrap_pyfunction!(call_external_flow))?;
    subm.add_wrapped(wrap_pyfunction!(repeat_sub_flow))?;
    subm.add_wrapped(wrap_pyfunction!(reset))?;
    subm.add_wrapped(wrap_pyfunction!(render_program_for))?;
    subm.add_wrapped(wrap_pyfunction!(start_eq_block))?;
    subm.add_wrapped(wrap_pyfunction!(end_eq_block))?;
    subm.add_wrapped(wrap_pyfunction!(start_neq_block))?;
    subm.add_wrapped(wrap_pyfunction!(end_neq_block))?;
    subm.add_wrapped(wrap_pyfunction!(set_debugging))?;
    subm.add_wrapped(wrap_pyfunction!(start_src_file))?;
    subm.add_wrapped(wrap_pyfunction!(end_src_file))?;
    subm.add_wrapped(wrap_pyfunction!(processed_ast))?;
    subm.add_wrapped(wrap_pyfunction!(processed_ast_str))?;
    subm.add_wrapped(wrap_pyfunction!(ast))?;
    subm.add_wrapped(wrap_pyfunction!(ast_str))?;
    subm.add_wrapped(wrap_pyfunction!(set_test_template_load_path))?;
    subm.add_wrapped(wrap_pyfunction!(set_uniqueness_option))?;
    subm.add_wrapped(wrap_pyfunction!(set_namespace))?;
    subm.add_wrapped(wrap_pyfunction!(set_smt7_options))?;
    subm.add_wrapped(wrap_pyfunction!(set_smt8_options))?;
    subm.add_wrapped(wrap_pyfunction!(set_ultraflex_options))?;
    subm.add_wrapped(wrap_pyfunction!(set_flow_visualization))?;
    subm.add_class::<SetupRef>()?;
    subm.add_wrapped(wrap_pyfunction!(setup_ref::setup_ref))?;
    m.add_submodule(subm)?;
    Ok(())
}

#[pyfunction]
fn set_test_template_load_path(load_path: Vec<PathBuf>) -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.set_test_template_load_path(load_path);
    Ok(())
}

#[pyfunction]
fn set_uniqueness_option(option: String) -> PyResult<()> {
    match UniquenessOption::from_str(&option) {
        Ok(uo) => {
            origen_metal::PROG_GEN_CONFIG.set_uniqueness_option(uo);
        }
        Err(e) => {
            return Err(PyErr::from(Error::new(&format!(
                "Failed to set the uniqueness option to '{}': {}",
                option, e
            ))))
        }
    }
    Ok(())
}

#[pyfunction]
fn set_smt7_options(render_default_tm_params: bool) -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.set_smt7_options(render_default_tm_params);
    Ok(())
}

/// Sets the V93K SMT8 options. With empty_else=False, a condition whose else branch has no content
/// is rendered without it, `if (...) { ... }`, rather than `if (...) { ... } else { }`. With
/// o1_formatting=True, flows are formatted as Origen 1 (origen_testers) writes them, see
/// Config::set_smt8_o1_formatting. With keep_sub_flow_instance_case=True, sub-flow instance names
/// keep their case, see Config::set_smt8_keep_sub_flow_instance_case. With flow_path, flow files
/// are written under that relative package/path instead of `flows` (e.g. `pkg.sub.flows` or
/// `pkg/sub/flows`). With calls_package_prefix, generated flow `calls` references are qualified
/// with `<prefix>.<flow_path>...`. With emit_suite_bypass=True, a test suite whose bypass
/// attribute is true is written with `bypass = true;`, see Config::set_smt8_emit_suite_bypass.
/// Like the other options, these take their defaults when they are not given.
#[pyfunction]
#[pyo3(signature=(
    create_limits_file,
    render_default_tm_params,
    empty_else=true,
    o1_formatting=false,
    keep_sub_flow_instance_case=false,
    flow_path=None,
    calls_package_prefix=None,
    emit_suite_bypass=false
))]
fn set_smt8_options(
    create_limits_file: bool,
    render_default_tm_params: bool,
    empty_else: bool,
    o1_formatting: bool,
    keep_sub_flow_instance_case: bool,
    flow_path: Option<String>,
    calls_package_prefix: Option<String>,
    emit_suite_bypass: bool,
) -> PyResult<()> {
    // Validate both options before mutating global config so invalid calls are atomic
    let validated_flow_path = match flow_path {
        Some(path) => Some(
            flow_api::normalize_smt8_flow_path(&path)
                .map_err(|e| PyValueError::new_err(e.to_string()))?
                .join("."),
        ),
        None => None,
    };
    let validated_calls_prefix = match calls_package_prefix {
        Some(prefix) => Some(
            flow_api::normalize_smt8_calls_package_prefix(&prefix)
                .map_err(|e| PyValueError::new_err(e.to_string()))?,
        ),
        None => None,
    };
    origen_metal::PROG_GEN_CONFIG.set_smt8_options(create_limits_file, render_default_tm_params);
    origen_metal::PROG_GEN_CONFIG.set_smt8_empty_else(empty_else);
    origen_metal::PROG_GEN_CONFIG.set_smt8_o1_formatting(o1_formatting);
    origen_metal::PROG_GEN_CONFIG.set_smt8_keep_sub_flow_instance_case(keep_sub_flow_instance_case);
    origen_metal::PROG_GEN_CONFIG.set_smt8_emit_suite_bypass(emit_suite_bypass);
    origen_metal::PROG_GEN_CONFIG
        .set_smt8_flow_path(validated_flow_path)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    origen_metal::PROG_GEN_CONFIG
        .set_smt8_calls_package_prefix(validated_calls_prefix)
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(())
}

#[pyfunction]
fn set_flow_visualization(enabled: bool) -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.set_flow_visualization_enabled(enabled);
    Ok(())
}

/// Sets the UltraFLEX options. With basic_flow_tables=True, each flow is rendered as a Basic
/// flow table, with its test instances on its flow lines and no separate test instance sheet,
/// see Config::set_ultraflex_basic_flow_tables. With blank_unnamed_tname=None (the default),
/// unnamed flow lines leave TName blank when basic_flow_tables=True and keep "_" in classic mode;
/// pass True or False to override explicitly. With global_spec_defaults=False, global spec
/// sheets don't start with the Vcl_default, Vch_default and Vph_default rows; with
/// sort_global_specs=False, their rows keep the order in which they were defined; and with
/// spec_values_as_given=True, global, AC and DC spec values are written as they were given,
/// without an added "=", see Config::set_ultraflex_global_spec_defaults,
/// Config::set_ultraflex_sort_global_specs and Config::set_ultraflex_spec_values_as_given.
/// With enable_expressions=True, a flow line's Enable column is an expression, "A || B" for
/// any of several enable words and "A && B" within nested conditions, instead of a
/// comma-separated list, see Config::set_ultraflex_enable_expressions. log_opcode is the
/// opcode of a log message's flow line, "logprint" (the default), "print" or "error-print",
/// and with quote_log_text=True its text is written in double quotes, see
/// Config::set_ultraflex_log_opcode and Config::set_ultraflex_quote_log_text.
/// classic_flows are the flows written as classic flow tables, with a test instance sheet,
/// when the others are Basic ones; classic_flow_table_version is the version of a classic
/// flow table, "2.2" (the default) or "3.0", as IG-XL 10 writes it; and with
/// omit_empty_sheets=True, a flow that has no pattern sets has no pattern set sheet, and a
/// classic flow table that has no tests no test instance sheet,
/// see Config::set_ultraflex_classic_flows, Config::set_ultraflex_classic_flow_table_version
/// and Config::set_ultraflex_omit_empty_sheets.
///
/// Every call sets every option: an omitted argument takes its default, whatever an earlier
/// call set, e.g. set_ultraflex_options(enable_expressions=True) also sets
/// basic_flow_tables=False. Pass all of the options that the program uses in one call.
#[pyfunction]
#[pyo3(signature=(
    basic_flow_tables=false,
    blank_unnamed_tname=None,
    global_spec_defaults=true,
    sort_global_specs=true,
    spec_values_as_given=false,
    enable_expressions=false,
    log_opcode="logprint",
    quote_log_text=false,
    classic_flows=None,
    classic_flow_table_version="2.2",
    omit_empty_sheets=false,
))]
fn set_ultraflex_options(
    basic_flow_tables: bool,
    blank_unnamed_tname: Option<bool>,
    global_spec_defaults: bool,
    sort_global_specs: bool,
    spec_values_as_given: bool,
    enable_expressions: bool,
    log_opcode: &str,
    quote_log_text: bool,
    classic_flows: Option<Vec<String>>,
    classic_flow_table_version: &str,
    omit_empty_sheets: bool,
) -> PyResult<()> {
    // Checked first, so that an invalid opcode or version leaves every option as it was
    let config = &origen_metal::PROG_GEN_CONFIG;
    let previous_version = config.ultraflex_classic_flow_table_version();
    config.set_ultraflex_classic_flow_table_version(classic_flow_table_version)?;
    if let Err(error) = config.set_ultraflex_log_opcode(log_opcode) {
        config.set_ultraflex_classic_flow_table_version(&previous_version)?;
        return Err(error.into());
    }
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_basic_flow_tables(basic_flow_tables);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_blank_unnamed_tname(blank_unnamed_tname);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_global_spec_defaults(global_spec_defaults);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_sort_global_specs(sort_global_specs);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_spec_values_as_given(spec_values_as_given);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_enable_expressions(enable_expressions);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_quote_log_text(quote_log_text);
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_classic_flows(classic_flows.unwrap_or_default());
    origen_metal::PROG_GEN_CONFIG.set_ultraflex_omit_empty_sheets(omit_empty_sheets);
    Ok(())
}

#[pyfunction]
fn set_debugging(value: bool) -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.set_debug_enabled(value);
    Ok(())
}

#[pyfunction]
/// Clears all flows and starts program generation from scratch
fn reset() -> PyResult<()> {
    origen_metal::FLOW.reset();
    Ok(())
}

/// Render a tester program, optionally overriding flow visualization for this call.
#[pyfunction(signature = (tester, output_dir, flow_visualization = None))]
fn render_program_for(
    tester: &str,
    output_dir: &str,
    flow_visualization: Option<bool>,
) -> PyResult<Vec<PathBuf>> {
    let t = match origen_metal::prog_gen::SupportedTester::from_str(tester) {
        Ok(t) => t,
        Err(e) => {
            return Err(PyErr::from(Error::new(&format!(
                "Failed to identify a supported tester type from '{}': {}",
                tester, e
            ))))
        }
    };
    let output_dir = Path::new(output_dir).to_path_buf();
    let previous = origen_metal::PROG_GEN_CONFIG.flow_visualization_enabled();
    if let Some(enabled) = flow_visualization {
        origen_metal::PROG_GEN_CONFIG.set_flow_visualization_enabled(enabled);
    }
    let result = origen_metal::prog_gen::render_program(t, &output_dir);
    if flow_visualization.is_some() {
        origen_metal::PROG_GEN_CONFIG.set_flow_visualization_enabled(previous);
    }
    let (files, model) = result?;
    // Only the files are returned. Freeing a large program's model (every test, test invocation
    // and limit) takes a noticeable time, so it is freed on another thread while the caller
    // carries on with the files.
    std::thread::spawn(move || drop(model));
    Ok(files)
}

#[pyfunction]
fn start_eq_block(testers: Vec<&str>) -> PyResult<(usize, Vec<String>)> {
    let mut ts: Vec<SupportedTester> = vec![];
    let mut clean_testers: Vec<String> = vec![];
    for t in testers {
        let st = SupportedTester::new(t)?;
        clean_testers.push(st.to_string());
        ts.push(st);
    }
    let n = node!(PGM::TesterEq, ts);
    let ref_id = FLOW.push_and_open(n)?;
    Ok((ref_id, clean_testers))
}

#[pyfunction]
fn end_eq_block(ref_id: usize) -> PyResult<()> {
    FLOW.close(ref_id)?;
    Ok(())
}

#[pyfunction]
fn start_neq_block(testers: Vec<&str>) -> PyResult<usize> {
    let mut ts: Vec<SupportedTester> = vec![];
    for t in testers {
        let st = SupportedTester::new(t)?;
        ts.push(st);
    }
    let n = node!(PGM::TesterNeq, ts);
    let ref_id = FLOW.push_and_open(n)?;
    Ok(ref_id)
}

#[pyfunction]
fn end_neq_block(ref_id: usize) -> PyResult<()> {
    FLOW.close(ref_id)?;
    Ok(())
}

#[pyfunction]
#[pyo3(signature=(
    name,
    sub_flow=None,
    bypass_sub_flows=None,
    add_flow_enable=None,
    file_beside_caller=false,
    file_name=None,
    omit_if_empty=false
))]
fn start_new_flow(
    name: &str,
    sub_flow: Option<bool>,
    bypass_sub_flows: Option<bool>,
    add_flow_enable: Option<&str>,
    file_beside_caller: bool,
    file_name: Option<String>,
    omit_if_empty: bool,
) -> PyResult<Vec<usize>> {
    if let Some(ref custom) = file_name {
        flow_api::validate_flow_file_name(custom)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
    }
    let sub_flow = match sub_flow {
        None => false,
        Some(x) => x,
    };
    let mut refs = vec![];
    if sub_flow {
        refs.push(flow_api::start_sub_flow_with_options(
            name,
            None,
            file_beside_caller,
            file_name,
            omit_if_empty,
            None,
        )?);
    } else {
        FLOW.start_with_options(name, file_name, omit_if_empty)?;
        refs.push(0);
        if let Some(bypass) = bypass_sub_flows {
            if bypass {
                refs.push(flow_api::start_bypass_sub_flows(None)?);
            }
        }
        if let Some(enable) = add_flow_enable {
            let flag = format!("{}_enable", name);
            refs.push(flow_api::start_condition(
                FlowCondition::IfEnable(vec![flag.clone()]),
                None,
            )?);
            if enable.to_lowercase() == "enabled" {
                flow_api::set_default_flag_state(flag, true, None)?;
            } else if enable.to_lowercase() == "disabled" {
                flow_api::set_default_flag_state(flag, false, None)?;
            } else {
                return Err(PyErr::from(Error::new(&format!(
                    "The add_flow_enable argument must be either None (default), \"enabled\" or \"disabled\", got '{}'",
                    enable
                ))));
            }
        }
    }
    refs.reverse();
    Ok(refs)
}

#[pyfunction]
fn set_namespace(namespace: String) -> PyResult<()> {
    flow_api::set_namespace(namespace, None)?;
    Ok(())
}

#[pyfunction]
fn end_flow(ref_ids: Vec<usize>) -> PyResult<()> {
    for ref_id in ref_ids {
        if ref_id == 0 {
            FLOW.end()?;
        } else {
            flow_api::end_block(ref_id)?;
        }
    }
    Ok(())
}

fn format_external_flow_value(value: &PyAny) -> PyResult<String> {
    if let Ok(b) = value.downcast::<PyBool>() {
        return Ok(if b.is_true() { "true" } else { "false" }.to_string());
    }
    if value.downcast::<PyLong>().is_ok() {
        return Ok(value.str()?.to_str()?.to_owned());
    }
    if let Ok(f) = value.downcast::<PyFloat>() {
        let v = f.value();
        if !v.is_finite() {
            return Err(PyValueError::new_err(format!(
                "External flow parameter float value must be finite; got {}",
                value
            )));
        }
        return Ok(value.str()?.to_str()?.to_owned());
    }
    if let Ok(s) = value.downcast::<PyString>() {
        let text = s.to_str()?;
        if text.trim().is_empty() || text.contains('\n') || text.contains('\r') {
            return Err(PyValueError::new_err(format!(
                "External flow parameter string value '{}' must be a non-empty single-line expression",
                text
            )));
        }
        return Ok(text.to_owned());
    }
    Err(PyTypeError::new_err(format!(
        "External flow parameter values must be bool, int, float, or str; got {}",
        value.get_type().name()?
    )))
}

fn extract_external_flow_params(params: Option<&PyAny>) -> PyResult<Vec<(String, String)>> {
    let mut out = vec![];
    let Some(params) = params else {
        return Ok(out);
    };
    if params.is_none() {
        return Ok(out);
    }
    let dict = params.downcast::<PyDict>().map_err(|_| {
        PyTypeError::new_err(format!(
            "External flow params must be a dict or None; got {}",
            params
                .get_type()
                .name()
                .unwrap_or(std::borrow::Cow::Borrowed("unknown"))
        ))
    })?;
    for (k, v) in dict {
        let key = k.downcast::<PyString>().map_err(|_| {
            PyTypeError::new_err(format!(
                "External flow parameter names must be strings; got {}",
                k.get_type()
                    .name()
                    .unwrap_or(std::borrow::Cow::Borrowed("unknown"))
            ))
        })?;
        let key_str = key.to_str()?;
        if !flow_api::is_external_flow_param_name(key_str) {
            return Err(PyValueError::new_err(format!(
                "External flow parameter name '{}' is invalid; expected an identifier, \
                 a $-prefixed identifier, or a dotted attribute path",
                key_str
            )));
        }
        let val_str = format_external_flow_value(v)?;
        out.push((key_str.to_owned(), val_str));
    }
    Ok(out)
}

pub(crate) fn call_external_flow_impl(
    path: &str,
    name: Option<&str>,
    params: Option<&PyAny>,
    bypass: bool,
    kwargs: Option<&PyDict>,
) -> PyResult<()> {
    if !flow_api::is_dotted_identifier(path) {
        return Err(PyValueError::new_err(format!(
            "External flow path '{}' is invalid; expected a dotted identifier path",
            path
        )));
    }
    let resolved_name = match name {
        Some(n) => n,
        None => path.rsplit('.').next().unwrap(),
    };
    if !flow_api::is_identifier(resolved_name) {
        return Err(PyValueError::new_err(format!(
            "External flow name '{}' is invalid; expected a valid flow identifier",
            resolved_name
        )));
    }
    let formatted_params = extract_external_flow_params(params)?;
    flow_options::validate_call_flow_options(kwargs, "call_external_flow", false)?;
    let result_options = flow_options::extract_result_options(kwargs)?;
    let flow_id = if flow_options::has_explicit_id(kwargs)? || result_options.has_any() {
        Some(flow_options::get_flow_id(kwargs)?)
    } else {
        None
    };

    flow_options::wrap_in_conditions(kwargs, false, || {
        let call_res = if bypass {
            let bypass_ref = flow_api::start_bypass_sub_flows(src_caller_meta())?;
            let res = flow_api::call_external_flow(
                path,
                name,
                formatted_params,
                flow_id.clone(),
                src_caller_meta(),
            );
            let close_res = flow_api::end_block(bypass_ref);
            res?;
            close_res?;
            Ok(())
        } else {
            flow_api::call_external_flow(
                path,
                name,
                formatted_params,
                flow_id.clone(),
                src_caller_meta(),
            )
        };
        call_res?;
        if let Some(fid) = &flow_id {
            result_options.apply(fid)?;
        }
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn repeat_sub_flow_impl(name: &str, kwargs: Option<&PyDict>) -> PyResult<()> {
    if name.trim().is_empty() || name.contains('\n') || name.contains('\r') {
        return Err(PyValueError::new_err(format!(
            "Repeated sub-flow name '{}' is invalid; expected a non-empty single-line name",
            name
        )));
    }
    flow_options::validate_call_flow_options(kwargs, "repeat_sub_flow", true)?;
    let result_options = flow_options::extract_result_options(kwargs)?;
    let flow_id = if flow_options::has_explicit_id(kwargs)? || result_options.has_any() {
        Some(flow_options::get_flow_id(kwargs)?)
    } else {
        None
    };

    flow_options::wrap_in_conditions(kwargs, false, || {
        flow_api::repeat_sub_flow(name, flow_id.clone(), src_caller_meta())?;
        if let Some(fid) = &flow_id {
            result_options.apply(fid)?;
        }
        Ok(())
    })?;
    Ok(())
}

/// Call an external SMT8 flow by its qualified dotted path without generating a child flow file.
#[pyfunction]
#[pyo3(signature=(path, name=None, params=None, bypass=false, **kwargs))]
fn call_external_flow(
    path: &str,
    name: Option<&str>,
    params: Option<&PyAny>,
    bypass: bool,
    kwargs: Option<&PyDict>,
) -> PyResult<()> {
    call_external_flow_impl(path, name, params, bypass, kwargs)
}

/// Re-execute an already-declared sub-flow or flow-group instance in the same flow without
/// emitting a duplicate child flow file or duplicate setup declaration.
#[pyfunction]
#[pyo3(signature=(name, **kwargs))]
fn repeat_sub_flow(name: &str, kwargs: Option<&PyDict>) -> PyResult<()> {
    repeat_sub_flow_impl(name, kwargs)
}

#[pyfunction]
/// Returns the AST for the current flow after it has been fully processed for the given tester type
fn processed_ast(tester: String) -> PyResult<Vec<u8>> {
    Ok(_processed_ast(&tester)?.to_pickle())
}

fn _processed_ast(tester: &str) -> Result<Node<PGM>> {
    let tester = match SupportedTester::from_str(&tester) {
        Ok(t) => t,
        Err(e) => {
            bail!(
                "Failed to identify a supported tester type from '{}': {}",
                tester,
                e
            )
        }
    };
    match tester {
        SupportedTester::V93KSMT7 => {
            let ast = FLOW.with_selected_flow(|flow| {
                let model = origen_metal::prog_gen::Model::new(tester);
                let (ast, _m) = origen_metal::prog_gen::process_flow(flow, model, tester, false)?;
                Ok(ast)
            })?;
            Ok(ast)
        }
        _ => bail!(
            "The tester type '{}' is not supported yet for processed AST generation",
            tester
        ),
    }
}

#[pyfunction]
fn processed_ast_str(tester: String) -> PyResult<String> {
    Ok(origen_metal::ast::to_string(&_processed_ast(&tester)?))
}

/// Returns the raw AST for the current flow in Python
#[pyfunction]
fn ast() -> PyResult<Vec<u8>> {
    Ok(FLOW.to_pickle())
}

#[pyfunction]
fn ast_str() -> PyResult<String> {
    Ok(origen_metal::ast::to_string(&FLOW.to_node()))
}

#[pyfunction]
fn start_src_file(file: PathBuf) -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.start_src_file(file)?;
    Ok(())
}

#[pyfunction]
fn end_src_file() -> PyResult<()> {
    origen_metal::PROG_GEN_CONFIG.end_src_file();
    Ok(())
}

/// Returns the last caller that was a test program flow
pub fn src_caller() -> Option<FrameInfo> {
    if let Some(f) = origen_metal::PROG_GEN_CONFIG.current_src_file() {
        caller_containing(&format!("{}", f.display()))
    } else {
        None
    }
}

/// Same as src_caller() but returns an AST metadata
pub fn src_caller_meta() -> Option<Meta> {
    if origen_metal::PROG_GEN_CONFIG.debug_enabled() {
        let c = src_caller();
        let m = match c {
            Some(m) => Some(m.to_meta()),
            None => None,
        };
        m
    } else {
        None
    }
}

/// Returns the last caller where the filename contains the given text
pub fn caller_containing(text: &str) -> Option<FrameInfo> {
    let mut stack = match _get_stack(Some(1), Filter::Contains(text)) {
        Err(_e) => return None,
        Ok(x) => x,
    };
    stack.pop()
}

/// Returns the full Python stack, including calls from app code, plugin code and Origen core
/// Returns None if an error occurred extracting the stack info.
pub fn stack() -> Option<Vec<FrameInfo>> {
    match _get_stack(None, Filter::None) {
        Err(_e) => {
            //log_debug!("{:?}", e);
            //let gil = Python::acquire_gil();
            //let py = gil.python();
            //e.print(py);
            None
        }
        Ok(x) => Some(x),
    }
}

fn _get_stack(max_depth: Option<usize>, filter: Filter) -> StdResult<Vec<FrameInfo>, PyErr> {
    Python::with_gil(|py| {
        let inspect = PyModule::import(py, "inspect")?;
        let stack: Vec<Vec<&PyAny>> = inspect.getattr("stack")?.call0()?.extract()?;
        let mut frames: Vec<FrameInfo> = vec![];
        for f in stack {
            let filename: String = f[1].extract()?;
            let include = match filter {
                Filter::None => true,
                Filter::StartsWith(s) => filename.starts_with(s),
                Filter::Contains(s) => filename.contains(s),
            };
            if include {
                frames.push(FrameInfo {
                    filename: filename,
                    lineno: f[2].extract()?,
                    function: f[3].extract()?,
                    code_context: f[4].extract()?,
                    index: f[5].extract()?,
                });

                if let Some(x) = max_depth {
                    if x == frames.len() {
                        break;
                    }
                }
            }
        }
        Ok(frames)
    })
}

pub fn to_param_value(value: &PyAny) -> Result<Option<ParamValue>> {
    if value.extract::<PyRef<SetupRef>>().is_ok() {
        bail!("SetupRef cannot be converted to a plain ParamValue");
    }
    Ok(if let Ok(v) = value.extract::<bool>() {
        Some(ParamValue::Bool(v))
    } else if let Ok(v) = value.extract::<u64>() {
        Some(ParamValue::UInt(v))
    } else if let Ok(v) = value.extract::<i64>() {
        Some(ParamValue::Int(v))
    } else if let Ok(v) = value.extract::<f64>() {
        Some(ParamValue::Float(v))
    } else if let Ok(v) = value.extract::<String>() {
        Some(ParamValue::String(v))
    } else if value.downcast::<PyList>().is_ok() || value.downcast::<PyTuple>().is_ok() {
        let mut values: Vec<ParamValue> = vec![];
        for item in value.iter()? {
            let item = item?;
            if item.is_none() {
                bail!("Illegal list value: None elements are not supported")
            }
            if item.downcast::<PyList>().is_ok() || item.downcast::<PyTuple>().is_ok() {
                bail!("Illegal list value: nested lists and tuples are not supported")
            }
            if item.downcast::<PyDict>().is_ok() {
                bail!("Illegal list value: mapping elements are not supported")
            }
            let item = to_param_value(item)?
                .ok_or_else(|| Error::new("Illegal list value: None elements are not supported"))?;
            match item {
                ParamValue::Bool(_)
                | ParamValue::UInt(_)
                | ParamValue::Int(_)
                | ParamValue::Float(_)
                | ParamValue::String(_) => values.push(item),
                _ => bail!("Illegal list value: only scalar elements are supported"),
            }
        }
        Some(ParamValue::List(values))
    } else if let Ok(None) = value.extract::<Option<String>>() {
        None
    } else {
        Some(ParamValue::Any(format!("{}", value.str()?)))
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PyAttrValue {
    Param(Option<ParamValue>),
    SetupRef(origen_metal::prog_gen::SetupRefValue),
}

pub(crate) fn to_attr_value(value: &PyAny) -> Result<PyAttrValue> {
    if value.is_none() {
        return Ok(PyAttrValue::Param(None));
    }
    if let Ok(v) = value.extract::<PyRef<SetupRef>>() {
        return Ok(PyAttrValue::SetupRef(
            origen_metal::prog_gen::SetupRefValue::setup_ref(v.reference.clone())?,
        ));
    }
    if value.downcast::<PyList>().is_ok() || value.downcast::<PyTuple>().is_ok() {
        let mut has_setup_ref = false;
        let mut items: Vec<origen_metal::prog_gen::SetupRefListItem> = vec![];
        for item in value.iter()? {
            let item = item?;
            if item.is_none() {
                bail!("Illegal list value: None elements are not supported")
            }
            if item.downcast::<PyList>().is_ok() || item.downcast::<PyTuple>().is_ok() {
                bail!("Illegal list value: nested lists and tuples are not supported")
            }
            if item.downcast::<PyDict>().is_ok() {
                bail!("Illegal list value: mapping elements are not supported")
            }
            if let Ok(sr) = item.extract::<PyRef<SetupRef>>() {
                has_setup_ref = true;
                items.push(origen_metal::prog_gen::SetupRefListItem::SetupRef(
                    origen_metal::prog_gen::SetupRef::new(sr.reference.clone())?,
                ));
            } else {
                let pv = to_param_value(item)?.ok_or_else(|| {
                    Error::new("Illegal list value: None elements are not supported")
                })?;
                match pv {
                    ParamValue::Bool(_)
                    | ParamValue::UInt(_)
                    | ParamValue::Int(_)
                    | ParamValue::Float(_)
                    | ParamValue::String(_) => {
                        items.push(origen_metal::prog_gen::SetupRefListItem::Param(pv));
                    }
                    _ => bail!("Illegal list value: only scalar elements are supported"),
                }
            }
        }
        if has_setup_ref {
            return Ok(PyAttrValue::SetupRef(
                origen_metal::prog_gen::SetupRefValue::List(items),
            ));
        }
        let plain = items
            .into_iter()
            .map(|item| match item {
                origen_metal::prog_gen::SetupRefListItem::Param(pv) => pv,
                origen_metal::prog_gen::SetupRefListItem::SetupRef(_) => unreachable!(),
            })
            .collect();
        return Ok(PyAttrValue::Param(Some(ParamValue::List(plain))));
    }
    Ok(PyAttrValue::Param(to_param_value(value)?))
}

pub(crate) fn set_attr_from_py(
    id: usize,
    name: &str,
    value: Option<&PyAny>,
    allow_missing: bool,
) -> Result<()> {
    match value {
        Some(v) => match to_attr_value(v)? {
            PyAttrValue::Param(pv) => {
                flow_api::set_test_attr(id, name, pv, allow_missing, src_caller_meta())?;
            }
            PyAttrValue::SetupRef(sr) => {
                flow_api::set_test_setup_ref_attr(id, name, sr, allow_missing, src_caller_meta())?;
            }
        },
        None => {
            flow_api::set_test_attr(id, name, None, allow_missing, src_caller_meta())?;
        }
    }
    Ok(())
}

pub(crate) fn to_limit_param_value(value: &PyAny) -> Result<Option<ParamValue>> {
    if value.downcast::<PyList>().is_ok() || value.downcast::<PyTuple>().is_ok() {
        Ok(Some(ParamValue::Any(format!("{}", value.str()?))))
    } else {
        to_param_value(value)
    }
}

#[allow(dead_code)] // Could be used in future
pub fn to_param_value_with_type(ptype: &ParamType, value: &PyAny) -> Result<ParamValue> {
    match ptype {
        ParamType::Bool => {
            if let Ok(v) = value.extract::<bool>() {
                Ok(ParamValue::Bool(v))
            } else {
                bail!("Illegal value, expected a Boolean, got: '{}'", value)
            }
        }
        ParamType::Int => {
            if let Ok(v) = value.extract::<i64>() {
                Ok(ParamValue::Int(v))
            } else {
                bail!("Illegal value, expected an Integer, got: '{}'", value)
            }
        }
        ParamType::UInt => {
            if let Ok(v) = value.extract::<u64>() {
                Ok(ParamValue::UInt(v))
            } else {
                bail!(
                    "Illegal value, expected an Unsigned Integer, got: '{}'",
                    value
                )
            }
        }
        ParamType::Float => {
            if let Ok(v) = value.extract::<f64>() {
                Ok(ParamValue::Float(v))
            } else {
                bail!("Illegal value, expected a Float, got: '{}'", value)
            }
        }
        ParamType::Current => {
            if let Ok(v) = value.extract::<f64>() {
                Ok(ParamValue::Current(v))
            } else {
                bail!("Illegal value, expected a Float, got: '{}'", value)
            }
        }
        ParamType::Voltage => {
            if let Ok(v) = value.extract::<f64>() {
                Ok(ParamValue::Voltage(v))
            } else {
                bail!("Illegal value, expected a Float, got: '{}'", value)
            }
        }
        ParamType::Time => {
            if let Ok(v) = value.extract::<f64>() {
                Ok(ParamValue::Time(v))
            } else {
                bail!("Illegal value, expected a Float, got: '{}'", value)
            }
        }
        ParamType::Frequency => {
            if let Ok(v) = value.extract::<f64>() {
                Ok(ParamValue::Frequency(v))
            } else {
                bail!("Illegal value, expected a Float, got: '{}'", value)
            }
        }
        ParamType::String => {
            if let Ok(v) = value.extract::<String>() {
                Ok(ParamValue::String(v))
            } else {
                bail!("Illegal value, expected a String, got: '{}'", value)
            }
        }
        ParamType::Class => {
            if let Ok(v) = value.extract::<String>() {
                Ok(ParamValue::Class(v))
            } else {
                bail!("Illegal value, expected a Class, got: '{}'", value)
            }
        }
        ParamType::ListStrings | ParamType::ListClasses => match to_param_value(value)? {
            Some(ParamValue::List(values)) => Ok(ParamValue::List(
                values
                    .into_iter()
                    .map(|item| match (ptype, item) {
                        (ParamType::ListClasses, ParamValue::String(v)) => ParamValue::Class(v),
                        (ParamType::ListStrings, ParamValue::Bool(v)) => {
                            ParamValue::String(v.to_string())
                        }
                        (ParamType::ListStrings, ParamValue::Int(v)) => {
                            ParamValue::String(v.to_string())
                        }
                        (ParamType::ListStrings, ParamValue::UInt(v)) => {
                            ParamValue::String(v.to_string())
                        }
                        (ParamType::ListStrings, ParamValue::Float(v)) => {
                            ParamValue::String(v.to_string())
                        }
                        (_, item) => item,
                    })
                    .collect(),
            )),
            _ => bail!("Illegal value, expected a List, got: '{}'", value),
        },
        ParamType::Any => Ok(ParamValue::Any(format!("{}", value.str()?))),
    }
}
