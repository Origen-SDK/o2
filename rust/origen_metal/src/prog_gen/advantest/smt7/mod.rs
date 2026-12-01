pub(crate) mod processors;

use crate::prog_gen::config::ConfigSnapshot;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::visualization::build_flow_visualization_files;
use crate::prog_gen::{
    process_flow_with_config, Model, PatternReferenceType, PatternType, VariableType,
};
use crate::utils::file::{
    acquire_destination_locks, anchor_output_dir, dedup_last_write, remap_anchored_path,
    write_files_ordered, write_files_parallel,
};
use crate::{Error, Result, FLOW, PROG_GEN_CONFIG};
use std::io::Write;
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
    let mut pending_files: Vec<(PathBuf, Vec<u8>)> = vec![];
    let mut first_error: Option<Error> = None;

    let testflow_dir = io_output_dir.join("testflow");
    if !testflow_dir.exists() {
        std::fs::create_dir_all(&testflow_dir)?;
    }
    let testflow_setup_dir = testflow_dir.join("setup");
    if !testflow_setup_dir.exists() {
        std::fs::create_dir_all(&testflow_setup_dir)?;
    }
    let vectors_dir = io_output_dir.join("vectors");
    if !vectors_dir.exists() {
        std::fs::create_dir_all(&vectors_dir)?;
    }

    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::V93KSMT7);

        for (name, flow) in flows {
            log_debug!("Rendering flow '{}' for V93k SMT7", name);
            let (ast, m) = match process_flow_with_config(
                flow,
                model,
                SupportedTester::V93KSMT7,
                true,
                config,
            ) {
                Ok(v) => v,
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::V93KSMT7);
                    first_error = Some(err);
                    break;
                }
            };
            if config.flow_visualization_enabled {
                match build_flow_visualization_files(
                    name,
                    SupportedTester::V93KSMT7,
                    &ast,
                    &m,
                    &io_output_dir,
                ) {
                    Ok(mut viz_files) => pending_files.append(&mut viz_files),
                    Err(err) => {
                        if compute_digests {
                            return Err(err);
                        }
                        model = m;
                        first_error = Some(err);
                        break;
                    }
                }
            }

            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            // Generate the main flow file
            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            match processors::flow_generator::run_buffered(
                &ast,
                &testflow_dir,
                m,
                config.smt7.clone(),
            ) {
                Ok((m, mut new_files)) => {
                    model = m;
                    pending_files.append(&mut new_files);
                }
                Err(err) => {
                    if compute_digests {
                        return Err(err);
                    }
                    model = Model::new(SupportedTester::V93KSMT7);
                    first_error = Some(err);
                    break;
                }
            }
        }

        if first_error.is_some() {
            return Ok(model);
        }

        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        // Pattern master files (pmfl)
        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        for (name, pat_ids) in &model.pattern_collections {
            if !pat_ids.is_empty() {
                let pmfl = vectors_dir.join(&format!("{}.pmfl", name));
                let mut f: Vec<u8> = Vec::new();
                writeln!(&mut f, "hp93000,pattern_master_file,0.1")?;
                writeln!(&mut f, "")?;
                writeln!(&mut f, "path:")?;
                writeln!(&mut f, "../vectors")?;
                writeln!(&mut f, "")?;
                writeln!(&mut f, "files:")?;
                for p in model.patterns_from_ids(pat_ids, true, true) {
                    if p.reference_type != PatternReferenceType::Origen {
                        writeln!(&mut f, "{}.binl.gz", p.path)?;
                    }
                }
                writeln!(&mut f, "")?;
                pending_files.push((pmfl, f));
            }
        }

        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        // Pattern compiler files (aiv)
        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        for (name, pat_ids) in &model.pattern_collections {
            if !pat_ids.is_empty() {
                let aiv = io_output_dir.join(&format!("{}.aiv", name));
                let mut f: Vec<u8> = Vec::new();
                writeln!(&mut f, "AI_DIR_FILE")?;
                writeln!(&mut f, "tmp_dir                         ./tmp")?;
                writeln!(&mut f, "tmf_dir                         ./")?;
                writeln!(&mut f, "vbc_dir                         ./")?;
                writeln!(&mut f, "avc_dir                         ./AVC/")?;
                let dut_name = "";
                writeln!(&mut f, "pinconfig_file                  ./{}.cfg", dut_name)?;
                writeln!(&mut f, "single_binary_pattern_dir       ./BINL/")?;
                writeln!(&mut f, "")?;
                writeln!(
                    &mut f,
                    "AI_V2B_OPTIONS  -ALT -c {}.vbc -k -z PS800",
                    dut_name
                )?;
                writeln!(&mut f, "")?;
                //% if $tester.multiport
                //PATTERNS name tmf_file port v2b_options
                //%   port = !!$tester.multiport ? " #{$tester.multiport}" : ''
                //% else
                writeln!(&mut f, "PATTERNS name tmf_file v2b_options")?;
                let pats = model.patterns_from_ids(pat_ids, true, true);
                let port = "";
                for p in &pats {
                    if p.reference_type != PatternReferenceType::Origen
                        && p.pattern_type == PatternType::Subroutine
                    {
                        writeln!(&mut f, "{} {}.tmf{} -s", p.path, dut_name, port)?;
                    }
                }
                for p in &pats {
                    if p.reference_type != PatternReferenceType::Origen
                        && p.pattern_type == PatternType::Main
                    {
                        writeln!(&mut f, "{} {}.tmf{}", p.path, dut_name, port)?;
                    }
                }
                pending_files.push((aiv, f));
                //% if $tester.multiport
                //%   patterns.each do |pattern|
                //
                //MULTI_PORT_BURST "<%= "#{$tester.multiport_name(pattern)}" %>"
                //PORTS     <%= $tester.multiport %>
                //SEQ_GRPS  grp1
                //          <%= pattern %>
                //%   end
                //% end
            }
        }

        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        // Flow setup files
        ////////////////////////////////////////////////////////////////////////////////////////////////////////
        for (name, flow) in &model.flows {
            if !flow.variables.is_empty() {
                let tf = testflow_setup_dir.join(&format!("{}_vars.tf", name));
                let mut f: Vec<u8> = Vec::new();
                let vars = model.variables_from_ids(&flow.variables, true, true);
                writeln!(&mut f, "hp93000,testflow,0.1")?;
                writeln!(&mut f, "language_revision = 1;")?;
                writeln!(&mut f, "")?;
                writeln!(&mut f, "declarations")?;
                writeln!(&mut f, "")?;
                let mut done_vars: Vec<&str> = vec![];
                for v in &vars {
                    if v.variable_type == VariableType::Job {
                        writeln!(&mut f, "@JOB = \"\";")?;
                    } else if v.variable_type == VariableType::Flag {
                        if !done_vars.contains(&v.name.as_str()) {
                            done_vars.push(&v.name);
                            writeln!(&mut f, "@{} = 0;", v.name)?;
                        }
                    }
                }
                writeln!(&mut f, "")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "flags")?;
                writeln!(&mut f, "")?;
                for v in &vars {
                    if v.variable_type == VariableType::Enable {
                        writeln!(&mut f, "user {} = 0;", v.name)?;
                    }
                }
                writeln!(&mut f, "")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "testmethodparameters")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "testmethodlimits")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "test_flow")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "binning")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "oocrule")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "context")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                writeln!(&mut f, "hardware_bin_descriptions")?;
                writeln!(&mut f, "end")?;
                writeln!(
                    &mut f,
                    "-----------------------------------------------------------------"
                )?;
                pending_files.push((tf, f));
            }
        }

        Ok(model)
    })?;

    let _pub_guard = acquire_destination_locks(pending_files.iter().map(|(p, _)| p.as_path()))?;
    if compute_digests {
        // Preserve flow-order overwrite semantics when generated paths collide and return sorted,
        // unique `(path, sha256_hex)` pairs matching the final bytes on disk.
        let pending_files = dedup_last_write(pending_files)?;
        let mut files: Vec<(PathBuf, Option<String>)> = write_files_parallel(pending_files, true)?
            .into_iter()
            .map(|(p, d)| (remap_anchored_path(p, &io_output_dir, output_dir), d))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((files, model))
    } else {
        // Legacy path-only API: preserve original emission order, multiplicity, and fail-fast
        // ordered write-failure and per-flow error semantics.
        let paths = write_files_ordered(pending_files)?;
        if let Some(err) = first_error {
            return Err(err);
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
