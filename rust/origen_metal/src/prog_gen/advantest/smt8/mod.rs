pub(crate) mod processors;

use crate::ast::{Node, Processor, Return, AST};
use crate::prog_gen::config::ConfigSnapshot;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::visualization::{build_flow_visualization_files, safe_visualization_stem};
use crate::prog_gen::{process_flow_with_config, Model, PGM};
use crate::utils::file::{
    acquire_destination_locks, anchor_output_dir, dedup_last_write, preflight_destinations,
    remap_anchored_path, write_files_ordered, write_files_parallel,
};
use crate::{Error, Result, FLOW, PROG_GEN_CONFIG};
use indexmap::IndexMap;
use rayon::prelude::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Main entry point to render the current test program, paths to all files generated are returned
pub fn render(output_dir: &Path) -> Result<(Vec<PathBuf>, Model)> {
    let config = PROG_GEN_CONFIG.snapshot();
    let io_output_dir = anchor_output_dir(output_dir, None)?;
    let (files, model) = render_internal(output_dir, &io_output_dir, &config, false)?;
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current test program and returns `(path, sha256_hex)` pairs sorted by path.
pub fn render_with_digests(output_dir: &Path) -> Result<(Vec<(PathBuf, String)>, Model)> {
    let config = PROG_GEN_CONFIG.snapshot();
    let io_output_dir = anchor_output_dir(output_dir, None)?;
    let (files, model) = render_internal(output_dir, &io_output_dir, &config, true)?;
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
    io_output_dir: &Path,
    config: &ConfigSnapshot,
    compute_digests: bool,
) -> Result<(Vec<(PathBuf, Option<String>)>, Model)> {
    let io_output_dir = io_output_dir.to_path_buf();
    let testflow_dir = io_output_dir.join("flows");
    if !testflow_dir.exists() {
        std::fs::create_dir_all(&testflow_dir)?;
    }

    struct PendingFlowStage {
        viz_files: Vec<(PathBuf, Vec<u8>)>,
        prep_or_viz_error: Option<Error>,
        limits_file: Option<(PathBuf, Vec<u8>)>,
        flow_files: Vec<(PathBuf, Vec<u8>)>,
        traversal_error: Option<Error>,
        merge_error: Option<Error>,
    }

    struct PerFlowOutcome {
        model: Option<Model>,
        stage: PendingFlowStage,
    }

    let (flow_stages, model) = FLOW.with_all_flows(|flows| {
        if flows_are_independent(flows, config.flow_visualization_enabled) {
            let flow_entries: Vec<(&String, &AST<PGM>)> = flows.iter().collect();
            let per_flow_outcomes: Vec<PerFlowOutcome> = flow_entries
                .par_iter()
                .map(|(name, flow)| {
                    log_debug!("Preparing flow '{}' for V93k SMT8", name);
                    let (ast, m) = match process_flow_with_config(
                        flow,
                        Model::new(SupportedTester::V93KSMT8),
                        SupportedTester::V93KSMT8,
                        true,
                        config,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            return PerFlowOutcome {
                                model: None,
                                stage: PendingFlowStage {
                                    viz_files: vec![],
                                    prep_or_viz_error: Some(e),
                                    limits_file: None,
                                    flow_files: vec![],
                                    traversal_error: None,
                                    merge_error: None,
                                },
                            };
                        }
                    };
                    let mut viz_files = vec![];
                    if config.flow_visualization_enabled {
                        match build_flow_visualization_files(
                            name,
                            SupportedTester::V93KSMT8,
                            &ast,
                            &m,
                            &io_output_dir,
                        ) {
                            Ok(mut files) => viz_files.append(&mut files),
                            Err(e) => {
                                return PerFlowOutcome {
                                    model: None,
                                    stage: PendingFlowStage {
                                        viz_files,
                                        prep_or_viz_error: Some(e),
                                        limits_file: None,
                                        flow_files: vec![],
                                        traversal_error: None,
                                        merge_error: None,
                                    },
                                };
                            }
                        }
                    }
                    log_debug!("Rendering the main flow file '{}' for V93k SMT8", name);
                    match processors::flow_generator::render_to_buffers(
                        &ast,
                        &testflow_dir,
                        m,
                        config,
                        !compute_digests,
                    ) {
                        Ok(out) => PerFlowOutcome {
                            model: out.model,
                            stage: PendingFlowStage {
                                viz_files,
                                prep_or_viz_error: None,
                                limits_file: out.limits_file,
                                flow_files: out.flow_files,
                                traversal_error: out.traversal_error,
                                merge_error: None,
                            },
                        },
                        Err(e) => PerFlowOutcome {
                            model: None,
                            stage: PendingFlowStage {
                                viz_files,
                                prep_or_viz_error: None,
                                limits_file: None,
                                flow_files: vec![],
                                traversal_error: Some(e),
                                merge_error: None,
                            },
                        },
                    }
                })
                .collect();

            let mut merged_model = Model::new(SupportedTester::V93KSMT8);
            let mut stages = Vec::with_capacity(per_flow_outcomes.len());
            for mut outcome in per_flow_outcomes {
                if outcome.stage.prep_or_viz_error.is_some()
                    || outcome.stage.traversal_error.is_some()
                {
                    if compute_digests {
                        let err = outcome
                            .stage
                            .prep_or_viz_error
                            .or(outcome.stage.traversal_error)
                            .expect("error present");
                        return Err(err);
                    }
                    stages.push(outcome.stage);
                    break;
                }
                if let Some(flow_model) = outcome.model {
                    if let Err(err) = merged_model.merge(flow_model) {
                        if compute_digests {
                            return Err(err);
                        }
                        outcome.stage.merge_error = Some(err);
                        stages.push(outcome.stage);
                        break;
                    }
                }
                stages.push(outcome.stage);
            }
            return Ok((stages, merged_model));
        }

        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut stages = vec![];

        for (name, flow) in flows {
            log_debug!("Preparing flow '{}' for V93k SMT8", name);
            let (ast, m) = match process_flow_with_config(
                flow,
                model,
                SupportedTester::V93KSMT8,
                true,
                config,
            ) {
                Ok(v) => v,
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::V93KSMT8);
                    stages.push(PendingFlowStage {
                        viz_files: vec![],
                        prep_or_viz_error: Some(err),
                        limits_file: None,
                        flow_files: vec![],
                        traversal_error: None,
                        merge_error: None,
                    });
                    break;
                }
            };
            let mut viz_files = vec![];
            if config.flow_visualization_enabled {
                match build_flow_visualization_files(
                    name,
                    SupportedTester::V93KSMT8,
                    &ast,
                    &m,
                    &io_output_dir,
                ) {
                    Ok(mut files) => viz_files.append(&mut files),
                    Err(err) => {
                        if compute_digests {
                            return Err(err);
                        }
                        model = m;
                        stages.push(PendingFlowStage {
                            viz_files,
                            prep_or_viz_error: Some(err),
                            limits_file: None,
                            flow_files: vec![],
                            traversal_error: None,
                            merge_error: None,
                        });
                        break;
                    }
                }
            }

            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            // Generate the flow and limits files
            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            log_debug!("Rendering the main flow file '{}' for V93k SMT8", name);
            match processors::flow_generator::render_to_buffers(
                &ast,
                &testflow_dir,
                m,
                config,
                !compute_digests,
            ) {
                Ok(out) => {
                    let had_error = out.traversal_error.is_some();
                    if had_error {
                        if compute_digests {
                            return Err(out.traversal_error.expect("error present"));
                        }
                        model = Model::new(SupportedTester::V93KSMT8);
                    } else {
                        model = out.model.expect("model present on ok");
                    }
                    stages.push(PendingFlowStage {
                        viz_files,
                        prep_or_viz_error: None,
                        limits_file: out.limits_file,
                        flow_files: out.flow_files,
                        traversal_error: out.traversal_error,
                        merge_error: None,
                    });
                    if had_error {
                        break;
                    }
                }
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::V93KSMT8);
                    stages.push(PendingFlowStage {
                        viz_files,
                        prep_or_viz_error: None,
                        limits_file: None,
                        flow_files: vec![],
                        traversal_error: Some(err),
                        merge_error: None,
                    });
                    break;
                }
            }
        }

        Ok((stages, model))
    })?;

    let lock_paths: Vec<&Path> = flow_stages
        .iter()
        .flat_map(|stage| {
            stage
                .viz_files
                .iter()
                .map(|(p, _)| p.as_path())
                .chain(stage.limits_file.iter().map(|(p, _)| p.as_path()))
                .chain(stage.flow_files.iter().map(|(p, _)| p.as_path()))
        })
        .collect();
    let _pub_guard = acquire_destination_locks(lock_paths)?;
    if compute_digests {
        // Preserve last-write-wins semantics for colliding flow/limits/visualization paths and
        // return sorted, unique `(path, sha256_hex)` pairs matching the final bytes on disk.
        let mut pending_files = vec![];
        for mut stage in flow_stages {
            pending_files.append(&mut stage.viz_files);
            if let Some(limits) = stage.limits_file {
                pending_files.push(limits);
            }
            pending_files.append(&mut stage.flow_files);
        }
        let pending_files = dedup_last_write(pending_files)?;
        preflight_destinations(pending_files.iter().map(|(p, _)| p.as_path()))?;
        let mut files: Vec<(PathBuf, Option<String>)> = write_files_parallel(pending_files, true)?
            .into_iter()
            .map(|(p, d)| (remap_anchored_path(p, &io_output_dir, output_dir), d))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((files, model))
    } else {
        // Legacy path-only API: preserve original emission order, multiplicity, and the 4-stage
        // per-flow lifecycle (open limits -> traverse -> flush queued flow files -> flush limits
        // last) while keeping parallel AST processing and formatting.
        let mut paths = vec![];
        for stage in flow_stages {
            paths.extend(write_files_ordered(stage.viz_files)?);
            if let Some(err) = stage.prep_or_viz_error {
                return Err(err);
            }
            paths.extend(processors::flow_generator::publish_flow_stage_ordered(
                stage.limits_file,
                stage.flow_files,
                stage.traversal_error,
            )?);
            if let Some(err) = stage.merge_error {
                return Err(err);
            }
        }
        Ok((
            paths
                .into_iter()
                .map(|p| (remap_anchored_path(p, &io_output_dir, output_dir), None))
                .collect(),
            model,
        ))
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
    use crate::prog_gen::{FlowID, GroupType, FLOW_TEST_LOCK};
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

    fn setup_valid_then_invalid_flows() -> Result<()> {
        FLOW.reset();
        // Flow 1: valid
        FLOW.start("valid")?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_valid".to_string(),
            FlowID::from_str("t_valid"),
            None,
            None,
            Some(10),
            None,
        )?;
        FLOW.end()?;

        // Flow 2: invalid (duplicate ID)
        FLOW.start("invalid")?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_dup_1".to_string(),
            FlowID::from_str("dup_id"),
            None,
            None,
            Some(20),
            None,
        )?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_dup_2".to_string(),
            FlowID::from_str("dup_id"),
            None,
            None,
            Some(30),
            None,
        )?;
        FLOW.end()?;
        Ok(())
    }

    #[test]
    fn path_only_render_preserves_earlier_flow_output_and_write_error_precedence() -> Result<()> {
        let _guard = FLOW_TEST_LOCK.lock();

        // (a) Valid flow 1 + invalid flow 2: SMT8 path-only writes flow 1 before returning flow 2's error.
        setup_valid_then_invalid_flows()?;
        let dir_smt8 = tempdir()?;
        let err = render(dir_smt8.path()).unwrap_err().to_string();
        assert!(err.contains("dup_id"), "unexpected error: {}", err);
        assert!(
            dir_smt8.path().join("flows").join("VALID.flow").is_file(),
            "expected earlier valid SMT8 flow output to be written"
        );

        // (b) Blocked flow 1 write + invalid flow 2: flow 1's write error wins over flow 2's validation error.
        let dir_smt8_blocked = tempdir()?;
        std::fs::create_dir_all(dir_smt8_blocked.path().join("flows").join("VALID.flow"))?;
        let err_blocked = render(dir_smt8_blocked.path()).unwrap_err().to_string();
        assert!(
            err_blocked.contains("Failed to write file"),
            "expected flow 1 write error to precede flow 2 validation error, got: {}",
            err_blocked
        );

        // Same checks for SMT7 path-only API
        let dir_smt7 = tempdir()?;
        let err_smt7 = crate::prog_gen::advantest::smt7::render(dir_smt7.path())
            .unwrap_err()
            .to_string();
        assert!(
            err_smt7.contains("dup_id"),
            "unexpected error: {}",
            err_smt7
        );
        assert!(
            dir_smt7.path().join("testflow").join("valid.tf").is_file(),
            "expected earlier valid SMT7 flow output to be written"
        );

        let dir_smt7_blocked = tempdir()?;
        std::fs::create_dir_all(dir_smt7_blocked.path().join("testflow").join("valid.tf"))?;
        let err_smt7_blocked = crate::prog_gen::advantest::smt7::render(dir_smt7_blocked.path())
            .unwrap_err()
            .to_string();
        assert!(
            err_smt7_blocked.contains("Failed to write file"),
            "expected SMT7 flow 1 write error, got: {}",
            err_smt7_blocked
        );

        // Same checks for UltraFLEX path-only API
        let dir_uflex = tempdir()?;
        let err_uflex = crate::prog_gen::teradyne::ultraflex::render(dir_uflex.path())
            .unwrap_err()
            .to_string();
        assert!(
            err_uflex.contains("dup_id"),
            "unexpected error: {}",
            err_uflex
        );
        assert!(
            dir_uflex.path().join("valid_flow.txt").is_file(),
            "expected earlier valid UltraFLEX flow output to be written"
        );

        let dir_uflex_blocked = tempdir()?;
        std::fs::create_dir_all(dir_uflex_blocked.path().join("valid_flow.txt"))?;
        let err_uflex_blocked =
            crate::prog_gen::teradyne::ultraflex::render(dir_uflex_blocked.path())
                .unwrap_err()
                .to_string();
        assert!(
            err_uflex_blocked.contains("Failed to write file"),
            "expected UltraFLEX flow 1 write error, got: {}",
            err_uflex_blocked
        );

        FLOW.reset();
        Ok(())
    }

    #[test]
    fn render_with_base_anchors_relative_output_dir_and_preserves_spelling() -> Result<()> {
        let _guard = FLOW_TEST_LOCK.lock();
        FLOW.reset();
        FLOW.start("valid")?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_valid".to_string(),
            FlowID::from_str("t_valid"),
            None,
            None,
            Some(10),
            None,
        )?;
        FLOW.end()?;

        let dir = tempdir()?;
        let base_a = dir.path().join("a");
        std::fs::create_dir_all(&base_a)?;
        let rel_out = Path::new("rel_out");
        let config = PROG_GEN_CONFIG.snapshot();

        let (plain_paths, _) = crate::prog_gen::render_program_with_config_and_base(
            SupportedTester::V93KSMT8,
            rel_out,
            Some(&base_a),
            &config,
        )?;
        assert!(plain_paths.iter().all(|p| p.starts_with(rel_out)));
        assert!(base_a
            .join("rel_out")
            .join("flows")
            .join("VALID.flow")
            .is_file());

        let (digest_pairs, _) = crate::prog_gen::render_program_with_digests_and_config_and_base(
            SupportedTester::V93KSMT8,
            Path::new("rel_out_dig"),
            Some(&base_a),
            &config,
        )?;
        assert!(digest_pairs
            .iter()
            .all(|(p, _)| p.starts_with(Path::new("rel_out_dig"))));
        for (rel_p, digest) in &digest_pairs {
            let disk_bytes = std::fs::read(base_a.join(rel_p))?;
            assert_eq!(sha256_hex(&disk_bytes), *digest);
        }

        FLOW.reset();
        Ok(())
    }

    #[test]
    fn path_only_render_preserves_same_flow_subflow_and_limits_order_and_error_precedence(
    ) -> Result<()> {
        let _guard = FLOW_TEST_LOCK.lock();
        FLOW.reset();
        FLOW.start("main")?;
        let sub_ref = crate::prog_gen::flow_api::start_sub_flow("early", None, None)?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_early".to_string(),
            FlowID::from_str("t_early"),
            None,
            None,
            Some(10),
            None,
        )?;
        crate::prog_gen::flow_api::end_block(sub_ref)?;
        // Loop without an iteration count triggers an AST traversal error in SMT8 flow_generator.
        let loop_ref = crate::prog_gen::flow_api::start_loop(None, None, false, 1, None)?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_after".to_string(),
            FlowID::from_str("t_after"),
            None,
            None,
            Some(20),
            None,
        )?;
        crate::prog_gen::flow_api::end_block(loop_ref)?;
        FLOW.end()?;

        // (a) Valid `early` sub-flow followed by an invalid loop: EARLY.flow and limits CSV must
        // both be written before the loop error is returned.
        let dir_a = tempdir()?;
        let err_a = render(dir_a.path()).unwrap_err().to_string();
        assert!(
            err_a.contains("only supports loops with an iteration count"),
            "unexpected error: {}",
            err_a
        );
        let early_flow = dir_a.path().join("flows").join("main").join("EARLY.flow");
        let limits_csv = dir_a.path().join("limits").join("Main.MAIN_Tests.csv");
        assert!(
            early_flow.is_file(),
            "expected completed sub-flow {} to be written before loop error",
            early_flow.display()
        );
        assert!(
            limits_csv.is_file(),
            "expected limits file {} to be written before loop error",
            limits_csv.display()
        );
        let limits_text = std::fs::read_to_string(&limits_csv)?;
        assert!(
            limits_text.contains("t_early"),
            "expected early sub-flow test in limits file, got:\n{}",
            limits_text
        );

        // (b) Limits destination is an existing directory before the invalid loop: the earlier
        // limits I/O error must be returned rather than the later loop traversal error, and the
        // sub-flow must not be written after the failed limits open.
        let dir_b = tempdir()?;
        std::fs::create_dir_all(dir_b.path().join("limits").join("Main.MAIN_Tests.csv"))?;
        let err_b = render(dir_b.path()).unwrap_err().to_string();
        assert!(
            err_b.contains("Failed to write file") && err_b.contains("Main.MAIN_Tests.csv"),
            "expected earlier limits I/O error to take precedence over loop error, got: {}",
            err_b
        );
        assert!(
            !dir_b
                .path()
                .join("flows")
                .join("main")
                .join("EARLY.flow")
                .exists(),
            "sub-flow should not be written after limits file fails"
        );

        // (c) Queued flow-write failure (existing directory at flows/main/EARLY.flow) followed by
        // a traversal error (loop without iteration count): the traversal error must win over the
        // queued flow-write error.
        let dir_c = tempdir()?;
        std::fs::create_dir_all(dir_c.path().join("flows").join("main").join("EARLY.flow"))?;
        let err_c = render(dir_c.path()).unwrap_err().to_string();
        assert!(
            err_c.contains("only supports loops with an iteration count"),
            "expected traversal error to take precedence over queued flow-write error, got: {}",
            err_c
        );

        FLOW.reset();
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn path_only_render_flushes_limits_last_leaving_completed_flow_files_on_disk() -> Result<()> {
        let _guard = FLOW_TEST_LOCK.lock();
        FLOW.reset();
        FLOW.start("main")?;
        let sub_ref = crate::prog_gen::flow_api::start_sub_flow("early", None, None)?;
        crate::prog_gen::flow_api::execute_test_str(
            "t_early".to_string(),
            FlowID::from_str("t_early"),
            None,
            None,
            Some(10),
            None,
        )?;
        crate::prog_gen::flow_api::end_block(sub_ref)?;
        FLOW.end()?;

        let dir = tempdir()?;
        let limits_dir = dir.path().join("limits");
        std::fs::create_dir_all(&limits_dir)?;
        std::os::unix::fs::symlink("/dev/full", limits_dir.join("Main.MAIN_Tests.csv"))?;

        let err = render(dir.path()).unwrap_err().to_string();
        assert!(
            err.contains("Failed to write file") && err.contains("Main.MAIN_Tests.csv"),
            "expected delayed limits flush I/O error, got: {}",
            err
        );
        let early_flow = dir.path().join("flows").join("main").join("EARLY.flow");
        assert!(
            early_flow.is_file(),
            "expected completed sub-flow {} to remain on disk when limits flush fails",
            early_flow.display()
        );

        FLOW.reset();
        Ok(())
    }
}
