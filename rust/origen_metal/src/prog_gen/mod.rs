pub mod advantest;
pub mod config;
mod expressions;
pub mod flow_api;
mod flow_manager;
mod model;
mod nodes;
mod processors;
mod supported_testers;
pub mod teradyne;
pub mod test_ids;
mod validators;
pub mod visualization;

use std::path::Path;
use std::path::PathBuf;

pub use flow_manager::FlowManager;
use model::load_test_from_lib;
pub use model::Bin;
pub use model::BinType;
pub use model::FlowCondition;
pub use model::FlowID;
pub use model::GroupType;
pub use model::Limit;
pub use model::LimitSelector;
pub use model::LimitType;
pub use model::Model;
pub use model::ParamType;
pub use model::ParamValue;
pub use model::Pattern;
pub use model::PatternGroupType;
pub use model::PatternReferenceType;
pub use model::PatternType;
pub use model::Test;

#[cfg(test)]
pub(crate) static FLOW_TEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
pub use model::TestCollection;
pub use model::TestCollectionItem;
pub use model::Variable;
pub use model::VariableOperation;
pub use model::VariableType;
pub use model::{IGXLResource, IGXLResourceKind};
pub use model::{TestTemplate, TestTemplateCollection, TestTemplateParameter};
pub use nodes::{LoopCount, PGM};
pub use supported_testers::SupportedTester;

use crate::ast::AST;
use crate::ast::{Attrs, Node};

#[derive(Debug, PartialEq, EnumString, Clone, Serialize)]
pub enum ResourcesType {
    #[strum(serialize = "All", serialize = "all", serialize = "ALL")]
    All,
    #[strum(
        serialize = "Pattern",
        serialize = "pattern",
        serialize = "PATTERN",
        serialize = "Patterns",
        serialize = "patterns",
        serialize = "PATTERNS"
    )]
    Patterns,
    #[strum(
        serialize = "Variable",
        serialize = "variable",
        serialize = "VARIABLE",
        serialize = "Variables",
        serialize = "variables",
        serialize = "VARIABLES"
    )]
    Variables,
}

/// The type of unique signature to append to test names and similar
#[derive(Debug, Serialize, Clone, PartialEq)]
pub enum UniquenessOption {
    /// No unique identitier
    None,
    /// Add an automatically generated signature
    Signature,
    /// Add the flow name
    Flowname,
    /// Add the given string
    String(String),
}

// Implement from_str for UniquenessOption
impl std::str::FromStr for UniquenessOption {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "none" => Ok(UniquenessOption::None),
            "signature" => Ok(UniquenessOption::Signature),
            "flowname" => Ok(UniquenessOption::Flowname),
            _ => Ok(UniquenessOption::String(s.to_string())),
        }
    }
}

pub trait ProgramGenerator {}

pub fn trace_error<T: Attrs>(node: &Node<T>, error: crate::Error) -> crate::Result<()> {
    let help = {
        let s = node.meta_string();
        if s != "" {
            s
        } else {
            if crate::PROG_GEN_CONFIG.debug_enabled() {
                // Don't display children since it's potentially huge
                let n = node.replace_children(vec![]);
                format!("Sorry, no flow source information was found, here is the flow node that failed if it helps:\n{}", n)
            } else {
                "Run again with the --debug switch to try and trace this back to a flow source file location".to_string()
            }
        }
    };
    bail!("{}\n{}", error, &help)
}

pub fn render_program(
    tester: SupportedTester,
    output_dir: &Path,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    render_program_with_options(tester, output_dir, None)
}

/// Renders the current test program for `tester` into `output_dir`, returning `(path, sha256_hex)`
/// pairs sorted by path alongside the extracted `Model`.
pub fn render_program_with_digests(
    tester: SupportedTester,
    output_dir: &Path,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    render_program_with_digests_and_options(tester, output_dir, None)
}

/// Renders the current test program with an optional per-call override for flow visualization,
/// avoiding mutation of global configuration while rendering.
pub fn render_program_with_options(
    tester: SupportedTester,
    output_dir: &Path,
    flow_visualization: Option<bool>,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    let mut config = crate::PROG_GEN_CONFIG.snapshot();
    if let Some(enabled) = flow_visualization {
        config.flow_visualization_enabled = enabled;
    }
    render_program_with_config(tester, output_dir, &config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot`.
pub fn render_program_with_config(
    tester: SupportedTester,
    output_dir: &Path,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    render_program_with_config_and_base(tester, output_dir, None, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot`, anchoring a relative
/// `output_dir` once against `base_dir` (or `env::current_dir()` when `base_dir` is `None`) for
/// locking and file I/O while preserving the caller-supplied `output_dir` spelling in returned
/// paths.
pub fn render_program_with_config_and_base(
    tester: SupportedTester,
    output_dir: &Path,
    base_dir: Option<&Path>,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    let anchor = crate::utils::file::PathAnchorContext::capture(output_dir, base_dir)?;
    render_program_with_config_and_anchor(tester, output_dir, &anchor, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot` and a pre-anchored
/// absolute `io_output_dir` for locking and file I/O while preserving the caller-supplied
/// `output_dir` spelling in returned paths.
pub fn render_program_with_config_and_io_dir(
    tester: SupportedTester,
    output_dir: &Path,
    io_output_dir: &Path,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    let anchor =
        crate::utils::file::PathAnchorContext::from_io_output_dir(io_output_dir.to_path_buf());
    render_program_with_config_and_anchor(tester, output_dir, &anchor, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot` and render-entry
/// `PathAnchorContext` for locking and file I/O while preserving the caller-supplied
/// `output_dir` spelling in returned paths.
pub fn render_program_with_config_and_anchor(
    tester: SupportedTester,
    output_dir: &Path,
    anchor: &crate::utils::file::PathAnchorContext,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<PathBuf>, Model)> {
    let io_output_dir = anchor.io_output_dir();
    let (files, model) = match tester {
        SupportedTester::V93KSMT7 => {
            advantest::smt7::render_internal(output_dir, io_output_dir, config, false)?
        }
        SupportedTester::V93KSMT8 => {
            advantest::smt8::render_internal(output_dir, io_output_dir, config, false)?
        }
        SupportedTester::ULTRAFLEX => {
            teradyne::ultraflex::render_internal(output_dir, anchor, config, false)?
        }
        _ => (vec![], Model::new(tester)),
    };
    Ok((files.into_iter().map(|(p, _)| p).collect(), model))
}

/// Renders the current test program with an optional per-call override for flow visualization,
/// hashing the exact written bytes in Rust and returning `(path, sha256_hex)` pairs sorted by path.
pub fn render_program_with_digests_and_options(
    tester: SupportedTester,
    output_dir: &Path,
    flow_visualization: Option<bool>,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    let mut config = crate::PROG_GEN_CONFIG.snapshot();
    if let Some(enabled) = flow_visualization {
        config.flow_visualization_enabled = enabled;
    }
    render_program_with_digests_and_config(tester, output_dir, &config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot`, returning
/// `(path, sha256_hex)` pairs sorted by path.
pub fn render_program_with_digests_and_config(
    tester: SupportedTester,
    output_dir: &Path,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    render_program_with_digests_and_config_and_base(tester, output_dir, None, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot` and an optional base
/// directory for anchoring a relative `output_dir`, returning `(path, sha256_hex)` pairs sorted
/// by path.
pub fn render_program_with_digests_and_config_and_base(
    tester: SupportedTester,
    output_dir: &Path,
    base_dir: Option<&Path>,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    let anchor = crate::utils::file::PathAnchorContext::capture(output_dir, base_dir)?;
    render_program_with_digests_and_config_and_anchor(tester, output_dir, &anchor, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot` and a pre-anchored
/// absolute `io_output_dir`, returning `(path, sha256_hex)` pairs sorted by path.
pub fn render_program_with_digests_and_config_and_io_dir(
    tester: SupportedTester,
    output_dir: &Path,
    io_output_dir: &Path,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    let anchor =
        crate::utils::file::PathAnchorContext::from_io_output_dir(io_output_dir.to_path_buf());
    render_program_with_digests_and_config_and_anchor(tester, output_dir, &anchor, config)
}

/// Renders the current test program using a pre-captured `ConfigSnapshot` and render-entry
/// `PathAnchorContext`, returning `(path, sha256_hex)` pairs sorted by path.
pub fn render_program_with_digests_and_config_and_anchor(
    tester: SupportedTester,
    output_dir: &Path,
    anchor: &crate::utils::file::PathAnchorContext,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Vec<(PathBuf, String)>, Model)> {
    let io_output_dir = anchor.io_output_dir();
    let (files, model) = match tester {
        SupportedTester::V93KSMT7 => {
            advantest::smt7::render_internal(output_dir, io_output_dir, config, true)?
        }
        SupportedTester::V93KSMT8 => {
            advantest::smt8::render_internal(output_dir, io_output_dir, config, true)?
        }
        SupportedTester::ULTRAFLEX => {
            teradyne::ultraflex::render_internal(output_dir, anchor, config, true)?
        }
        _ => (vec![], Model::new(tester)),
    };
    Ok((
        files
            .into_iter()
            .map(|(p, d)| (p, d.expect("digest computed when requested")))
            .collect(),
        model,
    ))
}

/// Returns a list of accepted test invocation options for the given tester, for example on V93KSMT7 this
/// would return a list of all test suite attributes
pub fn test_invocation_options(tester: SupportedTester) -> crate::Result<Vec<String>> {
    match tester {
        SupportedTester::V93KSMT7 | SupportedTester::V93KSMT8 => {
            let t = load_test_from_lib(&tester, "_internal", "test_suite")?;
            let mut options = vec![];
            if let Some(params) = t.parameter_list {
                for param in params.keys() {
                    options.push(param.to_owned());
                }
            }
            if let Some(params) = t.aliases {
                for param in params.keys() {
                    options.push(param.to_owned());
                }
            }
            Ok(options)
        }
        _ => Ok(vec![]),
    }
}

/// Processes the given flow AST so that it is ready to generate the flow for the given tester,
/// optionally validating it first
///
/// ```no_run
/// use origen_metal::FLOW;
/// use origen_metal::prog_gen::Model;
/// use origen_metal::prog_gen::SupportedTester;
/// use origen_metal::prog_gen::process_flow;
///
/// FLOW.with_all_flows(|flows| {
///     let mut model = Model::new(SupportedTester::V93KSMT7);
///     for (name, flow) in flows {
///         let ast;
///         (ast, model) = process_flow(flow, model, SupportedTester::V93KSMT7, true)?;
///     }
///     Ok(())
/// });
/// ```
pub fn process_flow(
    flow: &AST<PGM>,
    model: Model,
    tester: SupportedTester,
    validate: bool,
) -> crate::Result<(Node<PGM>, Model)> {
    let config = crate::PROG_GEN_CONFIG.snapshot();
    process_flow_with_config(flow, model, tester, validate, &config)
}

pub(crate) fn process_flow_with_config(
    flow: &AST<PGM>,
    model: Model,
    tester: SupportedTester,
    validate: bool,
    config: &config::ConfigSnapshot,
) -> crate::Result<(Node<PGM>, Model)> {
    log_debug!("Screening flow for tester {:?}", tester);
    //flow.to_file("unprocessed_ast.txt")?;
    let mut ast = flow.process(&mut |n| processors::target_tester::run(n, tester))?;

    // This should be run at the very start after the AST has been validated, it removes all define test
    // and attribute nodes.
    // The validators only read the flow, they check it on another thread while the model is
    // extracted, which reads it too. A validation error is returned as before, ahead of any
    // error from the extraction, or a panic in the extraction of an invalid flow.
    let mut m;
    let extracted: crate::Result<(Node<PGM>, Model)> = if validate {
        log_debug!("Validating flow for tester {:?}", tester);
        std::thread::scope(|scope| -> crate::Result<(Node<PGM>, Model)> {
            // Some validators recurse through nested conditions, give them the stack a main
            // thread usually has
            let validation = std::thread::Builder::new()
                .name("flow validation".to_string())
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, || -> crate::Result<()> {
                    validators::duplicate_ids::run(&ast)?;
                    validators::missing_ids::run(&ast)?;
                    validators::jobs::run(&ast)?;
                    validators::flags::run(&ast)
                })?;
            log_debug!("Extracting initial model from flow for tester {:?}", tester);
            let extracted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                processors::initial_model_extract::run_with_config(&ast, tester, model, config)
            }));
            match validation.join() {
                Ok(validated) => validated?,
                Err(panic) => std::panic::resume_unwind(panic),
            }
            log_debug!("Flow validation completed successfully");
            match extracted {
                Ok(extracted) => extracted,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        })
    } else {
        log_debug!("Extracting initial model from flow for tester {:?}", tester);
        //ast.to_file("pre_initial_model_extract_ast.txt")?;
        processors::initial_model_extract::run_with_config(&ast, tester, model, config)
    };
    (ast, m) = extracted?;

    //ast.to_file("unprocesed_ast.txt")?;
    log_debug!("Processing flow for tester {:?}", tester);
    // Only SMT8 writes each flow to a file of its own, a flow within a block of resources which
    // keeps flows is flattened like the content of other resources blocks on other testers
    ast = processors::clean_resources::run(&ast, tester == SupportedTester::V93KSMT8)?;
    ast = processors::nest_on_result_nodes::run(&ast)?;
    ast = processors::relationship::run(&ast)?;
    ast = processors::condition::run(&ast)?;
    ast = processors::continue_implementer::run(&ast)?;
    // A condition given as a list isn't inlined into its test when SMT8 flows are formatted as
    // Origen 1 writes them, which keeps such conditions
    ast = processors::flag_optimizer::run_keeping_list_guards(
        &ast,
        None,
        tester == SupportedTester::V93KSMT8 && config.smt8_o1_formatting,
    )?;
    // The names of the test invocations, to tell which tests a condition runs
    let test_names = m
        .test_invocations
        .iter()
        .filter_map(|(id, t)| match t.get("name") {
            Ok(Some(name)) => Some((*id, name.to_string())),
            _ => None,
        })
        .collect();
    // On SMT8 each flow group and sub-flow is a flow of its own, with its own suite names
    ast = processors::adjacent_if_combiner::run_with_test_names(
        &ast,
        test_names,
        tester == SupportedTester::V93KSMT8,
    )?;

    // Any tester-specific processing
    match tester {
        SupportedTester::V93KSMT7 => {
            (ast, m) = advantest::smt7::processors::clean_names_and_add_sig::run_with_config(
                &ast, m, config,
            )?;
        }
        SupportedTester::V93KSMT8 => {
            ast = advantest::smt8::processors::create_flow_data::run(&ast)?;
        }
        _ => {}
    }

    //ast.to_file("ast.txt")?;

    // Do a final model extract for things which may have been optimized away if done earlier, e.g. flag variables
    Ok(processors::final_model_extract::run(&ast, m)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_validation_error_is_returned_ahead_of_an_extraction_error() {
        // The flow assigns the same ID twice (a validation error) and makes two test
        // invocations with the same internal ID (an extraction error)
        let mut flow = AST::new();
        flow.push_and_open(Node::new(PGM::Flow("main".to_string())));
        for name in ["a", "b"] {
            flow.push(Node::new(PGM::DefTestInv(
                1,
                name.to_string(),
                SupportedTester::V93KSMT8,
            )));
            flow.push(Node::new(PGM::Test(1, FlowID::from_str("dup"))));
        }
        let error = process_flow(
            &flow,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("was assigned more than once"), "{}", error);

        let error = process_flow(
            &flow,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("two test invocations have been generated with the same internal ID"),
            "{}",
            error
        );
    }

    #[test]
    fn a_reference_to_a_suite_is_matched_by_the_suite_name() -> crate::Result<()> {
        // Two suites, probe and other, whose test method is added to the model directly
        let processed = |run_first: usize| -> crate::Result<String> {
            let mut model = Model::new(SupportedTester::V93KSMT8);
            let mut method = model::Test::new("tm", 1, SupportedTester::V93KSMT8);
            method.class_name = Some("lib.T".to_string());
            model.tests.insert(1, method);
            let mut flow = AST::new();
            flow.push_and_open(Node::new(PGM::Flow("main".to_string())));
            for (id, name) in [(2, "probe"), (3, "other")] {
                flow.push(Node::new(PGM::DefTestInv(
                    id,
                    name.to_string(),
                    SupportedTester::V93KSMT8,
                )));
                flow.push(Node::new(PGM::AssignTestToInv(id, 1)));
                flow.push(Node::new(PGM::SetAttr(
                    id,
                    "name".to_string(),
                    Some(ParamValue::Any(name.to_string())),
                    false,
                )));
            }
            let mut first = Node::new(PGM::Condition(FlowCondition::IfExpr(
                "probe.pass".to_string(),
            )));
            first.add_child(Node::new(PGM::Test(run_first, FlowID::from_str("first"))));
            let mut second = Node::new(PGM::Condition(FlowCondition::UnlessExpr(
                "probe.pass".to_string(),
            )));
            second.add_child(Node::new(PGM::SetFlag("FAILED".to_string(), true, false)));
            flow.push(first);
            flow.push(second);
            let (ast, _model) = process_flow(&flow, model, SupportedTester::V93KSMT8, true)?;
            Ok(ast.to_string())
        };
        // Running another suite, the conditions are combined, running probe again they are not
        assert!(processed(3)?.contains("Else"));
        assert!(!processed(2)?.contains("Else"));
        Ok(())
    }

    #[test]
    fn process_flow_uses_snapshotted_template_load_path_across_global_changes() -> crate::Result<()>
    {
        let _lock = config::TEMPLATE_LOAD_PATH_TEST_LOCK.lock();
        let original_load_path = crate::PROG_GEN_CONFIG.test_template_load_path();
        let dir_a = tempfile::tempdir()?;
        let dir_b = tempfile::tempdir()?;

        let write_tpl = |root: &Path, name: &str, class_name: &str| -> crate::Result<()> {
            let p = root.join(format!("v93ksmt8/snap_tpl_lib/{}.json", name));
            std::fs::create_dir_all(p.parent().unwrap())?;
            std::fs::write(
                p,
                format!(r#"{{"class_name": "{}", "parameters": {{}}}}"#, class_name),
            )?;
            Ok(())
        };

        write_tpl(dir_a.path(), "first", "lib_a.First")?;
        write_tpl(dir_a.path(), "second", "lib_a.Second")?;
        // Path B changes `first` and omits `second` completely.
        write_tpl(dir_b.path(), "first", "lib_b.First")?;

        let mut flow = AST::new();
        flow.push_and_open(Node::new(PGM::Flow("snap_tpl".to_string())));
        flow.push(Node::new(PGM::DefTest(
            1,
            "t_first".to_string(),
            SupportedTester::V93KSMT8,
            "snap_tpl_lib".to_string(),
            "first".to_string(),
        )));
        flow.push(Node::new(PGM::DefTest(
            2,
            "t_second".to_string(),
            SupportedTester::V93KSMT8,
            "snap_tpl_lib".to_string(),
            "second".to_string(),
        )));

        let result = std::panic::catch_unwind(|| -> crate::Result<()> {
            crate::PROG_GEN_CONFIG.set_test_template_load_path(vec![dir_a.path().to_path_buf()]);
            let snapshot = crate::PROG_GEN_CONFIG.snapshot();

            // Switch the global load path to B and warm the cache with B's version of `first`.
            crate::PROG_GEN_CONFIG.set_test_template_load_path(vec![dir_b.path().to_path_buf()]);
            let loaded_b = load_test_from_lib(&SupportedTester::V93KSMT8, "snap_tpl_lib", "first")?;
            assert_eq!(loaded_b.class_name.as_deref(), Some("lib_b.First"));

            // Extraction with the earlier snapshot must still resolve both templates from A.
            let (_ast, model) = process_flow_with_config(
                &flow,
                Model::new(SupportedTester::V93KSMT8),
                SupportedTester::V93KSMT8,
                true,
                &snapshot,
            )?;
            assert_eq!(model.tests[&1].class_name.as_deref(), Some("lib_a.First"));
            assert_eq!(model.tests[&2].class_name.as_deref(), Some("lib_a.Second"));

            // Global cache for the newer revision B must remain intact.
            let loaded_b_again =
                load_test_from_lib(&SupportedTester::V93KSMT8, "snap_tpl_lib", "first")?;
            assert_eq!(loaded_b_again.class_name.as_deref(), Some("lib_b.First"));
            Ok(())
        });
        crate::PROG_GEN_CONFIG.set_test_template_load_path(original_load_path);
        match result {
            Ok(res) => res,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
