//! Contains program generator processors that are (or are likely to be) applicable
//! to multiple tester targets

pub mod adjacent_if_combiner;
pub mod clean_resources;
pub mod condition;
pub mod continue_implementer;
pub mod final_model_extract;
pub mod flag_optimizer;
pub mod initial_model_extract;
pub mod nest_on_result_nodes;
pub mod relationship;
pub mod target_tester;

use crate::ast::Node;
use crate::prog_gen::PGM;
use std::collections::HashMap;

/// Normalizes a flow name to the uppercase underscore form used for SMT8 logical flow names
/// and repeated sub-flow lookups.
pub(crate) fn normalize_flow_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .to_uppercase()
}

/// Allocates the `(logical_name, instance_name)` for a local sub-flow or flow group within an
/// enclosing flow, appending `_1`, `_2`, ... when the same normalized name is declared more
/// than once in the same scope.
pub(crate) fn allocate_sub_flow_names(
    name: &str,
    keep_instance_case: bool,
    existing_flow_counter: &mut HashMap<String, usize>,
) -> (String, String) {
    let mut instance = name.split_whitespace().collect::<Vec<_>>().join("_");
    let mut logical_name = instance.to_uppercase();
    if !keep_instance_case {
        instance = logical_name.clone();
    }
    if let Some(count) = existing_flow_counter.get_mut(&logical_name) {
        *count += 1;
        let suffix = *count;
        logical_name = format!("{}_{}", logical_name, suffix);
        instance = format!("{}_{}", instance, suffix);
    } else {
        existing_flow_counter.insert(logical_name.clone(), 0);
    }
    (logical_name, instance)
}

/// Returns the names of the variables declared as outputs (`PGM::OutputVariable`) anywhere in
/// the given AST. A test method may change such a variable natively, so the condition
/// optimizers treat them like volatile flags.
pub fn declared_output_variables(node: &Node<PGM>) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    let mut pending: Vec<&Node<PGM>> = vec![node];
    while let Some(n) = pending.pop() {
        if let PGM::OutputVariable(name) = &n.attrs {
            if !names.contains(name) {
                names.push(name.to_string());
            }
        }
        pending.extend(n.children.iter().map(|c| c.as_ref()));
    }
    names
}

/// Returns true if a flag condition on `flag` reads one of the given declared output
/// variables. Flag names are rendered upper case, so `if_flag("debug")` reads a declared
/// `DEBUG`, while a declared `failCaptureModeVarStd` is only read by that exact name.
pub fn flag_reads_output(flag: &str, outputs: &[String]) -> bool {
    outputs
        .iter()
        .any(|o| o == flag || *o == flag.to_uppercase())
}
