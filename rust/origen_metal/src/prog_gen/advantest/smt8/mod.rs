pub(crate) mod processors;

use crate::ast::{Node, Processor, Return, AST};
use crate::prog_gen::config::ConfigSnapshot;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::visualization::{build_flow_visualization_files, safe_visualization_stem};
use crate::prog_gen::{process_flow_with_config, Model, PGM};
use crate::utils::file::{dedup_last_write, preflight_destinations, write_files_parallel};
use crate::{Result, FLOW, PROG_GEN_CONFIG};
use indexmap::IndexMap;
use rayon::prelude::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Main entry point to render the current test program, paths to all files generated are returned
pub fn render(output_dir: &Path) -> Result<(Vec<PathBuf>, Model)> {
    let config = PROG_GEN_CONFIG.snapshot();
    let (files, model) = render_internal(output_dir, &config, false)?;
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current test program and returns `(path, sha256_hex)` pairs sorted by path.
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
    let testflow_dir = output_dir.join("flows");
    if !testflow_dir.exists() {
        std::fs::create_dir_all(&testflow_dir)?;
    }

    let (pending_files, model) = FLOW.with_all_flows(|flows| {
        if flows_are_independent(flows, config.flow_visualization_enabled) {
            let flow_entries: Vec<(&String, &AST<PGM>)> = flows.iter().collect();
            let per_flow_outcomes: Vec<Result<(Model, Vec<(PathBuf, Vec<u8>)>)>> = flow_entries
                .par_iter()
                .map(|(name, flow)| {
                    log_debug!("Preparing flow '{}' for V93k SMT8", name);
                    let (ast, m) = process_flow_with_config(
                        flow,
                        Model::new(SupportedTester::V93KSMT8),
                        SupportedTester::V93KSMT8,
                        true,
                        config,
                    )?;
                    let mut flow_files = vec![];
                    if config.flow_visualization_enabled {
                        flow_files.append(&mut build_flow_visualization_files(
                            name,
                            SupportedTester::V93KSMT8,
                            &ast,
                            &m,
                            output_dir,
                        )?);
                    }
                    log_debug!("Rendering the main flow file '{}' for V93k SMT8", name);
                    let (m, mut new_files) = processors::flow_generator::render_to_buffers(
                        &ast,
                        &testflow_dir,
                        m,
                        config,
                    )?;
                    flow_files.append(&mut new_files);
                    Ok((m, flow_files))
                })
                .collect();

            let mut merged_model = Model::new(SupportedTester::V93KSMT8);
            let mut all_files = vec![];
            for outcome in per_flow_outcomes {
                let (flow_model, mut flow_files) = outcome?;
                merged_model.merge(flow_model)?;
                all_files.append(&mut flow_files);
            }
            return Ok((all_files, merged_model));
        }

        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut pending = vec![];

        for (name, flow) in flows {
            log_debug!("Preparing flow '{}' for V93k SMT8", name);
            let (ast, m) =
                process_flow_with_config(flow, model, SupportedTester::V93KSMT8, true, config)?;
            if config.flow_visualization_enabled {
                pending.append(&mut build_flow_visualization_files(
                    name,
                    SupportedTester::V93KSMT8,
                    &ast,
                    &m,
                    output_dir,
                )?);
            }

            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            // Generate the flow and limits files
            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            log_debug!("Rendering the main flow file '{}' for V93k SMT8", name);
            let (m, mut new_files) =
                processors::flow_generator::render_to_buffers(&ast, &testflow_dir, m, config)?;
            model = m;
            pending.append(&mut new_files);
        }

        Ok((pending, model))
    })?;

    // Preserve legacy last-write-wins semantics for colliding flow/limits/visualization paths
    // (both across sibling groups and across colliding top-level flows) and preflight destinations
    // in emission order before launching parallel writes.
    let pending_files = dedup_last_write(pending_files)?;
    preflight_destinations(pending_files.iter().map(|(p, _)| p.as_path()))?;
    let mut files = write_files_parallel(pending_files, compute_digests)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, model))
}

#[derive(Default)]
struct FlowDependencyScan {
    defined_ids: HashSet<usize>,
    referenced_ids: HashSet<usize>,
    sets_resources_filename: bool,
}

impl Processor<PGM> for FlowDependencyScan {
    fn on_node(&mut self, node: &Node<PGM>) -> Result<Return<PGM>> {
        match &node.attrs {
            PGM::DefTest(id, _, _, _, _) | PGM::DefTestInv(id, _, _) => {
                self.defined_ids.insert(*id);
            }
            PGM::DefTestCollectionItem(id, parent_id, _, _, _) => {
                self.defined_ids.insert(*id);
                self.referenced_ids.insert(*parent_id);
            }
            PGM::AssignTestToInv(inv_id, test_id) => {
                self.referenced_ids.insert(*inv_id);
                self.referenced_ids.insert(*test_id);
            }
            PGM::DefSubTest(test_id, _, _, _, _)
            | PGM::SetAttr(test_id, _, _, _)
            | PGM::Test(test_id, _)
            | PGM::Cz(test_id, _, _)
            | PGM::IGXLSetWaitFlags(test_id, _) => {
                self.referenced_ids.insert(*test_id);
            }
            PGM::SetLimit(test_id, inv_id, _, _) => {
                if let Some(id) = test_id {
                    self.referenced_ids.insert(*id);
                }
                if let Some(id) = inv_id {
                    self.referenced_ids.insert(*id);
                }
            }
            PGM::ResourcesFilename(_, _) => {
                self.sets_resources_filename = true;
            }
            _ => {}
        }
        Ok(Return::ProcessChildren)
    }
}

/// Returns true when multiple top-level flows are completely self-contained and write to
/// disjoint top-level output paths, so they can be processed and rendered in parallel.
fn flows_are_independent(flows: &IndexMap<String, AST<PGM>>, flow_visualization: bool) -> bool {
    if flows.len() <= 1 {
        return false;
    }
    let mut seen_flow_names = HashSet::with_capacity(flows.len());
    let mut seen_limits_names = HashSet::with_capacity(flows.len());
    let mut seen_viz_stems = HashSet::with_capacity(flows.len());
    let mut seen_all_defined_ids = HashSet::new();

    for (name, flow) in flows {
        let normalized_flow = name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("_")
            .to_uppercase();
        if !seen_flow_names.insert(normalized_flow) {
            return false;
        }
        let normalized_limits = name.replace(' ', "_").to_uppercase();
        if !seen_limits_names.insert(normalized_limits) {
            return false;
        }
        if flow_visualization {
            let viz_stem = safe_visualization_stem(name).to_ascii_lowercase();
            if !seen_viz_stems.insert(viz_stem) {
                return false;
            }
        }
        let mut scan = FlowDependencyScan::default();
        if flow.with_node(|n| n.walk(&mut scan)).is_err() {
            return false;
        }
        if scan.sets_resources_filename {
            return false;
        }
        if !scan.referenced_ids.is_subset(&scan.defined_ids) {
            return false;
        }
        for id in scan.defined_ids {
            if !seen_all_defined_ids.insert(id) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prog_gen::{FlowID, GroupType};
    use crate::utils::file::sha256_hex;
    use tempfile::tempdir;

    #[test]
    fn flows_are_independent_detects_disjoint_and_colliding_flows() {
        let mut disjoint = IndexMap::new();
        for (name, id) in [("flow_a", 1), ("flow_b", 2)] {
            let mut ast = AST::new();
            ast.start(Node::new_with_children(
                PGM::Flow(name.to_string()),
                vec![
                    Node::new(PGM::DefTestInv(
                        id,
                        format!("t_{}", id),
                        SupportedTester::V93KSMT8,
                    )),
                    Node::new(PGM::Test(id, FlowID::from_str(&format!("t_{}", id)))),
                ],
            ));
            disjoint.insert(name.to_string(), ast);
        }
        assert!(flows_are_independent(&disjoint, false));
        assert!(flows_are_independent(&disjoint, true));

        // Cross-flow reference to ID 1 from flow_b disables parallel flow processing
        let mut cross_ref = IndexMap::new();
        let mut ast_a = AST::new();
        ast_a.start(Node::new_with_children(
            PGM::Flow("flow_a".to_string()),
            vec![Node::new(PGM::DefTestInv(
                1,
                "t_1".to_string(),
                SupportedTester::V93KSMT8,
            ))],
        ));
        let mut ast_b = AST::new();
        ast_b.start(Node::new_with_children(
            PGM::Flow("flow_b".to_string()),
            vec![Node::new(PGM::Test(1, FlowID::from_str("t_1")))],
        ));
        cross_ref.insert("flow_a".to_string(), ast_a);
        cross_ref.insert("flow_b".to_string(), ast_b);
        assert!(!flows_are_independent(&cross_ref, false));

        // Case-insensitive filename collision disables parallel flow processing
        let mut colliding = IndexMap::new();
        for name in ["main", "MAIN"] {
            let mut ast = AST::new();
            ast.start(Node::new(PGM::Flow(name.to_string())));
            colliding.insert(name.to_string(), ast);
        }
        assert!(!flows_are_independent(&colliding, false));
    }

    #[test]
    fn multi_flow_render_with_digests_is_deterministic_and_matches_disk() -> Result<()> {
        FLOW.reset();
        for flow_name in ["zeta", "alpha", "beta"] {
            FLOW.start(flow_name)?;
            let g = crate::prog_gen::flow_api::start_group(
                format!("{}_sub", flow_name),
                None,
                GroupType::Flow,
                Some(FlowID::from_str(&format!("{}_sub", flow_name))),
                None,
            )?;
            crate::prog_gen::flow_api::execute_test_str(
                format!("{}_t1", flow_name),
                FlowID::from_str(&format!("{}_t1", flow_name)),
                None,
                None,
                Some(10),
                None,
            )?;
            crate::prog_gen::flow_api::end_block(g)?;
            FLOW.end()?;
        }

        let dir = tempdir()?;
        let (files_with_digests, model) = render_with_digests(dir.path())?;
        FLOW.reset();

        assert_eq!(model.flows.len(), 3);
        let paths: Vec<PathBuf> = files_with_digests.iter().map(|(p, _)| p.clone()).collect();
        let mut sorted = paths.clone();
        sorted.sort();
        assert_eq!(paths, sorted);
        assert!(paths.iter().any(|p| p.ends_with("ALPHA.flow")));
        assert!(paths.iter().any(|p| p.ends_with("BETA.flow")));
        assert!(paths.iter().any(|p| p.ends_with("ZETA.flow")));
        for (path, digest) in &files_with_digests {
            let bytes = std::fs::read(path)?;
            assert_eq!(sha256_hex(&bytes), *digest);
        }
        Ok(())
    }
}
