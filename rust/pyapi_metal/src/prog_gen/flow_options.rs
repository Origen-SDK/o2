//! Functions concerned with extracting known values from kwargs

use super::src_caller_meta;
use origen_metal::prog_gen::{flow_api, BinType, FlowCondition, FlowID};
use origen_metal::Result;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyBool, PyDict, PyString};

#[derive(Debug, Clone, Default)]
pub struct ResultOptions {
    pub bin: Option<usize>,
    pub softbin: Option<usize>,
    pub continue_on_fail: bool,
    pub on_fail_flags: Vec<String>,
    pub on_pass_flags: Vec<String>,
}

impl ResultOptions {
    pub fn has_any(&self) -> bool {
        self.bin.is_some()
            || self.continue_on_fail
            || !self.on_fail_flags.is_empty()
            || !self.on_pass_flags.is_empty()
    }

    pub fn apply(&self, fid: &FlowID) -> Result<()> {
        if let Some(bin) = self.bin {
            let ref_id = flow_api::start_on_failed(fid.to_owned(), None)?;
            let r = flow_api::bin(bin, self.softbin, BinType::Bad, None);
            let end = flow_api::end_block(ref_id);
            r?;
            end?;
        }
        if !self.on_fail_flags.is_empty() || self.continue_on_fail {
            let ref_id = flow_api::start_on_failed(fid.to_owned(), None)?;
            let res = (|| -> Result<()> {
                if self.continue_on_fail {
                    flow_api::continue_on_fail(None)?;
                }
                for flag in &self.on_fail_flags {
                    flow_api::set_flag(flag.clone(), true, src_caller_meta())?;
                }
                Ok(())
            })();
            let end = flow_api::end_block(ref_id);
            res?;
            end?;
        }
        if !self.on_pass_flags.is_empty() {
            let ref_id = flow_api::start_on_passed(fid.to_owned(), None)?;
            let res = (|| -> Result<()> {
                for flag in &self.on_pass_flags {
                    flow_api::set_flag(flag.clone(), true, src_caller_meta())?;
                }
                Ok(())
            })();
            let end = flow_api::end_block(ref_id);
            res?;
            end?;
        }
        Ok(())
    }
}

pub fn is_supported_call_flow_option(key: &str) -> bool {
    is_flow_option(key) || matches!(key, "on_fail" | "on_pass" | "continue" | "continue_on_fail")
}

pub fn validate_call_flow_options(
    kwargs: Option<&PyDict>,
    api_name: &str,
    allow_bypass_false: bool,
) -> PyResult<()> {
    if let Some(kwargs) = kwargs {
        for (k, v) in kwargs {
            let key = k.extract::<String>().map_err(|_| {
                PyTypeError::new_err(format!(
                    "{}: keyword option names must be strings",
                    api_name
                ))
            })?;
            if allow_bypass_false && key == "bypass" {
                if v.is_none() {
                    continue;
                }
                if let Ok(b) = v.downcast::<PyBool>() {
                    if b.is_true() {
                        return Err(PyValueError::new_err(format!(
                            "{} does not accept bypass=True; bypass is inherited from the declared sub-flow",
                            api_name
                        )));
                    }
                    continue;
                }
                return Err(PyTypeError::new_err(format!(
                    "Illegal 'bypass' value, expected a Boolean, got: '{}'",
                    v
                )));
            }
            if !is_supported_call_flow_option(&key) {
                return Err(PyValueError::new_err(format!(
                    "{} got an unsupported flow option '{}'",
                    api_name, key
                )));
            }
        }
    }
    Ok(())
}

pub fn get_bool_option(name: &str, kwargs: Option<&PyDict>) -> PyResult<bool> {
    if let Some(kwargs) = kwargs {
        if let Some(v) = kwargs.get_item(name)? {
            if v.is_none() {
                return Ok(false);
            }
            if let Ok(b) = v.downcast::<PyBool>() {
                return Ok(b.is_true());
            }
            return Err(PyTypeError::new_err(format!(
                "Illegal '{}' value, expected a Boolean, got: '{}'",
                name, v
            )));
        }
    }
    Ok(false)
}

pub fn get_optional_string_option(name: &str, kwargs: Option<&PyDict>) -> PyResult<Option<String>> {
    if let Some(kwargs) = kwargs {
        if let Some(v) = kwargs.get_item(name)? {
            if v.is_none() {
                return Ok(None);
            }
            if let Ok(s) = v.downcast::<PyString>() {
                return Ok(Some(s.to_str()?.to_owned()));
            }
            return Err(PyTypeError::new_err(format!(
                "Illegal '{}' value, expected a String or None, got: '{}'",
                name, v
            )));
        }
    }
    Ok(None)
}

pub fn has_explicit_id(kwargs: Option<&PyDict>) -> PyResult<bool> {
    if let Some(kwargs) = kwargs {
        if let Some(v) = kwargs.get_item("id")? {
            return Ok(!v.is_none());
        }
    }
    Ok(false)
}

fn extract_callback_flags(option_name: &str, kwargs: &PyDict) -> Result<Vec<String>> {
    let mut flags = vec![];
    if let Some(val) = kwargs.get_item(option_name)? {
        if val.is_none() {
            return Ok(flags);
        }
        if let Ok(dict) = val.downcast::<PyDict>() {
            for (k, v) in dict {
                if let Ok(k) = k.extract::<String>() {
                    match k.as_str() {
                        "set_flag" => {
                            if let Ok(v) = v.extract::<String>() {
                                flags.push(v);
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
        } else {
            bail!(
                "Illegal '{}' value, expected a Dict, got: '{}'",
                option_name,
                val
            );
        }
    }
    Ok(flags)
}

pub fn extract_result_options(kwargs: Option<&PyDict>) -> Result<ResultOptions> {
    let mut opts = ResultOptions::default();
    if let Some(kwargs) = kwargs {
        if let Some(v) = kwargs.get_item("bin")? {
            if !v.is_none() {
                opts.bin = get_bin(Some(kwargs))?;
            }
        }
        if let Some(v) = kwargs.get_item("softbin")? {
            if !v.is_none() {
                opts.softbin = get_softbin(Some(kwargs))?;
            }
        } else if let Some(v) = kwargs.get_item("soft_bin")? {
            if !v.is_none() {
                opts.softbin = get_softbin(Some(kwargs))?;
            }
        }
        let cont = match kwargs.get_item("continue")? {
            Some(v) => v.is_truthy()?,
            None => false,
        };
        let cont_on_fail = match kwargs.get_item("continue_on_fail")? {
            Some(v) => v.is_truthy()?,
            None => false,
        };
        opts.continue_on_fail = cont || cont_on_fail;
        opts.on_fail_flags = extract_callback_flags("on_fail", kwargs)?;
        opts.on_pass_flags = extract_callback_flags("on_pass", kwargs)?;
    }
    Ok(opts)
}

pub fn is_flow_option(key: &str) -> bool {
    match key {
        "id" => true,
        "bin" => true,
        "softbin" => true,
        "soft_bin" => true,
        "if_enable" => true,
        "if_enabled" => true,
        "unless_enable" => true,
        "unless_enabled" => true,
        "if_job" => true,
        "unless_job" => true,
        "if_part" => true,
        "unless_part" => true,
        "if_ran" => true,
        "unless_ran" => true,
        "if_passed" => true,
        "unless_passed" => true,
        "if_failed" => true,
        "unless_failed" => true,
        "if_flag" => true,
        "unless_flag" => true,
        "if_expr" => true,
        "unless_expr" => true,
        _ => false,
    }
}

/// Wraps everything generated by the given code block in any flow condition options (e.g.
/// if_failed, if_enabled, etc.) that are specified in the given kwargs.
/// If left open a vector of reference IDs will be returned and the user should call flow_api::end_block on them
/// when they are ready to close the condition block.
pub fn wrap_in_conditions<T, F>(
    kwargs: Option<&PyDict>,
    leave_open: bool,
    func: F,
) -> Result<(T, Option<Vec<usize>>)>
where
    F: FnOnce() -> Result<T>,
{
    if let Some(kwargs) = kwargs {
        let mut ref_ids = vec![];
        if let Some(ids) = extract_condition("if_enable", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfEnable(ids),
                is_list("if_enable", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_enabled", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfEnable(ids),
                is_list("if_enabled", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_enable", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessEnable(ids),
                is_list("unless_enable", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_enabled", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessEnable(ids),
                is_list("unless_enabled", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_job", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfJob(ids),
                is_list("if_job", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_job", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessJob(ids),
                is_list("unless_job", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_part", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfPart(ids),
                is_list("if_part", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_part", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessPart(ids),
                is_list("unless_part", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_ran", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfRan(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("if_ran", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_ran", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessRan(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("unless_ran", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_passed", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfPassed(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("if_passed", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_passed", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfFailed(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("unless_passed", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_failed", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfFailed(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("if_failed", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_failed", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfPassed(ids.iter().map(|id| FlowID::from_str(id)).collect()),
                is_list("unless_failed", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("if_flag", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::IfFlag(ids),
                is_list("if_flag", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(ids) = extract_condition("unless_flag", kwargs)? {
            ref_ids.push(flow_api::start_condition_with_list_form(
                FlowCondition::UnlessFlag(ids),
                is_list("unless_flag", kwargs)?,
                src_caller_meta(),
            )?);
        }
        if let Some(expression) = extract_expression("if_expr", kwargs)? {
            ref_ids.push(flow_api::start_condition(
                FlowCondition::IfExpr(expression),
                src_caller_meta(),
            )?);
        }
        if let Some(expression) = extract_expression("unless_expr", kwargs)? {
            ref_ids.push(flow_api::start_condition(
                FlowCondition::UnlessExpr(expression),
                src_caller_meta(),
            )?);
        }
        let r = func()?;
        ref_ids.reverse();
        if leave_open {
            Ok((r, Some(ref_ids)))
        } else {
            for id in ref_ids {
                flow_api::end_block(id)?;
            }
            Ok((r, None))
        }
    } else {
        Ok((func()?, None))
    }
}

fn extract_condition(name: &str, kwargs: &PyDict) -> Result<Option<Vec<String>>> {
    if let Some(v) = kwargs.get_item(name)? {
        if let Ok(v) = v.extract::<String>() {
            Ok(Some(vec![v]))
        } else if let Ok(v) = v.extract::<Vec<String>>() {
            Ok(Some(v))
        } else {
            bail!(
                "Illegal '{}' value, expected a String or a List of Strings, got: '{}'",
                name,
                v
            )
        }
    } else {
        Ok(None)
    }
}

/// Returns true if the given condition option is given as a list (or tuple) rather than as a
/// single string, e.g. `if_flag=["A"]` rather than `if_flag="A"`
fn is_list(name: &str, kwargs: &PyDict) -> Result<bool> {
    Ok(match kwargs.get_item(name)? {
        Some(v) => v.extract::<String>().is_err(),
        None => false,
    })
}

fn extract_expression(name: &str, kwargs: &PyDict) -> Result<Option<String>> {
    if let Some(v) = kwargs.get_item(name)? {
        Ok(Some(to_expression(name, v)?))
    } else {
        Ok(None)
    }
}

/// Extracts a tester expression condition value, which must be a single String
pub fn to_expression(name: &str, value: &PyAny) -> Result<String> {
    if let Ok(v) = value.extract::<String>() {
        Ok(v)
    } else {
        bail!(
            "Illegal '{}' value, expected a String expression, got: '{}' (combine multiple expressions within the String, e.g. with && or ||)",
            name,
            value
        )
    }
}

/// Returns a FlowID object from an "id" field present in the args, or else
/// a generated ID.
pub fn get_flow_id(kwargs: Option<&PyDict>) -> Result<FlowID> {
    if let Some(kwargs) = kwargs {
        if let Some(id) = kwargs.get_item("id")? {
            if let Ok(v) = id.extract::<String>() {
                return Ok(FlowID::from_str(&v));
            } else if let Ok(v) = id.extract::<usize>() {
                return Ok(FlowID::from_int(v));
            } else {
                bail!(
                    "Illegal 'id' value, expected a String or an Integer, got: '{}'",
                    id
                );
            }
        }
    }
    Ok(FlowID::new())
}

pub fn get_bin(kwargs: Option<&PyDict>) -> Result<Option<usize>> {
    if let Some(kwargs) = kwargs {
        if let Some(bin) = kwargs.get_item("bin")? {
            if let Ok(v) = bin.extract::<usize>() {
                return Ok(Some(v));
            } else {
                bail!("Illegal 'bin' value, expected an Integer, got: '{}'", bin);
            }
        }
    }
    Ok(None)
}

pub fn get_softbin(kwargs: Option<&PyDict>) -> Result<Option<usize>> {
    if let Some(kwargs) = kwargs {
        if let Some(bin) = kwargs.get_item("softbin")? {
            if let Ok(v) = bin.extract::<usize>() {
                return Ok(Some(v));
            } else {
                bail!(
                    "Illegal 'softbin' value, expected an Integer, got: '{}'",
                    bin
                );
            }
        }
        if let Some(bin) = kwargs.get_item("soft_bin")? {
            if let Ok(v) = bin.extract::<usize>() {
                return Ok(Some(v));
            } else {
                bail!(
                    "Illegal 'soft_bin' value, expected an Integer, got: '{}'",
                    bin
                );
            }
        }
    }
    Ok(None)
}

pub fn get_number(kwargs: Option<&PyDict>) -> Result<Option<usize>> {
    if let Some(kwargs) = kwargs {
        if let Some(n) = kwargs.get_item("number")? {
            if let Ok(v) = n.extract::<usize>() {
                return Ok(Some(v));
            } else {
                bail!("Illegal 'number' value, expected an Integer, got: '{}'", n);
            }
        }
    }
    Ok(None)
}

pub fn on_fail(fid: &FlowID, kwargs: Option<&PyDict>) -> Result<()> {
    if let Some(kwargs) = kwargs {
        let cont = kwargs.get_item("continue")?.is_some()
            || kwargs.get_item("continue_on_fail")?.is_some();
        if let Some(on_fail) = kwargs.get_item("on_fail")? {
            let ref_id = flow_api::start_on_failed(fid.to_owned(), None)?;
            if cont {
                flow_api::continue_on_fail(None)?;
            }
            if let Ok(on_fail) = on_fail.downcast::<PyDict>() {
                for (k, v) in on_fail {
                    if let Ok(k) = k.extract::<String>() {
                        match k.as_str() {
                            "set_flag" => {
                                if let Ok(v) = v.extract::<String>() {
                                    flow_api::set_flag(v, true, src_caller_meta())?;
                                } else {
                                    bail!(
                                        "Illegal value for set_flag, expected a String, got: '{}'",
                                        v
                                    );
                                }
                            }
                            _ => {
                                bail!("Illegal key in 'on_fail' Dict '{}'", k);
                            }
                        }
                    } else {
                        bail!(
                            "Illegal key in 'on_fail' Dict, expected a String, got: '{}'",
                            k
                        );
                    }
                }
            } else {
                bail!(
                    "Illegal 'on_fail' value, expected a Dict, got: '{}'",
                    on_fail
                );
            }
            flow_api::end_block(ref_id)?;
        } else if cont {
            let ref_id = flow_api::start_on_failed(fid.to_owned(), None)?;
            flow_api::continue_on_fail(None)?;
            flow_api::end_block(ref_id)?;
        }
    }
    Ok(())
}

pub fn on_pass(fid: &FlowID, kwargs: Option<&PyDict>) -> Result<()> {
    if let Some(kwargs) = kwargs {
        if let Some(on_pass) = kwargs.get_item("on_pass")? {
            let ref_id = flow_api::start_on_failed(fid.to_owned(), None)?;
            if let Ok(on_pass) = on_pass.downcast::<PyDict>() {
                for (k, v) in on_pass {
                    if let Ok(k) = k.extract::<String>() {
                        match k.as_str() {
                            "set_flag" => {
                                if let Ok(v) = v.extract::<String>() {
                                    flow_api::set_flag(v, true, src_caller_meta())?;
                                } else {
                                    bail!(
                                        "Illegal value for set_flag, expected a String, got: '{}'",
                                        v
                                    );
                                }
                            }
                            _ => {
                                bail!("Illegal key in 'on_pass' Dict '{}'", k);
                            }
                        }
                    } else {
                        bail!(
                            "Illegal key in 'on_pass' Dict, expected a String, got: '{}'",
                            k
                        );
                    }
                }
            } else {
                bail!(
                    "Illegal 'on_pass' value, expected a Dict, got: '{}'",
                    on_pass
                );
            }
            flow_api::end_block(ref_id)?;
        }
    }
    Ok(())
}
