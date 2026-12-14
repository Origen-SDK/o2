use super::instances::{build_instance_names, INSTANCE_FIELDS};
use super::patterns::{Patset, PatsetPattern};
use super::resources::ResourceRow;
use crate::ast::{Node, Processor, Return};
use crate::prog_gen::{
    BinType, FlowCondition, IGXLResourceKind, Limit, Model, PatternGroupType, ResourcesType,
    SupportedTester, PGM,
};
use crate::Result;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default)]
struct Gate {
    enable: Option<String>,
    job: Option<String>,
    part: Option<String>,
    device_sense: Option<String>,
    device_condition: Option<String>,
    device_name: Option<String>,
    group_specifier: Option<String>,
    group_sense: Option<String>,
    group_condition: Option<String>,
    group_name: Option<String>,
}

/// How UltraFLEX flow rows are written, see `Config::set_ultraflex_enable_expressions`,
/// `Config::set_ultraflex_log_opcode` and `Config::set_ultraflex_quote_log_text`
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FlowRowOptions {
    /// Write the Enable column as an expression, `A || B` and `A && B`
    pub(super) enable_expressions: bool,
    /// The opcode of a log message
    pub(super) log_opcode: String,
    /// Write the text of a log message in double quotes
    pub(super) quote_log_text: bool,
}

impl Default for FlowRowOptions {
    fn default() -> Self {
        Self {
            enable_expressions: false,
            log_opcode: "logprint".to_string(),
            quote_log_text: false,
        }
    }
}

impl FlowRowOptions {
    pub(super) fn from_config() -> Self {
        let config = &crate::PROG_GEN_CONFIG;
        Self {
            enable_expressions: config.ultraflex_enable_expressions(),
            log_opcode: config.ultraflex_log_opcode(),
            quote_log_text: config.ultraflex_quote_log_text(),
        }
    }
}

/// The flow columns of a row, Label to Comment, of which the last is the comment
pub(super) const FLOW_COLUMNS: usize = 32;

/// The columns of a flow row that an IG-XL opcode line gives by name, besides its opcode and
/// parameter, and their indexes in the row, see `flow_api::igxl_opcode_line`
pub const OPCODE_LINE_COLUMNS: [(&str, usize); 30] = [
    ("label", 0),
    ("enable", 1),
    ("job", 2),
    ("part", 3),
    ("env", 4),
    ("tname", 7),
    ("tnum", 8),
    ("lolim", 9),
    ("hilim", 10),
    ("scale", 11),
    ("units", 12),
    ("format", 13),
    ("bin_pass", 14),
    ("bin_fail", 15),
    ("sort_pass", 16),
    ("sort_fail", 17),
    ("result", 18),
    ("flag_pass", 19),
    ("flag_fail", 20),
    ("state", 21),
    ("group_specifier", 22),
    ("group_sense", 23),
    ("group_condition", 24),
    ("group_name", 25),
    ("device_sense", 26),
    ("device_condition", 27),
    ("device_name", 28),
    ("debug_assume", 29),
    ("debug_sites", 30),
    ("comment", 31),
];

/// The index in a flow row of the column of an IG-XL opcode line that `name` names, see
/// `OPCODE_LINE_COLUMNS`
pub fn opcode_line_column(name: &str) -> Result<usize> {
    match OPCODE_LINE_COLUMNS
        .iter()
        .find(|(column, _)| *column == name)
    {
        Some((_, index)) => Ok(*index),
        None => bail!(
            "'{}' is not a column of an IG-XL opcode line, the columns are: {}",
            name,
            OPCODE_LINE_COLUMNS
                .iter()
                .map(|(column, _)| *column)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
/// The CT Profile Data columns of a Basic flow table, after the Sites column
const CT_PROFILE_COLUMNS: usize = 5;

/// A row of a flow sheet
pub(super) enum FlowRow {
    /// Its flow columns, Label to Comment, and the test that it runs, whose instance a Basic
    /// flow table holds on the row
    Fields {
        fields: Vec<String>,
        test_id: Option<usize>,
    },
    /// A line given to render as it is
    Raw(String),
}

#[derive(Clone, Debug)]
pub(super) struct JobSheetBinding {
    pub(super) job: String,
    pub(super) flows: Vec<String>,
    pub(super) instances: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstanceLookup {
    Found(usize),
    Ambiguous,
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EffectiveJobGate {
    /// No job condition constrains this row (blank Job column; matches all jobs).
    Unconstrained,
    /// Only these jobs may run this row (non-empty, deduplicated, preserving order).
    Allow(Vec<String>),
    /// Any job except these may run this row (non-empty, deduplicated, preserving order).
    Exclude(Vec<String>),
    /// Contradictory nested job gates (for example `if_job("job_a")` inside `if_job("job_b")`);
    /// no job can satisfy all active gates.
    Never,
}

fn same_job_name(left: &str, right: &str) -> bool {
    left.to_uppercase() == right.to_uppercase()
}

impl EffectiveJobGate {
    fn apply_expr(&mut self, expr: &str) {
        let mut positive: Vec<String> = vec![];
        let mut negative: Vec<String> = vec![];
        for item in expr.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(excluded) = item.strip_prefix('!') {
                let excluded = excluded.trim();
                if !excluded.is_empty()
                    && !negative
                        .iter()
                        .any(|existing| same_job_name(existing, excluded))
                {
                    negative.push(excluded.to_string());
                }
            } else if !positive
                .iter()
                .any(|existing| same_job_name(existing, item))
            {
                positive.push(item.to_string());
            }
        }
        if !positive.is_empty() {
            *self = match std::mem::replace(self, Self::Unconstrained) {
                Self::Never => Self::Never,
                Self::Unconstrained => Self::Allow(positive),
                Self::Allow(current) => {
                    let narrowed: Vec<String> = current
                        .into_iter()
                        .filter(|job| positive.iter().any(|allowed| same_job_name(allowed, job)))
                        .collect();
                    if narrowed.is_empty() {
                        Self::Never
                    } else {
                        Self::Allow(narrowed)
                    }
                }
                Self::Exclude(excluded) => {
                    let narrowed: Vec<String> = positive
                        .into_iter()
                        .filter(|job| !excluded.iter().any(|blocked| same_job_name(blocked, job)))
                        .collect();
                    if narrowed.is_empty() {
                        Self::Never
                    } else {
                        Self::Allow(narrowed)
                    }
                }
            };
        }
        if !negative.is_empty() {
            *self = match std::mem::replace(self, Self::Unconstrained) {
                Self::Never => Self::Never,
                Self::Unconstrained => Self::Exclude(negative),
                Self::Allow(current) => {
                    let narrowed: Vec<String> = current
                        .into_iter()
                        .filter(|job| !negative.iter().any(|blocked| same_job_name(blocked, job)))
                        .collect();
                    if narrowed.is_empty() {
                        Self::Never
                    } else {
                        Self::Allow(narrowed)
                    }
                }
                Self::Exclude(mut excluded) => {
                    for job in negative {
                        if !excluded
                            .iter()
                            .any(|existing| same_job_name(existing, &job))
                        {
                            excluded.push(job);
                        }
                    }
                    Self::Exclude(excluded)
                }
            };
        }
    }

    fn matches(&self, job: &str) -> bool {
        match self {
            Self::Unconstrained => true,
            Self::Allow(allowed) => allowed.iter().any(|item| same_job_name(item, job)),
            Self::Exclude(excluded) => !excluded.iter().any(|item| same_job_name(item, job)),
            Self::Never => false,
        }
    }

    fn as_cell(&self) -> Option<String> {
        match self {
            Self::Unconstrained => Some(String::new()),
            Self::Allow(allowed) => Some(allowed.join(",")),
            Self::Exclude(excluded) => Some(
                excluded
                    .iter()
                    .map(|job| format!("!{}", job))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            Self::Never => None,
        }
    }
}

pub(super) struct FlowGenerator {
    pub(super) model: Model,
    pub(super) rows: Vec<FlowRow>,
    basic: bool,
    current_flow: Option<String>,
    job_bindings: Vec<JobSheetBinding>,
    gates: Vec<Gate>,
    resources: bool,
    pub(super) patsets: IndexMap<usize, Patset>,
    pub(super) wait_flags: HashMap<usize, Vec<String>>,
    effective_wait_flags: Option<HashMap<usize, Vec<String>>>,
    label_counter: usize,
    /// The If blocks that the rows being written are within, see `PGM::Condition`
    if_depth: usize,
    pub(super) resources_rows: Vec<ResourceRow>,
    resource_filename: String,
    resource_filenames: HashMap<IGXLResourceKind, String>,
    group_results: Vec<(String, String)>,
    pub(super) instance_names: HashMap<usize, String>,
    blank_unnamed_tname: bool,
    row_options: FlowRowOptions,
}

impl FlowGenerator {
    #[cfg(test)]
    pub(super) fn new(model: Model) -> Self {
        Self::with_context(model, false, false, vec![], None)
    }

    pub(super) fn with_context(
        model: Model,
        basic: bool,
        blank_unnamed_tname: bool,
        job_bindings: Vec<JobSheetBinding>,
        effective_wait_flags: Option<HashMap<usize, Vec<String>>>,
    ) -> Self {
        let instance_names = build_instance_names(&model);
        Self {
            model,
            rows: vec![],
            basic,
            current_flow: None,
            job_bindings,
            gates: vec![],
            resources: false,
            patsets: IndexMap::new(),
            wait_flags: HashMap::new(),
            effective_wait_flags,
            label_counter: 0,
            if_depth: 0,
            resources_rows: vec![],
            resource_filename: "global".to_string(),
            resource_filenames: HashMap::new(),
            group_results: vec![],
            instance_names,
            blank_unnamed_tname,
            row_options: FlowRowOptions::from_config(),
        }
    }

    /// The generator with these row options instead of the configuration's
    #[cfg(test)]
    pub(super) fn with_row_options(mut self, options: FlowRowOptions) -> Self {
        self.row_options = options;
        self
    }

    fn emit(&mut self, fields: Vec<String>) {
        self.emit_row(fields, None);
    }

    /// Emit a row which runs the given test, see `FlowRow::Fields`
    fn emit_row(&mut self, fields: Vec<String>, test_id: Option<usize>) {
        if self.basic {
            let job_gate = self.effective_basic_job_gate(fields.get(2).map(String::as_str));
            self.emit_row_with_job_gate(fields, test_id, Some(&job_gate));
        } else {
            self.emit_row_with_job_gate(fields, test_id, None);
        }
    }

    fn effective_basic_job_gate(&self, row_job: Option<&str>) -> EffectiveJobGate {
        let mut gate = EffectiveJobGate::Unconstrained;
        if let Some(expr) = row_job {
            gate.apply_expr(expr);
        }
        for active in &self.gates {
            if let Some(expr) = active.job.as_deref() {
                gate.apply_expr(expr);
            }
        }
        gate
    }

    fn emit_row_with_job_gate(
        &mut self,
        mut fields: Vec<String>,
        test_id: Option<usize>,
        basic_job_gate: Option<&EffectiveJobGate>,
    ) {
        if self.resources {
            return;
        }
        fields.resize(FLOW_COLUMNS, String::new());
        if let Some(job_gate) = basic_job_gate {
            let Some(job_cell) = job_gate.as_cell() else {
                return;
            };
            fields[2] = job_cell;
        }
        // The Enable column: as an expression here, else merged with the other gate
        // fields below
        if self.row_options.enable_expressions {
            let mut parts: Vec<&str> = vec![];
            if !fields[1].is_empty() {
                parts.push(fields[1].as_str());
            }
            parts.extend(self.gates.iter().filter_map(|gate| gate.enable.as_deref()));
            fields[1] = enable_expression(&parts);
        }
        for gate in &self.gates {
            if !self.row_options.enable_expressions {
                merge_field(&mut fields[1], gate.enable.as_deref());
            }
            if basic_job_gate.is_none() {
                merge_field(&mut fields[2], gate.job.as_deref());
            }
            merge_field(&mut fields[3], gate.part.as_deref());
            if let Some(value) = &gate.device_sense {
                fields[26] = value.clone();
            }
            if let Some(value) = &gate.device_condition {
                fields[27] = value.clone();
            }
            if let Some(value) = &gate.device_name {
                merge_field(&mut fields[28], Some(value));
            }
            if let Some(value) = &gate.group_specifier {
                fields[22] = value.clone();
            }
            if let Some(value) = &gate.group_sense {
                fields[23] = value.clone();
            }
            if let Some(value) = &gate.group_condition {
                fields[24] = value.clone();
            }
            if let Some(value) = &gate.group_name {
                merge_field(&mut fields[25], Some(value));
            }
        }
        self.rows.push(FlowRow::Fields { fields, test_id });
    }

    /// The flow sheet's rows, as a (classic) flow table writes them
    pub(super) fn classic_rows(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| match row {
                FlowRow::Fields { fields, .. } => format!("\t{}", fields.join("\t")),
                FlowRow::Raw(line) => line.clone(),
            })
            .collect()
    }

    /// The flow sheet's rows, as a version 3.0 classic flow table writes them: the flow
    /// columns, the CT Profile Data columns, the comment and an empty last column
    pub(super) fn classic_v3_rows(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| match row {
                FlowRow::Fields { fields, .. } => {
                    let mut columns: Vec<String> = vec![String::new()];
                    columns.extend(fields[..FLOW_COLUMNS - 1].iter().cloned());
                    columns.extend(vec![String::new(); CT_PROFILE_COLUMNS]);
                    columns.push(fields[FLOW_COLUMNS - 1].clone());
                    columns.push(String::new());
                    columns.join("\t")
                }
                FlowRow::Raw(line) => line.clone(),
            })
            .collect()
    }

    /// The tests that the flow's rows run
    pub(super) fn row_test_ids(&self) -> HashSet<usize> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                FlowRow::Fields { test_id, .. } => *test_id,
                FlowRow::Raw(_) => None,
            })
            .collect()
    }

    /// The flow sheet's rows, as a Basic flow table writes them: the flow columns, the CT
    /// Profile Data columns, the instance of the test that a row runs (Type to Arg129) and
    /// the comment
    pub(super) fn basic_rows(
        &self,
        wait_flags: &HashMap<usize, Vec<String>>,
    ) -> Result<Vec<String>> {
        let mut rows = vec![];
        for row in &self.rows {
            match row {
                FlowRow::Fields { fields, test_id } => {
                    let mut columns: Vec<String> = vec![String::new()];
                    columns.extend(fields[..FLOW_COLUMNS - 1].iter().cloned());
                    columns.extend(vec![String::new(); CT_PROFILE_COLUMNS]);
                    let instance = match test_id {
                        Some(id) => self.instance_fields(*id, wait_flags)?,
                        None => None,
                    };
                    match instance {
                        // Without its name, which is the row's Parameter, and its comment
                        Some(instance) => {
                            columns.extend(instance[1..INSTANCE_FIELDS - 1].iter().cloned())
                        }
                        None => columns.extend(vec![String::new(); INSTANCE_FIELDS - 2]),
                    }
                    columns.push(fields[FLOW_COLUMNS - 1].clone());
                    columns.push(String::new());
                    rows.push(columns.join("\t"));
                }
                FlowRow::Raw(line) => rows.push(line.clone()),
            }
        }
        Ok(rows)
    }

    fn simple_row(&mut self, opcode: &str, parameter: &str) {
        let mut row = vec![String::new(); 32];
        row[5] = opcode.to_string();
        row[6] = sanitize(parameter);
        self.emit(row);
    }

    /// Write a goto row, which IG-XL does not allow within an If block
    fn goto_row(&mut self, label: &str, cause: &str) -> Result<()> {
        if self.if_depth > 0 {
            bail!(
                "UltraFLEX IG-XL flows can't {} within an if_expr or unless_expr condition: \
                 it is written as a goto, which an If block can't contain",
                cause
            );
        }
        self.simple_row("goto", label);
        Ok(())
    }

    /// Write the If block of an expression condition: `If <expression>`, the condition's
    /// rows, an `Else` block of its else branch, if any, and `EndIf`
    fn if_block(&mut self, node: &Node<PGM>, expression: &str) -> Result<()> {
        self.simple_row("If", expression);
        for child in &node.children {
            if !matches!(child.attrs, PGM::Else) {
                child.process(self)?;
            }
        }
        for else_branch in node
            .children
            .iter()
            .filter(|c| matches!(c.attrs, PGM::Else))
        {
            self.simple_row("Else", "");
            else_branch.process_children(self)?;
        }
        self.simple_row("EndIf", "");
        Ok(())
    }

    fn test_row(
        &mut self,
        invocation_id: usize,
        opcode: &str,
        cz_setup: Option<&str>,
        flow_id: &crate::prog_gen::FlowID,
        flag_pass: bool,
        flag_fail: bool,
    ) -> Result<()> {
        let invocation = self
            .model
            .test_invocations
            .get(&invocation_id)
            .ok_or_else(|| {
                crate::Error::new(&format!("No UltraFLEX flow line with ID {}", invocation_id))
            })?;
        let is_unnamed = self.model.unnamed_test_invocations.contains(&invocation_id);
        let test = invocation.test_id.and_then(|id| self.model.tests.get(&id));
        let mut row = vec![String::new(); 32];
        let test_parameter = match (test, cz_setup) {
            (Some(test), Some(setup)) => format!(
                "{} {}",
                self.instance_names.get(&test.id).unwrap_or(&test.name),
                setup
            ),
            (Some(test), None) => self
                .instance_names
                .get(&test.id)
                .cloned()
                .unwrap_or_else(|| test.name.clone()),
            (None, _) => invocation.name.clone(),
        };
        row[7] = invocation.tname.clone().unwrap_or_else(|| {
            flow_line_tname(&invocation.name, is_unnamed, self.blank_unnamed_tname)
        });
        row[8] = invocation.number.map(|n| n.to_string()).unwrap_or_default();
        let mapped_fields = [
            (0, "label"),
            (1, "enable"),
            (2, "job"),
            (3, "part"),
            (4, "env"),
            (5, "opcode"),
            (6, "parameter"),
            (7, "tname"),
            (9, "lolim"),
            (10, "hilim"),
            (11, "scale"),
            (12, "units"),
            (13, "format"),
            (14, "bin_pass"),
            (15, "bin_fail"),
            (16, "sort_pass"),
            (17, "sort_fail"),
            (18, "result"),
            (19, "flag_pass"),
            (20, "flag_fail"),
            (21, "state"),
            (22, "group_specifier"),
            (23, "group_sense"),
            (24, "group_condition"),
            (25, "group_name"),
            (26, "device_sense"),
            (27, "device_condition"),
            (28, "device_name"),
            (29, "debug_assume"),
            (30, "debug_sites"),
        ];
        for (column, name) in mapped_fields {
            if let Some(value) = invocation.get(name)? {
                row[column] = value.to_string();
            }
        }
        let lo_limit = invocation
            .lo_limit
            .as_ref()
            .or_else(|| test.and_then(|t| t.lo_limit.as_ref()));
        let hi_limit = invocation
            .hi_limit
            .as_ref()
            .or_else(|| test.and_then(|t| t.hi_limit.as_ref()));
        if let Some(limit) = lo_limit {
            row[9] = limit.value.to_string();
        }
        if let Some(limit) = hi_limit {
            row[10] = limit.value.to_string();
        }
        row[12] = resolve_limit_units(&invocation.name, lo_limit, hi_limit)?;
        if let Some(comment) = invocation.get("comment")? {
            row[31] = comment.to_string();
        }
        let subtest_ids = test.map(|test| test.sub_tests.clone()).unwrap_or_default();
        row[5] = if opcode == "Test" && !subtest_ids.is_empty() {
            "Test-defer-limits".to_string()
        } else {
            opcode.to_string()
        };
        row[6] = test_parameter;
        row[18] = if opcode == "characterize" || flag_pass || flag_fail {
            "None".to_string()
        } else {
            invocation
                .get("result")?
                .map(ToString::to_string)
                .unwrap_or_else(|| "Fail".to_string())
        };
        if flag_pass {
            row[19] = format!("{}_PASSED", flow_id.to_str());
        }
        if flag_fail {
            row[20] = format!("{}_FAILED", flow_id.to_str());
        }
        let base_row = row.clone();
        let test_id: Option<usize> = test.map(|test| test.id);
        let test_name = test
            .map(|test| {
                self.instance_names
                    .get(&test.id)
                    .cloned()
                    .unwrap_or_else(|| test.name.clone())
            })
            .unwrap_or_default();
        let invocation_name = invocation.name.clone();
        self.emit_row(row, test_id);
        for subtest_id in subtest_ids {
            let subtest = self.model.sub_tests[subtest_id].clone();
            let mut limit_row = vec![String::new(); 32];
            limit_row[5] = "Use-Limit".to_string();
            limit_row[6] = test_name.clone();
            limit_row[7] = subtest.name.clone().unwrap_or_else(|| {
                flow_line_tname(&invocation_name, is_unnamed, self.blank_unnamed_tname)
            });
            limit_row[8] = subtest.number.map(|n| n.to_string()).unwrap_or_default();
            if let Some(limit) = &subtest.lo_limit {
                limit_row[9] = limit.value.to_string();
            }
            if let Some(limit) = &subtest.hi_limit {
                limit_row[10] = limit.value.to_string();
            }
            limit_row[12] = resolve_limit_units(
                subtest.name.as_deref().unwrap_or(&invocation_name),
                subtest.lo_limit.as_ref(),
                subtest.hi_limit.as_ref(),
            )?;
            for column in 11..=20 {
                if limit_row[column].is_empty() {
                    limit_row[column] = base_row[column].clone();
                }
            }
            self.emit(limit_row);
        }
        Ok(())
    }

    fn base_instance_name(&self, id: usize) -> Option<&str> {
        self.model.tests.get(&id).map(|test| {
            self.model
                .test_instance_group_name(id)
                .unwrap_or(test.name.as_str())
        })
    }

    /// Resolve `name` within `ids`, checking rendered instance names first and then original/base
    /// instance names, succeeding only when all matching candidates denote the same instance.
    fn resolve_in_ids(
        &self,
        ids: impl IntoIterator<Item = usize> + Clone,
        name: &str,
    ) -> InstanceLookup {
        let mut rendered_match: Option<(usize, (&str, &str))> = None;
        for id in ids.clone() {
            let Some(rendered) = self.instance_names.get(&id).map(String::as_str) else {
                continue;
            };
            if rendered != name {
                continue;
            }
            let Some(base) = self.base_instance_name(id) else {
                continue;
            };
            match rendered_match {
                None => rendered_match = Some((id, (base, rendered))),
                Some((_, prev_key)) if prev_key == (base, rendered) => {}
                Some(_) => return InstanceLookup::Ambiguous,
            }
        }
        if let Some((id, _)) = rendered_match {
            return InstanceLookup::Found(id);
        }

        let mut base_match: Option<(usize, &str)> = None;
        for id in ids {
            if self.base_instance_name(id) != Some(name) {
                continue;
            }
            let Some(rendered) = self.instance_names.get(&id).map(String::as_str) else {
                continue;
            };
            match base_match {
                None => base_match = Some((id, rendered)),
                Some((_, prev_rendered)) if prev_rendered == rendered => {}
                Some(_) => return InstanceLookup::Ambiguous,
            }
        }
        match base_match {
            Some((id, _)) => InstanceLookup::Found(id),
            None => InstanceLookup::NotFound,
        }
    }

    fn resolve_without_sheet_constraint(&self, name: &str) -> InstanceLookup {
        if let Some(flow) = self.model.get_flow(None) {
            match self.resolve_in_ids(flow.tests.iter().copied(), name) {
                InstanceLookup::Found(id) => return InstanceLookup::Found(id),
                InstanceLookup::Ambiguous => return InstanceLookup::Ambiguous,
                InstanceLookup::NotFound => {}
            }
        }
        self.resolve_in_ids(self.model.tests.keys().copied(), name)
    }

    fn resolve_for_job(
        &self,
        binding: &JobSheetBinding,
        current_flow: &str,
        name: &str,
    ) -> InstanceLookup {
        if binding.instances.is_empty() {
            return self.resolve_without_sheet_constraint(name);
        }

        let local_sheet = format!("{}_instances", current_flow);
        let includes_local_sheet = binding.instances.iter().any(|sheet| sheet == &local_sheet);
        if includes_local_sheet {
            if let Some(flow) = self.model.get_flow(None) {
                match self.resolve_in_ids(flow.tests.iter().copied(), name) {
                    InstanceLookup::Found(id) => return InstanceLookup::Found(id),
                    InstanceLookup::Ambiguous => return InstanceLookup::Ambiguous,
                    InstanceLookup::NotFound => {}
                }
            }
        }

        let mut job_ids = Vec::new();
        for sheet in &binding.instances {
            if includes_local_sheet && sheet == &local_sheet {
                continue;
            }
            if let Some(provider_flow) = sheet.strip_suffix("_instances") {
                if let Some(flow) = self.model.flows.get(provider_flow) {
                    job_ids.extend(flow.tests.iter().copied());
                }
            }
        }
        self.resolve_in_ids(job_ids.iter().copied(), name)
    }

    fn same_inline_instance(&self, left_id: usize, right_id: usize) -> Result<bool> {
        if left_id == right_id {
            return Ok(true);
        }
        let wait_flags = self
            .effective_wait_flags
            .as_ref()
            .unwrap_or(&self.wait_flags);
        let left = self.instance_fields(left_id, wait_flags)?;
        let right = self.instance_fields(right_id, wait_flags)?;
        Ok(match (left, right) {
            (Some(l), Some(r)) => l[1..INSTANCE_FIELDS - 1] == r[1..INSTANCE_FIELDS - 1],
            (None, None) => true,
            _ => false,
        })
    }

    fn lookups_agree(&self, left: InstanceLookup, right: InstanceLookup) -> Result<bool> {
        Ok(match (left, right) {
            (InstanceLookup::Found(l), InstanceLookup::Found(r)) => {
                self.same_inline_instance(l, r)?
            }
            (InstanceLookup::NotFound, InstanceLookup::NotFound)
            | (InstanceLookup::Ambiguous, InstanceLookup::Ambiguous) => true,
            _ => false,
        })
    }

    fn describe_job_lookup(&self, binding: &JobSheetBinding, lookup: InstanceLookup) -> String {
        match lookup {
            InstanceLookup::Found(id) => {
                let rendered = self
                    .instance_names
                    .get(&id)
                    .map(String::as_str)
                    .unwrap_or("?");
                let proc_name = self
                    .model
                    .tests
                    .get(&id)
                    .and_then(|test| test.get("proc_name").ok().flatten())
                    .map(ToString::to_string)
                    .unwrap_or_default();
                if proc_name.is_empty() {
                    format!("{} -> generated instance '{}'", binding.job, rendered)
                } else {
                    format!(
                        "{} -> generated instance '{}' ({})",
                        binding.job, rendered, proc_name
                    )
                }
            }
            InstanceLookup::NotFound => format!("{} -> external/unresolved", binding.job),
            InstanceLookup::Ambiguous => {
                format!("{} -> ambiguous generated instances", binding.job)
            }
        }
    }

    /// Resolve a test name string to a test instance ID for Basic flow tables:
    /// 1. If consuming jobs reference this flow, resolve each active job independently using
    ///    its declared test-instance sheets (keeping local preference when the job includes the
    ///    local sheet or has no explicit sheet constraint).
    /// 2. If active jobs resolve differently on the same row, return a diagnostic instructing
    ///    callers to gate the invocation by job.
    /// 3. Otherwise (no consuming job in the Job List), prefer an unambiguous local binding and
    ///    fall back to an unambiguous cross-flow match across the model.
    fn test_id_by_instance_name(
        &self,
        name: &str,
        job_gate: &EffectiveJobGate,
    ) -> Result<Option<usize>> {
        if *job_gate == EffectiveJobGate::Never {
            return Ok(None);
        }
        if let Some(current_flow) = self.current_flow.as_deref() {
            let flow_sheet = format!("{}_flow", current_flow);
            let consuming_jobs: Vec<&JobSheetBinding> = self
                .job_bindings
                .iter()
                .filter(|binding| binding.flows.iter().any(|flow| flow == &flow_sheet))
                .collect();
            if !consuming_jobs.is_empty() {
                let matching_jobs: Vec<&JobSheetBinding> = consuming_jobs
                    .into_iter()
                    .filter(|binding| job_gate.matches(&binding.job))
                    .collect();
                if matching_jobs.is_empty() {
                    return Ok(None);
                }

                let mut resolutions = Vec::with_capacity(matching_jobs.len());
                for binding in matching_jobs {
                    let lookup = self.resolve_for_job(binding, current_flow, name);
                    resolutions.push((binding, lookup));
                }

                let first = resolutions[0].1;
                let mut all_agree = true;
                for &(_, lookup) in &resolutions[1..] {
                    if !self.lookups_agree(first, lookup)? {
                        all_agree = false;
                        break;
                    }
                }
                if !all_agree {
                    let details: Vec<String> = resolutions
                        .iter()
                        .map(|(binding, lookup)| self.describe_job_lookup(binding, *lookup))
                        .collect();
                    bail!(
                        "UltraFLEX Basic flow '{}' cannot inline string test invocation '{}' on a \
                         single row because active jobs resolve it differently: {}. Gate the \
                         invocation by job (for example with if_job) so each Basic flow row has a \
                         single test instance.",
                        current_flow,
                        name,
                        details.join("; "),
                    );
                }

                return Ok(match first {
                    InstanceLookup::Found(id) => Some(id),
                    InstanceLookup::Ambiguous | InstanceLookup::NotFound => None,
                });
            }
        }

        Ok(match self.resolve_without_sheet_constraint(name) {
            InstanceLookup::Found(id) => Some(id),
            InstanceLookup::Ambiguous | InstanceLookup::NotFound => None,
        })
    }

    fn string_test_row(
        &mut self,
        name: &str,
        bin: Option<usize>,
        softbin: Option<usize>,
        number: Option<usize>,
        flow_id: &crate::prog_gen::FlowID,
        flag_pass: bool,
        flag_fail: bool,
    ) -> Result<()> {
        if self.resources {
            return Ok(());
        }
        let mut row = vec![String::new(); 32];
        row[5] = "Test".to_string();
        row[6] = name.to_string();
        row[7] = name.to_string();
        row[8] = number.map(|n| n.to_string()).unwrap_or_default();
        row[15] = bin.map(|n| n.to_string()).unwrap_or_default();
        row[17] = softbin.map(|n| n.to_string()).unwrap_or_default();
        row[18] = if flag_pass || flag_fail {
            "None"
        } else {
            "Fail"
        }
        .to_string();
        if flag_pass {
            row[19] = format!("{}_PASSED", flow_id.to_str());
        }
        if flag_fail {
            row[20] = format!("{}_FAILED", flow_id.to_str());
        }
        if self.basic {
            let job_gate = self.effective_basic_job_gate(Some(&row[2]));
            if job_gate == EffectiveJobGate::Never {
                return Ok(());
            }
            let test_id = self.test_id_by_instance_name(name, &job_gate)?;
            self.emit_row_with_job_gate(row, test_id, Some(&job_gate));
        } else {
            self.emit_row(row, None);
        }
        Ok(())
    }

    fn result_flags(node: &Node<PGM>) -> (bool, bool) {
        let pass = node
            .children
            .iter()
            .any(|n| matches!(n.attrs, PGM::OnPassed(_)));
        let fail = node
            .children
            .iter()
            .any(|n| matches!(n.attrs, PGM::OnFailed(_)));
        (pass, fail)
    }

    fn process_test_children(
        &mut self,
        node: &Node<PGM>,
        flow_id: &crate::prog_gen::FlowID,
    ) -> Result<()> {
        for child in &node.children {
            match &child.attrs {
                PGM::OnPassed(_) => {
                    self.gates.push(Gate {
                        device_condition: Some("flag-true".to_string()),
                        device_name: Some(format!("{}_PASSED", flow_id.to_str())),
                        ..Default::default()
                    });
                    child.process_children(self)?;
                    self.gates.pop();
                }
                PGM::OnFailed(_) => {
                    self.gates.push(Gate {
                        device_condition: Some("flag-true".to_string()),
                        device_name: Some(format!("{}_FAILED", flow_id.to_str())),
                        ..Default::default()
                    });
                    child.process_children(self)?;
                    self.gates.pop();
                }
                _ => {
                    child.process(self)?;
                }
            }
        }
        Ok(())
    }

    fn update_group_results(&mut self, flow_id: &crate::prog_gen::FlowID) -> Result<()> {
        if self.group_results.is_empty() {
            return Ok(());
        }
        self.gates.push(Gate {
            device_condition: Some("flag-true".to_string()),
            device_name: Some(format!("{}_FAILED", flow_id.to_str())),
            ..Default::default()
        });
        for (failed, passed) in self.group_results.clone() {
            self.simple_row("flag-true", &failed);
            self.simple_row("flag-false", &passed);
        }
        self.gates.pop();
        Ok(())
    }

    fn process_group(
        &mut self,
        node: &Node<PGM>,
        flow_id: Option<&crate::prog_gen::FlowID>,
    ) -> Result<()> {
        if let Some(flow_id) = flow_id {
            let failed = format!("{}_FAILED", flow_id.to_str());
            let passed = format!("{}_PASSED", flow_id.to_str());
            self.simple_row("flag-false", &failed);
            self.simple_row("flag-true", &passed);
            self.group_results.push((failed.clone(), passed.clone()));
            for child in &node.children {
                if !matches!(child.attrs, PGM::OnFailed(_) | PGM::OnPassed(_)) {
                    child.process(self)?;
                }
            }
            self.group_results.pop();
            for child in &node.children {
                match child.attrs {
                    PGM::OnFailed(_) => {
                        self.gates.push(Gate {
                            device_condition: Some("flag-true".to_string()),
                            device_name: Some(failed.clone()),
                            ..Default::default()
                        });
                        child.process_children(self)?;
                        self.gates.pop();
                    }
                    PGM::OnPassed(_) => {
                        self.gates.push(Gate {
                            device_condition: Some("flag-true".to_string()),
                            device_name: Some(passed.clone()),
                            ..Default::default()
                        });
                        child.process_children(self)?;
                        self.gates.pop();
                    }
                    _ => {}
                }
            }
        } else {
            node.process_children(self)?;
        }
        Ok(())
    }

    fn condition_gate(condition: &FlowCondition) -> Option<Gate> {
        match condition {
            FlowCondition::IfJob(values) => Some(Gate {
                job: Some(
                    values
                        .iter()
                        .map(|v| v.to_uppercase())
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                ..Default::default()
            }),
            FlowCondition::UnlessJob(values) => Some(Gate {
                job: Some(
                    values
                        .iter()
                        .map(|v| format!("!{}", v.to_uppercase()))
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                ..Default::default()
            }),
            // The Gate Part column, which IG-XL matches against the part that the program is
            // run for: any of the given parts, or with "!" none of them
            FlowCondition::IfPart(values) => Some(Gate {
                part: Some(values.join(",")),
                ..Default::default()
            }),
            FlowCondition::UnlessPart(values) => Some(Gate {
                part: Some(
                    values
                        .iter()
                        .map(|v| format!("!{}", v))
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                ..Default::default()
            }),
            FlowCondition::IfEnable(values) => Some(Gate {
                enable: Some(values.join(",")),
                ..Default::default()
            }),
            FlowCondition::IfFlag(values) => {
                if values.len() > 1 {
                    Some(Gate {
                        group_specifier: Some("any-active".to_string()),
                        group_condition: Some("flag-true".to_string()),
                        group_name: Some(values.join(",")),
                        ..Default::default()
                    })
                } else {
                    Some(Gate {
                        device_condition: Some("flag-true".to_string()),
                        device_name: Some(values.join(",")),
                        ..Default::default()
                    })
                }
            }
            FlowCondition::IfAnySitesFlag(values) => Some(Gate {
                group_specifier: Some("any-active".to_string()),
                group_condition: Some("flag-true".to_string()),
                group_name: Some(values.join(",")),
                ..Default::default()
            }),
            FlowCondition::UnlessFlag(values) => {
                if values.len() > 1 {
                    Some(Gate {
                        group_specifier: Some("any-active".to_string()),
                        group_sense: Some("not".to_string()),
                        group_condition: Some("flag-true".to_string()),
                        group_name: Some(values.join(",")),
                        ..Default::default()
                    })
                } else {
                    Some(Gate {
                        device_sense: Some("not".to_string()),
                        device_condition: Some("flag-true".to_string()),
                        device_name: Some(values.join(",")),
                        ..Default::default()
                    })
                }
            }
            FlowCondition::IfAllSitesFlag(values) => Some(Gate {
                group_specifier: Some("all-active".to_string()),
                group_condition: Some("flag-true".to_string()),
                group_name: Some(values.join(",")),
                ..Default::default()
            }),
            _ => None,
        }
    }
}
impl Processor<PGM> for FlowGenerator {
    fn on_node(&mut self, node: &Node<PGM>) -> Result<Return<PGM>> {
        Ok(match &node.attrs {
            PGM::Flow(name) => {
                self.model.select_flow(name)?;
                self.current_flow = Some(name.clone());
                Return::ProcessChildren
            }
            PGM::ResourcesFilename(name, kind) => {
                self.model.set_resources_filename(name.clone(), kind);
                if matches!(kind, ResourcesType::All) {
                    self.resource_filename = name.clone();
                }
                Return::None
            }
            PGM::IGXLResourcesFilename(kind, name) => {
                self.resource_filenames.insert(*kind, name.clone());
                Return::None
            }
            PGM::Resources => {
                let original = self.resources;
                self.resources = true;
                node.process_children(self)?;
                self.resources = original;
                Return::None
            }
            PGM::Test(id, flow_id) => {
                let (pass, mut fail) = Self::result_flags(node);
                fail |= !self.group_results.is_empty();
                self.test_row(*id, "Test", None, flow_id, pass, fail)?;
                self.process_test_children(node, flow_id)?;
                self.update_group_results(flow_id)?;
                Return::None
            }
            PGM::Cz(id, setup, flow_id) => {
                let (pass, mut fail) = Self::result_flags(node);
                fail |= !self.group_results.is_empty();
                self.test_row(*id, "characterize", Some(setup), flow_id, pass, fail)?;
                self.process_test_children(node, flow_id)?;
                self.update_group_results(flow_id)?;
                Return::None
            }
            PGM::TestStr(name, flow_id, bin, softbin, number) => {
                let (pass, mut fail) = Self::result_flags(node);
                fail |= !self.group_results.is_empty();
                self.string_test_row(name, *bin, *softbin, *number, flow_id, pass, fail)?;
                self.process_test_children(node, flow_id)?;
                self.update_group_results(flow_id)?;
                Return::None
            }
            PGM::Log(text) => {
                let opcode = self.row_options.log_opcode.clone();
                if self.row_options.quote_log_text {
                    // IG-XL's print opcodes take literal text, with no way to escape a quote
                    if text.contains('"') {
                        bail!(
                            "The UltraFLEX log message '{}' can't be written in double quotes: \
                             it contains one",
                            text
                        );
                    }
                    self.simple_row(&opcode, &format!("\"{}\"", text));
                } else {
                    self.simple_row(&opcode, text);
                }
                Return::None
            }
            PGM::IGXLOpcodeLine(opcode, parameter, columns) => {
                let mut row = vec![String::new(); FLOW_COLUMNS];
                row[5] = sanitize(opcode);
                row[6] = sanitize(parameter);
                for (name, value) in columns {
                    row[opcode_line_column(name)?] = sanitize(value);
                }
                self.emit(row);
                Return::None
            }
            PGM::Render(text) => {
                if !self.resources {
                    self.rows
                        .extend(text.lines().map(|line| FlowRow::Raw(line.to_string())));
                }
                Return::None
            }
            // A condition on an expression is an If block, `If <expression>`, its else branch,
            // if any, an Else block, and `EndIf`. The expression is IG-XL's Boolean expression,
            // e.g. of enable words, flags and site variables: `A && !B` or `count > 1`.
            PGM::Condition(
                condition @ (FlowCondition::IfExpr(_) | FlowCondition::UnlessExpr(_)),
            ) => {
                let expression = match condition {
                    FlowCondition::IfExpr(expression) => expression.trim().to_string(),
                    FlowCondition::UnlessExpr(expression) => format!("!({})", expression.trim()),
                    _ => unreachable!(),
                };
                self.if_depth += 1;
                let written = self.if_block(node, &expression);
                self.if_depth -= 1;
                written?;
                Return::None
            }
            // A condition with an else branch, made by combining adjacent opposite conditions, is
            // rendered as those two conditions, the else branch gated by the opposite condition
            PGM::Condition(condition)
                if node.children.iter().any(|c| matches!(c.attrs, PGM::Else)) =>
            {
                let mut body = vec![];
                let mut else_branches = vec![];
                for child in &node.children {
                    if matches!(child.attrs, PGM::Else) {
                        else_branches.push(child);
                    } else {
                        body.push(child.clone());
                    }
                }
                node.replace_children(body).process(self)?;
                for else_branch in else_branches {
                    match opposite_condition(condition) {
                        Some(opposite) => {
                            let mut gated = Node::new_with_meta(
                                PGM::Condition(opposite),
                                else_branch.meta.clone(),
                            );
                            gated.children = else_branch.children.clone();
                            gated.process(self)?;
                        }
                        None => bail!(
                            "UltraFLEX IG-XL flow generation does not support an else branch of \
                             the condition {:?}",
                            condition
                        ),
                    }
                }
                Return::None
            }
            PGM::Condition(condition) => {
                // IG-XL cannot express "unless any of these enable words" as a
                // single gate. Emit one enabled-word goto per word, then place a
                // label after the guarded body so any enabled word skips it.
                if let FlowCondition::UnlessEnable(words) = condition {
                    self.label_counter += 1;
                    let label = format!("ORIGEN_SKIP_{}", self.label_counter);
                    for word in words {
                        self.gates.push(Gate {
                            enable: Some(word.clone()),
                            ..Default::default()
                        });
                        let written = self.goto_row(&label, "skip by an unless_enable condition");
                        self.gates.pop();
                        written?;
                    }
                    for child in &node.children {
                        if !matches!(child.attrs, PGM::Else) {
                            child.process(self)?;
                        }
                    }
                    let mut row = vec![String::new(); 32];
                    row[0] = label;
                    row[5] = "nop".to_string();
                    self.emit(row);
                    Return::None
                } else if let Some(gate) = Self::condition_gate(condition) {
                    self.gates.push(gate);
                    for child in &node.children {
                        if !matches!(child.attrs, PGM::Else) {
                            child.process(self)?;
                        }
                    }
                    self.gates.pop();
                    Return::None
                } else {
                    Return::ProcessChildren
                }
            }
            PGM::Else => Return::None,
            PGM::SetFlag(flag, state, _) => {
                self.simple_row(if *state { "flag-true" } else { "flag-false" }, flag);
                Return::None
            }
            PGM::Enable(word) => {
                self.simple_row("enable-flow-word", word);
                Return::None
            }
            PGM::Disable(word) => {
                self.simple_row("disable-flow-word", word);
                Return::None
            }
            PGM::Label(label) => {
                let mut row = vec![String::new(); 32];
                row[0] = label.clone();
                row[5] = "nop".to_string();
                self.emit(row);
                Return::None
            }
            PGM::Goto(label) => {
                self.goto_row(label, "go to a label")?;
                Return::None
            }
            PGM::Comment(comment) => {
                let mut row = vec![String::new(); 32];
                row[5] = "nop".to_string();
                row[31] = sanitize(comment);
                self.emit(row);
                Return::None
            }
            PGM::Bin(hard, soft, kind) => {
                let mut row = vec![String::new(); 32];
                row[5] = "set-device".to_string();
                row[15] = hard.to_string();
                row[17] = soft.map(|n| n.to_string()).unwrap_or_default();
                row[18] = if matches!(kind, BinType::Good) {
                    "Pass"
                } else {
                    "Fail"
                }
                .to_string();
                self.emit(row);
                Return::None
            }
            PGM::PatternGroup(id, name, tester, kind) => {
                if tester.is_compatible_with(&SupportedTester::ULTRAFLEX) {
                    self.patsets.insert(
                        *id,
                        Patset {
                            name: name.clone(),
                            kind: kind.clone().unwrap_or(PatternGroupType::Patset),
                            patterns: vec![],
                        },
                    );
                }
                Return::None
            }
            PGM::PushPattern(id, path, start_label) => {
                if let Some(patset) = self.patsets.get_mut(id) {
                    patset.patterns.push(PatsetPattern {
                        path: path.clone(),
                        start_label: start_label.clone(),
                    });
                }
                Return::None
            }
            PGM::IGXLSetWaitFlags(id, flags) => {
                if !self.resources {
                    self.wait_flags.insert(*id, flags.clone());
                }
                Return::None
            }
            PGM::IGXLResource(resource) => {
                let sheet = self
                    .resource_filenames
                    .get(&resource.kind)
                    .cloned()
                    .unwrap_or_else(|| self.resource_filename.clone());
                self.resources_rows.push(ResourceRow {
                    sheet,
                    kind: resource.kind,
                    name: resource.name.clone(),
                    values: resource.values.clone(),
                });
                Return::None
            }
            PGM::Group(_, _, kind, flow_id) => {
                if matches!(kind, crate::prog_gen::GroupType::Test) {
                    // Test groups only scope IG-XL Test Instance membership. Their
                    // names and members were already captured by initial_model_extract;
                    // they do not represent executable Flow Table groups.
                    Return::ProcessChildren
                } else {
                    self.process_group(node, flow_id.as_ref())?;
                    Return::None
                }
            }
            PGM::SubFlow(name, _) => {
                if node.is_external_flow() {
                    // A call of a flow sheet that the program has, by its name, e.g.
                    // `call Flow_powerdown`, which takes no parameters
                    if !node.external_flow_params().unwrap_or_default().is_empty() {
                        bail!(
                            "External flow call '{}' passes parameters, which an UltraFLEX \
                             IG-XL flow can't: a call opcode takes only the flow sheet's name",
                            name
                        );
                    }
                    let sheet = node.external_flow_path().unwrap_or(name).to_string();
                    self.simple_row("call", &sheet);
                    return Ok(Return::None);
                }
                if node.is_repeated_flow() {
                    bail!(
                        "Repeated sub-flow '{}' is only supported for V93KSMT8 flows",
                        name
                    );
                }
                Return::ProcessChildren
            }
            PGM::OnFailed(_) | PGM::OnPassed(_) => Return::ProcessChildren,
            PGM::Continue | PGM::Delayed => Return::None,
            PGM::Unknown(kind, _) | PGM::Variable(_, kind, _) | PGM::Parameter(_, kind, _) => {
                bail!(
                    "UltraFLEX IG-XL flow generation does not support '{}' nodes",
                    kind
                )
            }
            PGM::Wait(_)
            | PGM::SetVariable(_, _)
            | PGM::Synchronize
            | PGM::OnError(_)
            | PGM::Call(_, _)
            | PGM::Loop(..)
            | PGM::Report(_, _)
            | PGM::Assertion(_, _)
            | PGM::Callback(_, _) => {
                bail!("The requested flow operation has no UltraFLEX IG-XL equivalent")
            }
            _ => Return::ProcessChildren,
        })
    }
}

/// Returns the condition which holds when the given one does not, for the conditions which the
/// adjacent if combiner gives an else branch
fn opposite_condition(condition: &FlowCondition) -> Option<FlowCondition> {
    Some(match condition {
        FlowCondition::IfFlag(v) => FlowCondition::UnlessFlag(v.clone()),
        FlowCondition::UnlessFlag(v) => FlowCondition::IfFlag(v.clone()),
        FlowCondition::IfEnable(v) => FlowCondition::UnlessEnable(v.clone()),
        FlowCondition::UnlessEnable(v) => FlowCondition::IfEnable(v.clone()),
        FlowCondition::IfExpr(e) => FlowCondition::UnlessExpr(e.clone()),
        FlowCondition::UnlessExpr(e) => FlowCondition::IfExpr(e.clone()),
        _ => return None,
    })
}

/// Collect post-cleaning `IGXLSetWaitFlags` assignments from a processed flow AST, ignoring any
/// inside `Resources` blocks.
pub(super) fn collect_wait_flags(node: &Node<PGM>, wait_flags: &mut HashMap<usize, Vec<String>>) {
    match &node.attrs {
        PGM::Resources | PGM::ResourcesKeepFlows => {}
        PGM::IGXLSetWaitFlags(id, flags) => {
            wait_flags.insert(*id, flags.clone());
        }
        _ => {
            for child in &node.children {
                collect_wait_flags(child, wait_flags);
            }
        }
    }
}

fn normalized_sheet_names(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|entry| entry.split(','))
        .map(str::trim)
        .filter(|sheet| !sheet.is_empty())
        .map(|sheet| {
            sheet
                .strip_suffix(".txt")
                .or_else(|| sheet.strip_suffix(".TXT"))
                .unwrap_or(sheet)
                .to_string()
        })
        .collect()
}

/// Collect Job List flow-to-instance-sheet bindings from a processed flow AST.
pub(super) fn collect_job_bindings(node: &Node<PGM>, bindings: &mut Vec<JobSheetBinding>) {
    match &node.attrs {
        PGM::IGXLResource(resource) if resource.kind == IGXLResourceKind::Jobs => {
            let flows = resource
                .values
                .get("flows")
                .map(|values| normalized_sheet_names(values))
                .unwrap_or_default();
            let instances = resource
                .values
                .get("instances")
                .map(|values| normalized_sheet_names(values))
                .unwrap_or_default();
            bindings.push(JobSheetBinding {
                job: resource.name.clone(),
                flows,
                instances,
            });
        }
        _ => {
            for child in &node.children {
                collect_job_bindings(child, bindings);
            }
        }
    }
}

/// The TName of a flow line that is not given one: blank for an unnamed flow line when
/// `blank_unnamed_tname` is enabled, otherwise its name (which is `"_"` for an unnamed flow line,
/// and preserved verbatim for explicitly named invocations including `""` and `"_"`).
fn flow_line_tname(name: &str, is_unnamed: bool, blank_unnamed_tname: bool) -> String {
    if is_unnamed && blank_unnamed_tname {
        String::new()
    } else {
        name.to_string()
    }
}

/// The Enable column of a flow line within conditions on these enable words, each a
/// comma-separated list of any of which enables the line, as an expression, see
/// `Config::set_ultraflex_enable_expressions`: `A || B` for one condition, `A && B` for
/// nested ones, with the alternatives of a condition in parentheses among others, e.g.
/// `(A || B) && C`
pub(super) fn enable_expression(conditions: &[&str]) -> String {
    // Each condition's words joined with ||, and whether it has several
    let alternatives: Vec<(String, bool)> = conditions
        .iter()
        .map(|condition| {
            let words: Vec<&str> = condition
                .split(',')
                .map(str::trim)
                .filter(|word| !word.is_empty())
                .collect();
            (words.join(" || "), words.len() > 1)
        })
        .filter(|(alternative, _)| !alternative.is_empty())
        .collect();
    if alternatives.len() == 1 {
        return alternatives[0].0.clone();
    }
    alternatives
        .iter()
        .map(|(alternative, several)| {
            if *several {
                format!("({})", alternative)
            } else {
                alternative.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" && ")
}

fn merge_field(field: &mut String, value: Option<&str>) {
    if let Some(value) = value {
        if !value.is_empty() {
            if !field.is_empty() {
                field.push(',');
            }
            field.push_str(value);
        }
    }
}

fn sanitize(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], "_")
}

pub(super) fn resolve_limit_units(
    test_name: &str,
    lo_limit: Option<&Limit>,
    hi_limit: Option<&Limit>,
) -> Result<String> {
    let lo_unit = lo_limit.map(Limit::unit_str).unwrap_or("");
    let hi_unit = hi_limit.map(Limit::unit_str).unwrap_or("");
    if !lo_unit.is_empty() && !hi_unit.is_empty() && lo_unit != hi_unit {
        bail!(
            "UltraFLEX test '{}' has incompatible limit units: low limit uses '{}' and high limit uses '{}'",
            test_name,
            lo_unit,
            hi_unit,
        )
    }
    Ok(if !hi_unit.is_empty() {
        hi_unit.to_string()
    } else {
        lo_unit.to_string()
    })
}
