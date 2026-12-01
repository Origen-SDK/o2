pub(crate) mod processors;

use crate::prog_gen::supported_testers::SupportedTester;
use crate::prog_gen::visualization::render_flow_visualization;
use crate::prog_gen::{process_flow, Model};
use crate::{Result, FLOW, PROG_GEN_CONFIG};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Main entry point to render the current test program, paths to all files generated are returned
pub fn render(output_dir: &Path) -> Result<(Vec<PathBuf>, Model)> {
    let mut files = vec![];
    let options = processors::flow_generator::Options::from_config();
    let testflow_dir = options.flow_root_dir(output_dir);
    let limits_dir = output_dir.join("limits");
    let mut written_paths = HashSet::new();

    let model = FLOW.with_all_flows(|flows| {
        let mut model = Model::new(SupportedTester::V93KSMT8);

        for (name, flow) in flows {
            log_debug!("Preparing flow '{}' for V93k SMT8", name);
            let (ast, m) = process_flow(flow, model, SupportedTester::V93KSMT8, true)?;

            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            // Generate the flow and limits files
            ////////////////////////////////////////////////////////////////////////////////////////////////////////
            log_debug!("Rendering the main flow file '{}' for V93k SMT8", name);
            let (m, mut new_files) = processors::flow_generator::run_with_layout(
                &ast,
                &testflow_dir,
                &limits_dir,
                m,
                &options,
                &mut written_paths,
            )?;
            model = m;
            if !new_files.is_empty() && PROG_GEN_CONFIG.flow_visualization_enabled() {
                files.append(&mut render_flow_visualization(
                    name,
                    SupportedTester::V93KSMT8,
                    &ast,
                    &model,
                    output_dir,
                )?);
            }
            files.append(&mut new_files);
        }

        Ok(model)
    })?;

    Ok((files, model))
}
