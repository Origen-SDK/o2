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
use crate::utils::file::{dest_path_key, write_files_parallel, DestPathKey, HashingWriter};
use crate::{Result, FLOW, PROG_GEN_CONFIG};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flow::FlowGenerator;
use patterns::write_referenced_list;
use resources::{ResourceGenerator, ResourceRow};

lazy_static! {
    static ref OUTPUT_DIR_LOCKS: Mutex<HashMap<DestPathKey, Arc<Mutex<()>>>> =
        Mutex::new(HashMap::new());
}

fn lock_output_dir(output_dir: &Path) -> Result<Arc<Mutex<()>>> {
    let key = dest_path_key(output_dir)?;
    let mut locks = OUTPUT_DIR_LOCKS.lock();
    Ok(locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone())
}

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
    let (files, model) = render_internal(output_dir, &config, false)?;
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current program as UltraFLEX IG-XL worksheets and returns `(path, sha256_hex)`
/// pairs sorted by path.
pub fn render_with_digests(output_dir: &Path) -> Result<(Vec<(PathBuf, String)>, Model)> {
    let config = PROG_GEN_CONFIG.snapshot();
    let (files, model) = render_internal(output_dir, &config, true)?;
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
    config: &ConfigSnapshot,
    compute_digests: bool,
) -> Result<(Vec<(PathBuf, Option<String>)>, Model)> {
    std::fs::create_dir_all(output_dir)?;
    let dir_lock = lock_output_dir(output_dir)?;
    let _dir_guard = dir_lock.lock();

    let mut generated: Vec<(PathBuf, Option<String>)> = vec![];
    let mut resource_rows = vec![];
    let mut referenced_patterns = vec![];
    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        for (name, flow) in flows {
            let (ast, next_model) =
                process_flow_with_config(flow, model, SupportedTester::ULTRAFLEX, true, config)?;
            if config.flow_visualization_enabled {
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
    for (path, digest) in
        ResourceGenerator::new(resource_rows).render_with_digests(output_dir, compute_digests)?
    {
        generated.push((path, digest));
    }
    if let Some((path, digest)) =
        write_referenced_list(output_dir, referenced_patterns, compute_digests)?
    {
        generated.push((path, digest));
    }
    let mut last_index: HashMap<DestPathKey, usize> = HashMap::with_capacity(generated.len());
    let mut keys = Vec::with_capacity(generated.len());
    for (idx, (path, _)) in generated.iter().enumerate() {
        let key = dest_path_key(path)?;
        last_index.insert(key.clone(), idx);
        keys.push(key);
    }
    let mut generated: Vec<(PathBuf, Option<String>)> = generated
        .into_iter()
        .enumerate()
        .zip(keys.into_iter())
        .filter_map(|((idx, item), key)| (last_index.get(&key) == Some(&idx)).then_some(item))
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

    let flow_path = output_dir.join(format!("{}_flow.txt", flow_name));
    let flow_digest = write_sheet(&flow_path, &FLOW_HEADER, &generator.rows, compute_digests)?;

    let instance_path = output_dir.join(format!("{}_instances.txt", flow_name));
    let instance_digest = generator.write_instances(&instance_path, flow_name, compute_digests)?;

    let patset_path = output_dir.join(format!("{}_patsets.txt", flow_name));
    let patset_digest = generator.write_patsets(&patset_path, compute_digests)?;

    let mut files = vec![
        (flow_path, flow_digest),
        (instance_path, instance_digest),
        (patset_path, patset_digest),
    ];
    let patgroups_path = output_dir.join(format!("{}_patgroups.txt", flow_name));
    if let Some(digest) = generator.write_patgroups(&patgroups_path, compute_digests)? {
        files.push((patgroups_path, digest));
    }
    let patsubrs_path = output_dir.join(format!("{}_patsubrs.txt", flow_name));
    if let Some(digest) = generator.write_patsubrs(&patsubrs_path, compute_digests)? {
        files.push((patsubrs_path, digest));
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

fn write_sheet(
    path: &Path,
    header: &[&str],
    rows: &[String],
    compute_digests: bool,
) -> Result<Option<String>> {
    let mut file = HashingWriter::with_hashing(std::fs::File::create(path)?, compute_digests);
    for line in header {
        writeln!(file, "{}", line)?;
    }
    for row in rows {
        writeln!(file, "{}", row)?;
    }
    Ok(file.finish_optional()?)
}

#[cfg(test)]
fn normalize_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests;
