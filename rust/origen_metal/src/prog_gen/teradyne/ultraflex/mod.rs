mod flow;
mod instances;
mod patterns;
mod resources;

use crate::ast::Node;
use crate::prog_gen::visualization::build_flow_visualization_files;
use crate::prog_gen::{process_flow, Model, SupportedTester, PGM};
use crate::utils::file::{write_files_parallel, HashingWriter};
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

/// Render the current program as UltraFLEX IG-XL text worksheets.
///
/// Flow, Test Instances and Pattern Sets are emitted as independent importable
/// sheets.  This deliberately uses the tester-neutral PGM AST rather than
/// exposing a second UltraFLEX-specific flow API.
pub fn render(output_dir: &Path) -> Result<(Vec<PathBuf>, Model)> {
    let (files, model) = render_internal(
        output_dir,
        PROG_GEN_CONFIG.flow_visualization_enabled(),
        false,
    )?;
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current program as UltraFLEX IG-XL worksheets and returns `(path, sha256_hex)`
/// pairs sorted by path.
pub fn render_with_digests(output_dir: &Path) -> Result<(Vec<(PathBuf, String)>, Model)> {
    let (files, model) = render_internal(
        output_dir,
        PROG_GEN_CONFIG.flow_visualization_enabled(),
        true,
    )?;
    Ok((
        files
            .into_iter()
            .map(|(p, d)| (p, d.expect("digest computed when requested")))
            .collect(),
        model,
    ))
}

pub(crate) fn render_internal(
    output_dir: &Path,
    flow_visualization: bool,
    compute_digests: bool,
) -> Result<(Vec<(PathBuf, Option<String>)>, Model)> {
    std::fs::create_dir_all(output_dir)?;
    let mut generated: Vec<(PathBuf, Option<String>)> = vec![];
    let mut resource_rows = vec![];
    let mut referenced_patterns = vec![];
    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        for (name, flow) in flows {
            let (ast, next_model) = process_flow(flow, model, SupportedTester::ULTRAFLEX, true)?;
            if flow_visualization {
                let viz_items = build_flow_visualization_files(
                    name,
                    SupportedTester::ULTRAFLEX,
                    &ast,
                    &next_model,
                    output_dir,
                )?;
                generated.append(&mut write_files_parallel(viz_items, compute_digests)?);
            }
            let (next_model, mut files, mut rows, mut patterns) =
                render_flow_with_digests(&ast, output_dir, next_model, name, compute_digests)?;
            model = next_model;
            generated.append(&mut files);
            resource_rows.append(&mut rows);
            referenced_patterns.append(&mut patterns);
        }
        Ok(model)
    })?;
    for (path, digest) in ResourceGenerator::new(resource_rows).render_with_digests(output_dir)? {
        generated.push((path, if compute_digests { Some(digest) } else { None }));
    }
    if let Some((path, digest)) = write_referenced_list(output_dir, referenced_patterns)? {
        generated.push((path, if compute_digests { Some(digest) } else { None }));
    }
    generated.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((generated, model))
}

#[cfg(test)]
fn render_flow(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
) -> Result<(Model, Vec<PathBuf>, Vec<ResourceRow>, Vec<String>)> {
    let (model, files, rows, patterns) =
        render_flow_with_digests(ast, output_dir, model, flow_name, false)?;
    Ok((
        model,
        files.into_iter().map(|(path, _)| path).collect(),
        rows,
        patterns,
    ))
}

fn render_flow_with_digests(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
    compute_digests: bool,
) -> Result<(
    Model,
    Vec<(PathBuf, Option<String>)>,
    Vec<ResourceRow>,
    Vec<String>,
)> {
    let mut generator = FlowGenerator::new(model);
    ast.process(&mut generator)?;

    let wrap = |digest: String| if compute_digests { Some(digest) } else { None };

    let flow_path = output_dir.join(format!("{}_flow.txt", flow_name));
    let flow_digest = write_sheet(&flow_path, &FLOW_HEADER, &generator.rows)?;

    let instance_path = output_dir.join(format!("{}_instances.txt", flow_name));
    let instance_digest = generator.write_instances(&instance_path, flow_name)?;

    let patset_path = output_dir.join(format!("{}_patsets.txt", flow_name));
    let patset_digest = generator.write_patsets(&patset_path)?;

    let mut files = vec![
        (flow_path, wrap(flow_digest)),
        (instance_path, wrap(instance_digest)),
        (patset_path, wrap(patset_digest)),
    ];
    let patgroups_path = output_dir.join(format!("{}_patgroups.txt", flow_name));
    if let Some(digest) = generator.write_patgroups(&patgroups_path)? {
        files.push((patgroups_path, wrap(digest)));
    }
    let patsubrs_path = output_dir.join(format!("{}_patsubrs.txt", flow_name));
    if let Some(digest) = generator.write_patsubrs(&patsubrs_path)? {
        files.push((patsubrs_path, wrap(digest)));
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

fn write_sheet(path: &Path, header: &[&str], rows: &[String]) -> Result<String> {
    let mut file = HashingWriter::new(std::fs::File::create(path)?);
    for line in header {
        writeln!(file, "{}", line)?;
    }
    for row in rows {
        writeln!(file, "{}", row)?;
    }
    Ok(file.finish()?)
}

#[cfg(test)]
fn normalize_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests;
