pub(crate) mod processors;

use crate::ast::{Node, Processor, Return, AST};
use crate::prog_gen::config::ConfigSnapshot;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::visualization::{build_flow_visualization_files, safe_visualization_stem};
use crate::prog_gen::{process_flow_with_config, Model, PGM};
use crate::utils::file::{
    acquire_destination_locks, dedup_last_write, preflight_destinations, write_files_ordered,
    write_files_parallel,
};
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

    let _pub_guard = acquire_destination_locks(pending_files.iter().map(|(p, _)| p.as_path()))?;
    if compute_digests {
        // Preserve last-write-wins semantics for colliding flow/limits/visualization paths and
        // return sorted, unique `(path, sha256_hex)` pairs matching the final bytes on disk.
        let pending_files = dedup_last_write(pending_files)?;
        preflight_destinations(pending_files.iter().map(|(p, _)| p.as_path()))?;
        let mut files = write_files_parallel(pending_files, true)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((files, model))
    } else {
        // Legacy path-only API: preserve original emission order, multiplicity, and fail-fast
        // ordered write-failure semantics while keeping parallel AST processing and formatting.
        let paths = write_files_ordered(pending_files)?;
        Ok((paths.into_iter().map(|p| (p, None)).collect(), model))
    }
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
    use parking_lot::Mutex;
    use tempfile::tempdir;

    static FLOW_TEST_LOCK: Mutex<()> = Mutex::new(());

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
        let _guard = FLOW_TEST_LOCK.lock();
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

    #[test]
    fn path_only_render_preserves_legacy_order_and_multiplicity() -> Result<()> {
        let _guard = FLOW_TEST_LOCK.lock();
        FLOW.reset();
        for flow_name in ["zeta", "alpha"] {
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

        let dir_plain = tempdir()?;
        let (plain_paths, _) = render(dir_plain.path())?;
        let rel_plain: Vec<String> = plain_paths
            .iter()
            .map(|p| {
                p.strip_prefix(dir_plain.path())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            rel_plain,
            vec![
                "limits/Main.ZETA_Tests.csv",
                "flows/zeta/ZETA_SUB.flow",
                "flows/ZETA.flow",
                "limits/Main.ALPHA_Tests.csv",
                "flows/alpha/ALPHA_SUB.flow",
                "flows/ALPHA.flow",
            ]
        );

        // Colliding top-level flows preserve multiplicity on path-only API and deduplicate on digest API.
        FLOW.reset();
        for (flow_name, test_name) in [("main", "t_lower"), ("MAIN", "t_upper")] {
            FLOW.start(flow_name)?;
            crate::prog_gen::flow_api::execute_test_str(
                test_name.to_string(),
                FlowID::from_str(test_name),
                None,
                None,
                Some(10),
                None,
            )?;
            FLOW.end()?;
        }
        let dir_col_plain = tempdir()?;
        let (col_plain, _) = render(dir_col_plain.path())?;
        let dir_col_dig = tempdir()?;
        let (col_dig, _) = render_with_digests(dir_col_dig.path())?;
        FLOW.reset();

        assert_eq!(col_plain.len(), 4);
        assert_eq!(col_dig.len(), 2);
        assert_eq!(
            col_plain
                .iter()
                .filter(|p| p.ends_with("MAIN.flow"))
                .count(),
            2
        );
        for (path, digest) in &col_dig {
            assert_eq!(sha256_hex(&std::fs::read(path)?), *digest);
        }
        Ok(())
    }
}
