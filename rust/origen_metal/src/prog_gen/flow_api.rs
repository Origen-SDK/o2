use super::{
    BinType, FlowCondition, FlowID, GroupType, Limit, LimitSelector, LoopCount, PatternGroupType,
    ResourcesType, UniquenessOption,
};
use super::{ParamValue, SetupRefValue};
use crate::ast::{FlowFileOptions, Meta};
use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::PGM;
use crate::{Result, FLOW};
use indexmap::IndexMap;

/// Start a sub-flow, the returned reference should be retained and passed to end_block
pub fn start_sub_flow(name: &str, flow_id: Option<FlowID>, meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::SubFlow, name.to_owned(), flow_id; meta);
    FLOW.push_and_open(n)
}

/// Start a sub-flow with optional SMT8 flow-file placement, naming, and empty-flow options.
/// The returned reference should be retained and passed to `end_block`.
pub fn start_sub_flow_with_options(
    name: &str,
    flow_id: Option<FlowID>,
    file_beside_caller: bool,
    file_name: Option<String>,
    omit_if_empty: bool,
    meta: Option<Meta>,
) -> Result<usize> {
    if let Some(ref custom) = file_name {
        validate_flow_file_name(custom)?;
    }
    let n = node!(PGM::SubFlow, name.to_owned(), flow_id; meta).with_flow_file_options(
        FlowFileOptions {
            file_beside_caller,
            file_name,
            omit_if_empty,
        },
    );
    FLOW.push_and_open(n)
}

/// Call an external flow by its qualified dotted path (e.g. `pkg.flows.POWERDOWN`) without
/// emitting a child flow file.
///
/// When `name` is `None`, the local flow instance name defaults to the last path segment.
/// `params` are ordered `(param_name, value_expr)` assignments emitted immediately before
/// `<instance>.execute();`.
pub fn call_external_flow(
    path: &str,
    name: Option<&str>,
    params: Vec<(String, String)>,
    flow_id: Option<FlowID>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = external_flow_node(path, name, params, flow_id, meta)?;
    FLOW.push(n)
}

/// Build a validated external flow AST node (useful for both `FLOW` and direct AST construction).
pub fn external_flow_node(
    path: &str,
    name: Option<&str>,
    params: Vec<(String, String)>,
    flow_id: Option<FlowID>,
    meta: Option<Meta>,
) -> Result<crate::ast::Node<PGM>> {
    if !is_dotted_identifier(path) {
        bail!(
            "External flow path '{}' is invalid; expected a dotted identifier path",
            path
        );
    }
    let instance_name = match name {
        Some(n) => n,
        None => path.rsplit('.').next().unwrap(),
    };
    if !is_identifier(instance_name) {
        bail!(
            "External flow name '{}' is invalid; expected a valid flow identifier",
            instance_name
        );
    }
    for (key, value) in &params {
        if !is_external_flow_param_name(key) {
            bail!(
                "External flow parameter name '{}' is invalid; expected an identifier, \
                 a $-prefixed identifier, or a dotted attribute path",
                key
            );
        }
        if value.trim().is_empty() || value.contains('\n') || value.contains('\r') {
            bail!(
                "External flow parameter '{}' has an invalid value '{}'; expected a non-empty \
                 single-line expression",
                key,
                value
            );
        }
    }
    Ok(node!(PGM::SubFlow, instance_name.to_owned(), flow_id; meta)
        .with_external_flow(path.to_owned(), params))
}

/// Re-execute an already-declared sub-flow or flow-group instance in the same enclosing flow
/// without emitting a duplicate child flow file or duplicate setup declaration.
pub fn repeat_sub_flow(name: &str, flow_id: Option<FlowID>, meta: Option<Meta>) -> Result<()> {
    let n = repeat_sub_flow_node(name, flow_id, meta)?;
    FLOW.push(n)
}

/// Start a repeated sub-flow block; the returned reference must be passed to `end_block`.
/// The block itself must not contain tests, sub-flows, or other executable flow statements.
pub fn start_repeat_sub_flow(
    name: &str,
    flow_id: Option<FlowID>,
    meta: Option<Meta>,
) -> Result<usize> {
    let n = repeat_sub_flow_node(name, flow_id, meta)?;
    FLOW.push_and_open(n)
}

/// Build a validated repeated sub-flow AST node.
pub fn repeat_sub_flow_node(
    name: &str,
    flow_id: Option<FlowID>,
    meta: Option<Meta>,
) -> Result<crate::ast::Node<PGM>> {
    if name.trim().is_empty() || name.contains('\n') || name.contains('\r') {
        bail!(
            "Repeated sub-flow name '{}' is invalid; expected a non-empty single-line name",
            name
        );
    }
    Ok(node!(PGM::SubFlow, name.to_owned(), flow_id; meta).with_repeated_flow())
}

pub fn end_block(ref_id: usize) -> Result<()> {
    FLOW.close(ref_id)
}

/// Defines a new test in the AST, returning its ID.
/// A test must be initially defined before attributes can be set on it. It won't actually
/// appear in the test flow until it is added to if via add_test()
pub fn define_test(
    name: &str,
    tester: &SupportedTester,
    lib_name: &str,
    template_name: &str,
    meta: Option<Meta>,
) -> Result<usize> {
    let id = crate::PROG_GEN_CONFIG.generate_unique_id();
    let n = node!(PGM::DefTest, id, name.to_owned(), tester.to_owned(), lib_name.to_owned(), template_name.to_owned(); meta);
    FLOW.push(n)?;
    Ok(id)
}

/// Defines a new test invocation in the AST, returning its ID.
/// A test invoration must be initially defined before attributes can be set on it. It won't actually
/// appear in the test flow until it is added to if via add_test()
pub fn define_test_invocation(
    name: &str,
    tester: &SupportedTester,
    meta: Option<Meta>,
) -> Result<usize> {
    let id = crate::PROG_GEN_CONFIG.generate_unique_id();
    let n = node!(PGM::DefTestInv, id, name.to_owned(), tester.to_owned(); meta);
    FLOW.push(n)?;
    Ok(id)
}

/// Defines a new unnamed test invocation in the AST, returning its ID.
/// Its public name is preserved (e.g. `"_"` for IG-XL flow lines), while its unnamed state is
/// tracked as internal, non-serialized node metadata (`Node::unnamed()`) on a standard
/// `PGM::DefTestInv` node so renderers can distinguish it from an explicitly named invocation.
pub fn define_unnamed_test_invocation(
    name: &str,
    tester: &SupportedTester,
    meta: Option<Meta>,
) -> Result<usize> {
    let id = crate::PROG_GEN_CONFIG.generate_unique_id();
    let n = node!(PGM::DefTestInv, id, name.to_owned(), tester.to_owned(); meta).with_unnamed(true);
    FLOW.push(n)?;
    Ok(id)
}

/// Set an attribute of either a test or a test invocation
pub fn set_test_attr(
    id: usize,
    name: &str,
    value: Option<ParamValue>,
    allow_missing: bool,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::SetAttr, id, name.to_owned(), value, allow_missing; meta);
    FLOW.push(n)?;
    Ok(())
}

/// Render the given attribute of a test even when its value is the attribute's default, which is
/// otherwise left out unless all defaults are rendered, see Test::render_defaults
pub fn render_test_attr_default(id: usize, name: &str, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::RenderDefault, id, name.to_owned(); meta);
    FLOW.push(n)?;
    Ok(())
}

/// Set a typed setupRef attribute (or list containing setupRefs) on a test, invocation, or collection item
pub fn set_test_setup_ref_attr(
    id: usize,
    name: &str,
    value: SetupRefValue,
    allow_missing: bool,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::SetAttr, id, name.to_owned(), None, allow_missing; meta)
        .with_setup_ref_value(value);
    FLOW.push(n)?;
    Ok(())
}

pub fn set_test_limit(
    test_id: Option<usize>,
    inv_id: Option<usize>,
    hilo: LimitSelector,
    value: Option<Limit>,
    meta: Option<Meta>,
) -> Result<()> {
    if test_id.is_none() && inv_id.is_none() {
        bail!("Either a test ID or an invocation ID must be supplied to set_test_limit");
    }
    if test_id.is_some() && inv_id.is_some() {
        bail!("Either a test ID *OR* an invocation ID must be supplied to set_test_limit, but not both");
    }
    let n = node!(PGM::SetLimit, test_id, inv_id, hilo, value; meta);
    FLOW.push(n)?;
    Ok(())
}

pub fn define_sub_test(
    test_id: usize,
    name: String,
    number: Option<usize>,
    lo_limit: Option<Limit>,
    hi_limit: Option<Limit>,
    meta: Option<Meta>,
) -> Result<()> {
    FLOW.push(node!(PGM::DefSubTest, test_id, name, number, lo_limit, hi_limit; meta))
}

pub fn assign_test_to_invocation(
    invocation_id: usize,
    test_id: usize,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::AssignTestToInv, invocation_id, test_id; meta);
    FLOW.push(n)?;
    Ok(())
}

pub fn define_test_collection_item(
    parent_id: usize,
    collection_name: &str,
    instance_id: &str,
    allow_missing: bool,
    meta: Option<Meta>,
) -> Result<usize> {
    let id = crate::PROG_GEN_CONFIG.generate_unique_id();
    let n = node!(
        PGM::DefTestCollectionItem,
        id,
        parent_id,
        collection_name.to_owned(),
        instance_id.to_owned(),
        allow_missing;
        meta
    );
    FLOW.push(n)?;
    Ok(id)
}

/// Execute the given test (or invocation) from the current flow
pub fn execute_test(id: usize, flow_id: FlowID, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Test, id, flow_id; meta);
    FLOW.push(n)
}

/// Re-execute an already-declared test (or invocation) in the current flow without
/// emitting a duplicate suite declaration on testers with flow-scoped suite blocks
/// (e.g. V93K SMT8).
pub fn repeat_test(id: usize, flow_id: FlowID, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Test, id, flow_id; meta).with_repeat(true);
    FLOW.push(n)
}

/// Re-execute an already-declared test (or invocation) in the current flow with optional per-run
/// softbin and test-number overrides, without modifying the declared suite.
pub fn repeat_test_with_overrides(
    id: usize,
    flow_id: FlowID,
    softbin: Option<usize>,
    number: Option<usize>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::Test, id, flow_id; meta)
        .with_repeat(true)
        .with_repeat_softbin(softbin)
        .with_repeat_number(number);
    FLOW.push(n)
}

/// Execute the given test (or invocation) from the current flow, where the test is a string that
/// will be rendered verbatim to the flow - no linkage to an actual test object will be checked or
/// inserted by Origen
pub fn execute_test_str(
    name: String,
    flow_id: FlowID,
    bin: Option<usize>,
    softbin: Option<usize>,
    number: Option<usize>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::TestStr, name, flow_id, bin, softbin, number; meta);
    FLOW.push(n)
}

/// Re-execute an already-declared test suite by name in the current flow without emitting a
/// duplicate suite declaration on testers with flow-scoped suite blocks (e.g. V93K SMT8).
pub fn repeat_test_str(
    name: String,
    flow_id: FlowID,
    bin: Option<usize>,
    softbin: Option<usize>,
    number: Option<usize>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::TestStr, name, flow_id, bin, softbin, number; meta).with_repeat(true);
    FLOW.push(n)
}

/// Cz the given test (or invocation) from the current flow
pub fn execute_cz_test(
    id: usize,
    cz_setup: String,
    flow_id: FlowID,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::Cz, id, cz_setup, flow_id; meta);
    FLOW.push(n)
}

pub fn define_pattern_group(
    name: String,
    tester: SupportedTester,
    kind: Option<PatternGroupType>,
    meta: Option<Meta>,
) -> Result<usize> {
    let id = crate::PROG_GEN_CONFIG.generate_unique_id();
    let n = node!(PGM::PatternGroup, id, name, tester, kind; meta);
    FLOW.push(n)?;
    Ok(id)
}

pub fn push_pattern_to_group(
    id: usize,
    path: String,
    start_label: Option<String>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::PushPattern, id, path, start_label; meta);
    FLOW.push(n)
}

/// Renders the given string directly to the test flow
pub fn render(text: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Render, text; meta);
    FLOW.push(n)
}

/// Define a row in an IG-XL resource worksheet.
pub fn define_igxl_resource(
    kind: String,
    name: String,
    values: IndexMap<String, Vec<String>>,
    meta: Option<Meta>,
) -> Result<()> {
    let resource = super::IGXLResource::new(kind, name, values)?;
    FLOW.push(node!(PGM::IGXLResource, resource; meta))
}

pub fn set_igxl_resources_filename(
    kind: super::IGXLResourceKind,
    name: String,
    meta: Option<Meta>,
) -> Result<()> {
    FLOW.push(node!(PGM::IGXLResourcesFilename, kind, name; meta))
}

pub fn log(text: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Log, text; meta);
    FLOW.push(n)
}

/// Mark the given flags as volatile, meaning their state could be changed by tests and therefore
/// should not be optimized out of the flow
pub fn set_volatile_flags(flags: Vec<String>, meta: Option<Meta>) -> Result<()> {
    for flag in flags {
        let n = node!(PGM::Volatile, flag; meta.clone());
        FLOW.push(n)?;
    }
    Ok(())
}

/// [IGXL only] Set the given wait flags on the given test instance
pub fn set_wait_flags(ti_id: usize, flags: Vec<String>, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::IGXLSetWaitFlags, ti_id, flags; meta);
    FLOW.push(n)
}

/// [IG-XL only] Add a row to the flow sheet as it is given, for an opcode that the flow API
/// does not otherwise write, e.g. `set-error-bin` or `limits-all`: its opcode, its
/// parameter, and any other columns by name, e.g. `bin_fail`, see
/// `teradyne::ultraflex::OPCODE_LINE_COLUMNS`. Like any other row, it is gated by the
/// conditions that enclose it, its own `enable` and `job` combined with theirs.
pub fn igxl_opcode_line(
    opcode: String,
    parameter: String,
    columns: Vec<(String, String)>,
    meta: Option<Meta>,
) -> Result<()> {
    use crate::prog_gen::teradyne::ultraflex::OPCODE_LINE_COLUMNS;

    let opcode = opcode.trim().to_string();
    if opcode.is_empty() || opcode.contains(['\t', '\r', '\n']) {
        bail!("An IG-XL opcode line needs an opcode, with no tab or line break, got '{opcode}'");
    }
    for (name, _) in &columns {
        if !OPCODE_LINE_COLUMNS.iter().any(|(column, _)| column == name) {
            bail!(
                "'{}' is not a column of an IG-XL opcode line, the columns are: {}",
                name,
                OPCODE_LINE_COLUMNS
                    .iter()
                    .map(|(column, _)| *column)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    let n = node!(PGM::IGXLOpcodeLine, opcode, parameter, columns; meta);
    FLOW.push(n)
}

/// Used to model flow groups, IG-XL test instance groups, etc.
pub fn start_group(
    name: String,
    tester: Option<SupportedTester>,
    kind: GroupType,
    flow_id: Option<FlowID>,
    meta: Option<Meta>,
) -> Result<usize> {
    if kind == GroupType::Flow && flow_id.is_none() {
        bail!("A flow_id must be supplied when starting a flow group");
    }
    let n = node!(PGM::Group, name, tester, kind, flow_id; meta);
    FLOW.push_and_open(n)
}

/// Start a group with optional SMT8 flow-file placement and naming options.
pub fn start_group_with_options(
    name: String,
    tester: Option<SupportedTester>,
    kind: GroupType,
    flow_id: Option<FlowID>,
    file_beside_caller: bool,
    file_name: Option<String>,
    meta: Option<Meta>,
) -> Result<usize> {
    if kind == GroupType::Flow && flow_id.is_none() {
        bail!("A flow_id must be supplied when starting a flow group");
    }
    if let Some(ref custom) = file_name {
        validate_flow_file_name(custom)?;
    }
    let n = node!(PGM::Group, name, tester, kind, flow_id; meta).with_flow_file_options(
        FlowFileOptions {
            file_beside_caller,
            file_name,
            omit_if_empty: false,
        },
    );
    FLOW.push_and_open(n)
}

pub fn start_condition(condition: FlowCondition, meta: Option<Meta>) -> Result<usize> {
    start_condition_with_list_form(condition, false, meta)
}

/// As start_condition(), marking the condition as given as a list when list_form is true, e.g.
/// `["A"]` rather than `"A"`, which a renderer may format differently, see Node::list_form()
pub fn start_condition_with_list_form(
    condition: FlowCondition,
    list_form: bool,
    meta: Option<Meta>,
) -> Result<usize> {
    let n = node!(PGM::Condition, condition; meta).with_list_form(list_form);
    FLOW.push_and_open(n)
}

/// As start_condition(), marking the condition as given as Origen 1's `whenever` when whenever
/// is true, which a renderer may lay out as Origen 1 lays out a `whenever` block, see
/// Node::whenever()
pub fn start_condition_with_whenever(
    condition: FlowCondition,
    whenever: bool,
    meta: Option<Meta>,
) -> Result<usize> {
    let n = node!(PGM::Condition, condition; meta).with_whenever(whenever);
    FLOW.push_and_open(n)
}

pub fn define_bin(
    number: usize,
    is_soft: bool,
    kind: BinType,
    description: Option<String>,
    priority: Option<usize>,
    meta: Option<Meta>,
) -> Result<()> {
    let n = node!(PGM::DefBin, number, is_soft, kind, description, priority; meta);
    FLOW.push(n)
}

/// Bin out the DUT
pub fn bin(hard: usize, soft: Option<usize>, kind: BinType, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Bin, hard, soft, kind; meta);
    FLOW.push(n)
}

/// Start an on-failed block (events to run if the given test or group failed), the returned
/// reference should be retained and passed to end_block
pub fn start_on_failed(flow_id: FlowID, meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::OnFailed, flow_id; meta);
    FLOW.push_and_open(n)
}

/// Start an on-passed block (events to run if the given test or group passed), the returned
/// reference should be retained and passed to end_block
pub fn start_on_passed(flow_id: FlowID, meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::OnPassed, flow_id; meta);
    FLOW.push_and_open(n)
}

/// Start a resources block, contained tests will not appear in the flow but the test definitions
/// will appear in the generated test program (e.g. in the test instances sheet)
pub fn start_resources(meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::Resources; meta);
    FLOW.push_and_open(n)
}

/// Start a resources block which, like start_resources, does not add its tests to the flow but
/// keeps the flow-type groups and sub-flows within it as flow definitions on the testers which
/// support them (V93K SMT8): each one is written as its own flow and declared by the enclosing
/// flow, which does not execute it. On other testers this is the same as start_resources. The
/// returned reference should be retained and passed to end_block
pub fn start_resources_keep_flows(meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::ResourcesKeepFlows; meta);
    FLOW.push_and_open(n)
}

pub fn set_flag(name: String, state: bool, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::SetFlag, name, state, false; meta);
    FLOW.push(n)
}

pub fn set_default_flag_state(name: String, state: bool, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::SetDefaultFlagState, name, state; meta);
    FLOW.push(n)
}

/// Assign a value, a literal or a tester expression, to a flow variable
pub fn set_variable(name: String, value: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::SetVariable, name, value; meta);
    FLOW.push(n)
}

/// Declare a flow variable, keeping the case of its name, as an output of the current flow
/// without assigning it, e.g. a variable which a test method sets natively.
/// For V93K SMT8 this renders `out <name> = -1;` in the current flow and in every enclosing
/// flow, with each parent copying the value up from its child (`<name> = CHILD.<name>;`).
/// A declaration applies to the whole flow and so it must be made at flow level, an error is
/// returned when it is within a condition or a loop.
pub fn declare_output_variable(name: String, meta: Option<Meta>) -> Result<()> {
    ensure_flow_level_declaration("declare_output_variable", &name)?;
    let n = node!(PGM::OutputVariable, name; meta);
    FLOW.push(n)
}

/// Declare a flow variable, keeping the case of its name, as an input of the current flow
/// without reading it, e.g. a value which the flow only passes down to its sub-flows.
/// For V93K SMT8 this renders `in <name> = -1;` in the current flow and in every enclosing
/// flow, with each parent passing its value down (`CHILD.<name> = <name>;`). A sub-flow
/// receives it only if it reads or declares it too.
/// A declaration applies to the whole flow and so it must be made at flow level, an error is
/// returned when it is within a condition or a loop.
pub fn declare_input_variable(name: String, meta: Option<Meta>) -> Result<()> {
    ensure_flow_level_declaration("declare_input_variable", &name)?;
    let n = node!(PGM::InputVariable, name; meta);
    FLOW.push(n)
}

/// Declare that the given flag, when set by the user in the current flow or in any of its
/// sub-flows, is local to the flows which read it.
/// By default a flag set by the user is passed out to every enclosing flow. For V93K SMT8 a
/// local flag is still declared `out <FLAG> = -1;` in the flow which sets it, but it is passed
/// out only as far as the highest enclosing flow in which another flow reads it, or not at
/// all when no other flow reads it. A flag which is also declared as an output variable is
/// not local.
/// A declaration applies to the whole flow and so it must be made at flow level, an error is
/// returned when it is within a condition or a loop.
pub fn declare_local_flag(name: String, meta: Option<Meta>) -> Result<()> {
    ensure_flow_level_declaration("declare_local_flag", &name)?;
    let n = node!(PGM::LocalFlag, name; meta);
    FLOW.push(n)
}

/// Declare that the given flow variable, keeping the case of its name, when assigned with
/// set_variable in the current flow or in any of its sub-flows, is local to the flows which read
/// it, as a flag declared with declare_local_flag is.
/// By default a variable which a flow assigns is an input of that flow and of every enclosing
/// flow. For V93K SMT8 a local variable is instead declared `out <name> = -1;` in the flow which
/// assigns it, and it is passed out only as far as the highest enclosing flow in which another
/// flow reads it, or not at all when no other flow reads it. A variable which is also declared
/// as an output variable is passed out to every enclosing flow. As for a flag which a flow sets,
/// a local variable which a flow assigns is not its input, even if it is declared as an input
/// variable.
/// A declaration applies to the whole flow and so it must be made at flow level, an error is
/// returned when it is within a condition or a loop.
pub fn declare_local_variable(name: String, meta: Option<Meta>) -> Result<()> {
    ensure_flow_level_declaration("declare_local_variable", &name)?;
    let n = node!(PGM::LocalVariable, name; meta);
    FLOW.push(n)
}

/// Returns an error if the given name is not an identifier, or if the current position is not at
/// flow level, e.g. it is within a condition or a loop
fn ensure_flow_level_declaration(api: &str, name: &str) -> Result<()> {
    if !is_identifier(&name) {
        bail!(
            "{}('{}'): the name of a flow variable must be an identifier \
             (letters, digits and underscores, not starting with a digit)",
            api,
            name
        );
    }
    FLOW.with_selected_flow(|flow| {
        for attrs in flow.open_attrs() {
            match attrs {
                PGM::Flow(_) | PGM::SubFlow(_, _) => break,
                PGM::Group(_, _, kind, _) if kind == &GroupType::Flow => break,
                PGM::Condition(_)
                | PGM::Loop(..)
                | PGM::OnFailed(_)
                | PGM::OnPassed(_)
                | PGM::Else
                | PGM::Whenever
                | PGM::WheneverAny
                | PGM::WheneverAll => bail!(
                    "{}('{}') must be called at flow level, not inside a condition or loop",
                    api,
                    name
                ),
                _ => {}
            }
        }
        Ok(())
    })
}

/// Returns true if the given name can be used as a flow variable name: letters, digits and
/// underscores, not starting with a digit
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Returns true if the given path is a non-empty dot-separated sequence of identifiers,
/// e.g. `pkg.flows.POWERDOWN`
pub fn is_dotted_identifier(path: &str) -> bool {
    !path.is_empty() && path.split('.').all(is_identifier)
}

/// Validate a custom SMT8 flow file / flow definition name. Must be a single identifier
/// (ASCII letters, digits, and underscores, not starting with a digit) with no path separators
/// or dots.
pub fn validate_flow_file_name(name: &str) -> Result<()> {
    if !is_identifier(name) {
        bail!(
            "Flow file_name '{}' is invalid; expected a flow identifier \
             (letters, digits, and underscores, not starting with a digit)",
            name
        );
    }
    Ok(())
}

/// Validate and normalize an SMT8 `flow_path` value into its relative package/directory segments.
/// Accepts either dotted package notation (e.g. `pkg.sub.flows`) or relative path notation
/// (e.g. `pkg/sub/flows`), rejecting empty strings, mixed separators, absolute paths,
/// path traversal segments, and non-identifier segments.
pub fn normalize_smt8_flow_path(path: &str) -> Result<Vec<String>> {
    if path.is_empty() {
        bail!(
            "SMT8 flow_path '{}' is invalid; expected a non-empty relative package or path \
             of identifiers (e.g. 'pkg.sub.flows' or 'pkg/sub/flows')",
            path
        );
    }
    let has_dot = path.contains('.');
    let has_fwd = path.contains('/');
    let has_back = path.contains('\\');
    if (has_dot as u8) + (has_fwd as u8) + (has_back as u8) > 1 {
        bail!(
            "SMT8 flow_path '{}' is invalid; do not mix path and package separators",
            path
        );
    }
    let sep = if has_fwd {
        '/'
    } else if has_back {
        '\\'
    } else {
        '.'
    };
    let segments: Vec<String> = path.split(sep).map(|s| s.to_owned()).collect();
    if segments.iter().any(|s| !is_identifier(s)) {
        bail!(
            "SMT8 flow_path '{}' is invalid; each segment must be an identifier \
             (letters, digits, and underscores, not starting with a digit)",
            path
        );
    }
    Ok(segments)
}

/// Validate and normalize an SMT8 `calls_package_prefix` value into a dotted identifier prefix
/// without a trailing dot. Accepts an optional single trailing dot (e.g. `pkg.dir` or `pkg.dir.`).
pub fn normalize_smt8_calls_package_prefix(prefix: &str) -> Result<String> {
    let trimmed = prefix.strip_suffix('.').unwrap_or(prefix);
    if !is_dotted_identifier(trimmed) {
        bail!(
            "SMT8 calls_package_prefix '{}' is invalid; expected a dotted identifier prefix \
             (e.g. 'pkg.dir')",
            prefix
        );
    }
    Ok(trimmed.to_owned())
}

/// Returns true if the given name is a valid external flow parameter name: an identifier,
/// a `$`-prefixed identifier, or a dotted attribute path (e.g. `$ALARM`, `timeout_ms`,
/// `input.value`)
pub fn is_external_flow_param_name(name: &str) -> bool {
    let mut segments = name.split('.');
    match segments.next() {
        Some(first) => {
            let first = first.strip_prefix('$').unwrap_or(first);
            is_identifier(first) && segments.all(is_identifier)
        }
        None => false,
    }
}

/// Start a loop which repeats its contents `count` times, the returned reference should be
/// retained and passed to end_block.
/// The count is either fixed or the name of a flow variable which holds it when the loop starts.
/// A fixed count must be at least 1, and so must a count held in a variable when the loop
/// starts: like a hand-written V93K SMT8 `for` loop, the range is not guarded and a lower count
/// counts down instead.
/// The iteration number is available within the loop as the given variable, counting up from
/// `start` through `count` values, or down to `start` when `descending` is true, e.g. 1 to 3,
/// or 0 to 2 when `start` is 0, for a count of 3.
pub fn start_loop(
    count: Option<LoopCount>,
    variable: Option<String>,
    descending: bool,
    start: i64,
    meta: Option<Meta>,
) -> Result<usize> {
    if let Some(LoopCount::Fixed(0)) = &count {
        bail!("loop count 0: a loop must repeat at least once");
    }
    if let Some(LoopCount::Variable(name)) = &count {
        if !is_identifier(name) {
            bail!(
                "loop count '{}': a loop count must be a number or the name of a flow variable \
                 (letters, digits and underscores, not starting with a digit)",
                name
            );
        }
    }
    let n = node!(PGM::Loop, count, variable, descending, start; meta);
    FLOW.push_and_open(n)
}

pub fn set_namespace(namespace: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Namespace, namespace; meta);
    FLOW.push(n)
}

pub fn continue_on_fail(meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::Continue; meta);
    FLOW.push(n)
}

pub fn set_resources_filename(name: String, kind: ResourcesType, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::ResourcesFilename, name, kind; meta);
    FLOW.push(n)
}

/// Contained flows will be bypassed
pub fn start_bypass_sub_flows(meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::BypassSubFlows; meta);
    FLOW.push_and_open(n)
}

pub fn flow_description(desc: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::FlowDescription, desc; meta);
    FLOW.push(n)
}

pub fn flow_name_override(name: String, meta: Option<Meta>) -> Result<()> {
    let n = node!(PGM::FlowNameOverride, name; meta);
    FLOW.push(n)
}

/// Contained test names and similar will the use the given uniqueness option
pub fn start_uniqueness(option: UniquenessOption, meta: Option<Meta>) -> Result<usize> {
    let n = node!(PGM::Uniqueness, option; meta);
    FLOW.push_and_open(n)
}
