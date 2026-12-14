mod flow;
mod instances;
mod patterns;
mod resources;

use crate::ast::Node;
use crate::prog_gen::visualization::render_flow_visualization;
use crate::prog_gen::{process_flow, IGXLResourceKind, Model, SupportedTester, PGM};
use crate::{Result, FLOW, PROG_GEN_CONFIG};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use flow::{collect_job_bindings, collect_wait_flags, FlowGenerator, JobSheetBinding};
pub use flow::{opcode_line_column, OPCODE_LINE_COLUMNS};
use patterns::write_referenced_list;
use resources::{ResourceGenerator, ResourceRow};

const FLOW_HEADER: [&str; 4] = [
    "DTFlowtableSheet,version=2.2:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tFlow Table",
    "\t\t\t\t\t\tFlow Domain:",
    "\t\t\tGate\t\t\tCommand\t\t\t\tLimits\t\tDatalog Display Results\t\t\tBin Number\t\tSort Number\t\t\tFlag\t\t\tGroup\t\t\t\tDevice\t\t\tDebug",
    "\tLabel\tEnable\tJob\tPart\tEnv\tOpcode\tParameter\tTName\tTNum\tLoLim\tHiLim\tScale\tUnits\tFormat\tPass\tFail\tPass\tFail\tResult\tPass\tFail\tState\tSpecifier\tSense\tCondition\tName\tSense\tCondition\tName\tAssume\tSites\tComment",
];

/// The fields of each line of a Basic flow table: an empty first column, the flow columns
/// (Label to Sites), the CT Profile Data columns, the test instance columns (Type to
/// Arg129), the comment and an empty last column
const BASIC_FLOW_FIELDS: usize = 181;

/// The fields of each line of a version 3.0 classic flow table: an empty first column, the
/// flow columns (Label to Sites), the CT Profile Data columns, the comment and an empty last
/// column
const CLASSIC_V3_FLOW_FIELDS: usize = 39;

/// The column titles that a Basic and a version 3.0 classic flow table have in common, from
/// the empty first column to the last CT Profile Data column, Flow Step Locked
const FLOW_COLUMN_TITLES: [&str; 37] = [
    "",
    "Label",
    "Enable",
    "Job",
    "Part",
    "Env",
    "Opcode",
    "Parameter",
    "TName",
    "TNum",
    "LoLim",
    "HiLim",
    "Datalog Display Scale",
    "Units",
    "Format",
    "Pass",
    "Fail",
    "Pass",
    "Fail",
    "Result",
    "Pass",
    "Fail",
    "State",
    "Specifier",
    "Sense",
    "Condition",
    "Name",
    "Sense",
    "Condition",
    "Name",
    "Assume",
    "Sites",
    "Elapsed Time (s)",
    "Background Type",
    "Serialize",
    "Resource Lock",
    "Flow Step Locked",
];

/// The titles of the groups of `FLOW_COLUMN_TITLES`, by the field of their first column
const FLOW_GROUP_TITLES: [(usize, &str); 11] = [
    (3, "Gate"),
    (6, "Command"),
    (10, "Limits"),
    (12, "Datalog Display Results"),
    (15, "Bin Number"),
    (17, "Sort Number"),
    (20, "Action"),
    (23, "Group"),
    (27, "Device"),
    (30, "Debug"),
    (32, "CT Profile Data"),
];

/// A header line of `fields` fields, each title at its field
fn header_line(fields: usize, titles: &[(usize, &str)]) -> String {
    let mut line = vec![String::new(); fields];
    for (field, title) in titles {
        line[*field] = title.to_string();
    }
    line.join("\t")
}

/// The header of a version 3.0 classic flow table, as IG-XL 10 writes it: the columns of a
/// Basic flow table without its test instance columns
fn classic_v3_flow_header() -> Vec<String> {
    let line = |titles: &[(usize, &str)]| header_line(CLASSIC_V3_FLOW_FIELDS, titles);
    let mut columns = FLOW_COLUMN_TITLES
        .iter()
        .copied()
        .enumerate()
        .collect::<Vec<_>>();
    columns.push((FLOW_COLUMN_TITLES.len(), "Comment"));
    vec![
        line(&[
            (
                0,
                "DTFlowtableSheet,version=3.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1",
            ),
            (1, "Flow Table"),
        ]),
        line(&[(6, "Flow Domain:")]),
        line(&FLOW_GROUP_TITLES),
        line(&columns),
    ]
}

/// The header of a Basic flow table, each line's titles by their field
fn basic_flow_header() -> Vec<String> {
    let mut columns: Vec<String> = FLOW_COLUMN_TITLES
        .iter()
        .chain(
            [
                "Type",
                "Name",
                "Called As",
                "Category",
                "Selector",
                "Category",
                "Selector",
                "Time Sets",
                "Edge Sets",
                "Pin Levels",
                "Mixed Signal Timing",
                "Overlay",
            ]
            .iter(),
        )
        .map(|title| title.to_string())
        .collect();
    columns.extend((0..=129).map(|i| format!("Arg{}", i)));
    columns.push("Comment".to_string());
    columns.push(String::new());

    let line = |titles: &[(usize, &str)]| header_line(BASIC_FLOW_FIELDS, titles);
    let mut groups = FLOW_GROUP_TITLES.to_vec();
    groups.extend([
        (37, "Test Procedure"),
        (40, "DC Specs"),
        (42, "AC Specs"),
        (44, "Sheet Parameters"),
        (49, "Other Parameters"),
    ]);
    vec![
        line(&[
            (
                0,
                "DTFlowtableBasicSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1",
            ),
            (1, "Flow Table (Basic)"),
        ]),
        line(&[(6, "Flow Domain:")]),
        line(&groups),
        columns.join("\t"),
    ]
}

/// Render the current program as UltraFLEX IG-XL text worksheets.
///
/// Flow, Test Instances and Pattern Sets are emitted as independent importable
/// sheets.  This deliberately uses the tester-neutral PGM AST rather than
/// exposing a second UltraFLEX-specific flow API.
pub fn render(output_dir: &Path) -> Result<(Vec<PathBuf>, Model)> {
    std::fs::create_dir_all(output_dir)?;
    let mut generated = vec![];
    let mut resource_rows = vec![];
    let mut referenced_patterns = vec![];
    let basic = PROG_GEN_CONFIG.ultraflex_basic_flow_tables();
    let blank_unnamed_tname = PROG_GEN_CONFIG.ultraflex_blank_unnamed_tname();
    let options = SheetOptions::from_config()?;
    let mut flow_names = vec![];
    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        flow_names = flows.keys().cloned().collect::<Vec<_>>();
        if basic {
            let mut processed_flows = Vec::with_capacity(flows.len());
            for (name, flow) in flows {
                let (ast, next_model) =
                    process_flow(flow, model, SupportedTester::ULTRAFLEX, true)?;
                if PROG_GEN_CONFIG.flow_visualization_enabled() {
                    generated.append(&mut render_flow_visualization(
                        name,
                        SupportedTester::ULTRAFLEX,
                        &ast,
                        &next_model,
                        output_dir,
                    )?);
                }
                model = next_model;
                processed_flows.push((name.clone(), ast));
            }
            let (next_model, mut files, mut rows, mut patterns) = render_basic_flows_with(
                &processed_flows,
                output_dir,
                model,
                blank_unnamed_tname,
                &options,
            )?;
            model = next_model;
            generated.append(&mut files);
            resource_rows.append(&mut rows);
            referenced_patterns.append(&mut patterns);
        } else {
            for (name, flow) in flows {
                let (ast, next_model) =
                    process_flow(flow, model, SupportedTester::ULTRAFLEX, true)?;
                if PROG_GEN_CONFIG.flow_visualization_enabled() {
                    generated.append(&mut render_flow_visualization(
                        name,
                        SupportedTester::ULTRAFLEX,
                        &ast,
                        &next_model,
                        output_dir,
                    )?);
                }
                let mut rendered = render_flow_sheets(
                    &ast,
                    output_dir,
                    next_model,
                    name,
                    false,
                    blank_unnamed_tname,
                    None,
                    None,
                    &options,
                )?;
                model = rendered.model;
                generated.append(&mut rendered.files);
                resource_rows.append(&mut rendered.resource_rows);
                referenced_patterns.append(&mut rendered.patterns);
            }
        }
        Ok(model)
    })?;
    if basic {
        for name in &options.classic_flows {
            if !flow_names.contains(name) {
                log_warning!(
                    "UltraFLEX classic_flows names '{}', which is not a flow of the program, \
                     its flows are: {}",
                    name,
                    flow_names.join(", ")
                );
            }
        }
    }
    // The sheets of the flows that weren't written: a Basic flow's test instance sheet, and
    // with omit_empty_sheets an empty one, which the Job List can't name
    let written = generated.iter().collect::<HashSet<_>>();
    let omitted_sheets = flow_names
        .iter()
        .flat_map(|name| [format!("{}_instances", name), format!("{}_patsets", name)])
        .filter(|sheet| !written.contains(&output_dir.join(format!("{}.txt", sheet))))
        .collect::<HashSet<_>>();
    reconcile_job_sheets(&mut resource_rows, &omitted_sheets);
    generated.append(&mut ResourceGenerator::new(resource_rows).render(output_dir)?);
    if let Some(path) = write_referenced_list(output_dir, referenced_patterns)? {
        generated.push(path);
    }
    Ok((generated, model))
}

/// How the sheets of the flows are written, see `Config::set_ultraflex_classic_flows`,
/// `Config::set_ultraflex_classic_flow_table_version` and
/// `Config::set_ultraflex_omit_empty_sheets`
#[derive(Clone, Debug, Default)]
struct SheetOptions {
    /// The flows written as classic flow tables in Basic mode
    classic_flows: Vec<String>,
    /// The version of a classic flow table
    classic_version: ClassicFlowTableVersion,
    /// Leave out an empty pattern set sheet, and a classic flow's empty test instance sheet
    omit_empty_sheets: bool,
}

impl SheetOptions {
    fn from_config() -> Result<Self> {
        Ok(Self {
            classic_flows: PROG_GEN_CONFIG.ultraflex_classic_flows(),
            classic_version: ClassicFlowTableVersion::from_version(
                &PROG_GEN_CONFIG.ultraflex_classic_flow_table_version(),
            )?,
            omit_empty_sheets: PROG_GEN_CONFIG.ultraflex_omit_empty_sheets(),
        })
    }
}

/// A version of the classic flow table, see `config::ULTRAFLEX_CLASSIC_FLOW_TABLE_VERSIONS`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ClassicFlowTableVersion {
    #[default]
    V2_2,
    V3_0,
}

impl ClassicFlowTableVersion {
    fn from_version(version: &str) -> Result<Self> {
        Ok(match version {
            "2.2" => Self::V2_2,
            "3.0" => Self::V3_0,
            _ => bail!(
                "UltraFLEX classic_flow_table_version '{}' is not supported",
                version
            ),
        })
    }
}

/// A flow's rendering: the model after it, its files, its resource rows, the patterns that
/// it references and the tests that its rows run
struct RenderedFlow {
    model: Model,
    files: Vec<PathBuf>,
    resource_rows: Vec<ResourceRow>,
    patterns: Vec<String>,
    row_test_ids: HashSet<usize>,
}

/// Render a flow using the current global UltraFLEX configuration.
#[cfg(test)]
fn render_flow(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    render_flow_as(
        ast,
        output_dir,
        model,
        flow_name,
        PROG_GEN_CONFIG.ultraflex_basic_flow_tables(),
        PROG_GEN_CONFIG.ultraflex_blank_unnamed_tname(),
        None,
        None,
    )
}

/// Render all processed flows as `render_basic_flows_with` does, with the default options
#[cfg(test)]
fn render_basic_flows(
    processed_flows: &[(String, Node<PGM>)],
    output_dir: &Path,
    model: Model,
    blank_unnamed_tname: bool,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    render_basic_flows_with(
        processed_flows,
        output_dir,
        model,
        blank_unnamed_tname,
        &SheetOptions::default(),
    )
}

/// Render all processed flows as Basic flow tables after every flow's definitions and
/// post-cleaning wait flags have been collected, but those of `options.classic_flows`,
/// which are classic flow tables. A Basic flow that defines tests that no Basic flow's rows
/// run, e.g. within a resources block, has a test instance sheet of them.
fn render_basic_flows_with(
    processed_flows: &[(String, Node<PGM>)],
    output_dir: &Path,
    mut model: Model,
    blank_unnamed_tname: bool,
    options: &SheetOptions,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    let is_classic = |name: &str| options.classic_flows.iter().any(|flow| flow == name);
    let mut effective_wait_flags = HashMap::new();
    let mut job_bindings = vec![];
    for (name, ast) in processed_flows {
        if !is_classic(name) {
            collect_wait_flags(ast, &mut effective_wait_flags);
            collect_job_bindings(ast, &mut job_bindings);
        }
    }
    let mut generated = vec![];
    let mut resource_rows = vec![];
    let mut referenced_patterns = vec![];
    let mut row_test_ids = HashSet::new();
    for (name, ast) in processed_flows {
        let classic = is_classic(name);
        let mut rendered = render_flow_sheets(
            ast,
            output_dir,
            model,
            name,
            !classic,
            blank_unnamed_tname,
            (!classic).then_some(&effective_wait_flags),
            (!classic).then_some(job_bindings.as_slice()),
            options,
        )?;
        model = rendered.model;
        generated.append(&mut rendered.files);
        resource_rows.append(&mut rendered.resource_rows);
        referenced_patterns.append(&mut rendered.patterns);
        if !classic {
            row_test_ids.extend(rendered.row_test_ids);
        }
    }
    for (name, _) in processed_flows {
        if is_classic(name) {
            continue;
        }
        let unrun = model
            .get_flow(Some(name))
            .map(|flow| flow.tests.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !row_test_ids.contains(id))
            .collect::<Vec<_>>();
        if unrun.is_empty() {
            continue;
        }
        let generator = FlowGenerator::with_context(
            model,
            true,
            blank_unnamed_tname,
            vec![],
            Some(effective_wait_flags.clone()),
        );
        let instance_path = output_dir.join(format!("{}_instances.txt", name));
        generator.write_instance_sheet(&instance_path, unrun, &effective_wait_flags)?;
        generated.push(instance_path);
        model = generator.model;
    }
    Ok((model, generated, resource_rows, referenced_patterns))
}

/// Render a flow as a Basic flow table when `basic`, else as a classic flow table, of the
/// version of `Config::ultraflex_classic_flow_table_version`, and its test instance sheet.
#[cfg(test)]
fn render_flow_as(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
    basic: bool,
    blank_unnamed_tname: bool,
    effective_wait_flags: Option<&HashMap<usize, Vec<String>>>,
    job_bindings: Option<&[JobSheetBinding]>,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    let rendered = render_flow_sheets(
        ast,
        output_dir,
        model,
        flow_name,
        basic,
        blank_unnamed_tname,
        effective_wait_flags,
        job_bindings,
        &SheetOptions::default(),
    )?;
    Ok((
        rendered.model,
        rendered.files,
        rendered.resource_rows,
        rendered.patterns,
    ))
}

/// Render a flow as `render_flow_as` does, returning its rendering
fn render_flow_sheets(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
    basic: bool,
    blank_unnamed_tname: bool,
    effective_wait_flags: Option<&HashMap<usize, Vec<String>>>,
    job_bindings: Option<&[JobSheetBinding]>,
    options: &SheetOptions,
) -> Result<RenderedFlow> {
    let bindings = match job_bindings {
        Some(bindings) => bindings.to_vec(),
        None => {
            let mut collected = vec![];
            collect_job_bindings(ast, &mut collected);
            collected
        }
    };
    let collected_wait_flags = if basic && effective_wait_flags.is_none() {
        let mut collected = HashMap::new();
        collect_wait_flags(ast, &mut collected);
        Some(collected)
    } else {
        effective_wait_flags.cloned()
    };
    let mut generator = FlowGenerator::with_context(
        model,
        basic,
        blank_unnamed_tname,
        bindings,
        collected_wait_flags,
    );
    ast.process(&mut generator)?;

    let flow_path = output_dir.join(format!("{}_flow.txt", flow_name));
    let mut files = vec![flow_path.clone()];
    if basic {
        // Its test instances are on its flow lines
        let header = basic_flow_header();
        let header: Vec<&str> = header.iter().map(String::as_str).collect();
        let wait_flags = effective_wait_flags.unwrap_or(&generator.wait_flags);
        write_sheet(&flow_path, &header, &generator.basic_rows(wait_flags)?)?;
    } else {
        match options.classic_version {
            ClassicFlowTableVersion::V3_0 => {
                let header = classic_v3_flow_header();
                let header: Vec<&str> = header.iter().map(String::as_str).collect();
                write_sheet(&flow_path, &header, &generator.classic_v3_rows())?;
            }
            ClassicFlowTableVersion::V2_2 => {
                write_sheet(&flow_path, &FLOW_HEADER, &generator.classic_rows())?;
            }
        }
        let instance_path = output_dir.join(format!("{}_instances.txt", flow_name));
        let has_tests = generator
            .model
            .get_flow(Some(flow_name))
            .map_or(false, |flow| !flow.tests.is_empty());
        if has_tests || !options.omit_empty_sheets {
            generator.write_instances(&instance_path, flow_name)?;
            files.push(instance_path);
        }
    }

    let patset_path = output_dir.join(format!("{}_patsets.txt", flow_name));
    if generator.write_patsets(&patset_path, options.omit_empty_sheets)? {
        files.push(patset_path);
    }
    let patgroups_path = output_dir.join(format!("{}_patgroups.txt", flow_name));
    if generator.write_patgroups(&patgroups_path)? {
        files.push(patgroups_path);
    }
    let patsubrs_path = output_dir.join(format!("{}_patsubrs.txt", flow_name));
    if generator.write_patsubrs(&patsubrs_path)? {
        files.push(patsubrs_path);
    }

    let patterns = generator
        .patsets
        .values()
        .flat_map(|group| group.patterns.iter())
        .map(|pattern| {
            Path::new(&pattern.path)
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or(&pattern.path)
                .to_string()
        })
        .collect();
    let row_test_ids = generator.row_test_ids();
    Ok(RenderedFlow {
        model: generator.model,
        files,
        resource_rows: generator.resources_rows,
        patterns,
        row_test_ids,
    })
}

/// Omit the Job List's references to the given flow sheets, which weren't written, e.g.
/// `<flow>_instances` of a Basic flow that runs all of its tests, while keeping references to
/// other sheets, e.g. external test instance sheets
fn reconcile_job_sheets(resource_rows: &mut [ResourceRow], omitted_sheets: &HashSet<String>) {
    if omitted_sheets.is_empty() {
        return;
    }
    for row in resource_rows {
        if row.kind != IGXLResourceKind::Jobs {
            continue;
        }
        for column in ["instances", "patsets"] {
            if let Some(sheets) = row.values.get_mut(column) {
                let kept: Vec<String> = sheets
                    .iter()
                    .flat_map(|entry| entry.split(','))
                    .map(str::trim)
                    .filter(|sheet| {
                        if sheet.is_empty() {
                            return false;
                        }
                        let base = sheet
                            .strip_suffix(".txt")
                            .or_else(|| sheet.strip_suffix(".TXT"))
                            .unwrap_or(sheet);
                        !omitted_sheets.contains(base)
                    })
                    .map(str::to_string)
                    .collect();
                *sheets = kept;
            }
        }
    }
}

fn write_sheet(path: &Path, header: &[&str], rows: &[String]) -> Result<()> {
    let mut file = std::fs::File::create(path)?;
    for line in header {
        writeln!(file, "{}", line)?;
    }
    for row in rows {
        writeln!(file, "{}", row)?;
    }
    Ok(())
}

#[cfg(test)]
fn normalize_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests;
