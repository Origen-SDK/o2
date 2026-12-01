mod flow;
mod instances;
mod patterns;
mod resources;

use crate::ast::Node;
use crate::prog_gen::config::ConfigSnapshot;
#[cfg(test)]
use crate::prog_gen::process_flow;
use crate::prog_gen::visualization::build_flow_visualization_files;
use crate::prog_gen::{process_flow_with_config, Model, SupportedTester, PGM};
use crate::utils::file::{
    acquire_destination_locks, dedup_last_write, dest_path_key, remap_anchored_path,
    write_files_ordered, write_files_parallel, DestPathKey, PathAnchorContext,
};
use crate::{Error, Result, FLOW, PROG_GEN_CONFIG};
use std::collections::HashMap;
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
    let config = PROG_GEN_CONFIG.snapshot();
    let anchor = PathAnchorContext::capture(output_dir, None)?;
    let (files, model) = render_internal(output_dir, &anchor, &config, false)?;
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current program as UltraFLEX IG-XL worksheets and returns `(path, sha256_hex)`
/// pairs sorted by path.
pub fn render_with_digests(output_dir: &Path) -> Result<(Vec<(PathBuf, String)>, Model)> {
    let config = PROG_GEN_CONFIG.snapshot();
    let anchor = PathAnchorContext::capture(output_dir, None)?;
    let (files, model) = render_internal(output_dir, &anchor, &config, true)?;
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
    anchor: &PathAnchorContext,
    config: &ConfigSnapshot,
    compute_digests: bool,
) -> Result<(Vec<(PathBuf, Option<String>)>, Model)> {
    let io_output_dir = anchor.io_output_dir().to_path_buf();
    if !compute_digests {
        std::fs::create_dir_all(&io_output_dir)?;
    }
    let mut pending_flow_files: Vec<(PathBuf, Vec<u8>)> = vec![];
    let mut resource_rows = vec![];
    let mut referenced_patterns = vec![];
    let mut first_error: Option<Error> = None;
    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        for (name, flow) in flows {
            let (ast, next_model) = match process_flow_with_config(
                flow,
                model,
                SupportedTester::ULTRAFLEX,
                true,
                config,
            ) {
                Ok(v) => v,
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::ULTRAFLEX);
                    first_error = Some(err);
                    break;
                }
            };
            if config.flow_visualization_enabled {
                match build_flow_visualization_files(
                    name,
                    SupportedTester::ULTRAFLEX,
                    &ast,
                    &next_model,
                    &io_output_dir,
                ) {
                    Ok(mut viz_files) => pending_flow_files.append(&mut viz_files),
                    Err(err) => {
                        if compute_digests {
                            return Err(err);
                        }
                        model = next_model;
                        first_error = Some(err);
                        break;
                    }
                }
            }
            match render_flow_to_buffers(&ast, &io_output_dir, next_model, name) {
                Ok((next_model, mut files, mut rows, mut patterns)) => {
                    model = next_model;
                    pending_flow_files.append(&mut files);
                    resource_rows.append(&mut rows);
                    referenced_patterns.append(&mut patterns);
                }
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::ULTRAFLEX);
                    first_error = Some(err);
                    break;
                }
            }
        }
        Ok(model)
    })?;

    let resource_generator = ResourceGenerator::new(resource_rows);
    let mut lock_paths: Vec<PathBuf> = pending_flow_files
        .iter()
        .map(|(path, _)| path.clone())
        .collect();
    let resolved_sheets = if first_error.is_none() {
        let resolved = resource_generator.resolve_sheets(anchor, output_dir)?;
        lock_paths.extend(resolved.iter().map(|sheet| sheet.io_path.clone()));
        if !referenced_patterns.is_empty() {
            lock_paths.push(io_output_dir.join("referenced.list"));
        }
        resolved
    } else {
        vec![]
    };
    let _pub_guard = acquire_destination_locks(lock_paths.iter().map(PathBuf::as_path))?;

    if compute_digests {
        std::fs::create_dir_all(&io_output_dir)?;
    }

    // Carry `(io_path, display_path, digest)` explicitly so explicitly absolute resource sheet
    // paths beneath a relative output root are never rewritten back to relative paths.
    let mut generated: Vec<(PathBuf, PathBuf, Option<String>)> = if compute_digests {
        let deduped = dedup_last_write(pending_flow_files)?;
        write_files_parallel(deduped, true)?
            .into_iter()
            .map(|(io_path, digest)| {
                let display_path = remap_anchored_path(io_path.clone(), &io_output_dir, output_dir);
                (io_path, display_path, digest)
            })
            .collect()
    } else {
        let paths = write_files_ordered(pending_flow_files)?;
        if let Some(err) = first_error {
            return Err(err);
        }
        paths
            .into_iter()
            .map(|io_path| {
                let display_path = remap_anchored_path(io_path.clone(), &io_output_dir, output_dir);
                (io_path, display_path, None)
            })
            .collect()
    };
    for (io_path, display_path, digest) in resource_generator.render_resolved_with_digests(
        &io_output_dir,
        &resolved_sheets,
        compute_digests,
    )? {
        generated.push((io_path, display_path, digest));
    }
    if let Some((path, digest)) =
        write_referenced_list(&io_output_dir, referenced_patterns, compute_digests)?
    {
        let display_path = remap_anchored_path(path.clone(), &io_output_dir, output_dir);
        generated.push((path, display_path, digest));
    }
    if !compute_digests {
        let generated = generated
            .into_iter()
            .map(|(_, display_path, digest)| (display_path, digest))
            .collect();
        return Ok((generated, model));
    }
    let mut last_index: HashMap<DestPathKey, usize> = HashMap::with_capacity(generated.len());
    let mut keys = Vec::with_capacity(generated.len());
    for (idx, (io_path, _, _)) in generated.iter().enumerate() {
        let key = dest_path_key(io_path)?;
        last_index.insert(key.clone(), idx);
        keys.push(key);
    }
    let mut generated: Vec<(PathBuf, Option<String>)> = generated
        .into_iter()
        .enumerate()
        .zip(keys.into_iter())
        .filter_map(|((idx, (_, display_path, digest)), key)| {
            (last_index.get(&key) == Some(&idx)).then_some((display_path, digest))
        })
        .collect();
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
    let (model, files, rows, patterns) = render_flow_to_buffers(ast, output_dir, model, flow_name)?;
    let paths = write_files_ordered(files)?;
    Ok((model, paths, rows, patterns))
}

fn render_flow_to_buffers(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    flow_name: &str,
) -> Result<(
    Model,
    Vec<(PathBuf, Vec<u8>)>,
    Vec<ResourceRow>,
    Vec<String>,
)> {
    let mut generator = FlowGenerator::new(model);
    ast.process(&mut generator)?;

    let flow_path = output_dir.join(format!("{}_flow.txt", flow_name));
    let flow_bytes = render_sheet_bytes(&FLOW_HEADER, &generator.rows)?;

    let instance_path = output_dir.join(format!("{}_instances.txt", flow_name));
    let instance_bytes = generator.render_instances_bytes(flow_name)?;

    let patset_path = output_dir.join(format!("{}_patsets.txt", flow_name));
    let patset_bytes = generator.render_patsets_bytes()?;

    let mut files = vec![
        (flow_path, flow_bytes),
        (instance_path, instance_bytes),
        (patset_path, patset_bytes),
    ];
    let patgroups_path = output_dir.join(format!("{}_patgroups.txt", flow_name));
    if let Some(bytes) = generator.render_patgroups_bytes()? {
        files.push((patgroups_path, bytes));
    }
    let patsubrs_path = output_dir.join(format!("{}_patsubrs.txt", flow_name));
    if let Some(bytes) = generator.render_patsubrs_bytes()? {
        files.push((patsubrs_path, bytes));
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

fn render_sheet_bytes(header: &[&str], rows: &[String]) -> Result<Vec<u8>> {
    let mut file: Vec<u8> = Vec::new();
    for line in header {
        writeln!(file, "{}", line)?;
    }
    for row in rows {
        writeln!(file, "{}", row)?;
    }
    Ok(file)
}

#[cfg(test)]
fn normalize_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests;
