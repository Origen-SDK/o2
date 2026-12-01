mod flow;
mod instances;
mod patterns;
mod resources;

use crate::ast::Node;
use crate::prog_gen::visualization::render_flow_visualization;
use crate::prog_gen::{process_flow, Model, SupportedTester, PGM};
use crate::{Result, FLOW, PROG_GEN_CONFIG};
use std::io::Write;
use std::path::{Path, PathBuf};

use flow::FlowGenerator;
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

/// The header of a Basic flow table, each line's titles by their field
fn basic_flow_header() -> Vec<String> {
    let mut columns: Vec<String> = [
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
    .iter()
    .map(|title| title.to_string())
    .collect();
    columns.extend((0..=129).map(|i| format!("Arg{}", i)));
    columns.push("Comment".to_string());
    columns.push(String::new());

    let line = |titles: &[(usize, &str)]| -> String {
        let mut fields = vec![String::new(); BASIC_FLOW_FIELDS];
        for (field, title) in titles {
            fields[*field] = title.to_string();
        }
        fields.join("\t")
    };
    vec![
        line(&[
            (
                0,
                "DTFlowtableBasicSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1",
            ),
            (1, "Flow Table (Basic)"),
        ]),
        line(&[(6, "Flow Domain:")]),
        line(&[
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
            (37, "Test Procedure"),
            (40, "DC Specs"),
            (42, "AC Specs"),
            (44, "Sheet Parameters"),
            (49, "Other Parameters"),
        ]),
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
    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        for (name, flow) in flows {
            let (ast, next_model) = process_flow(flow, model, SupportedTester::ULTRAFLEX, true)?;
            if PROG_GEN_CONFIG.flow_visualization_enabled() {
                generated.append(&mut render_flow_visualization(
                    name,
                    SupportedTester::ULTRAFLEX,
                    &ast,
                    &next_model,
                    output_dir,
                )?);
            }
            let (next_model, mut files, mut rows, mut patterns) =
                render_flow(&ast, output_dir, next_model, name)?;
            model = next_model;
            generated.append(&mut files);
            resource_rows.append(&mut rows);
            referenced_patterns.append(&mut patterns);
        }
        Ok(model)
    })?;
    generated.append(&mut ResourceGenerator::new(resource_rows).render(output_dir)?);
    if let Some(path) = write_referenced_list(output_dir, referenced_patterns)? {
        generated.push(path);
    }
    Ok((generated, model))
}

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
    )
}

/// As render_flow, as a Basic flow table when `basic`, else as a flow table and its test
/// instance sheet
fn render_flow_as(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
    basic: bool,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    let mut generator = FlowGenerator::new(model);
    ast.process(&mut generator)?;

    let flow_path = output_dir.join(format!("{}_flow.txt", flow_name));
    let mut files = vec![flow_path.clone()];
    if basic {
        // Its test instances are on its flow lines
        let header = basic_flow_header();
        let header: Vec<&str> = header.iter().map(String::as_str).collect();
        write_sheet(&flow_path, &header, &generator.basic_rows()?)?;
    } else {
        write_sheet(&flow_path, &FLOW_HEADER, &generator.classic_rows())?;
        let instance_path = output_dir.join(format!("{}_instances.txt", flow_name));
        generator.write_instances(&instance_path, flow_name)?;
        files.push(instance_path);
    }

    let patset_path = output_dir.join(format!("{}_patsets.txt", flow_name));
    generator.write_patsets(&patset_path)?;

    files.push(patset_path);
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
    Ok((generator.model, files, generator.resources_rows, patterns))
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
