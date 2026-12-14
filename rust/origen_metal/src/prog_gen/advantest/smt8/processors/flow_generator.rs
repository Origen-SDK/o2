use crate::ast::{Node, Processor, Return};
use crate::prog_gen::advantest::smt8::processors::create_flow_data::FlowData;
use crate::prog_gen::config::SMT8Config;
use crate::prog_gen::model::{Test, TestCollectionItem};
use crate::prog_gen::{
    BinType, FlowCondition, GroupType, LoopCount, Model, ParamValue, SetupRefListItem,
    SetupRefValue, PGM,
};
use crate::Result;
use indexmap::{IndexMap, IndexSet};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;

/// Writes the flow files on another thread while the flows are generated, creating their
/// directories: file system operations, creating a directory in particular, can be slow
/// compared to generating a file's contents. The queue of files is bounded, so a slow file
/// system holds up the generation instead of the files accumulating in memory. When dropped
/// without finish(), e.g. when the generation panics, it still waits for the queued files, so
/// none is written after the generation has returned.
struct FileWriter {
    sender: Option<mpsc::SyncSender<(PathBuf, Vec<u8>)>>,
    thread: Option<JoinHandle<std::io::Result<()>>>,
}

impl FileWriter {
    /// The number of files which can be waiting to be written
    const QUEUE_LENGTH: usize = 64;

    fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<(PathBuf, Vec<u8>)>(Self::QUEUE_LENGTH);
        let thread = std::thread::spawn(move || -> std::io::Result<()> {
            let mut directories: HashSet<PathBuf> = HashSet::new();
            for (path, contents) in receiver {
                if let Some(directory) = path.parent() {
                    if !directories.contains(directory) {
                        if !directory.exists() {
                            std::fs::create_dir_all(directory)?;
                        }
                        directories.insert(directory.to_owned());
                    }
                }
                std::fs::write(&path, &contents)?;
            }
            Ok(())
        });
        FileWriter {
            sender: Some(sender),
            thread: Some(thread),
        }
    }

    /// Write a file, creating its directory if needed. Any error is returned by `finish()`.
    fn write(&self, path: PathBuf, contents: Vec<u8>) {
        if let Some(sender) = &self.sender {
            // The thread only stops receiving after an error, which finish() returns
            let _ = sender.send((path, contents));
        }
    }

    /// Wait for every file to be written, returning the first error
    fn finish(&mut self) -> Result<()> {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            match thread.join() {
                Ok(written) => written?,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        Ok(())
    }
}

impl Drop for FileWriter {
    fn drop(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            // Only reached without finish(), which returns the outcome
            let _ = thread.join();
        }
    }
}

struct LimitsFile {
    path: PathBuf,
    contents: Vec<u8>,
}

/// Does the final writing of the flow AST to a SMT7 flow file
struct FlowGenerator {
    #[allow(dead_code)]
    name: String,
    description: Option<String>,
    name_override: Option<String>,
    sub_flow_open: bool,
    bypass_sub_flows: bool,
    output_dir: PathBuf,
    limits_dir: PathBuf,
    generated_files: Vec<PathBuf>,
    written_paths: HashSet<PathBuf>,
    model: Model,
    test_methods: BTreeMap<String, usize>,
    test_suites: BTreeMap<String, usize>,
    test_method_names: HashMap<usize, String>,
    resources_block: bool,
    flow_stack: Vec<FlowFile>,
    limits_file: Option<LimitsFile>,
    namespaces: Vec<String>,
    options: SMT8Config,
    /// Render an else branch which has no content, see Config::set_smt8_empty_else
    empty_else: bool,
    /// Format the flows as Origen 1 writes them, see Config::set_smt8_o1_formatting
    o1_formatting: bool,
    /// Keep the case of sub-flow instance names, see Config::set_smt8_keep_sub_flow_instance_case
    keep_sub_flow_instance_case: bool,
    /// Write `bypass = true;` in a bypassed suite's block, see Config::set_smt8_emit_suite_bypass
    emit_suite_bypass: bool,
    /// Flow root package path (dotted, e.g. `flows` or `pkg.sub.flows`)
    flow_package: String,
    /// Optional package prefix prepended to generated flow `calls` references
    calls_package_prefix: Option<String>,
    /// The number of repeats rendered before the suite they repeat, see PendingSuiteRepeat
    pending_suite_repeat_count: usize,
    writer: FileWriter,
}

/// Contains the data for a .flow file
#[derive(Default)]
struct FlowFile {
    /// The name of the flow file and its `flow <name> {` definition (explicit `file_name` if set,
    /// otherwise `logical_name`)
    name: String,
    /// The normalized uppercase logical flow name (including `_1`, `_2` deduplication suffixes),
    /// used for child subdirectories and repeated sub-flow lookup
    logical_name: String,
    /// The name of the instance of the flow which its parent calls, the same as `logical_name`
    /// unless the case of instance names is kept
    instance: String,
    path: PathBuf,
    /// Directory for this flow's default (non-`file_beside_caller`) child sub-flows
    child_dir: PathBuf,
    /// Omit writing this top-level flow file if both its `setup` and `execute` blocks are empty
    omit_if_empty: bool,
    indent: usize,
    execute_lines: Vec<String>,
    execute_line_buffers: Vec<Vec<String>>,
    render_bins: bool,
    test_ids: Vec<(String, usize)>,
    /// Declared test suite names in this flow mapped to their invocation ID
    declared_suites: HashMap<String, usize>,
    /// Invocation IDs declared in this flow mapped to their rendered suite name
    declared_suite_by_id: HashMap<usize, String>,
    existing_test_counter: HashMap<String, usize>,
    existing_flow_counter: HashMap<String, usize>,
    /// The sub-flows which this flow calls, (instance name, local or external target)
    sub_flows: Vec<(String, SubFlowTarget)>,
    /// External flows already declared in this flow: instance name -> (qualified path, bypassed)
    declared_external_flows: HashMap<String, (String, bool)>,
    /// Declared sub-flows (and external flows) available for re-execution in this flow
    declared_sub_flows: Vec<DeclaredSubFlow>,
    /// Exact instance name -> index in `declared_sub_flows`
    declared_sub_flows_by_instance: HashMap<String, usize>,
    /// Normalized uppercase flow name -> index in `declared_sub_flows`
    declared_sub_flows_by_name: HashMap<String, usize>,
    /// Sub-flows which are called with bypass enabled
    bypassed_sub_flows: HashSet<String>,
    /// Repeats rendered before the suite they repeat, resolved when the flow file is closed
    pending_suite_repeats: Vec<PendingSuiteRepeat>,
    /// The length of the limits file when this flow file was opened, the placeholder rows of its
    /// pending repeats are after it
    limits_start: usize,
    flow_data: FlowData,
}

/// A repeat of a test suite which is rendered before the suite's declaration, e.g. one in a
/// test's pass branch of a suite declared in its fail branch, which is rendered after it. Whether
/// it is valid, and which declaration it refers to, are decided when its flow file is closed,
/// with the same outcome as if the declaration had been rendered first. Until then, its suite
/// name (when not known) and its limits row are written as placeholders.
struct PendingSuiteRepeat {
    /// The invocation ID of a PGM::Test repeat, which is looked up first
    repeat_id: Option<usize>,
    /// The suite name, looked up when the invocation ID is not declared
    name: String,
    /// The placeholder written for the suite name in the execute lines, if the name was not known
    name_token: Option<String>,
    /// The placeholder line written in the limits file for the repeat's row, if it has one
    limits_token: Option<String>,
    /// The path of the flow within the top-level flow, for the limits row
    flow_path: Option<String>,
    bin: Option<usize>,
    softbin: Option<usize>,
    number_override: Option<usize>,
}

impl PendingSuiteRepeat {
    /// Marks the placeholders, it cannot be in a suite name or a flow
    const MARKER: char = '\u{1}';

    /// Returns the text with the placeholders which have a value replaced by it, in one pass;
    /// the others are left as they are
    fn replace_placeholders(text: &str, values: &HashMap<String, String>) -> String {
        let mut replaced = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find(Self::MARKER) {
            replaced.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            match after.find(Self::MARKER) {
                Some(len) => {
                    let token = &rest[start..start + len + 2];
                    replaced.push_str(values.get(token).map(|v| v.as_str()).unwrap_or(token));
                    rest = &after[len + 1..];
                }
                None => {
                    replaced.push_str(&rest[start..]);
                    rest = "";
                }
            }
        }
        replaced.push_str(rest);
        replaced
    }
}

enum SubFlowTarget {
    /// A generated child sub-flow, storing its dotted path relative to the flow root without
    /// the `.flow` extension (e.g. `main.SUB`, `EMPTY`, or `main.CUSTOM_FILE`)
    Local(String),
    /// An external SMT8 flow referenced by its exact qualified package path
    External(String),
}

#[derive(Clone)]
struct DeclaredSubFlow {
    instance: String,
    flow_data: FlowData,
    /// Auto-generated OnPassed/OnFailed SetFlag branches from the original declaration
    auto_result_branches: Vec<Box<Node<PGM>>>,
    /// Ordered, deduplicated auto-generated result flags to reset before repeating
    auto_result_flags: Vec<String>,
}

impl FlowFile {
    /// Returns an error if a sub-flow instance has the same name as a test suite of this flow,
    /// both are declared and executed by their names. Sub-flow instances are upper case unless
    /// their case is kept (or the flow is external, whose instance name keeps its case), which
    /// can make one the same as a suite.
    fn check_instance_names(&self, keep_sub_flow_instance_case: bool) -> Result<()> {
        for (instance, target) in &self.sub_flows {
            if !keep_sub_flow_instance_case && matches!(target, SubFlowTarget::Local(_)) {
                continue;
            }
            if self
                .test_ids
                .iter()
                .any(|(test_name, _)| test_name == instance)
            {
                bail!(
                    "In SMT8 flow '{}', the test suite '{}' and the sub-flow (or flow group) \
                     instance '{}' have the same name, rename one of them",
                    self.name,
                    instance,
                    instance
                );
            }
        }
        Ok(())
    }

    fn record_declared_sub_flow(&mut self, normalized_name: String, declared: DeclaredSubFlow) {
        let idx = self.declared_sub_flows.len();
        let instance = declared.instance.clone();
        self.declared_sub_flows.push(declared);
        self.declared_sub_flows_by_instance.insert(instance, idx);
        self.declared_sub_flows_by_name
            .entry(normalized_name)
            .or_insert(idx);
    }

    /// Adds a line to the execute section of the flow file, automatically
    /// indenting it appropriately
    fn execute_line(&mut self, line: String) {
        let indent = "    ".repeat(self.indent);
        self.push_execute_line(format!("{}{}", indent, line));
    }

    fn push_execute_line(&mut self, line: String) {
        if let Some(buffer) = self.execute_line_buffers.last_mut() {
            buffer.push(line);
        } else {
            self.execute_lines.push(line);
        }
    }

    fn start_execute_buffer(&mut self) {
        self.execute_line_buffers.push(vec![]);
    }

    fn finish_execute_buffer(&mut self) -> Vec<String> {
        self.execute_line_buffers.pop().unwrap_or_default()
    }

    /// Flushes captured execute lines to the active output target.
    /// If a parent result branch is being buffered, these lines are appended to
    /// that parent buffer rather than directly to the final execute section.
    fn flush_buffered_execute_lines(&mut self, lines: Vec<String>, indent: usize) {
        for line in lines {
            self.push_execute_line(format!("{}{}", "    ".repeat(indent), line));
        }
    }
}

#[cfg(test)]
pub fn run(ast: &Node<PGM>, output_dir: &Path, model: Model) -> Result<(Model, Vec<PathBuf>)> {
    run_with_options(ast, output_dir, model, &Options::from_config())
}

/// The rendering options which are taken from the config
pub(crate) struct Options {
    /// See Config::set_smt8_empty_else
    pub(crate) empty_else: bool,
    /// See Config::set_smt8_o1_formatting
    pub(crate) o1_formatting: bool,
    /// See Config::set_smt8_keep_sub_flow_instance_case
    pub(crate) keep_sub_flow_instance_case: bool,
    /// See Config::set_smt8_emit_suite_bypass
    pub(crate) emit_suite_bypass: bool,
    /// Optional override for `SMT8Config::create_limits_file` (used in unit tests)
    pub(crate) create_limits_file: Option<bool>,
    /// Custom relative flow package (dotted, e.g. `pkg.sub.flows`); defaults to `flows`
    pub(crate) flow_path: Option<String>,
    /// Optional package prefix prepended to generated flow `calls` references
    pub(crate) calls_package_prefix: Option<String>,
}

impl Default for Options {
    /// The default options of the config
    fn default() -> Self {
        Options {
            empty_else: true,
            o1_formatting: false,
            keep_sub_flow_instance_case: false,
            emit_suite_bypass: false,
            create_limits_file: None,
            flow_path: None,
            calls_package_prefix: None,
        }
    }
}

impl Options {
    pub(crate) fn from_config() -> Options {
        Options {
            empty_else: crate::PROG_GEN_CONFIG.smt8_empty_else(),
            o1_formatting: crate::PROG_GEN_CONFIG.smt8_o1_formatting(),
            keep_sub_flow_instance_case: crate::PROG_GEN_CONFIG.smt8_keep_sub_flow_instance_case(),
            emit_suite_bypass: crate::PROG_GEN_CONFIG.smt8_emit_suite_bypass(),
            create_limits_file: None,
            flow_path: crate::PROG_GEN_CONFIG.smt8_flow_path(),
            calls_package_prefix: crate::PROG_GEN_CONFIG.smt8_calls_package_prefix(),
        }
    }

    pub(crate) fn flow_package(&self) -> &str {
        self.flow_path.as_deref().unwrap_or("flows")
    }

    pub(crate) fn flow_root_dir(&self, program_dir: &Path) -> PathBuf {
        let mut dir = program_dir.to_path_buf();
        for segment in self.flow_package().split('.') {
            dir.push(segment);
        }
        dir
    }
}

/// As run, with the option to render an empty else given, rather than taken from the config
#[cfg(test)]
fn run_with_empty_else(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    empty_else: bool,
) -> Result<(Model, Vec<PathBuf>)> {
    let options = Options {
        empty_else,
        ..Options::from_config()
    };
    run_with_options(ast, output_dir, model, &options)
}

/// As run, with the options given, rather than taken from the config
#[cfg(test)]
fn run_with_options(
    ast: &Node<PGM>,
    output_dir: &Path,
    model: Model,
    options: &Options,
) -> Result<(Model, Vec<PathBuf>)> {
    let limits_dir = output_dir.parent().unwrap().join("limits");
    let mut written_paths = HashSet::new();
    run_with_layout(
        ast,
        output_dir,
        &limits_dir,
        model,
        options,
        &mut written_paths,
    )
}

/// Renders one top-level flow AST into `output_dir` (the flow root directory) with limits files
/// placed under `limits_dir`, sharing `written_paths` across top-level flows to detect collisions.
pub(crate) fn run_with_layout(
    ast: &Node<PGM>,
    output_dir: &Path,
    limits_dir: &Path,
    model: Model,
    options: &Options,
    written_paths: &mut HashSet<PathBuf>,
) -> Result<(Model, Vec<PathBuf>)> {
    // For debugging
    //ast.to_file("smt8_flow.txt")?;

    let mut p = FlowGenerator::new_with_layout(
        output_dir,
        limits_dir,
        model,
        options,
        std::mem::take(written_paths),
    );

    let mut i = 0;
    for (_, t) in &p.model.tests {
        let name = format!("tm_{}", i + 1);
        p.test_method_names.insert(t.id, name.clone());
        p.test_methods.insert(name, t.id);
        i += 1;
    }

    for (_, t) in &p.model.test_invocations {
        p.test_suites
            .insert(t.get("name")?.unwrap().to_string(), t.id);
    }
    let generated = ast.process(&mut p);
    *written_paths = std::mem::take(&mut p.written_paths);
    // The files are complete once all of them have been written
    let written = p.writer.finish();
    generated?;
    written?;
    Ok((p.model, p.generated_files))
}

impl FlowGenerator {
    #[cfg(test)]
    fn new(output_dir: &Path, model: Model, options: &Options) -> FlowGenerator {
        let limits_dir = output_dir.parent().unwrap().join("limits");
        Self::new_with_layout(output_dir, &limits_dir, model, options, HashSet::new())
    }

    fn new_with_layout(
        output_dir: &Path,
        limits_dir: &Path,
        model: Model,
        options: &Options,
        written_paths: HashSet<PathBuf>,
    ) -> FlowGenerator {
        let mut smt8_options = crate::PROG_GEN_CONFIG.smt8_options();
        if let Some(create_limits_file) = options.create_limits_file {
            smt8_options.create_limits_file = create_limits_file;
        }
        FlowGenerator {
            name: "".to_string(),
            description: None,
            name_override: None,
            sub_flow_open: false,
            bypass_sub_flows: false,
            output_dir: output_dir.to_owned(),
            limits_dir: limits_dir.to_owned(),
            generated_files: vec![],
            written_paths,
            model: model,
            test_methods: BTreeMap::new(),
            test_suites: BTreeMap::new(),
            test_method_names: HashMap::new(),
            resources_block: false,
            flow_stack: vec![],
            limits_file: None,
            namespaces: vec![],
            options: smt8_options,
            empty_else: options.empty_else,
            o1_formatting: options.o1_formatting,
            keep_sub_flow_instance_case: options.keep_sub_flow_instance_case,
            emit_suite_bypass: options.emit_suite_bypass,
            flow_package: options.flow_package().to_owned(),
            calls_package_prefix: options.calls_package_prefix.clone(),
            pending_suite_repeat_count: 0,
            writer: FileWriter::new(),
        }
    }

    fn alpha_cmp(a: &str, b: &str) -> Ordering {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    }

    fn natural_cmp(a: &str, b: &str) -> Ordering {
        let mut left = a.chars().peekable();
        let mut right = b.chars().peekable();

        loop {
            match (left.peek(), right.peek()) {
                (None, None) => return Ordering::Equal,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(lc), Some(rc)) => {
                    if lc.is_ascii_digit() && rc.is_ascii_digit() {
                        let mut l_digits = String::new();
                        let mut r_digits = String::new();
                        while let Some(c) = left.peek() {
                            if c.is_ascii_digit() {
                                l_digits.push(*c);
                                left.next();
                            } else {
                                break;
                            }
                        }
                        while let Some(c) = right.peek() {
                            if c.is_ascii_digit() {
                                r_digits.push(*c);
                                right.next();
                            } else {
                                break;
                            }
                        }
                        let l_trimmed = l_digits.trim_start_matches('0');
                        let r_trimmed = r_digits.trim_start_matches('0');
                        let number_cmp = l_trimmed
                            .len()
                            .cmp(&r_trimmed.len())
                            .then_with(|| l_trimmed.cmp(r_trimmed))
                            .then_with(|| l_digits.len().cmp(&r_digits.len()));
                        if number_cmp != Ordering::Equal {
                            return number_cmp;
                        }
                    } else {
                        let l = left.next().unwrap();
                        let r = right.next().unwrap();
                        let char_cmp = l
                            .to_ascii_lowercase()
                            .cmp(&r.to_ascii_lowercase())
                            .then_with(|| l.cmp(&r));
                        if char_cmp != Ordering::Equal {
                            return char_cmp;
                        }
                    }
                }
            }
        }
    }

    fn format_number(value: f64) -> String {
        if value.is_infinite() {
            if value.is_sign_positive() {
                "Infinity".to_string()
            } else {
                "-Infinity".to_string()
            }
        } else {
            format!("{}", value)
        }
    }

    fn format_plain_float(value: f64) -> String {
        if value.is_infinite() {
            Self::format_number(value)
        } else if value.fract() == 0.0 {
            format!("{:.1}", value)
        } else {
            format!("{}", value)
        }
    }

    /// Renders a condition as `if (<expression>) { ... } else { ... }`. The node's content is the
    /// first branch when positive (an if_* condition), else the second (an unless_* condition), and
    /// the content of its Else child, if any, is the other branch. When the option to render an
    /// empty else is off, the else is left out when it has no content.
    fn render_condition(
        &mut self,
        node: &Node<PGM>,
        expression: &str,
        positive: bool,
    ) -> Result<()> {
        let else_node = node.children.iter().find(|n| matches!(n.attrs, PGM::Else));
        // Laid out as Origen 1 lays out a whenever block, e.g.
        //   if (A == 1 || B == 1)
        //   {
        //   }
        //   else
        //   {
        //   }
        let whenever = self.o1_formatting && node.whenever();
        let else_lines: &[&str] = if whenever {
            &["}", "else", "{"]
        } else {
            &["} else {"]
        };
        {
            let current_flow = self.flow_stack.last_mut().unwrap();
            if whenever {
                current_flow.execute_line(format!("if ({})", expression));
                current_flow.execute_line("{".to_string());
            } else {
                current_flow.execute_line(format!("if ({}) {{", expression));
            }
            current_flow.indent += 1;
        }
        if positive {
            node.process_children(self)?;
        } else if let Some(else_node) = else_node {
            else_node.process_children(self)?;
        }
        if self.empty_else {
            {
                let current_flow = self.flow_stack.last_mut().unwrap();
                current_flow.indent -= 1;
                for line in else_lines {
                    current_flow.execute_line(line.to_string());
                }
                current_flow.indent += 1;
            }
            self.render_else_branch(node, else_node, positive)?;
            let current_flow = self.flow_stack.last_mut().unwrap();
            current_flow.indent -= 1;
            current_flow.execute_line("}".to_string());
        } else {
            self.flow_stack.last_mut().unwrap().start_execute_buffer();
            let rendered = self.render_else_branch(node, else_node, positive);
            let current_flow = self.flow_stack.last_mut().unwrap();
            let lines = current_flow.finish_execute_buffer();
            rendered?;
            current_flow.indent -= 1;
            if !lines.is_empty() {
                for line in else_lines {
                    current_flow.execute_line(line.to_string());
                }
                current_flow.flush_buffered_execute_lines(lines, 0);
            }
            current_flow.execute_line("}".to_string());
        }
        Ok(())
    }

    /// Renders the second branch of a condition, see render_condition
    fn render_else_branch(
        &mut self,
        node: &Node<PGM>,
        else_node: Option<&Box<Node<PGM>>>,
        positive: bool,
    ) -> Result<()> {
        if !positive {
            node.process_children(self)?;
        } else if let Some(else_node) = else_node {
            else_node.process_children(self)?;
        }
        Ok(())
    }

    /// Renders the content of the given flow-type group or sub-flow node into the flow file which
    /// has just been opened for it, and closes it. A flow kept within a resources block is a flow
    /// definition, its content is rendered as it is outside of resources.
    fn render_flow_content(&mut self, node: &Node<PGM>) -> Result<FlowFile> {
        let orig_resources_block = self.resources_block;
        self.resources_block = false;
        // Bypass applies to the call of this flow, not to the flows that it calls
        let orig_bypass = self.bypass_sub_flows;
        self.bypass_sub_flows = false;
        let processed = node.process_children(self);
        self.bypass_sub_flows = orig_bypass;
        self.resources_block = orig_resources_block;
        processed?;
        self.close_flow_file(self.namespaces.last().cloned())
    }

    /// Emits input variable assignments, `<instance>.execute();`, and output variable readbacks
    /// for executing a sub-flow instance in the current flow.
    fn emit_sub_flow_execution(&mut self, instance: &str, flow_data: &FlowData) {
        let o1_formatting = self.o1_formatting;
        let current_flow = self.flow_stack.last_mut().unwrap();
        let inputs = flow_data.sorted_input_vars();
        let outputs: Vec<String> = flow_data
            .sorted_output_flags()
            .into_iter()
            .filter(|v| {
                current_flow.flow_data.output_flags.contains(v)
                    || current_flow.flow_data.referenced_flags.contains(v)
                    || current_flow.flow_data.downstream_flags.contains(v)
            })
            .collect();
        // Origen 1 groups the assignments of each kind in a block headed by a comment
        let open_block = |current_flow: &mut FlowFile, kind: &str| {
            current_flow.execute_line(format!("// {} sub-flow {} variables", instance, kind));
            current_flow.execute_line("{".to_string());
            current_flow.indent += 1;
        };
        let close_block = |current_flow: &mut FlowFile| {
            current_flow.indent -= 1;
            current_flow.execute_line("}".to_string());
        };
        let grouped = o1_formatting && !inputs.is_empty();
        if grouped {
            open_block(current_flow, "input");
        }
        for v in &inputs {
            current_flow.execute_line(format!("{}.{} = {};", instance, v, v));
        }
        if grouped {
            close_block(current_flow);
        }
        current_flow.execute_line(format!("{}.execute();", instance));
        let grouped = o1_formatting && !outputs.is_empty();
        if grouped {
            open_block(current_flow, "output");
        }
        for v in &outputs {
            current_flow.execute_line(format!("{} = {}.{};", v, instance, v));
        }
        if grouped {
            close_block(current_flow);
        }
    }

    /// Declares the given flow, which has just been rendered, in the current flow and executes it
    /// there, passing its inputs in and its outputs back. A flow kept within a resources block is
    /// declared but not executed. Returns true if the flow is executed.
    fn call_flow(&mut self, flow: &FlowFile, node_children: &[Box<Node<PGM>>]) -> bool {
        let executed = !self.resources_block;
        let (auto_result_branches, auto_result_flags) =
            Self::extract_auto_result_branches(node_children);
        let rel_dotted = flow
            .path
            .strip_prefix(&self.output_dir)
            .unwrap()
            .with_extension("")
            .to_str()
            .unwrap()
            .replace('\\', ".")
            .replace('/', ".");
        {
            let current_flow = self.flow_stack.last_mut().unwrap();
            current_flow
                .sub_flows
                .push((flow.instance.clone(), SubFlowTarget::Local(rel_dotted)));
            if self.bypass_sub_flows {
                current_flow
                    .bypassed_sub_flows
                    .insert(flow.instance.clone());
            }
            current_flow.record_declared_sub_flow(
                flow.logical_name.clone(),
                DeclaredSubFlow {
                    instance: flow.instance.clone(),
                    flow_data: flow.flow_data.clone(),
                    auto_result_branches,
                    auto_result_flags,
                },
            );
        }
        if executed {
            self.emit_sub_flow_execution(&flow.instance, &flow.flow_data);
        }
        executed
    }

    /// Extracts auto-generated `SetFlag(..., true, true)` result branches (`OnPassed` first, then
    /// `OnFailed`) and their ordered, deduplicated upper-case flag names from a flow node's
    /// children.
    fn extract_auto_result_branches(
        children: &[Box<Node<PGM>>],
    ) -> (Vec<Box<Node<PGM>>>, Vec<String>) {
        let mut passed_branches: Vec<Box<Node<PGM>>> = vec![];
        let mut failed_branches: Vec<Box<Node<PGM>>> = vec![];
        let mut passed_flags: Vec<String> = vec![];
        let mut failed_flags: Vec<String> = vec![];
        for child in children {
            let (target_branches, target_flags) = match &child.attrs {
                PGM::OnPassed(_) => (&mut passed_branches, &mut passed_flags),
                PGM::OnFailed(_) => (&mut failed_branches, &mut failed_flags),
                _ => continue,
            };
            let mut auto_children: Vec<Box<Node<PGM>>> = vec![];
            for item in &child.children {
                if let PGM::SetFlag(flag, true, true) = &item.attrs {
                    let upper = flag.to_uppercase();
                    if !target_flags.contains(&upper) {
                        target_flags.push(upper);
                    }
                    auto_children.push(item.clone());
                }
            }
            if !auto_children.is_empty() {
                target_branches.push(Box::new(child.replace_children(auto_children)));
            }
        }
        passed_branches.extend(failed_branches);
        for f in failed_flags {
            if !passed_flags.contains(&f) {
                passed_flags.push(f);
            }
        }
        (passed_branches, passed_flags)
    }

    fn has_result_branches(children: &[Box<Node<PGM>>]) -> bool {
        children
            .iter()
            .any(|c| matches!(c.attrs, PGM::OnPassed(_) | PGM::OnFailed(_)))
    }

    fn validate_call_only_children(children: &[Box<Node<PGM>>], label: &str) -> Result<()> {
        for child in children {
            if !matches!(child.attrs, PGM::OnPassed(_) | PGM::OnFailed(_)) {
                bail!(
                    "{} cannot contain tests, sub-flows, or other flow statements",
                    label
                );
            }
        }
        Ok(())
    }

    fn render_external_flow_call(&mut self, instance_name: &str, node: &Node<PGM>) -> Result<()> {
        Self::validate_call_only_children(
            &node.children,
            &format!("External flow call '{}'", instance_name),
        )?;
        let external_path = node
            .external_flow_path()
            .ok_or_else(|| crate::Error::new("Missing external flow path metadata"))?
            .to_owned();
        let params = node.external_flow_params().unwrap_or(&[]).to_vec();
        let bypassed = self.bypass_sub_flows;
        let (auto_result_branches, auto_result_flags) =
            Self::extract_auto_result_branches(&node.children);
        {
            let current_flow = self.flow_stack.last_mut().unwrap();
            if current_flow.sub_flows.iter().any(|(inst, target)| {
                inst == instance_name && matches!(target, SubFlowTarget::Local(_))
            }) {
                bail!(
                    "In SMT8 flow '{}', the external flow '{}' has the same instance name as a \
                     sub-flow (or flow group); rename one of them",
                    current_flow.name,
                    instance_name
                );
            }
            if let Some((existing_path, existing_bypassed)) =
                current_flow.declared_external_flows.get(instance_name)
            {
                if existing_path != &external_path {
                    bail!(
                        "In SMT8 flow '{}', the external flows '{}' and '{}' are both called \
                         '{}'; give one a different instance name",
                        current_flow.name,
                        existing_path,
                        external_path,
                        instance_name
                    );
                }
                if *existing_bypassed != bypassed {
                    bail!(
                        "In SMT8 flow '{}', the external flow '{}' is called both with and \
                         without bypass; use consistent bypass settings or distinct instance names",
                        current_flow.name,
                        instance_name
                    );
                }
            } else {
                current_flow
                    .declared_external_flows
                    .insert(instance_name.to_owned(), (external_path.clone(), bypassed));
                current_flow.sub_flows.push((
                    instance_name.to_owned(),
                    SubFlowTarget::External(external_path),
                ));
                if bypassed {
                    current_flow
                        .bypassed_sub_flows
                        .insert(instance_name.to_owned());
                }
                let normalized = crate::prog_gen::processors::normalize_flow_name(instance_name);
                current_flow.record_declared_sub_flow(
                    normalized,
                    DeclaredSubFlow {
                        instance: instance_name.to_owned(),
                        flow_data: FlowData::default(),
                        auto_result_branches,
                        auto_result_flags,
                    },
                );
            }
        }
        if !self.resources_block {
            {
                let current_flow = self.flow_stack.last_mut().unwrap();
                for (key, value) in &params {
                    current_flow.execute_line(format!("{}.{} = {};", instance_name, key, value));
                }
                current_flow.execute_line(format!("{}.execute();", instance_name));
            }
            self.render_result_branches(&node.children, instance_name, false)?;
        }
        Ok(())
    }

    fn render_repeated_sub_flow(&mut self, target_name: &str, node: &Node<PGM>) -> Result<()> {
        Self::validate_call_only_children(
            &node.children,
            &format!("A repeated sub-flow '{}'", target_name),
        )?;
        if self.resources_block {
            return Ok(());
        }
        let normalized = crate::prog_gen::processors::normalize_flow_name(target_name);
        let declared = {
            let current_flow = self.flow_stack.last().unwrap();
            let is_exact_external = current_flow
                .declared_external_flows
                .contains_key(target_name);
            if !is_exact_external {
                if let Some(&count) = current_flow.existing_flow_counter.get(&normalized) {
                    if count > 0 {
                        bail!(
                            "In SMT8 flow '{}', cannot repeat sub-flow '{}' because {} sub-flows \
                             with that name have been declared; give them distinct names or repeat \
                             the numbered instance name",
                            current_flow.name,
                            target_name,
                            count + 1
                        );
                    }
                }
            }
            let idx = current_flow
                .declared_sub_flows_by_instance
                .get(target_name)
                .or_else(|| current_flow.declared_sub_flows_by_name.get(&normalized))
                .copied();
            match idx {
                Some(idx) => current_flow.declared_sub_flows[idx].clone(),
                None => bail!(
                    "In SMT8 flow '{}', cannot repeat sub-flow '{}' because no sub-flow or flow \
                     group with that name has been declared in this flow",
                    current_flow.name,
                    target_name
                ),
            }
        };
        let has_own_results = Self::has_result_branches(&node.children);
        if !has_own_results && !declared.auto_result_flags.is_empty() {
            let current_flow = self.flow_stack.last_mut().unwrap();
            for flag in &declared.auto_result_flags {
                current_flow.execute_line(format!("{} = -1;", flag));
            }
        }
        self.emit_sub_flow_execution(&declared.instance, &declared.flow_data);
        if has_own_results {
            self.render_result_branches(&node.children, &declared.instance, false)?;
        } else if !declared.auto_result_branches.is_empty() {
            self.render_result_branches(&declared.auto_result_branches, &declared.instance, false)?;
        }
        Ok(())
    }

    /// Renders the content of a test's OnPassed or OnFailed branch into a buffer
    fn render_result_branch(
        &mut self,
        branch: &Node<PGM>,
        suppress_bins: bool,
    ) -> Result<Vec<String>> {
        let original_render_bins = {
            let current_flow = self.flow_stack.last_mut().unwrap();
            let original_render_bins = current_flow.render_bins;
            current_flow.start_execute_buffer();
            if suppress_bins {
                current_flow.render_bins = false;
            }
            original_render_bins
        };
        branch.process_children(self)?;
        let current_flow = self.flow_stack.last_mut().unwrap();
        current_flow.render_bins = original_render_bins;
        Ok(current_flow.finish_execute_buffer())
    }

    /// Renders a test's result branches. A test with both passed and failed content renders
    /// them as `if (<test>.pass) { ... } else { ... }`.
    fn render_result_branches(
        &mut self,
        children: &Vec<Box<Node<PGM>>>,
        subject_name: &str,
        suppress_bins: bool,
    ) -> Result<()> {
        let mut passed: Vec<String> = vec![];
        let mut failed: Vec<String> = vec![];
        // The passed branches are rendered first, whatever their order in the AST, since they are
        // written first, `if (<subject>.pass) { <passed> } else { <failed> }`, and something
        // declared in one, e.g. a sub-flow, may be repeated in the other
        for branch in children {
            if matches!(&branch.attrs, PGM::OnPassed(_)) {
                passed.extend(self.render_result_branch(branch, suppress_bins)?);
            }
        }
        for branch in children {
            if matches!(&branch.attrs, PGM::OnFailed(_)) {
                failed.extend(self.render_result_branch(branch, suppress_bins)?);
            }
        }
        let current_flow = self.flow_stack.last_mut().unwrap();
        if !passed.is_empty() {
            current_flow.execute_line(format!("if ({}.pass) {{", subject_name));
            current_flow.flush_buffered_execute_lines(passed, 1);
            if !failed.is_empty() {
                current_flow.execute_line("} else {".to_string());
                current_flow.flush_buffered_execute_lines(failed, 1);
            }
            current_flow.execute_line("}".to_string());
        } else if !failed.is_empty() {
            current_flow.execute_line(format!("if (!{}.pass) {{", subject_name));
            current_flow.flush_buffered_execute_lines(failed, 1);
            current_flow.execute_line("}".to_string());
        }
        Ok(())
    }

    fn write_param_value<W: Write>(
        f: &mut W,
        indent: usize,
        name: &str,
        value: &ParamValue,
    ) -> Result<()> {
        let indent = "    ".repeat(indent);
        match value {
            ParamValue::String(v) | ParamValue::Any(v) => {
                writeln!(f, "{}{} = \"{}\";", indent, name, v)?;
            }
            ParamValue::Class(v) => {
                writeln!(f, "{}{} = {};", indent, name, v)?;
            }
            ParamValue::List(values) => {
                let values = values
                    .iter()
                    .map(Self::format_list_item)
                    .collect::<Result<Vec<String>>>()?
                    .join(", ");
                writeln!(f, "{}{} = #[{}];", indent, name, values)?;
            }
            ParamValue::Int(v) => {
                writeln!(f, "{}{} = {};", indent, name, v)?;
            }
            ParamValue::UInt(v) => {
                writeln!(f, "{}{} = {};", indent, name, v)?;
            }
            ParamValue::Float(v) => {
                writeln!(f, "{}{} = {};", indent, name, Self::format_plain_float(*v))?;
            }
            ParamValue::Current(v) => {
                writeln!(
                    f,
                    "{}{} = \"{}[A]\";",
                    indent,
                    name,
                    Self::format_number(*v)
                )?;
            }
            ParamValue::Voltage(v) => {
                writeln!(
                    f,
                    "{}{} = \"{}[V]\";",
                    indent,
                    name,
                    Self::format_number(*v)
                )?;
            }
            ParamValue::Time(v) => {
                writeln!(
                    f,
                    "{}{} = \"{}[s]\";",
                    indent,
                    name,
                    Self::format_number(*v)
                )?;
            }
            ParamValue::Frequency(v) => {
                writeln!(
                    f,
                    "{}{} = \"{}[Hz]\";",
                    indent,
                    name,
                    Self::format_number(*v)
                )?;
            }
            ParamValue::Bool(v) => {
                writeln!(
                    f,
                    "{}{} = {};",
                    indent,
                    name,
                    if *v { "true" } else { "false" }
                )?;
            }
        }
        Ok(())
    }

    fn format_list_item(value: &ParamValue) -> Result<String> {
        Ok(match value {
            ParamValue::String(v) | ParamValue::Any(v) => format!("\"{}\"", v),
            ParamValue::Class(v) => v.clone(),
            ParamValue::Int(v) => v.to_string(),
            ParamValue::UInt(v) => v.to_string(),
            ParamValue::Float(v) => Self::format_plain_float(*v),
            ParamValue::Current(v) => format!("\"{}[A]\"", Self::format_number(*v)),
            ParamValue::Voltage(v) => format!("\"{}[V]\"", Self::format_number(*v)),
            ParamValue::Time(v) => format!("\"{}[s]\"", Self::format_number(*v)),
            ParamValue::Frequency(v) => format!("\"{}[Hz]\"", Self::format_number(*v)),
            ParamValue::Bool(v) => if *v { "true" } else { "false" }.to_string(),
            ParamValue::List(_) => bail!("Nested parameter lists cannot be rendered"),
        })
    }

    fn write_setup_ref_value<W: Write>(
        f: &mut W,
        indent: usize,
        name: &str,
        value: &SetupRefValue,
    ) -> Result<()> {
        let indent = "    ".repeat(indent);
        match value {
            SetupRefValue::Single(sr) => {
                let v = sr.reference();
                if !crate::prog_gen::is_dotted_identifier(v) {
                    bail!(
                        "Invalid setupRef target '{}' for parameter '{}': must be a dotted identifier",
                        v,
                        name
                    );
                }
                writeln!(f, "{}{} = setupRef({});", indent, name, v)?;
            }
            SetupRefValue::List(items) => {
                let formatted = items
                    .iter()
                    .map(Self::format_setup_ref_list_item)
                    .collect::<Result<Vec<String>>>()?;
                writeln!(f, "{}{} = #[{}];", indent, name, formatted.join(", "))?;
            }
        }
        Ok(())
    }

    fn format_setup_ref_list_item(item: &SetupRefListItem) -> Result<String> {
        match item {
            SetupRefListItem::SetupRef(sr) => {
                let v = sr.reference();
                if !crate::prog_gen::is_dotted_identifier(v) {
                    bail!(
                        "Invalid setupRef target '{}': must be a dotted identifier",
                        v
                    );
                }
                Ok(format!("setupRef({})", v))
            }
            SetupRefListItem::Param(v) => Self::format_list_item(v),
        }
    }

    /// Renders the parameters of a test suite, or of the given collection item within it
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn render_sorted_contents<W: Write>(
        &self,
        f: &mut W,
        indent: usize,
        item: Option<&TestCollectionItem>,
        values: &IndexMap<String, ParamValue>,
        default_values: &IndexMap<String, ParamValue>,
        render_defaults: Option<&IndexSet<String>>,
        collections: &IndexMap<String, Vec<usize>>,
    ) -> Result<()> {
        let empty_refs: IndexMap<String, SetupRefValue> = IndexMap::new();
        let empty: HashSet<&str> = HashSet::new();
        self.render_sorted_contents_excluding(
            f,
            indent,
            item,
            values,
            default_values,
            render_defaults,
            &empty_refs,
            &empty_refs,
            collections,
            &empty,
        )
    }

    /// Renders the parameters of a test suite, or of the given collection item within it,
    /// leaving out those named in skip_names
    #[allow(clippy::too_many_arguments)]
    fn render_sorted_contents_excluding<W: Write>(
        &self,
        f: &mut W,
        indent: usize,
        item: Option<&TestCollectionItem>,
        values: &IndexMap<String, ParamValue>,
        default_values: &IndexMap<String, ParamValue>,
        render_defaults: Option<&IndexSet<String>>,
        setup_refs: &IndexMap<String, SetupRefValue>,
        default_setup_refs: &IndexMap<String, SetupRefValue>,
        collections: &IndexMap<String, Vec<usize>>,
        skip_names: &HashSet<&str>,
    ) -> Result<()> {
        // A parameter whose value is its default is left out, unless all defaults are rendered
        // or it is one which is rendered regardless, see Test::render_defaults
        let rendered_regardless =
            |name: &String| render_defaults.is_some_and(|names| names.contains(name));
        let omitted = |name: &String, value: &ParamValue| {
            skip_names.contains(name.as_str())
                || (!self.options.render_default_tmparams
                    && !rendered_regardless(name)
                    && default_values
                        .get(name)
                        .is_some_and(|default| default.is_same_value(value)))
        };
        let omitted_setup_ref = |name: &String, value: &SetupRefValue| {
            skip_names.contains(name.as_str())
                || (!self.options.render_default_tmparams
                    && !rendered_regardless(name)
                    && default_setup_refs
                        .get(name)
                        .is_some_and(|default| default.is_same_value(value)))
        };
        let mut names: Vec<String> = values
            .iter()
            .filter_map(|(name, value)| {
                if omitted(name, value) {
                    None
                } else {
                    Some(name.clone())
                }
            })
            .collect();
        for (name, value) in setup_refs {
            if !omitted_setup_ref(name, value) {
                names.push(name.clone());
            }
        }
        for (collection_name, ids) in collections {
            let has_renderable_items = ids.iter().any(|id| {
                self.model
                    .test_collection_items
                    .get(id)
                    .is_some_and(|item| item.available)
            });
            if has_renderable_items {
                names.push(collection_name.clone());
            }
        }
        match (self.o1_formatting, item) {
            // Origen 1 orders a test suite's parameters by the byte order of their names
            // camelized, see o1_param_sort_key()
            (true, None) => names.sort_by(|a, b| {
                o1_param_sort_key(a)
                    .cmp(&o1_param_sort_key(b))
                    .then_with(|| a.cmp(b))
            }),
            // and a collection item's parameters in the order of their definition, followed here
            // by its collections in the order of theirs, anything else follows those by name.
            // A template defines a collection's parameters and its collections in separate maps,
            // so a collection defined between two parameters, which Origen 1 writes in between them,
            // is written after them here.
            (true, Some(item)) => {
                let position = |name: &String| {
                    item.params
                        .get_index_of(name)
                        .or_else(|| {
                            item.collection_defs
                                .get_index_of(name)
                                .map(|i| item.params.len() + i)
                        })
                        .unwrap_or(usize::MAX)
                };
                names.sort_by(|a, b| {
                    position(a)
                        .cmp(&position(b))
                        .then_with(|| Self::alpha_cmp(a, b))
                });
            }
            (false, _) => names.sort_by(|a, b| Self::alpha_cmp(a, b)),
        }
        names.dedup();

        for name in names {
            if let Some(value) = setup_refs.get(&name) {
                if omitted_setup_ref(&name, value) {
                    continue;
                }
                Self::write_setup_ref_value(f, indent, &name, value)?;
                continue;
            }
            if let Some(value) = values.get(&name) {
                if omitted(&name, value) {
                    continue;
                }
                Self::write_param_value(f, indent, &name, value)?;
                continue;
            }

            if let Some(ids) = collections.get(&name) {
                let mut items = ids
                    .iter()
                    .filter_map(|id| self.model.test_collection_items.get(id))
                    .filter(|item| item.available)
                    .collect::<Vec<_>>();
                items.sort_by(|a, b| Self::natural_cmp(&a.instance_id, &b.instance_id));
                for item in items {
                    let indent_str = "    ".repeat(indent);
                    writeln!(
                        f,
                        "{}{}[{}] = {{",
                        indent_str, item.collection_name, item.instance_id
                    )?;
                    let empty_skip: HashSet<&str> = HashSet::new();
                    self.render_sorted_contents_excluding(
                        f,
                        indent + 1,
                        Some(item),
                        &item.values,
                        &item.default_values,
                        None,
                        &item.setup_refs,
                        &item.default_setup_refs,
                        &item.collections,
                        &empty_skip,
                    )?;
                    writeln!(f, "{}}};", indent_str)?;
                }
            }
        }
        Ok(())
    }

    fn method_renders_setup_ref(&self, test: &Test, attr_name: &str) -> bool {
        if let Some(value) = test.setup_refs.get(attr_name) {
            return self.options.render_default_tmparams
                || !test
                    .definition
                    .default_setup_refs
                    .get(attr_name)
                    .is_some_and(|default| default.is_same_value(value));
        }
        false
    }

    /// Resolve a suite's `setup_refs` entries to their effective emitted SMT8 attribute names.
    /// Exact invocation parameters and undeclared custom/dotted suite attributes keep their
    /// verbatim key; non-invocation keys matching a declared parameter (or alias) on the
    /// attached test method resolve to that parameter's canonical emitted name so emission,
    /// method deduplication, and measurement fallback all agree on the same name.
    fn effective_suite_setup_refs<'a>(
        test_invocation: &'a Test,
        attached_test: Option<&'a Test>,
    ) -> IndexMap<&'a str, &'a SetupRefValue> {
        let mut resolved = IndexMap::new();
        for (attr_name, value) in &test_invocation.setup_refs {
            let emitted_name = if test_invocation.definition.params.contains_key(attr_name) {
                attr_name.as_str()
            } else if let Some(test) = attached_test {
                if test.has_param(attr_name) {
                    test.to_param_name(attr_name).unwrap_or(attr_name.as_str())
                } else {
                    attr_name.as_str()
                }
            } else {
                attr_name.as_str()
            };
            resolved.insert(emitted_name, value);
        }
        resolved
    }

    /// Resolve the effective legacy `pattern` fallback for a test suite.
    /// Returns `None` if a typed `SetupRef` override for `measurement.pattern` (on the suite or
    /// its attached method) or a direct `pattern` `SetupRef` overrides the legacy
    /// `measurement.pattern = setupRef(<ns>patterns.<pat>)`
    /// assignment, ensuring each effective `measurement.pattern` is emitted at most once and
    /// pattern bookkeeping stays aligned with the winning assignment.
    fn effective_legacy_pattern(&self, test_invocation: &Test) -> Result<Option<String>> {
        let attached_test = test_invocation.test(&self.model);
        let suite_setup_refs = Self::effective_suite_setup_refs(test_invocation, attached_test);
        if suite_setup_refs.contains_key("measurement.pattern")
            || suite_setup_refs.contains_key("pattern")
        {
            return Ok(None);
        }
        if let Some(test) = attached_test {
            if self.method_renders_setup_ref(test, "measurement.pattern") {
                return Ok(None);
            }
        }
        Ok(test_invocation.get("pattern")?.map(|p| p.to_string()))
    }

    /// Resolve the effective legacy `spec` fallback for a test suite.
    /// Returns `None` if a typed `SetupRef` override for `measurement.specification` (on the suite
    /// or its attached method) or a direct `spec` `SetupRef` overrides the legacy
    /// `measurement.specification = setupRef(<ns>specs.<spec>)`
    /// assignment.
    fn effective_legacy_spec(&self, test_invocation: &Test) -> Result<Option<String>> {
        let attached_test = test_invocation.test(&self.model);
        let suite_setup_refs = Self::effective_suite_setup_refs(test_invocation, attached_test);
        if suite_setup_refs.contains_key("measurement.specification")
            || suite_setup_refs.contains_key("spec")
        {
            return Ok(None);
        }
        if let Some(test) = attached_test {
            if self.method_renders_setup_ref(test, "measurement.specification") {
                return Ok(None);
            }
        }
        Ok(test_invocation.get("spec")?.map(|p| p.to_string()))
    }

    fn current_flow_path(&self) -> Option<String> {
        if self.flow_stack.is_empty() || self.flow_stack.len() == 1 {
            None
        } else {
            let mut p = "".to_string();
            for f in &self.flow_stack[1..self.flow_stack.len()] {
                if p.is_empty() {
                    p = f.instance.to_string();
                } else {
                    p = format!("{}.{}", p, f.instance);
                }
            }
            Some(p)
        }
    }

    #[cfg(test)]
    fn open_flow_file(&mut self, name: &str, flow_data: FlowData) -> Result<()> {
        self.open_flow_file_with_options(name, flow_data, None)
    }

    fn open_flow_file_with_options(
        &mut self,
        name: &str,
        flow_data: FlowData,
        file_options: Option<&crate::ast::FlowFileOptions>,
    ) -> Result<()> {
        let file_beside_caller = file_options.map_or(false, |o| o.file_beside_caller);
        let explicit_file_name = file_options.and_then(|o| o.file_name.clone());
        if let Some(ref custom) = explicit_file_name {
            crate::prog_gen::flow_api::validate_flow_file_name(custom)?;
        }
        let is_top_level = self.flow_stack.is_empty();
        let omit_if_empty = is_top_level && file_options.map_or(false, |o| o.omit_if_empty);

        // Create a clean name where each run of spaces is an underscore, keeping any underscores
        // of the name itself, e.g. a MAIN__RETEST sub-flow. The logical flow name is upper case,
        // its instance name keeps its case when asked.
        let (logical_name, instance) = if let Some(current_flow) = self.flow_stack.last_mut() {
            let (logical_name, instance) = crate::prog_gen::processors::allocate_sub_flow_names(
                name,
                self.keep_sub_flow_instance_case,
                &mut current_flow.existing_flow_counter,
            );
            if current_flow.declared_external_flows.contains_key(&instance) {
                bail!(
                    "In SMT8 flow '{}', the sub-flow (or flow group) '{}' has the same instance \
                     name as an external flow; rename one of them",
                    current_flow.name,
                    instance
                );
            }
            (logical_name, instance)
        } else {
            let mut empty_counter = HashMap::new();
            crate::prog_gen::processors::allocate_sub_flow_names(
                name,
                self.keep_sub_flow_instance_case,
                &mut empty_counter,
            )
        };
        let file_stem = explicit_file_name.unwrap_or_else(|| logical_name.clone());
        let (flow_path, child_dir) = match self.flow_stack.last() {
            // The directory is created when the file is written, see FileWriter
            Some(f) => {
                let dir = if file_beside_caller {
                    f.path.parent().unwrap().to_path_buf()
                } else {
                    f.child_dir.clone()
                };
                (
                    dir.join(format!("{}.flow", file_stem)),
                    f.child_dir.join(logical_name.to_lowercase()),
                )
            }
            None => (
                self.output_dir.join(format!("{}.flow", file_stem)),
                self.output_dir.join(logical_name.to_lowercase()),
            ),
        };
        self.flow_stack.push(FlowFile {
            name: file_stem,
            logical_name,
            instance,
            path: flow_path,
            child_dir,
            omit_if_empty,
            render_bins: true,
            limits_start: self
                .limits_file
                .as_ref()
                .map(|l| l.contents.len())
                .unwrap_or(0),
            flow_data,
            ..Default::default()
        });
        Ok(())
    }

    /// Returns the explicit `bypass` boolean set on a test invocation, or `None` if unset.
    fn explicit_suite_bypass(
        test_invocation: &crate::prog_gen::model::Test,
    ) -> Result<Option<bool>> {
        if !test_invocation.has_param("bypass") {
            return Ok(None);
        }
        match test_invocation.get("bypass")? {
            Some(v) => Ok(Some(v.to_bool()?)),
            None => Ok(None),
        }
    }

    /// Returns true if the given test invocation has `bypass = true`.
    fn suite_is_bypassed(test_invocation: &crate::prog_gen::model::Test) -> Result<bool> {
        Ok(Self::explicit_suite_bypass(test_invocation)?.unwrap_or(false))
    }

    fn write_test_limits_row(
        &mut self,
        test_name: &str,
        tname: Option<&str>,
        test_number: &str,
        lo_limit: &str,
        hi_limit: &str,
        bin: Option<usize>,
        softbin: Option<usize>,
    ) -> Result<()> {
        let row = Self::format_test_limits_row(
            self.current_flow_path().as_deref(),
            test_name,
            tname,
            test_number,
            lo_limit,
            hi_limit,
            bin,
            softbin,
        );
        writeln!(&mut self.limits_file.as_mut().unwrap().contents, "{}", row)?;
        Ok(())
    }

    /// Returns a test's row of the limits file, without its line ending
    fn format_test_limits_row(
        flow_path: Option<&str>,
        test_name: &str,
        tname: Option<&str>,
        test_number: &str,
        lo_limit: &str,
        hi_limit: &str,
        bin: Option<usize>,
        softbin: Option<usize>,
    ) -> String {
        let test_path = match flow_path {
            Some(p) => format!("{}.{}", p, test_name),
            None => test_name.to_string(),
        };
        let b = if let Some(softbin) = softbin {
            softbin.to_string()
        } else if let Some(bin) = bin {
            bin.to_string()
        } else {
            "".to_string()
        };
        // Test Suite,Test,Test Number,Test Text,Low Limit,High Limit,Unit,Soft Bin
        let test_text = if let Some(test_name_alt) = tname {
            format!("{}.{}", test_name, test_name_alt)
        } else {
            test_name.to_string()
        };
        format!(
            "{},{},{},{},{},{},,{}",
            test_path,
            tname.unwrap_or(test_name),
            test_number,
            &test_text,
            lo_limit,
            hi_limit,
            b
        )
    }

    /// Validates that a separate test invocation object repeated by name does not specify
    /// suite-level settings or limits that conflict with the already-declared suite.
    fn check_repeat_suite_compatibility(
        &self,
        flow_name: &str,
        suite_name: &str,
        declared_invocation: &crate::prog_gen::model::Test,
        repeat_invocation: &crate::prog_gen::model::Test,
    ) -> Result<()> {
        let declared_bypass = Self::suite_is_bypassed(declared_invocation)?;
        if let Some(repeat_bypass) = Self::explicit_suite_bypass(repeat_invocation)? {
            if repeat_bypass != declared_bypass {
                bail!(
                    "In SMT8 flow '{}', repeated test suite '{}' sets bypass = {}, which conflicts with the already-declared suite '{}' (bypass = {})",
                    flow_name,
                    suite_name,
                    repeat_bypass,
                    suite_name,
                    declared_bypass
                );
            }
        }
        let declared_pattern = declared_invocation.get("pattern")?.map(|p| p.to_string());
        if let Some(repeat_pattern) = repeat_invocation.get("pattern")?.map(|p| p.to_string()) {
            if declared_pattern.as_deref() != Some(repeat_pattern.as_str()) {
                bail!(
                    "In SMT8 flow '{}', repeated test suite '{}' sets pattern = '{}', which conflicts with the already-declared suite '{}' (pattern = {:?})",
                    flow_name,
                    suite_name,
                    repeat_pattern,
                    suite_name,
                    declared_pattern
                );
            }
        }
        let declared_spec = declared_invocation.get("spec")?.map(|s| s.to_string());
        if let Some(repeat_spec) = repeat_invocation.get("spec")?.map(|s| s.to_string()) {
            if declared_spec.as_deref() != Some(repeat_spec.as_str()) {
                bail!(
                    "In SMT8 flow '{}', repeated test suite '{}' sets spec = '{}', which conflicts with the already-declared suite '{}' (spec = {:?})",
                    flow_name,
                    suite_name,
                    repeat_spec,
                    suite_name,
                    declared_spec
                );
            }
        }
        if let Some(repeat_test) = repeat_invocation.test(&self.model) {
            let declared_test = declared_invocation.test(&self.model).ok_or_else(|| {
                crate::Error::new(&format!(
                    "In SMT8 flow '{}', repeated test suite '{}' specifies a test method, which conflicts with the already-declared suite '{}' (no test method)",
                    flow_name, suite_name, suite_name
                ))
            })?;
            if repeat_test.class_name != declared_test.class_name {
                bail!(
                    "In SMT8 flow '{}', repeated test suite '{}' uses test method class {:?}, which conflicts with the already-declared suite '{}' ({:?})",
                    flow_name,
                    suite_name,
                    repeat_test.class_name,
                    suite_name,
                    declared_test.class_name
                );
            }
            // The test method parameters are compared as they are rendered
            let no_skip: HashSet<&str> = HashSet::new();
            let render_body = |test: &Test| -> Result<Vec<u8>> {
                let mut body: Vec<u8> = Vec::new();
                self.render_sorted_contents_excluding(
                    &mut body,
                    3,
                    None,
                    &test.values,
                    &test.definition.default_values,
                    Some(&test.render_defaults),
                    &test.setup_refs,
                    &test.definition.default_setup_refs,
                    &test.collections,
                    &no_skip,
                )?;
                Ok(body)
            };
            let declared_body = render_body(declared_test)?;
            let repeat_body = render_body(repeat_test)?;
            if repeat_body != declared_body {
                bail!(
                    "In SMT8 flow '{}', repeated test suite '{}' sets test method parameters that conflict with the already-declared suite '{}'",
                    flow_name,
                    suite_name,
                    suite_name
                );
            }
        }
        if repeat_invocation.lo_limit.is_some()
            && repeat_invocation.lo_limit != declared_invocation.lo_limit
        {
            bail!(
                "In SMT8 flow '{}', repeated test suite '{}' sets a low limit that conflicts with the already-declared suite '{}'",
                flow_name,
                suite_name,
                suite_name
            );
        }
        if repeat_invocation.hi_limit.is_some()
            && repeat_invocation.hi_limit != declared_invocation.hi_limit
        {
            bail!(
                "In SMT8 flow '{}', repeated test suite '{}' sets a high limit that conflicts with the already-declared suite '{}'",
                flow_name,
                suite_name,
                suite_name
            );
        }
        if repeat_invocation.tname.is_some() && repeat_invocation.tname != declared_invocation.tname
        {
            bail!(
                "In SMT8 flow '{}', repeated test suite '{}' sets test name {:?}, which conflicts with the already-declared suite '{}' ({:?})",
                flow_name,
                suite_name,
                repeat_invocation.tname,
                suite_name,
                declared_invocation.tname
            );
        }
        if repeat_invocation.number.is_some()
            && repeat_invocation.number != declared_invocation.number
        {
            bail!(
                "In SMT8 flow '{}', repeated test suite '{}' sets test number {:?}, which conflicts with the already-declared suite '{}' ({:?})",
                flow_name,
                suite_name,
                repeat_invocation.number,
                suite_name,
                declared_invocation.number
            );
        }
        Ok(())
    }

    /// Emits a repeated execution of an already-declared suite, resolving suite-level limits
    /// through the declared suite while preserving per-run metadata (`bin`, `softbin`, optional
    /// `number_override`).
    fn emit_repeated_suite(
        &mut self,
        node: &Node<PGM>,
        test_name: &str,
        declared_id: usize,
        bin: Option<usize>,
        softbin: Option<usize>,
        number_override: Option<usize>,
    ) -> Result<()> {
        if !self.resources_block && self.options.create_limits_file {
            let (test_number, lo_limit, hi_limit, tname) =
                self.repeated_suite_limits(declared_id, number_override);
            self.write_test_limits_row(
                test_name,
                tname.as_deref(),
                &test_number,
                &lo_limit,
                &hi_limit,
                bin,
                softbin,
            )?;
        }
        if !self.resources_block {
            self.flow_stack
                .last_mut()
                .unwrap()
                .execute_line(format!("{}.execute();", test_name));
            self.render_result_branches(&node.children, test_name, true)?;
        }
        Ok(())
    }

    /// Returns the test number, low and high limits and test name of a repeat's limits row, which
    /// are those of the declared suite, unless the repeat overrides the number
    fn repeated_suite_limits(
        &self,
        declared_id: usize,
        number_override: Option<usize>,
    ) -> (String, String, String, Option<String>) {
        let declared_invocation = &self.model.test_invocations[&declared_id];
        let test_number = number_override
            .or(declared_invocation.number)
            .map(|tn| format!("{}", tn))
            .unwrap_or_default();
        let lo_limit = declared_invocation
            .lo_limit
            .as_ref()
            .map(|l| format!("{}{}", l.value, l.unit_str()))
            .unwrap_or_default();
        let hi_limit = declared_invocation
            .hi_limit
            .as_ref()
            .map(|h| format!("{}{}", h.value, h.unit_str()))
            .unwrap_or_default();
        let tname = declared_invocation.tname.clone();
        (test_number, lo_limit, hi_limit, tname)
    }

    /// Emits a repeat of a suite which the current flow has not declared yet, as
    /// emit_repeated_suite does, with placeholders for what depends on the declaration, see
    /// PendingSuiteRepeat. `repeat_id` is the invocation ID of a PGM::Test repeat, whose suite
    /// name is not known until then, it may be a numbered one.
    fn emit_pending_repeated_suite(
        &mut self,
        node: &Node<PGM>,
        repeat_id: Option<usize>,
        name: &str,
        bin: Option<usize>,
        softbin: Option<usize>,
        number_override: Option<usize>,
    ) -> Result<()> {
        let marker = PendingSuiteRepeat::MARKER;
        let n = self.pending_suite_repeat_count;
        self.pending_suite_repeat_count += 1;
        let name_token = repeat_id.map(|_| format!("{}SMT8_REPEAT_{}{}", marker, n, marker));
        let limits_token = if !self.resources_block && self.options.create_limits_file {
            let token = format!("{}SMT8_REPEAT_LIMITS_{}{}", marker, n, marker);
            writeln!(
                &mut self.limits_file.as_mut().unwrap().contents,
                "{}",
                token
            )?;
            Some(token)
        } else {
            None
        };
        let subject = name_token.clone().unwrap_or_else(|| name.to_string());
        let flow_path = self.current_flow_path();
        self.flow_stack
            .last_mut()
            .unwrap()
            .pending_suite_repeats
            .push(PendingSuiteRepeat {
                repeat_id,
                name: name.to_string(),
                name_token,
                limits_token,
                flow_path,
                bin,
                softbin,
                number_override,
            });
        if !self.resources_block {
            self.flow_stack
                .last_mut()
                .unwrap()
                .execute_line(format!("{}.execute();", subject));
            self.render_result_branches(&node.children, &subject, true)?;
        }
        Ok(())
    }

    /// Resolves the repeats of the current flow file which were rendered before the suite they
    /// repeat, now that all of its suites are declared, see PendingSuiteRepeat
    fn resolve_pending_suite_repeats(&mut self) -> Result<()> {
        let pending =
            std::mem::take(&mut self.flow_stack.last_mut().unwrap().pending_suite_repeats);
        let mut names: HashMap<String, String> = HashMap::new();
        let mut rows: HashMap<String, String> = HashMap::new();
        for repeat in &pending {
            let current_flow = self.flow_stack.last().unwrap();
            // Looked up as when the repeat is rendered after the declaration
            let declared = repeat
                .repeat_id
                .and_then(|id| {
                    current_flow
                        .declared_suite_by_id
                        .get(&id)
                        .map(|name| (name.clone(), id))
                })
                .or_else(|| {
                    current_flow
                        .declared_suites
                        .get(&repeat.name)
                        .map(|id| (repeat.name.clone(), *id))
                });
            let (test_name, declared_id) = match declared {
                Some(declared) => declared,
                None => bail!(
                    "In SMT8 flow '{}', cannot repeat test suite '{}' because it has not been declared in this flow",
                    current_flow.name,
                    repeat.name
                ),
            };
            if let Some(repeat_id) = repeat.repeat_id {
                if repeat_id != declared_id {
                    self.check_repeat_suite_compatibility(
                        &current_flow.name,
                        &test_name,
                        &self.model.test_invocations[&declared_id],
                        &self.model.test_invocations[&repeat_id],
                    )?;
                }
            }
            if let Some(token) = &repeat.limits_token {
                let (test_number, lo_limit, hi_limit, tname) =
                    self.repeated_suite_limits(declared_id, repeat.number_override);
                rows.insert(
                    token.clone(),
                    Self::format_test_limits_row(
                        repeat.flow_path.as_deref(),
                        &test_name,
                        tname.as_deref(),
                        &test_number,
                        &lo_limit,
                        &hi_limit,
                        repeat.bin,
                        repeat.softbin,
                    ),
                );
            }
            if let Some(token) = &repeat.name_token {
                names.insert(token.clone(), test_name);
            }
        }
        let current_flow = self.flow_stack.last_mut().unwrap();
        for line in current_flow.execute_lines.iter_mut() {
            if line.contains(PendingSuiteRepeat::MARKER) {
                *line = PendingSuiteRepeat::replace_placeholders(line, &names);
                if line.contains(PendingSuiteRepeat::MARKER) {
                    bail!(
                        "In SMT8 flow '{}', a repeated test suite was not resolved (an Origen Metal bug): {:?}",
                        current_flow.name,
                        line
                    );
                }
            }
        }
        if !rows.is_empty() {
            // Only the rows written since this flow was opened can be its placeholders, the
            // placeholders of the flows which call it are left to be resolved when they close
            let limits_start = current_flow.limits_start;
            let limits = self.limits_file.as_mut().unwrap();
            let tail = String::from_utf8(limits.contents.split_off(limits_start))
                .map_err(|e| crate::Error::new(&e.to_string()))?;
            limits.contents.extend_from_slice(
                PendingSuiteRepeat::replace_placeholders(&tail, &rows).as_bytes(),
            );
        }
        Ok(())
    }

    fn close_flow_file(&mut self, namespace: Option<String>) -> Result<FlowFile> {
        self.resolve_pending_suite_repeats()?;
        let flow_file = self.flow_stack.pop().unwrap();
        flow_file.check_instance_names(self.keep_sub_flow_instance_case)?;
        let init_flags: Vec<String> = if self.o1_formatting {
            // Only the flags which this flow sets itself are initialized, as Origen 1 does, not those
            // which it only declares as outputs, which a test method sets natively. Also a test's
            // result which this flow holds for a sub-flow which reads it, so that the reader gets
            // -1 when the sub-flow which runs the test is skipped, unless it is passed in.
            let data = &flow_file.flow_data;
            let mut flags: Vec<String> = data
                .set_flags
                .iter()
                .chain(
                    data.held_for_readers
                        .iter()
                        .filter(|v| !data.is_input(v) && !data.set_flags.contains(*v)),
                )
                .cloned()
                .collect();
            flags.sort();
            flags
        } else {
            let data = &flow_file.flow_data;
            flow_file
                .flow_data
                .sorted_modified_flags()
                .into_iter()
                .filter(|v| !(data.held_for_readers.contains(v) && data.is_input(v)))
                .collect()
        };
        let setup_empty = flow_file.test_ids.is_empty() && flow_file.sub_flows.is_empty();
        let execute_empty = init_flags.is_empty()
            && flow_file.execute_lines.is_empty()
            && (self.o1_formatting || flow_file.flow_data.output_flags.is_empty());
        if flow_file.omit_if_empty
            && setup_empty
            && execute_empty
            && flow_file.flow_data.output_flags.is_empty()
        {
            if self.flow_stack.is_empty() {
                self.limits_file = None;
            }
            return Ok(flow_file);
        }
        if !self.written_paths.insert(flow_file.path.clone()) {
            let rel = flow_file
                .path
                .strip_prefix(&self.output_dir)
                .unwrap_or(&flow_file.path)
                .display()
                .to_string();
            bail!(
                "SMT8 flow '{}' cannot write flow file '{}': another flow already writes that path",
                flow_file.logical_name,
                rel
            );
        }
        let namespace = {
            match namespace {
                Some(n) => format!("{}.", n),
                None => "".to_string(),
            }
        };
        let calls_prefix = match &self.calls_package_prefix {
            Some(p) => format!("{}.", p),
            None => String::new(),
        };
        // Written by self.writer once complete
        let mut f: Vec<u8> = Vec::new();
        self.generated_files.push(flow_file.path.clone());

        writeln!(&mut f, "flow {} {{", flow_file.name)?;
        // Remove any vars from input_vars that are also in output_vars
        let sorted_input_vars = flow_file.flow_data.sorted_input_vars();
        for v in &sorted_input_vars {
            // Maybe typing is needed here later?
            if v == "JOB" {
                writeln!(&mut f, "    in {} = \"\";", v)?;
            } else {
                writeln!(&mut f, "    in {} = -1;", v)?;
            }
        }
        if !sorted_input_vars.is_empty() {
            writeln!(&mut f, "")?;
        }
        //// If not the top-level flow itself
        //if !self.flow_stack.is_empty() {
        for v in flow_file.flow_data.sorted_output_flags() {
            writeln!(&mut f, "    out {} = -1;", v)?;
        }
        if !flow_file.flow_data.output_flags.is_empty() {
            writeln!(&mut f, "")?;
        }
        //}
        writeln!(&mut f, "    setup {{")?;
        // sort the test suites by the name to ensure consistent ordering in the setup section
        let mut sorted_test_ids = flow_file.test_ids.clone();
        sorted_test_ids.sort_by_key(|(test_name, _)| test_name.clone());
        for (test_name, tid) in &sorted_test_ids {
            let test_invocation = &self.model.test_invocations[tid];
            //if flow_file.name == "ERASE_VFY" {
            //    dbg!(test_invocation);
            //}
            if let Some(test) = test_invocation.test(&self.model) {
                //if flow_file.name == "ERASE_VFY" {
                //    dbg!(test);
                //}
                writeln!(
                    &mut f,
                    "        suite {} calls {} {{",
                    test_name,
                    test.class_name.as_ref().unwrap()
                )?;
                let suite_setup_refs =
                    Self::effective_suite_setup_refs(test_invocation, Some(test));
                let suite_skip_names: HashSet<&str> = suite_setup_refs.keys().copied().collect();
                if let Some(pattern) = self.effective_legacy_pattern(test_invocation)? {
                    writeln!(
                        &mut f,
                        "            measurement.pattern = setupRef({}patterns.{});",
                        &namespace, pattern
                    )?;
                }
                if let Some(spec) = self.effective_legacy_spec(test_invocation)? {
                    writeln!(
                        &mut f,
                        "            measurement.specification = setupRef({}specs.{});",
                        &namespace, spec
                    )?;
                }
                for (attr_name, value) in &suite_setup_refs {
                    Self::write_setup_ref_value(&mut f, 3, attr_name, value)?;
                }
                self.render_sorted_contents_excluding(
                    &mut f,
                    3,
                    None,
                    &test.values,
                    &test.definition.default_values,
                    Some(&test.render_defaults),
                    &test.setup_refs,
                    &test.definition.default_setup_refs,
                    &test.collections,
                    &suite_skip_names,
                )?;
                if self.emit_suite_bypass && Self::suite_is_bypassed(test_invocation)? {
                    writeln!(&mut f, "            bypass = true;")?;
                }
                writeln!(&mut f, "        }}")?;
            }
            writeln!(&mut f, "")?;
        }
        for (instance, target) in &flow_file.sub_flows {
            let call = match target {
                SubFlowTarget::Local(rel_dotted) => format!(
                    "        flow {} calls {}{}{}.{} {{",
                    instance, calls_prefix, &namespace, self.flow_package, rel_dotted
                ),
                SubFlowTarget::External(external_path) => {
                    format!("        flow {} calls {} {{", instance, external_path)
                }
            };
            if flow_file.bypassed_sub_flows.contains(instance) {
                writeln!(&mut f, "{}", call)?;
                writeln!(&mut f, "            bypass = true;")?;
                writeln!(&mut f, "        }}")?;
            } else {
                writeln!(&mut f, "{} }}", call)?;
            }
        }
        writeln!(&mut f, "    }}")?;
        writeln!(&mut f, "")?;
        writeln!(&mut f, "    execute {{")?;
        for v in &init_flags {
            writeln!(&mut f, "        {} = -1;", v)?;
        }
        if self.o1_formatting {
            if !init_flags.is_empty() {
                writeln!(&mut f, "")?;
            }
        } else if !flow_file.flow_data.output_flags.is_empty() {
            writeln!(&mut f, "")?;
        }
        for line in &flow_file.execute_lines {
            writeln!(&mut f, "        {}", line)?;
        }
        writeln!(&mut f, "    }}")?;
        writeln!(&mut f, "}}")?;
        self.writer.write(flow_file.path.clone(), f);
        if self.flow_stack.is_empty() {
            if let Some(limits) = self.limits_file.take() {
                if limits
                    .contents
                    .contains(&(PendingSuiteRepeat::MARKER as u8))
                {
                    bail!(
                        "In SMT8 flow '{}', the limits row of a repeated test suite was not resolved (an Origen Metal bug)",
                        flow_file.name
                    );
                }
                self.generated_files.insert(0, limits.path.clone());
                self.writer.write(limits.path, limits.contents);
            }
        }
        Ok(flow_file)
    }
}

impl Processor<PGM> for FlowGenerator {
    fn on_node(&mut self, node: &Node<PGM>) -> crate::Result<Return<PGM>> {
        let result = match &node.attrs {
            PGM::ResourcesFilename(name, kind) => {
                self.model.set_resources_filename(name.to_owned(), kind);
                Return::Unmodified
            }
            PGM::Namespace(namespace) => {
                self.namespaces.push(namespace.to_owned());
                Return::None
            }
            PGM::Flow(name) => {
                log_debug!("Rendering flow '{}' for V93k SMT8", name);

                if self.options.create_limits_file {
                    let path = self.limits_dir.join(format!(
                        "Main.{}_Tests.csv",
                        name.replace(" ", "_").to_uppercase()
                    ));
                    let mut contents = Vec::new();
                    writeln!(
                        &mut contents,
                        "Test Suite,Test,Test Number,Test Text,Low Limit,High Limit,Unit,Soft Bin"
                    )?;
                    writeln!(&mut contents, ",,,,default,default")?;
                    self.limits_file = Some(LimitsFile { path, contents });
                }

                self.name = name.to_owned();
                self.model.select_flow(name)?;
                let flow_data = if let PGM::FlowData(fdata) = &node.children[0].attrs {
                    (**fdata).clone()
                } else {
                    FlowData::default()
                };
                self.open_flow_file_with_options(name, flow_data, node.flow_file_options())?;
                node.process_children(self)?;
                self.close_flow_file(self.namespaces.last().cloned())?;

                Return::None
            }
            PGM::BypassSubFlows => {
                let orig = self.bypass_sub_flows;
                self.bypass_sub_flows = true;
                node.process_children(self)?;
                self.bypass_sub_flows = orig;
                Return::None
            }
            PGM::FlowDescription(desc) => {
                if self.flow_stack.len() == 1 {
                    self.description = Some(desc.to_owned());
                }
                Return::None
            }
            PGM::FlowNameOverride(name) => {
                if self.flow_stack.len() == 1 {
                    self.name_override = Some(name.to_owned());
                }
                Return::None
            }
            PGM::SubFlow(name, _fid) => {
                if node.is_external_flow() {
                    log_debug!("Rendering external flow call '{}'", name);
                    self.render_external_flow_call(name, node)?;
                    return Ok(Return::None);
                }
                if node.is_repeated_flow() {
                    log_debug!("Rendering repeated sub-flow '{}'", name);
                    self.render_repeated_sub_flow(name, node)?;
                    return Ok(Return::None);
                }
                log_debug!("Rendering sub-flow '{}'", name);
                let flow_data = if let PGM::FlowData(fdata) = &node.children[0].attrs {
                    (**fdata).clone()
                } else {
                    FlowData::default()
                };
                self.open_flow_file_with_options(name, flow_data, node.flow_file_options())?;
                let orig = self.sub_flow_open;
                self.sub_flow_open = true;
                let flow = self.render_flow_content(node)?;
                self.sub_flow_open = orig;
                if self.call_flow(&flow, &node.children) {
                    self.render_result_branches(&node.children, &flow.instance, false)?;
                }
                Return::None
            }
            PGM::Group(name, _, kind, _) => {
                if kind == &GroupType::Flow {
                    log_debug!("Rendering group '{}'", name);
                    let flow_data = if let PGM::FlowData(fdata) = &node.children[0].attrs {
                        (**fdata).clone()
                    } else {
                        FlowData::default()
                    };
                    self.open_flow_file_with_options(name, flow_data, node.flow_file_options())?;
                    let flow = self.render_flow_content(node)?;
                    if self.call_flow(&flow, &node.children) {
                        self.render_result_branches(&node.children, &flow.instance, false)?;
                    }
                } else {
                    node.process_children(self)?;
                }
                Return::None
            }
            PGM::Log(msg) => {
                self.flow_stack
                    .last_mut()
                    .unwrap()
                    .execute_line(format!("println(\"{}\");", msg));
                Return::None
            }
            PGM::Test(id, _flow_id) => {
                if node.repeat() {
                    let (bin, softbin) = extract_bin(&node.children);
                    let softbin = softbin.or_else(|| node.repeat_softbin());
                    // The declaration, or the suite name if it has not been declared yet
                    let declared = {
                        let test_invocation =
                            self.model.test_invocations.get(id).ok_or_else(|| {
                                crate::Error::new(&format!(
                                    "No test invocation exists with ID '{}'",
                                    id
                                ))
                            })?;
                        let current_flow = self.flow_stack.last().unwrap();
                        let declared = if let Some(declared_name) =
                            current_flow.declared_suite_by_id.get(id)
                        {
                            Ok((declared_name.clone(), *id))
                        } else {
                            let name = match test_invocation.get("name")? {
                                Some(name) => name.to_string(),
                                None => test_invocation.name.clone(),
                            };
                            match current_flow.declared_suites.get(&name) {
                                Some(declared_id) => Ok((name, *declared_id)),
                                // Resolved when the flow is closed, see PendingSuiteRepeat
                                None => Err(name),
                            }
                        };
                        if let Ok((test_name, declared_id)) = &declared {
                            if id != declared_id {
                                let declared_invocation = &self.model.test_invocations[declared_id];
                                self.check_repeat_suite_compatibility(
                                    &current_flow.name,
                                    test_name,
                                    declared_invocation,
                                    test_invocation,
                                )?;
                            }
                        }
                        declared
                    };
                    match declared {
                        Ok((test_name, declared_id)) => self.emit_repeated_suite(
                            node,
                            &test_name,
                            declared_id,
                            bin,
                            softbin,
                            node.repeat_number(),
                        )?,
                        Err(name) => self.emit_pending_repeated_suite(
                            node,
                            Some(*id),
                            &name,
                            bin,
                            softbin,
                            node.repeat_number(),
                        )?,
                    }
                    return Ok(Return::ProcessChildren);
                }
                let mut test_number = "".to_string();
                let mut lo_limit = "".to_string();
                let mut hi_limit = "".to_string();
                let (bin, softbin) = extract_bin(&node.children);
                let (test_name, pattern, tname) = {
                    let test_invocation = &self.model.test_invocations[id];
                    let mut test_name = test_invocation.get("name")?.unwrap().to_string();
                    {
                        let current_flow = self.flow_stack.last_mut().unwrap();
                        if current_flow.existing_test_counter.contains_key(&test_name) {
                            let orig_test_name = test_name.clone();
                            test_name = format!(
                                "{}_{}",
                                test_name,
                                current_flow
                                    .existing_test_counter
                                    .get(&orig_test_name)
                                    .unwrap()
                            );
                            let count = current_flow
                                .existing_test_counter
                                .get(&orig_test_name)
                                .unwrap()
                                + 1;
                            current_flow
                                .existing_test_counter
                                .insert(orig_test_name, count);
                        } else {
                            current_flow
                                .existing_test_counter
                                .insert(test_name.to_owned(), 1);
                        }
                        current_flow.test_ids.push((test_name.clone(), *id));
                        current_flow.declared_suites.insert(test_name.clone(), *id);
                        current_flow
                            .declared_suite_by_id
                            .entry(*id)
                            .or_insert_with(|| test_name.clone());
                        if let Some(tn) = test_invocation.number {
                            test_number = format!("{}", tn);
                        }
                        if let Some(l) = &test_invocation.lo_limit {
                            lo_limit = format!("{}{}", l.value, l.unit_str());
                        }
                        if let Some(h) = &test_invocation.hi_limit {
                            hi_limit = format!("{}{}", h.value, h.unit_str());
                        }
                        //if *id == 6 {
                        //    dbg!(&test_invocation);
                        //    let test = test_invocation.test(&self.model).unwrap();
                        //    dbg!(test);
                        //}
                        (
                            test_name,
                            self.effective_legacy_pattern(test_invocation)?,
                            test_invocation.tname.clone(),
                        )
                    }
                };
                if !self.resources_block && self.options.create_limits_file {
                    self.write_test_limits_row(
                        &test_name,
                        tname.as_deref(),
                        &test_number,
                        &lo_limit,
                        &hi_limit,
                        bin,
                        softbin,
                    )?;
                }
                // Record any pattern reference made by this test in the model
                if let Some(pattern) = pattern {
                    self.model.record_pattern_reference(pattern, None, None);
                }
                if !self.resources_block {
                    self.flow_stack
                        .last_mut()
                        .unwrap()
                        .execute_line(format!("{}.execute();", &test_name));
                    self.render_result_branches(&node.children, &test_name, true)?;
                }
                Return::ProcessChildren
            }
            PGM::TestStr(name, _flow_id, bin, softbin, number) => {
                if node.repeat() {
                    let declared_id = self
                        .flow_stack
                        .last()
                        .unwrap()
                        .declared_suites
                        .get(name)
                        .copied();
                    let (child_bin, child_softbin) = extract_bin(&node.children);
                    let bin = bin.or(child_bin);
                    let softbin = softbin.or(child_softbin).or_else(|| node.repeat_softbin());
                    let number = (*number).or_else(|| node.repeat_number());
                    match declared_id {
                        Some(declared_id) => {
                            self.emit_repeated_suite(node, name, declared_id, bin, softbin, number)?
                        }
                        // Resolved when the flow is closed, see PendingSuiteRepeat
                        None => self
                            .emit_pending_repeated_suite(node, None, name, bin, softbin, number)?,
                    }
                    return Ok(Return::ProcessChildren);
                }
                if !self.resources_block && self.options.create_limits_file {
                    let test_path = match self.current_flow_path() {
                        Some(p) => format!("{}.{}", p, &name),
                        None => name.clone(),
                    };
                    writeln!(
                        &mut self.limits_file.as_mut().unwrap().contents,
                        "{},{},{},{},0,0,,{}",
                        test_path,
                        &name,
                        number.as_ref().map(|n| n.to_string()).unwrap_or_default(),
                        &name,
                        softbin.as_ref().map(|b| b.to_string()).unwrap_or_default()
                    )?;
                }
                self.flow_stack
                    .last_mut()
                    .unwrap()
                    .execute_line(format!("{}.execute();", name));
                self.render_result_branches(&node.children, name, true)?;
                Return::ProcessChildren
            }
            PGM::OnFailed(_) => Return::None, // Handled within the PGMTest handler
            PGM::OnPassed(_) => Return::None, // Handled within the PGMTest handler
            PGM::Else => Return::None,        // Handled by its parent
            PGM::Condition(cond) => match cond {
                FlowCondition::IfPart(_) | FlowCondition::UnlessPart(_) => {
                    bail!("V93K SMT8 flows have no equivalent of a part condition (if_part)")
                }
                FlowCondition::IfJob(jobs) | FlowCondition::UnlessJob(jobs) => {
                    let expression = jobs
                        .iter()
                        .map(|j| {
                            if jobs.len() > 1 {
                                format!("(JOB == \"{}\")", j.to_uppercase())
                            } else {
                                format!("JOB == \"{}\"", j.to_uppercase())
                            }
                        })
                        .collect::<Vec<String>>()
                        .join(" || ");
                    self.render_condition(
                        node,
                        &expression,
                        matches!(cond, FlowCondition::IfJob(_)),
                    )?;
                    Return::None
                }
                FlowCondition::IfEnable(flags)
                | FlowCondition::UnlessEnable(flags)
                | FlowCondition::IfFlag(flags)
                | FlowCondition::UnlessFlag(flags) => {
                    // Formatted as Origen 1 does, each flag of a list is in parentheses, even a
                    // list of one, e.g. if ((A == 1)), unlike a single flag, if (A == 1)
                    let list_form = flags.len() > 1 || (self.o1_formatting && node.list_form());
                    let expression = flags
                        .iter()
                        .map(|f| {
                            if list_form {
                                format!("({} == 1)", f.to_uppercase())
                            } else {
                                format!("{} == 1", f.to_uppercase())
                            }
                        })
                        .collect::<Vec<String>>()
                        .join(" || ");
                    let positive =
                        matches!(cond, FlowCondition::IfEnable(_) | FlowCondition::IfFlag(_));
                    self.render_condition(node, &expression, positive)?;
                    Return::None
                }
                FlowCondition::IfExpr(expression) | FlowCondition::UnlessExpr(expression) => {
                    self.render_condition(
                        node,
                        expression,
                        matches!(cond, FlowCondition::IfExpr(_)),
                    )?;
                    Return::None
                }
                _ => Return::ProcessChildren,
            },
            // A loop within resources only holds the flows which are kept there, it is not
            // executed
            PGM::Loop(..) if self.resources_block => {
                node.process_children(self)?;
                Return::None
            }
            PGM::Loop(count, variable, descending, start) => {
                // The first and last values of the loop variable, joined like this to match
                // hand-written SMT8, e.g. 1..3 and 1 .. count. Computed as i128 so that no start
                // and count can overflow.
                let start = *start as i128;
                let (first, last, sep) = match count {
                    // SMT8 counts down a range whose first value is greater, so 1..0 would run
                    // twice
                    Some(LoopCount::Fixed(0)) => {
                        bail!("A V93K SMT8 loop must repeat at least once, its count is 0")
                    }
                    Some(LoopCount::Fixed(c)) => (
                        start.to_string(),
                        (start + *c as i128 - 1).to_string(),
                        "..",
                    ),
                    Some(LoopCount::Variable(name)) => {
                        let last = match start - 1 {
                            0 => name.to_string(),
                            offset if offset > 0 => format!("{} + {}", name, offset),
                            offset => format!("{} - {}", name, -offset),
                        };
                        (start.to_string(), last, " .. ")
                    }
                    None => bail!(
                        "V93K SMT8 flow generation only supports loops with an iteration count"
                    ),
                };
                let variable = variable.clone().unwrap_or_else(|| "index".to_string());
                // Origen 1 puts the loop's opening brace on its own line
                let brace = if self.o1_formatting { "" } else { " {" };
                {
                    let current_flow = self.flow_stack.last_mut().unwrap();
                    if *descending {
                        current_flow.execute_line(format!(
                            "for ({} : {}{}{}){}",
                            variable, last, sep, first, brace
                        ));
                    } else {
                        current_flow.execute_line(format!(
                            "for ({} : {}{}{}){}",
                            variable, first, sep, last, brace
                        ));
                    }
                    if self.o1_formatting {
                        current_flow.execute_line("{".to_string());
                    }
                    current_flow.indent += 1;
                }
                node.process_children(self)?;
                let current_flow = self.flow_stack.last_mut().unwrap();
                current_flow.indent -= 1;
                current_flow.execute_line("}".to_string());
                Return::None
            }
            PGM::SetVariable(name, value) => {
                let current_flow = self.flow_stack.last_mut().unwrap();
                current_flow.execute_line(format!("{} = {};", name, value));
                Return::None
            }
            // Only declares the variable, see create_flow_data
            PGM::OutputVariable(_)
            | PGM::InputVariable(_)
            | PGM::LocalFlag(_)
            | PGM::LocalVariable(_) => Return::None,
            PGM::SetFlag(flag, state, _is_auto_generated) => {
                let flag = flag.to_uppercase();
                let current_flow = self.flow_stack.last_mut().unwrap();
                if *state {
                    current_flow.execute_line(format!("{} = 1;", &flag));
                } else {
                    current_flow.execute_line(format!("{} = 0;", &flag));
                }
                Return::None
            }
            PGM::Bin(bin, softbin, kind) => {
                let current_flow = self.flow_stack.last_mut().unwrap();
                // Currently only rendering pass bins or those not associated with a test (should come from the bin
                // table if its associated with a test)  (same as O1)
                match kind {
                    BinType::Bad => {
                        if current_flow.render_bins {
                            current_flow
                                .execute_line(format!("addBin({});", softbin.unwrap_or(*bin)));
                        }
                    }
                    BinType::Good => {
                        current_flow.execute_line(format!("addBin({});", softbin.unwrap_or(*bin)));
                    }
                };
                Return::None
            }
            PGM::Render(text) => {
                let current_flow = self.flow_stack.last_mut().unwrap();
                // Use split to preserve empty and trailing lines in the rendered text.
                for line in text.split('\n') {
                    current_flow.execute_line(line.to_owned());
                }
                Return::None
            }
            PGM::Resources => {
                let orig = self.resources_block;
                self.resources_block = true;
                node.process_children(self)?;
                self.resources_block = orig;
                Return::None
            }
            // Only analysed to declare the flow's variables
            PGM::FlowDataOnly => Return::None,
            _ => Return::ProcessChildren,
        };
        Ok(result)
    }

    fn on_processed_node(&mut self, node: &Node<PGM>) -> Result<Return<PGM>> {
        match &node.attrs {
            PGM::Namespace(_) => {
                self.namespaces.pop();
            }
            _ => {}
        }
        // Rendering consumes the input AST for side effects only. Dropping each
        // processed node avoids rebuilding and then discarding a duplicate tree.
        Ok(Return::None)
    }
}

/// The key by which Origen 1 orders a test suite's parameters, the name camelized as
/// ActiveSupport's `camelize(:lower)` does: each word after an underscore is capitalized, its
/// first letter upper case and the rest lower case, e.g. `specSearch.valid_allF` is
/// `specSearch.validAllf` and `specSearch.valid_F2P` is `specSearch.validF2p`, which puts the
/// SpecSearch flags in the order valid_allF, valid_allP, valid_F2P, valid_P2F. Origen 1
/// camelizes the name within its `[name, type]` pair, so its first character is kept as it is.
fn o1_param_sort_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '_' && c != '/' {
            key.push(c);
            continue;
        }
        if c == '/' {
            key.push_str("::");
        }
        let mut first = true;
        while let Some(&w) = chars.peek() {
            if !w.is_ascii_alphanumeric() {
                break;
            }
            chars.next();
            if first {
                key.push(w.to_ascii_uppercase());
                first = false;
            } else {
                key.push(w.to_ascii_lowercase());
            }
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::{run, run_with_empty_else, run_with_options, FileWriter, FlowGenerator, Options};
    use crate::prog_gen::{
        process_flow, FlowCondition, FlowID, GroupType, LoopCount, Model, ParamValue,
        SetupRefListItem, SetupRefValue, SupportedTester, PGM,
    };
    use std::cmp::Ordering;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn files_are_written_with_their_directories() -> crate::Result<()> {
        let dir = tempdir()?;
        let mut writer = FileWriter::new();
        let first = dir.path().join("a").join("b").join("FIRST.flow");
        let second = dir.path().join("a").join("SECOND.flow");
        writer.write(first.clone(), b"first\n".to_vec());
        writer.write(second.clone(), b"second\n".to_vec());
        // The last write of a file wins, as when written in order
        writer.write(second.clone(), b"second again\n".to_vec());
        writer.finish()?;
        assert_eq!(fs::read_to_string(&first)?, "first\n");
        assert_eq!(fs::read_to_string(&second)?, "second again\n");
        Ok(())
    }

    #[test]
    fn file_write_errors_are_returned_when_finished() -> crate::Result<()> {
        let dir = tempdir()?;
        let blocking_file = dir.path().join("not_a_directory");
        fs::write(&blocking_file, "")?;
        let mut writer = FileWriter::new();
        writer.write(blocking_file.join("FLOW.flow"), b"flow\n".to_vec());
        // Writes after an error are not made
        writer.write(dir.path().join("LATER.flow"), b"later\n".to_vec());
        assert!(writer.finish().is_err());
        assert!(!dir.path().join("LATER.flow").exists());
        // Finishing again is fine
        writer.finish()?;
        Ok(())
    }

    /// Makes a FIFO, a write to it is held up until it is read
    #[cfg(unix)]
    fn fifo(path: &std::path::Path) {
        assert!(std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success());
    }

    #[cfg(unix)]
    #[test]
    fn a_held_up_file_system_holds_up_the_generation() -> crate::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempdir()?;
        let gate = dir.path().join("GATE.flow");
        fifo(&gate);
        let queued = AtomicBool::new(false);
        std::thread::scope(|scope| -> crate::Result<()> {
            let generation = scope.spawn(|| -> crate::Result<()> {
                let mut writer = FileWriter::new();
                writer.write(gate.clone(), b"gate\n".to_vec());
                for i in 0..FileWriter::QUEUE_LENGTH + 2 {
                    writer.write(dir.path().join(format!("{}.flow", i)), vec![]);
                }
                queued.store(true, Ordering::SeqCst);
                writer.finish()
            });
            std::thread::sleep(std::time::Duration::from_millis(200));
            let queued_while_held_up = queued.load(Ordering::SeqCst);
            assert_eq!(fs::read_to_string(&gate)?, "gate\n");
            generation.join().unwrap()?;
            assert!(!queued_while_held_up);
            assert!(queued.load(Ordering::SeqCst));
            Ok(())
        })
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_written_before_an_unfinished_writer_is_dropped() -> crate::Result<()> {
        let dir = tempdir()?;
        let gate = dir.path().join("GATE.flow");
        fifo(&gate);
        let late = dir.path().join("LATE.flow");
        let reader = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                fs::read(&gate).unwrap()
            })
        };
        let writer = FileWriter::new();
        writer.write(gate.clone(), b"gate\n".to_vec());
        writer.write(late.clone(), b"late\n".to_vec());
        // As when the generation panics
        drop(writer);
        assert!(late.exists());
        assert_eq!(reader.join().unwrap(), b"gate\n");
        Ok(())
    }

    /// Renders the given flow AST for SMT8 and returns the content of the named flow file
    fn render_flow_file(flow: crate::ast::Node<PGM>, file_name: &str) -> crate::Result<String> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(file_name))
            .expect("expected generated SMT8 flow file");
        Ok(fs::read_to_string(flow_path)?)
    }

    #[test]
    fn opposite_conditions_within_a_loop_are_rendered_as_if_else() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "combined".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(2)), Some("i".to_string()), false, 1 =>
                node!(PGM::Condition, FlowCondition::IfExpr("t.pass".to_string()) =>
                    node!(PGM::SetFlag, "FLAG_B".to_string(), true, false)
                ),
                node!(PGM::Condition, FlowCondition::UnlessExpr("t.pass".to_string()) =>
                    node!(PGM::TestStr, "t_b".to_string(), FlowID::from_str("t_b"), None, None, None)
                )
            )
        );
        let flow = render_flow_file(flow, "COMBINED.flow")?;
        assert!(
            flow.contains(
                "        for (i : 1..2) {\n\
                \x20           if (t.pass) {\n\
                \x20               FLAG_B = 1;\n\
                \x20           } else {\n\
                \x20               t_b.execute();\n\
                \x20           }\n\
                \x20       }\n"
            ),
            "{}",
            flow
        );
        Ok(())
    }

    #[test]
    fn loops_are_rendered_ascending_and_descending() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "loops".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(3)), Some("attempt".to_string()), false, 1 =>
                node!(PGM::TestStr, "looped".to_string(), FlowID::from_str("looped"), None, None, None)
            ),
            node!(PGM::Loop, Some(LoopCount::Fixed(9)), None, true, 1 =>
                node!(PGM::TestStr, "countdown".to_string(), FlowID::from_str("countdown"), None, None, None)
            )
        );
        let flow = render_flow_file(flow, "LOOPS.flow")?;

        assert!(flow.contains("for (attempt : 1..3) {\n            looped.execute();\n        }"));
        assert!(flow.contains("for (index : 9..1) {\n            countdown.execute();\n        }"));
        // Loop counters are local to the flow, not inputs
        assert!(!flow.contains("in attempt"));
        assert!(!flow.contains("in index"));
        Ok(())
    }

    #[test]
    fn loops_can_start_at_any_index() -> crate::Result<()> {
        let looped = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        let flow = node!(PGM::Flow, "starts".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(6)), Some("i".to_string()), false, 0 =>
                looped("from_0")
            ),
            node!(PGM::Loop, Some(LoopCount::Fixed(6)), Some("j".to_string()), true, 0 =>
                looped("down_to_0")
            ),
            node!(PGM::Loop, Some(LoopCount::Fixed(2)), Some("k".to_string()), false, 5 =>
                looped("from_5")
            )
        );
        let flow = render_flow_file(flow, "STARTS.flow")?;
        assert!(flow.contains("for (i : 0..5) {"), "{}", flow);
        assert!(flow.contains("for (j : 5..0) {"), "{}", flow);
        assert!(flow.contains("for (k : 5..6) {"), "{}", flow);
        Ok(())
    }

    #[test]
    fn loops_can_repeat_to_a_count_held_in_a_flow_variable() -> crate::Result<()> {
        let looped = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        let count = |name: &str| Some(LoopCount::Variable(name.to_string()));
        let flow = node!(PGM::Flow, "counted".to_string() =>
            node!(PGM::Loop, count("retryCount"), Some("attempt".to_string()), false, 1 =>
                looped("up")
            ),
            node!(PGM::Loop, count("retryCount"), Some("attempt".to_string()), true, 1 =>
                looped("down")
            ),
            node!(PGM::Loop, count("retryCount"), Some("attempt".to_string()), false, 0 =>
                looped("from_0")
            ),
            node!(PGM::Loop, count("retryCount"), Some("attempt".to_string()), false, 3 =>
                looped("from_3")
            ),
            // A nested loop may count to the variable of the loop around it
            node!(PGM::Loop, Some(LoopCount::Fixed(3)), Some("outer".to_string()), false, 1 =>
                node!(PGM::Loop, count("outer"), Some("inner".to_string()), false, 1 =>
                    looped("nested")
                )
            )
        );
        let flow = render_flow_file(flow, "COUNTED.flow")?;
        assert!(
            flow.contains("for (attempt : 1 .. retryCount) {"),
            "{}",
            flow
        );
        assert!(
            flow.contains("for (attempt : retryCount .. 1) {"),
            "{}",
            flow
        );
        assert!(
            flow.contains("for (attempt : 0 .. retryCount - 1) {"),
            "{}",
            flow
        );
        assert!(
            flow.contains("for (attempt : 3 .. retryCount + 2) {"),
            "{}",
            flow
        );
        assert!(flow.contains("for (inner : 1 .. outer) {"), "{}", flow);
        // The count is an input of the flow, keeping its case, the loop variables are not
        assert!(flow.contains("    in retryCount = -1;"), "{}", flow);
        assert!(!flow.contains("in outer"), "{}", flow);
        assert!(!flow.contains("RETRYCOUNT"), "{}", flow);
        Ok(())
    }

    #[test]
    fn a_loop_count_declared_as_an_output_is_not_an_input() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "counted".to_string() =>
            node!(PGM::SubFlow, "sub".to_string(), None =>
                node!(PGM::TestStr, "set_count".to_string(), FlowID::from_str("set_count"), None, None, None),
                node!(PGM::Loop, Some(LoopCount::Variable("retryCount".to_string())), Some("attempt".to_string()), false, 1 =>
                    node!(PGM::TestStr, "step".to_string(), FlowID::from_str("step"), None, None, None)
                ),
                node!(PGM::OutputVariable, "retryCount".to_string())
            )
        );
        let sub = render_flow_file(flow.clone(), "SUB.flow")?;
        assert!(sub.contains("    out retryCount = -1;"), "{}", sub);
        assert!(!sub.contains("in retryCount"), "{}", sub);
        assert!(sub.contains("for (attempt : 1 .. retryCount) {"), "{}", sub);
        let top = render_flow_file(flow, "COUNTED.flow")?;
        assert!(!top.contains("in retryCount"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_loop_without_a_count_is_an_error() {
        let flow = node!(PGM::Flow, "unbounded".to_string() =>
            node!(PGM::Loop, None, None, false, 1 =>
                node!(PGM::TestStr, "t".to_string(), FlowID::from_str("t"), None, None, None)
            )
        );
        assert!(render_flow_file(flow, "UNBOUNDED.flow").is_err());
    }

    #[test]
    fn a_loop_with_a_fixed_count_of_0_is_an_error() {
        // SMT8 would run 1..0 twice, counting down
        let flow = node!(PGM::Flow, "never".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(0)), None, false, 1 =>
                node!(PGM::TestStr, "t".to_string(), FlowID::from_str("t"), None, None, None)
            )
        );
        assert!(render_flow_file(flow, "NEVER.flow").is_err());
    }

    #[test]
    fn loop_ranges_at_the_limits_of_the_start_index_do_not_overflow() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "limits".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(2)), Some("i".to_string()), false, i64::MAX =>
                node!(PGM::TestStr, "high".to_string(), FlowID::from_str("high"), None, None, None)
            ),
            node!(PGM::Loop, Some(LoopCount::Variable("count".to_string())), Some("j".to_string()), false, i64::MIN =>
                node!(PGM::TestStr, "low".to_string(), FlowID::from_str("low"), None, None, None)
            )
        );
        let flow = render_flow_file(flow, "LIMITS.flow")?;
        assert!(
            flow.contains("for (i : 9223372036854775807..9223372036854775808) {"),
            "{}",
            flow
        );
        assert!(
            flow.contains("for (j : -9223372036854775808 .. count - 9223372036854775809) {"),
            "{}",
            flow
        );
        Ok(())
    }

    #[test]
    fn a_loop_counter_read_by_a_flow_called_within_the_loop_is_passed_down_to_it(
    ) -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(3)), Some("outer".to_string()), false, 1 =>
                flow_group("grp", vec![
                    node!(PGM::Loop, Some(LoopCount::Variable("outer".to_string())), Some("inner".to_string()), false, 1 =>
                        test_str("in_grp")
                    ),
                    flow_group("nested", vec![
                        node!(PGM::Condition, FlowCondition::IfExpr("outer > 1".to_string()) =>
                            test_str("in_nested")
                        )
                    ]),
                ])
            )
        );
        // The caller's loop counter is passed down from within its loop, it's not an input of
        // the caller
        let top = render_flow_file(flow.clone(), "TOP.flow")?;
        assert!(!top.contains("in outer"), "{}", top);
        assert!(
            top.contains(
                "for (outer : 1..3) {\n            GRP.outer = outer;\n            GRP.execute();"
            ),
            "{}",
            top
        );
        let grp = render_flow_file(flow.clone(), "GRP.flow")?;
        assert!(grp.contains("    in outer = -1;"), "{}", grp);
        assert!(grp.contains("for (inner : 1 .. outer) {"), "{}", grp);
        assert!(grp.contains("NESTED.outer = outer;"), "{}", grp);
        let nested = render_flow_file(flow, "NESTED.flow")?;
        assert!(nested.contains("    in outer = -1;"), "{}", nested);
        Ok(())
    }

    #[test]
    fn a_failure_tested_by_several_conditions_is_flagged_once() -> crate::Result<()> {
        let t = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        let failed = |name: &str| FlowCondition::IfFailed(vec![FlowID::from_str(name)]);
        let flow = node!(PGM::Flow, "flagged".to_string() =>
            t("t_first"),
            node!(PGM::Condition, failed("t_first") =>
                t("t_second"),
                node!(PGM::Condition, failed("t_second") => t("t_second_check"))
            ),
            node!(PGM::Condition, failed("t_second") => t("t_after_second"))
        );
        let flow = render_flow_file(flow, "FLAGGED.flow")?;
        assert_eq!(flow.matches("T_SECOND_FAILED = 1;").count(), 1, "{}", flow);
        assert_eq!(flow.matches("T_FIRST_FAILED = 1;").count(), 1, "{}", flow);
        Ok(())
    }

    #[test]
    fn expression_conditions_are_rendered_and_their_variables_input() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "expressions".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("mode == 6".to_string()) =>
                node!(PGM::TestStr, "when_6".to_string(), FlowID::from_str("when_6"), None, None, None)
            ),
            node!(PGM::Condition, FlowCondition::UnlessExpr("mode == 6".to_string()) =>
                node!(PGM::TestStr, "unless_6".to_string(), FlowID::from_str("unless_6"), None, None, None)
            )
        );
        let flow = render_flow_file(flow, "EXPRESSIONS.flow")?;

        assert!(flow.contains("in mode = -1;"));
        // Like flag conditions, adjacent opposite expressions are combined into an if/else
        assert!(flow.contains(
            "if (mode == 6) {\n            when_6.execute();\n        } else {\n            unless_6.execute();\n        }"
        ));
        Ok(())
    }

    #[test]
    fn expression_conditions_render_both_branches() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "branches".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("mode == 6".to_string()) =>
                node!(PGM::TestStr, "when_6".to_string(), FlowID::from_str("when_6"), None, None, None)
            ),
            node!(PGM::TestStr, "between".to_string(), FlowID::from_str("between"), None, None, None),
            node!(PGM::Condition, FlowCondition::UnlessExpr("mode == 6".to_string()) =>
                node!(PGM::TestStr, "unless_6".to_string(), FlowID::from_str("unless_6"), None, None, None)
            )
        );
        let flow = render_flow_file(flow, "BRANCHES.flow")?;

        // Like flag conditions, an expression condition always renders both branches
        assert!(flow.contains(
            "if (mode == 6) {\n            when_6.execute();\n        } else {\n        }"
        ));
        assert!(flow.contains(
            "if (mode == 6) {\n        } else {\n            unless_6.execute();\n        }"
        ));
        Ok(())
    }

    #[test]
    fn flags_read_by_expressions_are_not_input_variables() -> crate::Result<()> {
        // The flag is set before and after the expression that reads it
        for set_first in [true, false] {
            let set_flag = node!(PGM::SetFlag, "RETRY".to_string(), true, false);
            let condition = node!(PGM::Condition, FlowCondition::IfExpr("RETRY == 1".to_string()) =>
                node!(PGM::TestStr, "retry".to_string(), FlowID::from_str("retry"), None, None, None)
            );
            let (first, second) = if set_first {
                (set_flag, condition)
            } else {
                (condition, set_flag)
            };
            let flow = node!(PGM::Flow, "flags".to_string() => first, second);
            let flow = render_flow_file(flow, "FLAGS.flow")?;

            assert!(flow.contains("out RETRY = -1;"), "{}", flow);
            assert!(!flow.contains("in RETRY"), "{}", flow);
        }
        Ok(())
    }

    #[test]
    fn variables_are_assigned_and_passed_down() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "variables".to_string() =>
            node!(PGM::SetVariable, "per_tile_passed".to_string(), "0".to_string()),
            node!(PGM::Group, "inner".to_string(), None, GroupType::Flow, Some(FlowID::from_str("inner")) =>
                node!(PGM::Loop, Some(LoopCount::Fixed(9)), Some("per_tile_index".to_string()), true, 1 =>
                    node!(PGM::Condition, FlowCondition::IfExpr("per_tile_passed == 0 && per_tile_index > 1".to_string()) =>
                        node!(PGM::SetVariable, "per_tile_passed".to_string(), "1".to_string())
                    )
                )
            )
        );
        let top = render_flow_file(flow.clone(), "VARIABLES.flow")?;
        assert!(top.contains("in per_tile_passed = -1;"));
        assert!(top.contains("per_tile_passed = 0;"));
        assert!(top.contains("INNER.per_tile_passed = per_tile_passed;\n        INNER.execute();"));

        let inner = render_flow_file(flow, "INNER.flow")?;
        assert!(inner.contains("in per_tile_passed = -1;"));
        assert!(!inner.contains("in per_tile_index"));
        assert!(inner.contains("for (per_tile_index : 9..1) {"));
        assert!(inner.contains("if (per_tile_passed == 0 && per_tile_index > 1) {"));
        assert!(inner.contains("per_tile_passed = 1;"));
        Ok(())
    }

    #[test]
    fn declared_output_variables_keep_their_case_and_are_passed_up() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "outputs".to_string() =>
            node!(PGM::SubFlow, "sub".to_string(), None =>
                node!(PGM::TestStr, "set_params".to_string(), FlowID::from_str("set_params"), None, None, None),
                node!(PGM::Condition, FlowCondition::IfExpr("failCaptureModeVarStd == 6".to_string()) =>
                    node!(PGM::TestStr, "std".to_string(), FlowID::from_str("std"), None, None, None)
                ),
                node!(PGM::OutputVariable, "failCaptureModeVarStd".to_string())
            ),
            node!(PGM::Group, "grp".to_string(), None, GroupType::Flow, Some(FlowID::from_str("grp")) =>
                node!(PGM::OutputVariable, "BITMAP".to_string())
            ),
            node!(PGM::Group, "reader".to_string(), None, GroupType::Flow, Some(FlowID::from_str("reader")) =>
                node!(PGM::Condition, FlowCondition::IfExpr("failCaptureModeVarStd == 6".to_string()) =>
                    node!(PGM::TestStr, "reads".to_string(), FlowID::from_str("reads"), None, None, None)
                )
            )
        );

        // Declared, initialized and read in the declaring flow, but never assigned
        let sub = render_flow_file(flow.clone(), "SUB.flow")?;
        assert!(
            sub.contains("    out failCaptureModeVarStd = -1;"),
            "{}",
            sub
        );
        assert!(!sub.contains("in failCaptureModeVarStd"), "{}", sub);
        assert!(
            sub.contains("        failCaptureModeVarStd = -1;"),
            "{}",
            sub
        );
        assert!(sub.contains("if (failCaptureModeVarStd == 6) {"), "{}", sub);
        assert_eq!(
            sub.matches("failCaptureModeVarStd = ").count(),
            2,
            "{}",
            sub
        );

        let grp = render_flow_file(flow.clone(), "GRP.flow")?;
        assert!(grp.contains("    out BITMAP = -1;"), "{}", grp);
        assert_eq!(grp.matches("BITMAP = ").count(), 2, "{}", grp);

        // Passed up from the declaring flows, and down to a flow that reads it
        let top = render_flow_file(flow.clone(), "OUTPUTS.flow")?;
        assert!(
            top.contains("    out failCaptureModeVarStd = -1;"),
            "{}",
            top
        );
        assert!(top.contains("    out BITMAP = -1;"), "{}", top);
        assert!(
            top.contains("failCaptureModeVarStd = SUB.failCaptureModeVarStd;"),
            "{}",
            top
        );
        assert!(top.contains("BITMAP = GRP.BITMAP;"), "{}", top);
        assert!(
            top.contains("READER.failCaptureModeVarStd = failCaptureModeVarStd;"),
            "{}",
            top
        );
        assert!(!top.contains("FAILCAPTUREMODEVARSTD"), "{}", top);

        let reader = render_flow_file(flow, "READER.flow")?;
        assert!(
            reader.contains("    in failCaptureModeVarStd = -1;"),
            "{}",
            reader
        );
        Ok(())
    }

    /// A flow with a parent flow containing a sub-flow which sets FLAG and a sub-flow which
    /// reads it, in the given order
    fn setter_and_reader(setter_first: bool) -> crate::ast::Node<PGM> {
        let t = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        let setter = node!(PGM::Group, "setter".to_string(), None, GroupType::Flow, Some(FlowID::from_str("setter")) =>
            t("check"),
            node!(PGM::SetFlag, "flag".to_string(), true, false)
        );
        let reader = node!(PGM::Group, "reader".to_string(), None, GroupType::Flow, Some(FlowID::from_str("reader")) =>
            node!(PGM::Condition, FlowCondition::UnlessFlag(vec!["flag".to_string()]) =>
                t("gated")
            )
        );
        let (first, second) = if setter_first {
            (setter, reader)
        } else {
            (reader, setter)
        };
        node!(PGM::Flow, "top".to_string() =>
            node!(PGM::Group, "parent".to_string(), None, GroupType::Flow, Some(FlowID::from_str("parent")) =>
                first,
                second
            )
        )
    }

    #[test]
    fn a_flag_set_by_an_earlier_sub_flow_is_not_an_input_of_the_enclosing_flows(
    ) -> crate::Result<()> {
        let flow = setter_and_reader(true);
        let parent = render_flow_file(flow.clone(), "PARENT.flow")?;
        assert!(parent.contains("    out FLAG = -1;"), "{}", parent);
        assert!(!parent.contains("in FLAG"), "{}", parent);
        assert!(
            parent.contains(
                "FLAG = SETTER.FLAG;\n        READER.FLAG = FLAG;\n        READER.execute();"
            ),
            "{}",
            parent
        );
        let top = render_flow_file(flow.clone(), "TOP.flow")?;
        assert!(top.contains("    out FLAG = -1;"), "{}", top);
        assert!(!top.contains("in FLAG"), "{}", top);
        let reader = render_flow_file(flow, "READER.flow")?;
        assert!(reader.contains("    in FLAG = -1;"), "{}", reader);
        Ok(())
    }

    #[test]
    fn a_flag_read_before_a_sub_flow_sets_it_is_an_input_of_the_enclosing_flows(
    ) -> crate::Result<()> {
        let flow = setter_and_reader(false);
        let parent = render_flow_file(flow.clone(), "PARENT.flow")?;
        assert!(parent.contains("    in FLAG = -1;"), "{}", parent);
        assert!(parent.contains("READER.FLAG = FLAG;"), "{}", parent);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("    in FLAG = -1;"), "{}", top);
        assert!(top.contains("PARENT.FLAG = FLAG;"), "{}", top);
        Ok(())
    }

    fn flow_group(name: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut group = node!(
            PGM::Group,
            name.to_string(),
            None,
            GroupType::Flow,
            Some(FlowID::from_str(name))
        );
        for child in children {
            group.add_child(child);
        }
        group
    }

    fn test_str(name: &str) -> crate::ast::Node<PGM> {
        node!(
            PGM::TestStr,
            name.to_string(),
            FlowID::from_str(name),
            None,
            None,
            None
        )
    }

    fn unless_flag(flag: &str, test: &str) -> crate::ast::Node<PGM> {
        node!(PGM::Condition, FlowCondition::UnlessFlag(vec![flag.to_string()]) =>
            test_str(test)
        )
    }

    fn set_flag(flag: &str) -> crate::ast::Node<PGM> {
        node!(PGM::SetFlag, flag.to_string(), true, false)
    }

    fn local_flag(flag: &str) -> crate::ast::Node<PGM> {
        node!(PGM::LocalFlag, flag.to_string())
    }

    #[test]
    fn a_local_flag_which_no_other_flow_reads_stays_in_the_flow_which_sets_it() -> crate::Result<()>
    {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("sub", vec![
                local_flag("flag"),
                test_str("check"),
                set_flag("flag"),
                unless_flag("flag", "on_fail"),
                // Read by a sub-flow of the flow which sets it, it is passed down
                flow_group("nested", vec![test_str("first"), unless_flag("flag", "nested_test")]),
            ])
        );
        let sub = render_flow_file(flow.clone(), "SUB.flow")?;
        assert!(sub.contains("    out FLAG = -1;"), "{}", sub);
        assert!(sub.contains("NESTED.FLAG = FLAG;"), "{}", sub);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("FLAG"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_flag_is_passed_out_as_far_as_the_highest_flow_with_another_reader(
    ) -> crate::Result<()> {
        // Declared by the parent, for the sub-flow which sets it
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("parent", vec![
                local_flag("FLAG"),
                flow_group("mid", vec![
                    flow_group("setter", vec![test_str("check"), set_flag("flag")]),
                ]),
                flow_group("reader", vec![unless_flag("flag", "gated")]),
            ])
        );
        let mid = render_flow_file(flow.clone(), "MID.flow")?;
        assert!(mid.contains("    out FLAG = -1;"), "{}", mid);
        assert!(mid.contains("FLAG = SETTER.FLAG;"), "{}", mid);
        // The parent holds it, initializing it, copying it up from the setter's flow and passing
        // it down to the reader, but it isn't an output or an input of the parent
        let parent = render_flow_file(flow.clone(), "PARENT.flow")?;
        assert!(!parent.contains("out FLAG"), "{}", parent);
        assert!(!parent.contains("in FLAG"), "{}", parent);
        assert!(parent.contains("        FLAG = -1;"), "{}", parent);
        assert!(
            parent.contains(
                "FLAG = MID.FLAG;\n        READER.FLAG = FLAG;\n        READER.execute();"
            ),
            "{}",
            parent
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("FLAG"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_flag_read_by_an_expression_stays_in_the_flow_which_holds_it() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("parent", vec![
                local_flag("FLAG"),
                flow_group("setter", vec![test_str("check"), set_flag("flag")]),
                flow_group("reader", vec![
                    node!(PGM::Condition, FlowCondition::IfExpr("FLAG == 1".to_string()) =>
                        test_str("gated")
                    )
                ]),
            ])
        );
        let parent = render_flow_file(flow.clone(), "PARENT.flow")?;
        assert!(!parent.contains("in FLAG"), "{}", parent);
        assert!(!parent.contains("out FLAG"), "{}", parent);
        assert!(
            parent.contains("FLAG = SETTER.FLAG;\n        READER.FLAG = FLAG;"),
            "{}",
            parent
        );
        let reader = render_flow_file(flow.clone(), "READER.flow")?;
        assert!(reader.contains("    in FLAG = -1;"), "{}", reader);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("FLAG"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_flag_read_by_an_enclosing_flow_is_passed_out_to_it() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("mid", vec![
                flow_group("setter", vec![local_flag("flag"), set_flag("flag")]),
            ]),
            unless_flag("flag", "gated")
        );
        let mid = render_flow_file(flow.clone(), "MID.flow")?;
        assert!(mid.contains("    out FLAG = -1;"), "{}", mid);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("out FLAG"), "{}", top);
        assert!(!top.contains("in FLAG"), "{}", top);
        assert!(top.contains("FLAG = MID.FLAG;"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_flag_passed_up_to_a_flow_which_reads_it_with_an_expression_is_not_its_input(
    ) -> crate::Result<()> {
        let reads = || {
            node!(PGM::Condition, FlowCondition::IfExpr("FLAG == 1".to_string()) =>
                test_str("gated")
            )
        };
        // The holder of a local flag reads it, and a flag passed up to every enclosing flow is
        // read by one of them
        for local in [true, false] {
            let mut parent = vec![flow_group(
                "setter",
                vec![test_str("check"), set_flag("flag")],
            )];
            if local {
                parent.insert(0, local_flag("FLAG"));
            }
            parent.push(reads());
            let flow = node!(PGM::Flow, "top".to_string() => flow_group("parent", parent));
            let parent = render_flow_file(flow.clone(), "PARENT.flow")?;
            assert!(!parent.contains("in FLAG"), "{}", parent);
            assert!(
                parent.contains("FLAG = SETTER.FLAG;\n        if (FLAG == 1) {"),
                "{}",
                parent
            );
            let top = render_flow_file(flow, "TOP.flow")?;
            assert!(!top.contains("in FLAG"), "{}", top);
            assert_eq!(top.contains("out FLAG"), !local, "{}", top);
        }
        Ok(())
    }

    #[test]
    fn a_flag_declared_local_and_as_an_output_is_output() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("sub", vec![
                local_flag("flag"),
                node!(PGM::OutputVariable, "FLAG".to_string()),
                set_flag("flag"),
            ])
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("    out FLAG = -1;"), "{}", top);
        assert!(top.contains("FLAG = SUB.FLAG;"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_flag_which_is_not_declared_local_is_passed_out_to_every_enclosing_flow(
    ) -> crate::Result<()> {
        // Declared local by a flow which doesn't enclose the flow which sets it
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("other", vec![local_flag("flag")]),
            flow_group("sub", vec![set_flag("flag"), unless_flag("flag", "gated")])
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("    out FLAG = -1;"), "{}", top);
        assert!(top.contains("FLAG = SUB.FLAG;"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_flag_set_by_a_flow_is_not_its_input_when_its_sub_flow_reads_it() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            node!(PGM::SetFlag, "flag".to_string(), true, false),
            node!(PGM::Group, "reader".to_string(), None, GroupType::Flow, Some(FlowID::from_str("reader")) =>
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["flag".to_string()]) =>
                    node!(PGM::TestStr, "gated".to_string(), FlowID::from_str("gated"), None, None, None)
                )
            )
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("in FLAG"), "{}", top);
        assert!(
            top.contains("FLAG = 1;\n        READER.FLAG = FLAG;"),
            "{}",
            top
        );
        Ok(())
    }

    #[test]
    fn declared_input_variables_keep_their_case_and_are_passed_down() -> crate::Result<()> {
        let t = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        let flow = node!(PGM::Flow, "inputs".to_string() =>
            // Declared by a flow which only passes it down, and by the sub-flow which receives it
            node!(PGM::Group, "outer".to_string(), None, GroupType::Flow, Some(FlowID::from_str("outer")) =>
                node!(PGM::InputVariable, "tileMask".to_string()),
                node!(PGM::Group, "sub".to_string(), None, GroupType::Flow, Some(FlowID::from_str("sub")) =>
                    node!(PGM::InputVariable, "tileMask".to_string()),
                    t("in_sub")
                ),
                node!(PGM::Group, "other".to_string(), None, GroupType::Flow, Some(FlowID::from_str("other")) =>
                    t("in_other")
                )
            ),
            // Declared only by a flow nested in a flow which doesn't declare it
            node!(PGM::Group, "middle".to_string(), None, GroupType::Flow, Some(FlowID::from_str("middle")) =>
                node!(PGM::Group, "deep".to_string(), None, GroupType::Flow, Some(FlowID::from_str("deep")) =>
                    node!(PGM::InputVariable, "DEPTH".to_string()),
                    t("in_deep")
                )
            )
        );

        let top = render_flow_file(flow.clone(), "INPUTS.flow")?;
        assert!(top.contains("    in tileMask = -1;"), "{}", top);
        assert!(top.contains("    in DEPTH = -1;"), "{}", top);
        assert!(
            top.contains("OUTER.tileMask = tileMask;\n        OUTER.execute();"),
            "{}",
            top
        );
        assert!(top.contains("MIDDLE.DEPTH = DEPTH;"), "{}", top);
        assert!(!top.contains("out "), "{}", top);

        let outer = render_flow_file(flow.clone(), "OUTER.flow")?;
        assert!(outer.contains("    in tileMask = -1;"), "{}", outer);
        assert!(outer.contains("SUB.tileMask = tileMask;"), "{}", outer);
        // Not passed to a sub-flow which neither reads nor declares it
        assert!(!outer.contains("OTHER.tileMask"), "{}", outer);
        assert!(!outer.contains("TILEMASK"), "{}", outer);

        let sub = render_flow_file(flow.clone(), "SUB.flow")?;
        assert!(sub.contains("    in tileMask = -1;"), "{}", sub);
        let other = render_flow_file(flow.clone(), "OTHER.flow")?;
        assert!(!other.contains("tileMask"), "{}", other);

        let middle = render_flow_file(flow.clone(), "MIDDLE.flow")?;
        assert!(middle.contains("    in DEPTH = -1;"), "{}", middle);
        assert!(middle.contains("DEEP.DEPTH = DEPTH;"), "{}", middle);
        let deep = render_flow_file(flow, "DEEP.flow")?;
        assert!(deep.contains("    in DEPTH = -1;"), "{}", deep);
        Ok(())
    }

    #[test]
    fn declared_output_variables_read_as_flags_are_outputs() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "control".to_string() =>
            node!(PGM::TestStr, "set_params".to_string(), FlowID::from_str("set_params"), None, None, None),
            node!(PGM::Condition, FlowCondition::UnlessFlag(vec!["DEBUG".to_string()]) =>
                node!(PGM::TestStr, "not_debug".to_string(), FlowID::from_str("not_debug"), None, None, None)
            ),
            node!(PGM::OutputVariable, "DEBUG".to_string()),
            // Declared and also set by the user, a single output
            node!(PGM::OutputVariable, "RETRY".to_string()),
            node!(PGM::SetFlag, "retry".to_string(), true, false)
        );
        let flow = render_flow_file(flow, "CONTROL.flow")?;
        assert!(flow.contains("    out DEBUG = -1;"), "{}", flow);
        assert!(!flow.contains("in DEBUG"), "{}", flow);
        assert_eq!(flow.matches("out RETRY = -1;").count(), 1, "{}", flow);
        assert!(flow.contains("RETRY = 1;"), "{}", flow);
        Ok(())
    }

    #[test]
    fn declared_output_variables_are_output_when_a_generated_flag_has_their_name(
    ) -> crate::Result<()> {
        // T1_RAN is also the flag that Origen generates for an if_ran("t1") condition
        let flow = node!(PGM::Flow, "outer".to_string() =>
            node!(PGM::SubFlow, "sub".to_string(), None =>
                node!(PGM::TestStr, "t1".to_string(), FlowID::from_str("t1"), None, None, None),
                node!(PGM::SetFlag, "T1_RAN".to_string(), true, true),
                node!(PGM::Condition, FlowCondition::IfFlag(vec!["T1_RAN".to_string()]) =>
                    node!(PGM::TestStr, "t2".to_string(), FlowID::from_str("t2"), None, None, None)
                ),
                node!(PGM::OutputVariable, "T1_RAN".to_string())
            )
        );
        let sub = render_flow_file(flow.clone(), "SUB.flow")?;
        assert!(sub.contains("    out T1_RAN = -1;"), "{}", sub);
        let outer = render_flow_file(flow, "OUTER.flow")?;
        assert!(outer.contains("    out T1_RAN = -1;"), "{}", outer);
        assert!(outer.contains("T1_RAN = SUB.T1_RAN;"), "{}", outer);
        Ok(())
    }

    #[test]
    fn bypassed_groups_are_called_with_bypass() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "bypassing".to_string() =>
            node!(PGM::BypassSubFlows =>
                node!(PGM::Group, "skipped".to_string(), None, GroupType::Flow, Some(FlowID::from_str("skipped")) =>
                    node!(PGM::Group, "nested".to_string(), None, GroupType::Flow, Some(FlowID::from_str("nested")) =>
                        node!(PGM::TestStr, "in_nested".to_string(), FlowID::from_str("in_nested"), None, None, None)
                    )
                )
            ),
            node!(PGM::Group, "kept".to_string(), None, GroupType::Flow, Some(FlowID::from_str("kept")) =>
                node!(PGM::TestStr, "in_kept".to_string(), FlowID::from_str("in_kept"), None, None, None)
            )
        );
        let top = render_flow_file(flow.clone(), "BYPASSING.flow")?;
        assert!(top.contains("flow SKIPPED calls"));
        assert!(top.contains(".SKIPPED {\n            bypass = true;\n        }"));
        assert!(top.contains(".KEPT { }"));

        // Bypass applies only to the call of the bypassed flow, not to the flows it calls
        let skipped = render_flow_file(flow, "SKIPPED.flow")?;
        assert!(skipped.contains(".NESTED { }"));
        assert!(!skipped.contains("bypass = true;"));
        Ok(())
    }

    #[test]
    fn natural_sort_orders_numeric_suffixes() {
        let mut ids = vec!["param10", "param2", "param1", "param11", "param3"];
        ids.sort_by(|a, b| FlowGenerator::natural_cmp(a, b));
        assert_eq!(
            ids,
            vec!["param1", "param2", "param3", "param10", "param11"]
        );
    }

    #[test]
    fn formats_smt8_list_items_by_scalar_type() {
        let values = vec![
            ParamValue::String("SLC, SDA".to_string()),
            ParamValue::Class("DEFECT_SCREEN".to_string()),
            ParamValue::Bool(true),
            ParamValue::Int(3),
        ];
        assert_eq!(
            values
                .iter()
                .map(FlowGenerator::format_list_item)
                .collect::<crate::Result<Vec<String>>>()
                .unwrap(),
            vec!["\"SLC, SDA\"", "DEFECT_SCREEN", "true", "3"]
        );
    }

    #[test]
    fn writes_class_and_list_values_with_smt8_syntax() -> crate::Result<()> {
        let output_dir = tempdir()?;
        let path = output_dir.path().join("params.txt");
        let mut file = std::fs::File::create(&path)?;
        FlowGenerator::write_param_value(
            &mut file,
            0,
            "decodingType",
            &ParamValue::Class("SMU14".to_string()),
        )?;
        FlowGenerator::write_param_value(
            &mut file,
            0,
            "categories",
            &ParamValue::List(vec![ParamValue::Class("DEFECT_SCREEN".to_string())]),
        )?;
        drop(file);
        assert_eq!(
            fs::read_to_string(path)?,
            "decodingType = SMU14;\ncategories = #[DEFECT_SCREEN];\n"
        );
        Ok(())
    }

    #[test]
    fn rejects_nested_lists_instead_of_panicking() -> crate::Result<()> {
        let output_dir = tempdir()?;
        let path = output_dir.path().join("params.txt");
        let mut file = std::fs::File::create(path)?;
        let error = FlowGenerator::write_param_value(
            &mut file,
            0,
            "nested",
            &ParamValue::List(vec![ParamValue::List(vec![])]),
        )
        .unwrap_err();
        assert!(error.to_string().contains("Nested parameter lists"));
        Ok(())
    }

    #[test]
    fn writes_setup_ref_values_and_list_items_with_smt8_syntax() -> crate::Result<()> {
        let mut buf: Vec<u8> = Vec::new();
        FlowGenerator::write_setup_ref_value(
            &mut buf,
            0,
            "operatingSequence",
            &SetupRefValue::setup_ref("my_pkg.opSeqs.burst_1")?,
        )?;
        FlowGenerator::write_setup_ref_value(
            &mut buf,
            1,
            "custom.nested.ref",
            &SetupRefValue::setup_ref("other.ns.specs.Main")?,
        )?;
        FlowGenerator::write_setup_ref_value(
            &mut buf,
            0,
            "refs",
            &SetupRefValue::List(vec![
                SetupRefListItem::SetupRef(crate::prog_gen::SetupRef::new("pkg.specs.A")?),
                SetupRefListItem::SetupRef(crate::prog_gen::SetupRef::new("pkg.specs.B")?),
            ]),
        )?;
        assert_eq!(
            String::from_utf8(buf).unwrap(),
            "operatingSequence = setupRef(my_pkg.opSeqs.burst_1);\n    custom.nested.ref = setupRef(other.ns.specs.Main);\nrefs = #[setupRef(pkg.specs.A), setupRef(pkg.specs.B)];\n"
        );

        assert!(SetupRefValue::setup_ref("pkg.bad; inject").is_err());
        Ok(())
    }

    #[test]
    fn renders_arbitrary_setup_refs_without_breaking_legacy_pattern_and_spec() -> crate::Result<()>
    {
        let template: crate::prog_gen::TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Custom",
                "parameters": {
                    "label": { "type": "String" },
                    "specification": { "type": "String" },
                    "methodRef": { "type": "SetupRef" }
                }
            }"#,
        )?;

        let mut model = Model::new(SupportedTester::V93KSMT8);
        for id in [1usize, 3, 5] {
            let mut tm = crate::prog_gen::Test::new("custom_tm", id, SupportedTester::V93KSMT8);
            tm.import_test_template(&template)?;
            model.tests.insert(id, tm);
        }

        let flow = node!(PGM::Flow, "setup_refs".to_string() =>
            node!(PGM::Namespace, "active_ns".to_string()),
            // Suite 1: arbitrary suite-level and method-level SetupRefs (unaffected by active_ns)
            node!(PGM::DefTestInv, 2, "custom_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 2, 1),
            node!(PGM::SetAttr, 2, "name".to_string(), Some(ParamValue::String("custom_suite".to_string())), false),
            node!(PGM::SetAttr, 2, "operatingSequence".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("my_pkg.opSeqs.burst_1")?),
            node!(PGM::SetAttr, 2, "specification".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("my_pkg.mainSpec.Spc_1")?),
            node!(PGM::SetAttr, 2, "custom.nested.ref".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("other_pkg.sub.MySetup")?),
            node!(PGM::SetAttr, 1, "specification".to_string(), Some(ParamValue::String("shadowed_by_suite".to_string())), false),
            node!(PGM::SetAttr, 1, "label".to_string(), Some(ParamValue::String("setupRef(quoted_literal)".to_string())), false),
            node!(PGM::SetAttr, 1, "methodRef".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("third_pkg.refs.Target")?),
            node!(PGM::SetAttr, 1, "extra.method.ref".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("fourth_pkg.refs.Extra")?),
            node!(PGM::Test, 2, FlowID::from_str("custom_suite")),

            // Suite 2: legacy pattern & spec string attributes retain measurement.* + namespace prefix
            node!(PGM::DefTestInv, 4, "legacy_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 4, 3),
            node!(PGM::SetAttr, 4, "name".to_string(), Some(ParamValue::String("legacy_suite".to_string())), false),
            node!(PGM::SetAttr, 4, "pattern".to_string(), Some(ParamValue::String("pat_legacy".to_string())), false),
            node!(PGM::SetAttr, 4, "spec".to_string(), Some(ParamValue::String("spec_legacy".to_string())), false),
            node!(PGM::Test, 4, FlowID::from_str("legacy_suite")),

            // Suite 3: pattern & spec assigned SetupRef render exact attribute names without prefixes
            node!(PGM::DefTestInv, 6, "direct_pattern_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 6, 5),
            node!(PGM::SetAttr, 6, "name".to_string(), Some(ParamValue::String("direct_pattern_suite".to_string())), false),
            node!(PGM::SetAttr, 6, "pattern".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("pat_pkg.patterns.pat_direct")?),
            node!(PGM::SetAttr, 6, "spec".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("spec_pkg.specs.spec_direct")?),
            node!(PGM::Test, 6, FlowID::from_str("direct_pattern_suite"))
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let (model, files) = run(&ast, output_dir.path(), model)?;
        let flow_file = files
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("SETUP_REFS.flow"))
            .expect("SETUP_REFS.flow should be generated");
        let rendered = fs::read_to_string(flow_file)?;

        // Suite 1: arbitrary SetupRefs rendered verbatim; string literal stays quoted; no duplicate specification
        assert!(
            rendered.contains(
                "        suite custom_suite calls example.tm.Custom {\n\
                 \x20           operatingSequence = setupRef(my_pkg.opSeqs.burst_1);\n\
                 \x20           specification = setupRef(my_pkg.mainSpec.Spc_1);\n\
                 \x20           custom.nested.ref = setupRef(other_pkg.sub.MySetup);\n\
                 \x20           extra.method.ref = setupRef(fourth_pkg.refs.Extra);\n\
                 \x20           label = \"setupRef(quoted_literal)\";\n\
                 \x20           methodRef = setupRef(third_pkg.refs.Target);\n\
                 \x20       }"
            ),
            "Unexpected custom_suite rendering:\n{}",
            rendered
        );

        // Suite 2: legacy pattern and spec unchanged
        assert!(
            rendered.contains(
                "        suite legacy_suite calls example.tm.Custom {\n\
                 \x20           measurement.pattern = setupRef(active_ns.patterns.pat_legacy);\n\
                 \x20           measurement.specification = setupRef(active_ns.specs.spec_legacy);\n\
                 \x20       }"
            ),
            "Unexpected legacy_suite rendering:\n{}",
            rendered
        );

        // Suite 3: pattern and spec with SetupRef render exact attribute names without prefixes
        assert!(
            rendered.contains(
                "        suite direct_pattern_suite calls example.tm.Custom {\n\
                 \x20           pattern = setupRef(pat_pkg.patterns.pat_direct);\n\
                 \x20           spec = setupRef(spec_pkg.specs.spec_direct);\n\
                 \x20       }"
            ),
            "Unexpected direct_pattern_suite rendering:\n{}",
            rendered
        );

        // Only legacy pattern should be recorded as a raw pattern reference in model.patterns
        let pat_paths: Vec<&str> = model.patterns.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(pat_paths, vec!["pat_legacy"]);
        Ok(())
    }

    #[test]
    fn measurement_collision_emits_once_and_aligns_pattern_bookkeeping() -> crate::Result<()> {
        let template: crate::prog_gen::TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Custom",
                "parameters": {}
            }"#,
        )?;

        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut tm = crate::prog_gen::Test::new("custom_tm", 1, SupportedTester::V93KSMT8);
        tm.import_test_template(&template)?;
        model.tests.insert(1, tm);

        let flow = node!(PGM::Flow, "collision".to_string() =>
            node!(PGM::DefTestInv, 2, "collide_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 2, 1),
            node!(PGM::SetAttr, 2, "name".to_string(), Some(ParamValue::String("collide_suite".to_string())), false),
            node!(PGM::SetAttr, 2, "pattern".to_string(), Some(ParamValue::String("LegacyPat".to_string())), false),
            node!(PGM::SetAttr, 2, "spec".to_string(), Some(ParamValue::String("LegacySpec".to_string())), false),
            node!(PGM::SetAttr, 1, "measurement.pattern".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("pkg.patterns.Qualified")?),
            node!(PGM::SetAttr, 1, "measurement.specification".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("pkg.specs.QualifiedSpec")?),
            node!(PGM::Test, 2, FlowID::from_str("collide_suite"))
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let (model, files) = run(&ast, output_dir.path(), model)?;
        let flow_file = files
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("COLLISION.flow"))
            .expect("COLLISION.flow should be generated");
        let rendered = fs::read_to_string(flow_file)?;

        assert_eq!(
            rendered.matches("measurement.pattern =").count(),
            1,
            "{}",
            rendered
        );
        assert_eq!(
            rendered.matches("measurement.specification =").count(),
            1,
            "{}",
            rendered
        );
        assert!(
            rendered.contains("measurement.pattern = setupRef(pkg.patterns.Qualified);"),
            "{}",
            rendered
        );
        assert!(
            rendered.contains("measurement.specification = setupRef(pkg.specs.QualifiedSpec);"),
            "{}",
            rendered
        );
        assert!(
            model.patterns.is_empty(),
            "Expected no legacy pattern in model.patterns: {:?}",
            model.patterns
        );
        Ok(())
    }

    #[test]
    fn plain_method_measurement_strings_keep_legacy_assignments_and_pattern_bookkeeping(
    ) -> crate::Result<()> {
        let template: crate::prog_gen::TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.PlainMeas",
                "parameters": {
                    "measurement.pattern": { "type": "String" },
                    "measurement.specification": { "type": "String" }
                }
            }"#,
        )?;

        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut tm = crate::prog_gen::Test::new("plain_tm", 1, SupportedTester::V93KSMT8);
        tm.import_test_template(&template)?;
        model.tests.insert(1, tm);

        let flow = node!(PGM::Flow, "plain_meas".to_string() =>
            node!(PGM::DefTestInv, 2, "plain_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 2, 1),
            node!(PGM::SetAttr, 2, "name".to_string(), Some(ParamValue::String("plain_suite".to_string())), false),
            node!(PGM::SetAttr, 2, "pattern".to_string(), Some(ParamValue::String("LegacyPat".to_string())), false),
            node!(PGM::SetAttr, 2, "spec".to_string(), Some(ParamValue::String("LegacySpec".to_string())), false),
            node!(PGM::SetAttr, 1, "measurement.pattern".to_string(), Some(ParamValue::String("plain_pat".to_string())), false),
            node!(PGM::SetAttr, 1, "measurement.specification".to_string(), Some(ParamValue::String("plain_spec".to_string())), false),
            node!(PGM::Test, 2, FlowID::from_str("plain_suite"))
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let (model, files) = run(&ast, output_dir.path(), model)?;
        let flow_file = files
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("PLAIN_MEAS.flow"))
            .expect("PLAIN_MEAS.flow should be generated");
        let rendered = fs::read_to_string(flow_file)?;

        assert!(
            rendered.contains(
                "        suite plain_suite calls example.tm.PlainMeas {\n\
                 \x20           measurement.pattern = setupRef(patterns.LegacyPat);\n\
                 \x20           measurement.specification = setupRef(specs.LegacySpec);\n\
                 \x20           measurement.pattern = \"plain_pat\";\n\
                 \x20           measurement.specification = \"plain_spec\";\n\
                 \x20       }"
            ),
            "Unexpected plain_suite rendering:\n{}",
            rendered
        );
        let pat_paths: Vec<&str> = model.patterns.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(pat_paths, vec!["LegacyPat"]);
        Ok(())
    }

    #[test]
    fn suite_setup_ref_alias_emits_canonical_method_field_and_deduplicates_consistently(
    ) -> crate::Result<()> {
        let template: crate::prog_gen::TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Aliased",
                "parameters": {
                    "canonical": { "type": "String" },
                    "measurement.pattern": { "type": "String" }
                },
                "aliases": {
                    "alias": "canonical",
                    "pat_alias": "measurement.pattern"
                }
            }"#,
        )?;

        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut tm = crate::prog_gen::Test::new("aliased_tm", 1, SupportedTester::V93KSMT8);
        tm.import_test_template(&template)?;
        model.tests.insert(1, tm);

        let flow = node!(PGM::Flow, "aliased_refs".to_string() =>
            node!(PGM::DefTestInv, 2, "alias_suite".to_string(), SupportedTester::V93KSMT8),
            node!(PGM::AssignTestToInv, 2, 1),
            node!(PGM::SetAttr, 2, "name".to_string(), Some(ParamValue::String("alias_suite".to_string())), false),
            node!(PGM::SetAttr, 2, "pattern".to_string(), Some(ParamValue::String("LegacyPat".to_string())), false),
            node!(PGM::SetAttr, 1, "canonical".to_string(), Some(ParamValue::String("Plain".to_string())), false),
            node!(PGM::SetAttr, 2, "alias".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("pkg.Special")?),
            node!(PGM::SetAttr, 2, "pat_alias".to_string(), None, false).with_setup_ref_value(SetupRefValue::setup_ref("pkg.patterns.AliasedPat")?),
            node!(PGM::Test, 2, FlowID::from_str("alias_suite"))
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let (model, files) = run(&ast, output_dir.path(), model)?;
        let flow_file = files
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("ALIASED_REFS.flow"))
            .expect("ALIASED_REFS.flow should be generated");
        let rendered = fs::read_to_string(flow_file)?;

        assert!(
            rendered.contains(
                "        suite alias_suite calls example.tm.Aliased {\n\
                 \x20           canonical = setupRef(pkg.Special);\n\
                 \x20           measurement.pattern = setupRef(pkg.patterns.AliasedPat);\n\
                 \x20       }"
            ),
            "Unexpected alias_suite rendering:\n{}",
            rendered
        );
        assert!(!rendered.contains("alias ="), "{}", rendered);
        assert!(!rendered.contains("pat_alias ="), "{}", rendered);
        assert!(!rendered.contains("\"Plain\""), "{}", rendered);
        assert!(!rendered.contains("LegacyPat"), "{}", rendered);
        assert!(
            model.patterns.is_empty(),
            "Expected no legacy pattern in model.patterns: {:?}",
            model.patterns
        );
        Ok(())
    }

    #[test]
    fn alpha_sort_is_case_insensitive() {
        assert_eq!(
            FlowGenerator::alpha_cmp("testName", "testerState"),
            Ordering::Greater
        );
        assert_eq!(
            FlowGenerator::alpha_cmp("Y1Variable", "zDataDeltaLimit"),
            Ordering::Less
        );
    }

    #[test]
    fn conditional_render_is_emitted() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "conditional_render".to_string() =>
            node!(PGM::Render, "initialize();".to_string()),
            node!(PGM::TestStr, "test1".to_string(), FlowID::from_str("test1"), None, None, None),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("test1")]) =>
                node!(PGM::Render, "stop();".to_string())
            )
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("CONDITIONAL_RENDER.flow")
            })
            .expect("expected generated SMT8 flow file");
        let flow = fs::read_to_string(flow_path)?;

        assert!(flow.contains("        initialize();\n        test1.execute();"));
        assert!(flow.contains("if (TEST1_FAILED == 1) {\n            stop();\n        }"));
        Ok(())
    }

    #[test]
    fn passed_and_failed_branches_render_as_if_else() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "branches".to_string() =>
            node!(PGM::TestStr, "t1".to_string(), FlowID::from_str("t1"), None, None, None =>
                node!(PGM::OnFailed, FlowID::from_str("t1") =>
                    node!(PGM::Render, "failed();".to_string())
                ),
                node!(PGM::OnPassed, FlowID::from_str("t1") =>
                    node!(PGM::Render, "passed();".to_string())
                )
            )
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("BRANCHES.flow"))
            .expect("expected generated SMT8 flow file");
        let flow = fs::read_to_string(flow_path)?;

        assert!(
            flow.contains("t1.execute();\n        if (t1.pass) {\n            passed();\n        } else {\n            failed();\n        }"),
            "{}",
            flow
        );
        Ok(())
    }

    #[test]
    fn only_failed_branch_renders_as_if_not_passed() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "failed_only".to_string() =>
            node!(PGM::TestStr, "t1".to_string(), FlowID::from_str("t1"), None, None, None =>
                node!(PGM::OnFailed, FlowID::from_str("t1") =>
                    node!(PGM::Render, "failed();".to_string())
                )
            )
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("FAILED_ONLY.flow")
            })
            .expect("expected generated SMT8 flow file");
        let flow = fs::read_to_string(flow_path)?;

        assert!(
            flow.contains(
                "t1.execute();\n        if (!t1.pass) {\n            failed();\n        }\n"
            ),
            "{}",
            flow
        );
        assert!(!flow.contains("else"), "{}", flow);
        Ok(())
    }

    #[test]
    fn flow_names_keep_their_underscores() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "main__retest  final".to_string() =>
            node!(PGM::TestStr, "test1".to_string(), FlowID::from_str("test1"), None, None, None)
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        // A run of spaces is one underscore, the name's own underscores are kept
        assert!(
            files.iter().any(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("MAIN__RETEST_FINAL.flow")
            }),
            "{:?}",
            files
        );
        Ok(())
    }

    #[test]
    fn multiline_render_is_indented() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "multiline_render".to_string() =>
            node!(PGM::Volatile, "render_enabled".to_string()),
            node!(PGM::Render, "initialize();\nconfigure();".to_string()),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["render_enabled".to_string()]) =>
                node!(PGM::Render, "stop();\ncleanup();".to_string())
            )
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("MULTILINE_RENDER.flow")
            })
            .expect("expected generated SMT8 flow file");
        let flow = fs::read_to_string(flow_path)?;

        assert!(flow.contains("        initialize();\n        configure();"));
        assert!(flow.contains(
            "if (RENDER_ENABLED == 1) {\n            stop();\n            cleanup();\n        }"
        ));
        Ok(())
    }

    #[test]
    fn nested_result_branch_keeps_parent_guard() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "if_failed_retest".to_string() =>
            node!(PGM::Volatile, "$Alarm".to_string()),
            node!(PGM::TestStr, "primary_check".to_string(), FlowID::from_str("primary_check"), None, None, None),
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("primary_check")]) =>
                node!(PGM::TestStr, "primary_check_retest".to_string(), FlowID::from_str("primary_check_retest_id"), None, None, None),
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("primary_check_retest_id")]) =>
                    node!(PGM::Condition, FlowCondition::IfFlag(vec!["$Alarm".to_string()]))
                )
            )
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let flow_path = files
            .iter()
            .find(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("IF_FAILED_RETEST.flow")
            })
            .expect("expected generated SMT8 flow file");
        let flow = fs::read_to_string(flow_path)?;

        assert!(flow.contains("primary_check.execute();"));
        assert!(flow.contains("if (!primary_check.pass) {"));
        assert!(flow.contains("primary_check_retest.execute();"));
        assert!(flow.contains("if (!primary_check_retest.pass) {"));
        assert!(
            !flow.contains("primary_check.execute();\n        if (!primary_check_retest.pass) {")
        );
        Ok(())
    }

    fn set_variable(name: &str, value: &str) -> crate::ast::Node<PGM> {
        node!(PGM::SetVariable, name.to_string(), value.to_string())
    }

    fn if_expr_node(
        expression: &str,
        children: Vec<crate::ast::Node<PGM>>,
    ) -> crate::ast::Node<PGM> {
        let mut node = node!(
            PGM::Condition,
            FlowCondition::IfExpr(expression.to_string())
        );
        for child in children {
            node.add_child(child);
        }
        node
    }

    fn local_variable(name: &str) -> crate::ast::Node<PGM> {
        node!(PGM::LocalVariable, name.to_string())
    }

    /// The flow of the issue: a counter which assigns and reads its own variable
    fn counter(declare_local: bool) -> crate::ast::Node<PGM> {
        let mut children = vec![];
        if declare_local {
            children.push(local_variable("passed_count"));
        }
        children.extend(vec![
            set_variable("passed_count", "-1"),
            test_str("count"),
            if_expr_node("count.pass", vec![set_variable("passed_count", "1")]),
            if_expr_node("passed_count == 1", vec![test_str("counted")]),
        ]);
        flow_group("counter", children)
    }

    #[test]
    fn a_local_variable_assigned_and_read_by_one_flow_stays_in_it() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![counter(true)])
        );
        let counter = render_flow_file(flow.clone(), "COUNTER.flow")?;
        assert!(
            counter.contains("    out passed_count = -1;"),
            "{}",
            counter
        );
        assert!(!counter.contains("in passed_count"), "{}", counter);
        assert!(
            counter.contains("    execute {\n        passed_count = -1;\n\n        passed_count = -1;\n        count.execute();"),
            "{}",
            counter
        );
        for file in ["OUTER.flow", "TOP.flow"] {
            let parent = render_flow_file(flow.clone(), file)?;
            assert!(!parent.contains("passed_count"), "{}: {}", file, parent);
        }
        Ok(())
    }

    #[test]
    fn a_variable_declared_local_by_an_enclosing_flow_is_local() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![local_variable("passed_count"), counter(false)])
        );
        let counter = render_flow_file(flow.clone(), "COUNTER.flow")?;
        assert!(
            counter.contains("    out passed_count = -1;"),
            "{}",
            counter
        );
        assert!(!counter.contains("in passed_count"), "{}", counter);
        for file in ["OUTER.flow", "TOP.flow"] {
            let parent = render_flow_file(flow.clone(), file)?;
            assert!(!parent.contains("passed_count"), "{}: {}", file, parent);
        }
        Ok(())
    }

    #[test]
    fn a_local_variable_is_passed_out_as_far_as_another_reader() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![
                local_variable("v"),
                flow_group("setter", vec![set_variable("v", "1")]),
                flow_group("reader", vec![if_expr_node("v == 1", vec![test_str("t")])]),
            ])
        );
        let setter = render_flow_file(flow.clone(), "SETTER.flow")?;
        assert!(setter.contains("    out v = -1;"), "{}", setter);
        assert!(!setter.contains("in v"), "{}", setter);
        let outer = render_flow_file(flow.clone(), "OUTER.flow")?;
        assert!(!outer.contains("in v"), "{}", outer);
        assert!(!outer.contains("out v"), "{}", outer);
        assert!(outer.contains("v = SETTER.v;"), "{}", outer);
        assert!(outer.contains("READER.v = v;"), "{}", outer);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains(" v "), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_variable_declared_as_an_output_is_passed_out_to_every_enclosing_flow(
    ) -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![flow_group("setter", vec![
                local_variable("v"),
                node!(PGM::OutputVariable, "v".to_string()),
                set_variable("v", "1"),
            ])])
        );
        for file in ["SETTER.flow", "OUTER.flow", "TOP.flow"] {
            let rendered = render_flow_file(flow.clone(), file)?;
            assert!(
                rendered.contains("    out v = -1;"),
                "{}: {}",
                file,
                rendered
            );
            assert!(!rendered.contains("in v"), "{}: {}", file, rendered);
        }
        Ok(())
    }

    #[test]
    fn an_assigned_variable_which_is_not_declared_local_is_an_input_as_before() -> crate::Result<()>
    {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![counter(false)])
        );
        let counter = render_flow_file(flow.clone(), "COUNTER.flow")?;
        assert!(counter.contains("    in passed_count = -1;"), "{}", counter);
        let outer = render_flow_file(flow.clone(), "OUTER.flow")?;
        assert!(
            outer.contains("COUNTER.passed_count = passed_count;"),
            "{}",
            outer
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("    in passed_count = -1;"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_variable_is_passed_down_to_a_sub_flow_which_reads_it() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("outer", vec![
                local_variable("cnt"),
                set_variable("cnt", "1"),
                flow_group("child", vec![if_expr_node("cnt > 0", vec![set_flag("CHILD_SAW")])]),
            ])
        );
        let outer = render_flow_file(flow.clone(), "OUTER.flow")?;
        assert!(outer.contains("    out cnt = -1;"), "{}", outer);
        assert!(!outer.contains("in cnt"), "{}", outer);
        assert!(outer.contains("CHILD.cnt = cnt;"), "{}", outer);
        let child = render_flow_file(flow.clone(), "CHILD.flow")?;
        assert!(child.contains("    in cnt = -1;"), "{}", child);
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(!top.contains("cnt"), "{}", top);
        Ok(())
    }

    fn if_enable_node(enable: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut node = node!(
            PGM::Condition,
            FlowCondition::IfEnable(vec![enable.to_string()])
        );
        for child in children {
            node.add_child(child);
        }
        node
    }

    #[test]
    fn a_local_flag_assigned_as_a_variable_by_another_flow_is_routed_as_before() -> crate::Result<()>
    {
        let flow = node!(PGM::Flow, "top".to_string() =>
            local_flag("X"),
            flow_group("setter", vec![set_flag("X")]),
            flow_group("writer", vec![if_enable_node("w", vec![set_variable("X", "2")])])
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("X = SETTER.X;"), "{}", top);
        assert!(top.contains("WRITER.X = X;"), "{}", top);
        assert!(!top.contains("in X = -1;"), "{}", top);
        Ok(())
    }

    #[test]
    fn a_local_variable_declaration_does_not_apply_to_a_flag_of_its_name() -> crate::Result<()> {
        let flow = |declare: bool| {
            let mut top = node!(PGM::Flow, "top".to_string());
            if declare {
                top.add_child(local_variable("X"));
            }
            top.add_child(flow_group("setter", vec![set_flag("X")]));
            top
        };
        let undeclared = render_flow_file(flow(false), "TOP.flow")?;
        assert!(undeclared.contains("    out X = -1;"), "{}", undeclared);
        assert!(undeclared.contains("X = SETTER.X;"), "{}", undeclared);
        let declared = render_flow_file(flow(true), "TOP.flow")?;
        assert_eq!(declared, undeclared);
        Ok(())
    }

    #[test]
    fn a_local_variable_named_as_an_enable_of_its_flow_is_an_error() {
        let flow = node!(PGM::Flow, "top".to_string() =>
            flow_group("child", vec![
                local_variable("GATE"),
                if_enable_node("gate", vec![set_variable("GATE", "0")]),
            ])
        );
        let error = render_flow_file(flow, "CHILD.flow")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("The local variable 'GATE' is held by a flow which also needs an input"),
            "{}",
            error
        );
    }

    #[test]
    fn a_local_variable_named_as_an_input_of_a_sub_flow_is_an_error() {
        let consumer = |condition: FlowCondition| {
            let mut node = node!(PGM::Condition, condition);
            node.add_child(test_str("t"));
            flow_group("consumer", vec![node])
        };
        for (name, condition) in [
            ("GATE", FlowCondition::IfEnable(vec!["gate".to_string()])),
            ("JOB", FlowCondition::IfJob(vec!["ft".to_string()])),
        ] {
            let flow = node!(PGM::Flow, "top".to_string() =>
                local_variable(name),
                set_variable(name, "1"),
                consumer(condition)
            );
            let error = render_flow_file(flow, "TOP.flow").unwrap_err().to_string();
            assert!(
                error.contains(&format!(
                    "The local variable '{}' is held by a flow which also needs an input",
                    name
                )),
                "{}",
                error
            );
        }
    }

    #[test]
    fn a_flag_condition_reads_a_local_variable_of_its_name() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "top".to_string() =>
            local_variable("READY"),
            flow_group("setter", vec![set_variable("READY", "1")]),
            flow_group("reader", vec![node!(PGM::Condition, FlowCondition::IfFlag(vec!["READY".to_string()]) =>
                test_str("t")
            )])
        );
        let top = render_flow_file(flow, "TOP.flow")?;
        assert!(top.contains("READY = SETTER.READY;"), "{}", top);
        assert!(top.contains("READER.READY = READY;"), "{}", top);
        assert!(!top.contains("in READY"), "{}", top);
        Ok(())
    }

    fn o1(o1_formatting: bool) -> Options {
        Options {
            o1_formatting,
            ..Default::default()
        }
    }

    /// Renders the given flow AST for SMT8, formatted as Origen 1 does or not, and returns the content
    /// of every flow file by its name
    fn render_flows(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run_with_options(&ast, output_dir.path(), model, &o1(o1_formatting))?;
        let mut flows = std::collections::HashMap::new();
        for path in files {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".flow") {
                flows.insert(name, fs::read_to_string(&path)?);
            }
        }
        Ok(flows)
    }

    fn o1_example() -> crate::ast::Node<PGM> {
        let test = |name: &str| {
            node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(name),
                None,
                None,
                None
            )
        };
        node!(PGM::Flow, "main".to_string() =>
            node!(PGM::SubFlow, "vmin".to_string(), None =>
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["CONTINUE_ON_FAIL".to_string()]) =>
                    test("t1")
                ),
                node!(PGM::SetFlag, "RUN_FALLBACK_TRUE".to_string(), true, false)
            ),
            node!(PGM::Group, "plain".to_string(), None, GroupType::Flow, Some(FlowID::from_str("plain")) =>
                test("t2")
            ),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["RUN_FALLBACK_TRUE".to_string()]) =>
                test("t3")
            )
        )
    }

    #[test]
    fn flows_are_formatted_as_origen_1_does_when_asked() -> crate::Result<()> {
        let flows = render_flows(o1_example(), true)?;
        let main = &flows["MAIN.flow"];
        assert!(
            main.contains(
                "    execute {\n\
                \x20       // VMIN sub-flow input variables\n\
                \x20       {\n\
                \x20           VMIN.CONTINUE_ON_FAIL = CONTINUE_ON_FAIL;\n\
                \x20       }\n\
                \x20       VMIN.execute();\n\
                \x20       // VMIN sub-flow output variables\n\
                \x20       {\n\
                \x20           RUN_FALLBACK_TRUE = VMIN.RUN_FALLBACK_TRUE;\n\
                \x20       }\n\
                \x20       PLAIN.execute();\n"
            ),
            "{}",
            main
        );
        // A flag which only a sub-flow sets is declared, but not initialized
        assert!(main.contains("    out RUN_FALLBACK_TRUE = -1;"), "{}", main);
        assert!(
            !main.contains("        RUN_FALLBACK_TRUE = -1;"),
            "{}",
            main
        );
        // The sub-flow which sets it initializes it
        let vmin = &flows["VMIN.flow"];
        assert!(
            vmin.contains("    execute {\n        RUN_FALLBACK_TRUE = -1;\n\n"),
            "{}",
            vmin
        );
        Ok(())
    }

    #[test]
    fn flows_are_formatted_as_before_by_default() -> crate::Result<()> {
        let flows = render_flows(o1_example(), false)?;
        let main = &flows["MAIN.flow"];
        assert!(
            main.contains(
                "    execute {\n\
                \x20       RUN_FALLBACK_TRUE = -1;\n\
                \n\
                \x20       VMIN.CONTINUE_ON_FAIL = CONTINUE_ON_FAIL;\n\
                \x20       VMIN.execute();\n\
                \x20       RUN_FALLBACK_TRUE = VMIN.RUN_FALLBACK_TRUE;\n\
                \x20       PLAIN.execute();\n"
            ),
            "{}",
            main
        );
        assert!(!main.contains("sub-flow"), "{}", main);
        Ok(())
    }

    #[test]
    fn suite_parameters_are_ordered_by_camelized_byte_order_when_formatted_as_origen_1_does(
    ) -> crate::Result<()> {
        let mut values = indexmap::IndexMap::new();
        for name in [
            "scan.SSN",
            "logging",
            "outputType",
            "Zed",
            "alpha2",
            "alpha10",
            "specSearch.valid_P2F",
            "specSearch.valid_F2P",
            "specSearch.valid_allP",
            "specSearch.valid_allF",
        ] {
            values.insert(name.to_string(), ParamValue::Int(1));
        }
        let render = |o1_formatting: bool| -> crate::Result<Vec<String>> {
            let output_dir = tempdir()?;
            let generator = FlowGenerator::new(
                output_dir.path(),
                Model::new(SupportedTester::V93KSMT8),
                &o1(o1_formatting),
            );
            let mut rendered: Vec<u8> = vec![];
            generator.render_sorted_contents(
                &mut rendered,
                0,
                None,
                &values,
                &indexmap::IndexMap::new(),
                None,
                &indexmap::IndexMap::new(),
            )?;
            Ok(String::from_utf8(rendered)
                .unwrap()
                .lines()
                .map(|l| l.split(' ').next().unwrap().to_string())
                .collect())
        };
        assert_eq!(
            render(true)?,
            vec![
                "Zed",
                "alpha10",
                "alpha2",
                "logging",
                "outputType",
                "scan.SSN",
                // Origen 1's order: valid_allF is validAllf, valid_F2P is validF2p
                "specSearch.valid_allF",
                "specSearch.valid_allP",
                "specSearch.valid_F2P",
                "specSearch.valid_P2F"
            ]
        );
        assert_eq!(
            render(false)?,
            vec![
                "alpha10",
                "alpha2",
                "logging",
                "outputType",
                "scan.SSN",
                "specSearch.valid_allF",
                "specSearch.valid_allP",
                "specSearch.valid_F2P",
                "specSearch.valid_P2F",
                "Zed"
            ]
        );
        Ok(())
    }

    #[test]
    fn collection_parameters_are_in_definition_order_when_formatted_as_origen_1_does(
    ) -> crate::Result<()> {
        use crate::prog_gen::model::{TestCollection, TestCollectionItem};
        use crate::prog_gen::ParamType;
        let mut collection = TestCollection::new("variable");
        for name in ["expression", "outputVariable", "outputType", "logging"] {
            collection
                .params
                .insert(name.to_string(), ParamType::String);
        }
        let mut item = TestCollectionItem::from_collection(100, 1, "param0", &collection);
        for name in ["logging", "outputType", "outputVariable", "expression"] {
            item.values
                .insert(name.to_string(), ParamValue::String(name.to_string()));
        }
        let mut suite_values = indexmap::IndexMap::new();
        for name in ["testDescription.a", "binning.binnable"] {
            suite_values.insert(name.to_string(), ParamValue::Int(1));
        }
        let mut collections = indexmap::IndexMap::new();
        collections.insert("variable".to_string(), vec![100]);

        let render = |o1_formatting: bool| -> crate::Result<Vec<String>> {
            let output_dir = tempdir()?;
            let mut model = Model::new(SupportedTester::V93KSMT8);
            model.test_collection_items.insert(100, item.clone());
            let generator = FlowGenerator::new(output_dir.path(), model, &o1(o1_formatting));
            let mut rendered: Vec<u8> = vec![];
            generator.render_sorted_contents(
                &mut rendered,
                0,
                None,
                &suite_values,
                &indexmap::IndexMap::new(),
                None,
                &collections,
            )?;
            Ok(String::from_utf8(rendered)
                .unwrap()
                .lines()
                .map(|l| l.trim().split(' ').next().unwrap().to_string())
                .collect())
        };
        assert_eq!(
            render(true)?,
            vec![
                "binning.binnable",
                "testDescription.a",
                "variable[param0]",
                "expression",
                "outputVariable",
                "outputType",
                "logging",
                "};"
            ]
        );
        assert_eq!(
            render(false)?,
            vec![
                "binning.binnable",
                "testDescription.a",
                "variable[param0]",
                "expression",
                "logging",
                "outputType",
                "outputVariable",
                "};"
            ]
        );
        Ok(())
    }

    #[test]
    fn a_declared_output_is_not_initialized_when_formatted_as_origen_1_does() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::OutputVariable, "nativeOut".to_string()),
            node!(PGM::OutputVariable, "BOTH".to_string()),
            node!(PGM::SetFlag, "BOTH".to_string(), true, false),
            node!(PGM::SetFlag, "EXPLICIT".to_string(), true, false)
        );
        let main = render_flows(flow.clone(), true)?
            .remove("MAIN.flow")
            .unwrap();
        assert!(main.contains("    out nativeOut = -1;"), "{}", main);
        assert!(
            main.contains("    execute {\n        BOTH = -1;\n        EXPLICIT = -1;\n\n"),
            "{}",
            main
        );
        assert!(!main.contains("        nativeOut = -1;"), "{}", main);
        // By default, it is initialized as before
        let main = render_flows(flow, false)?.remove("MAIN.flow").unwrap();
        assert!(main.contains("        nativeOut = -1;"), "{}", main);
        Ok(())
    }

    #[test]
    fn a_flag_which_is_only_cleared_is_not_initialized_when_formatted_as_origen_1_does(
    ) -> crate::Result<()> {
        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::OutputVariable, "CLEARED".to_string()),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["clear".to_string()]) =>
                node!(PGM::SetFlag, "CLEARED".to_string(), false, false),
                node!(PGM::SetFlag, "BOTH".to_string(), false, false)
            ),
            node!(PGM::SetFlag, "BOTH".to_string(), true, false)
        );
        let main = render_flows(flow.clone(), true)?
            .remove("MAIN.flow")
            .unwrap();
        assert!(
            main.contains("    execute {\n        BOTH = -1;\n\n        if (CLEAR == 1) {"),
            "{}",
            main
        );
        assert!(!main.contains("        CLEARED = -1;"), "{}", main);
        assert!(main.contains("CLEARED = 0;"), "{}", main);
        let main = render_flows(flow, false)?.remove("MAIN.flow").unwrap();
        assert!(main.contains("        CLEARED = -1;"), "{}", main);
        Ok(())
    }

    #[test]
    fn the_flags_a_flow_sets_are_not_serialized_with_its_data() {
        let mut data = super::FlowData::default();
        data.set_flags.insert("X".to_string());
        let serialized = serde_json::to_string(&data).unwrap();
        assert!(!serialized.contains("set_flags"), "{}", serialized);
        assert!(serialized.contains("modified_flags"), "{}", serialized);
    }

    /// Renders the given flow AST for SMT8, with or without empty else branches, and returns the
    /// execute section of its top-level flow file
    fn render_execute(flow: crate::ast::Node<PGM>, empty_else: bool) -> crate::Result<String> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run_with_empty_else(&ast, output_dir.path(), model, empty_else)?;
        let flow = fs::read_to_string(
            files
                .iter()
                .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("MAIN.flow"))
                .expect("expected generated SMT8 flow file"),
        )?;
        Ok(flow.split_once("    execute {\n").unwrap().1.to_string())
    }

    fn condition(
        condition: FlowCondition,
        children: Vec<crate::ast::Node<PGM>>,
    ) -> crate::ast::Node<PGM> {
        let mut node = node!(PGM::Condition, condition);
        for child in children {
            node.add_child(child);
        }
        node
    }

    #[test]
    fn an_empty_else_is_rendered_unless_turned_off() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Loop, Some(LoopCount::Fixed(2)), Some("i".to_string()), false, 1 =>
                condition(FlowCondition::IfExpr("x.pass".to_string()), vec![test_str("t1")])
            ),
            condition(FlowCondition::IfJob(vec!["ws".to_string()]), vec![test_str("t2")]),
            condition(FlowCondition::IfEnable(vec!["e".to_string()]), vec![test_str("t3")]),
            condition(FlowCondition::IfFlag(vec!["f".to_string()]), vec![test_str("t4")])
        );
        let rendered = render_execute(flow.clone(), true)?;
        assert_eq!(
            rendered,
            "        for (i : 1..2) {\n\
            \x20           if (x.pass) {\n\
            \x20               t1.execute();\n\
            \x20           } else {\n\
            \x20           }\n\
            \x20       }\n\
            \x20       if (JOB == \"WS\") {\n\
            \x20           t2.execute();\n\
            \x20       } else {\n\
            \x20       }\n\
            \x20       if (E == 1) {\n\
            \x20           t3.execute();\n\
            \x20       } else {\n\
            \x20       }\n\
            \x20       if (F == 1) {\n\
            \x20           t4.execute();\n\
            \x20       } else {\n\
            \x20       }\n\
            \x20   }\n\
            }\n"
        );
        let rendered = render_execute(flow, false)?;
        assert_eq!(
            rendered,
            "        for (i : 1..2) {\n\
            \x20           if (x.pass) {\n\
            \x20               t1.execute();\n\
            \x20           }\n\
            \x20       }\n\
            \x20       if (JOB == \"WS\") {\n\
            \x20           t2.execute();\n\
            \x20       }\n\
            \x20       if (E == 1) {\n\
            \x20           t3.execute();\n\
            \x20       }\n\
            \x20       if (F == 1) {\n\
            \x20           t4.execute();\n\
            \x20       }\n\
            \x20   }\n\
            }\n"
        );
        Ok(())
    }

    #[test]
    fn an_else_with_content_is_rendered_when_empty_else_is_off() -> crate::Result<()> {
        let flow = node!(PGM::Flow, "main".to_string() =>
            // Content only in the else branch
            condition(FlowCondition::UnlessFlag(vec!["f".to_string()]), vec![test_str("t1")]),
            // Content in both branches, with an empty else nested in the else branch
            condition(FlowCondition::IfExpr("a".to_string()), vec![
                test_str("t2"),
                node!(PGM::Else =>
                    condition(FlowCondition::IfExpr("b".to_string()), vec![test_str("t3")])
                ),
            ])
        );
        let rendered = render_execute(flow, false)?;
        assert_eq!(
            rendered,
            "        if (F == 1) {\n\
            \x20       } else {\n\
            \x20           t1.execute();\n\
            \x20       }\n\
            \x20       if (a) {\n\
            \x20           t2.execute();\n\
            \x20       } else {\n\
            \x20           if (b) {\n\
            \x20               t3.execute();\n\
            \x20           }\n\
            \x20       }\n\
            \x20   }\n\
            }\n"
        );
        Ok(())
    }

    /// Renders the given flow AST for SMT8 and returns the name and content of every flow file
    fn render_flow_files(flow: crate::ast::Node<PGM>) -> crate::Result<Vec<(String, String)>> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run(&ast, output_dir.path(), model)?;
        let mut flows = vec![];
        for path in files {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".flow") {
                flows.push((name, fs::read_to_string(&path)?));
            }
        }
        Ok(flows)
    }

    fn resources(keep_flows: bool, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut block = if keep_flows {
            node!(PGM::ResourcesKeepFlows)
        } else {
            node!(PGM::Resources)
        };
        for child in children {
            block.add_child(child);
        }
        block
    }

    fn main_flow(children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut flow = node!(PGM::Flow, "main".to_string());
        for child in children {
            flow.add_child(child);
        }
        flow
    }

    fn sub_flow(name: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut flow = node!(PGM::SubFlow, name.to_string(), None);
        for child in children {
            flow.add_child(child);
        }
        flow
    }

    fn if_enable(enable: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut condition = node!(
            PGM::Condition,
            FlowCondition::IfEnable(vec![enable.to_string()])
        );
        for child in children {
            condition.add_child(child);
        }
        condition
    }

    fn if_flag(flag: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut condition = node!(
            PGM::Condition,
            FlowCondition::IfFlag(vec![flag.to_string()])
        );
        for child in children {
            condition.add_child(child);
        }
        condition
    }

    fn if_expr(expression: &str, children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut condition = node!(
            PGM::Condition,
            FlowCondition::IfExpr(expression.to_string())
        );
        for child in children {
            condition.add_child(child);
        }
        condition
    }

    fn flow_file<'a>(flows: &'a [(String, String)], name: &str) -> &'a str {
        &flows
            .iter()
            .find(|(file, _)| file == name)
            .unwrap_or_else(|| panic!("expected flow file {} in {:?}", name, flows))
            .1
    }

    #[test]
    fn a_flow_within_resources_is_flattened_unless_flows_are_kept() -> crate::Result<()> {
        for kept in [
            flow_group("shared", vec![test_str("t1")]),
            sub_flow("shared", vec![test_str("t1")]),
        ] {
            let flows = render_flow_files(main_flow(vec![resources(false, vec![kept.clone()])]))?;
            assert_eq!(flows.len(), 1, "{:?}", flows);
            let main = flow_file(&flows, "MAIN.flow");
            assert!(!main.contains("SHARED"), "{}", main);
            assert!(!main.contains("t1"), "{}", main);

            let flows = render_flow_files(main_flow(vec![resources(true, vec![kept])]))?;
            assert_eq!(flows.len(), 2, "{:?}", flows);
            let main = flow_file(&flows, "MAIN.flow");
            assert!(
                main.contains(
                    "    setup {\n        flow SHARED calls flows.main.SHARED { }\n    }"
                ),
                "{}",
                main
            );
            assert!(main.contains("    execute {\n    }"), "{}", main);
            assert!(!main.contains("t1"), "{}", main);
            let shared = flow_file(&flows, "SHARED.flow");
            assert!(
                shared.contains("    execute {\n        t1.execute();\n    }"),
                "{}",
                shared
            );
        }
        Ok(())
    }

    #[test]
    fn a_kept_flow_is_declared_but_not_executed_by_the_enclosing_flow() -> crate::Result<()> {
        // The kept flow is within conditions and a non-flow group, it reads an enable and sets a
        // flag which the enclosing flow reads, and it has a result branch
        let mut kept = flow_group(
            "shared",
            vec![if_enable("E", vec![test_str("t1")]), set_flag("F")],
        );
        kept.add_child(node!(PGM::OnFailed, FlowID::from_str("shared") =>
            node!(PGM::Log, "shared failed".to_string())
        ));
        let flows = render_flow_files(main_flow(vec![
            resources(
                true,
                vec![if_flag(
                    "G",
                    vec![
                        node!(PGM::Group, "tests".to_string(), None, GroupType::Test, None =>
                            node!(PGM::BypassSubFlows => kept)
                        ),
                    ],
                )],
            ),
            if_flag("F", vec![test_str("t2")]),
        ]))?;
        let main = flow_file(&flows, "MAIN.flow");
        // Its interface is as if it were executed
        assert!(main.contains("    in E = -1;"), "{}", main);
        assert!(main.contains("    out F = -1;"), "{}", main);
        assert!(
            main.contains(
                "        flow SHARED calls flows.main.SHARED {\n            bypass = true;\n        }"
            ),
            "{}",
            main
        );
        // Nothing executes it, passes it inputs, reads its outputs or tests its result
        assert!(!main.contains("SHARED."), "{}", main);
        assert!(!main.contains("shared failed"), "{}", main);
        assert!(!main.contains("t1"), "{}", main);
        assert!(
            main.contains("if (F == 1) {\n            t2.execute();\n        }"),
            "{}",
            main
        );

        let shared = flow_file(&flows, "SHARED.flow");
        assert!(shared.contains("    in E = -1;"), "{}", shared);
        assert!(shared.contains("    out F = -1;"), "{}", shared);
        assert!(
            shared.contains("if (E == 1) {\n            t1.execute();\n        }"),
            "{}",
            shared
        );
        assert!(shared.contains("F = 1;"), "{}", shared);
        Ok(())
    }

    #[test]
    fn a_flow_within_a_kept_flow_is_executed_by_it() -> crate::Result<()> {
        let flows = render_flow_files(main_flow(vec![resources(
            true,
            vec![flow_group(
                "shared",
                vec![flow_group("inner", vec![test_str("t1")])],
            )],
        )]))?;
        let shared = flow_file(&flows, "SHARED.flow");
        assert!(
            shared.contains("flow INNER calls flows.main.shared.INNER { }"),
            "{}",
            shared
        );
        assert!(shared.contains("INNER.execute();"), "{}", shared);
        let inner = flow_file(&flows, "INNER.flow");
        assert!(inner.contains("t1.execute();"), "{}", inner);
        Ok(())
    }

    #[test]
    fn the_variables_read_within_kept_resources_are_inputs_unless_the_flow_holds_them(
    ) -> crate::Result<()> {
        let block = || {
            vec![
                if_flag("F", vec![test_str("t1")]),
                if_enable("E", vec![test_str("t2")]),
                if_expr("mode == 6", vec![test_str("t3")]),
                node!(PGM::Loop, Some(LoopCount::Fixed(3)), Some("attempt".to_string()), true, 1 =>
                    if_expr("attempt > 1", vec![test_str("t4")])
                ),
            ]
        };
        let flows = render_flow_files(main_flow(vec![resources(true, block())]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(main.contains("    in E = -1;"), "{}", main);
        assert!(main.contains("    in F = -1;"), "{}", main);
        assert!(main.contains("    in mode = -1;"), "{}", main);
        assert!(!main.contains("attempt"), "{}", main);
        // Nothing within the block is rendered
        assert!(main.contains("    execute {\n    }"), "{}", main);

        // A flag which the flow sets is not an input
        let flows = render_flow_files(main_flow(vec![set_flag("F"), resources(true, block())]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(!main.contains("in F"), "{}", main);
        assert!(main.contains("    in E = -1;"), "{}", main);

        // Nor is it when the block sets it, as when the block is executed
        let mut content = block();
        content.push(set_flag("F"));
        let flows = render_flow_files(main_flow(vec![resources(true, content)]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(!main.contains("in F"), "{}", main);
        assert!(main.contains("    out F = -1;"), "{}", main);
        assert!(!main.contains("F = 1;"), "{}", main);

        // Without keeping flows, the content of the block is not analysed
        let flows = render_flow_files(main_flow(vec![resources(false, block())]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(!main.contains(" in "), "{}", main);
        Ok(())
    }

    #[test]
    fn a_test_result_condition_within_kept_resources_does_not_flag_the_test() -> crate::Result<()> {
        let flows = render_flow_files(main_flow(vec![
            test_str("t1"),
            resources(
                true,
                vec![
                    node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("t1")]) =>
                        test_str("t2")
                    ),
                ],
            ),
        ]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(
            main.contains("    execute {\n        t1.execute();\n    }"),
            "{}",
            main
        );
        Ok(())
    }

    #[test]
    fn the_counter_of_a_loop_around_a_kept_flow_is_not_an_input_of_the_enclosing_flow(
    ) -> crate::Result<()> {
        let flows = render_flow_files(main_flow(vec![resources(
            true,
            vec![
                node!(PGM::Loop, Some(LoopCount::Fixed(3)), Some("attempt".to_string()), false, 1 =>
                    flow_group("shared", vec![if_expr("attempt > 1", vec![test_str("t1")])])
                ),
                node!(PGM::Loop, Some(LoopCount::Variable("retryCount".to_string())), Some("retry".to_string()), false, 1 =>
                    flow_group("retried", vec![if_expr("retry > 1", vec![test_str("t2")])])
                ),
            ],
        )]))?;
        let main = flow_file(&flows, "MAIN.flow");
        assert!(!main.contains("attempt"), "{}", main);
        assert!(!main.contains("in retry ="), "{}", main);
        // The count is read by the loop, as when it is executed
        assert!(main.contains("    in retryCount = -1;"), "{}", main);
        assert!(
            main.contains("flow SHARED calls flows.main.SHARED { }"),
            "{}",
            main
        );
        assert!(
            main.contains("flow RETRIED calls flows.main.RETRIED { }"),
            "{}",
            main
        );
        assert!(main.contains("    execute {\n    }"), "{}", main);
        let shared = flow_file(&flows, "SHARED.flow");
        assert!(shared.contains("    in attempt = -1;"), "{}", shared);
        let retried = flow_file(&flows, "RETRIED.flow");
        assert!(retried.contains("    in retry = -1;"), "{}", retried);
        Ok(())
    }

    #[test]
    fn the_conditions_around_kept_resources_do_not_remove_those_within_a_kept_flow(
    ) -> crate::Result<()> {
        let guarded = || vec![if_flag("F", vec![set_flag("DID_RUN")])];
        // Adjacent guards are combined, and the combined node is processed again
        let adjacent = || {
            vec![
                if_flag("F", vec![set_flag("DID_RUN")]),
                if_flag("F", vec![set_flag("DID_RUN_ALSO")]),
            ]
        };
        let one = "if (F == 1) {\n            DID_RUN = 1;\n        }";
        let both =
            "if (F == 1) {\n            DID_RUN = 1;\n            DID_RUN_ALSO = 1;\n        }";
        for (kept, expected) in [
            (flow_group("shared", guarded()), one),
            (sub_flow("shared", guarded()), one),
            (flow_group("shared", adjacent()), both),
            (sub_flow("shared", adjacent()), both),
        ] {
            let flows = render_flow_files(main_flow(vec![if_flag(
                "F",
                vec![resources(true, vec![kept])],
            )]))?;
            let shared = flow_file(&flows, "SHARED.flow");
            assert!(shared.contains("    in F = -1;"), "{}", shared);
            assert!(shared.contains(expected), "{}", shared);
        }
        Ok(())
    }

    #[test]
    fn resources_which_keep_flows_are_plain_resources_on_other_testers() -> crate::Result<()> {
        let content = || {
            vec![if_flag(
                "F",
                vec![
                    flow_group("shared", vec![test_str("t1")]),
                    sub_flow("child", vec![if_enable("E", vec![test_str("t2")])]),
                ],
            )]
        };
        for tester in [
            SupportedTester::V93KSMT7,
            SupportedTester::ULTRAFLEX,
            SupportedTester::J750,
        ] {
            let processed = |keep_flows: bool| -> crate::Result<String> {
                let mut flow_ast = crate::ast::AST::new();
                flow_ast.start(main_flow(vec![resources(keep_flows, content())]));
                let (ast, _model) = process_flow(&flow_ast, Model::new(tester), tester, true)?;
                Ok(ast.to_string())
            };
            assert_eq!(processed(true)?, processed(false)?, "{:?}", tester);
        }
        Ok(())
    }

    #[test]
    fn a_kept_flow_gets_no_o1_variable_blocks_as_it_is_not_executed() -> crate::Result<()> {
        let flow = main_flow(vec![resources(
            true,
            vec![flow_group(
                "shared",
                vec![if_enable("E", vec![test_str("t1")]), set_flag("F")],
            )],
        )]);
        let flows = render_flows(flow, true)?;
        let main = &flows["MAIN.flow"];
        assert!(
            main.contains("flow SHARED calls flows.main.SHARED { }"),
            "{}",
            main
        );
        assert!(!main.contains("sub-flow"), "{}", main);
        assert!(!main.contains("SHARED."), "{}", main);
        let shared = &flows["SHARED.flow"];
        assert!(
            shared.contains("    execute {\n        F = -1;\n"),
            "{}",
            shared
        );
        Ok(())
    }

    fn instance_case_example() -> crate::ast::Node<PGM> {
        let group = |name: &str, id: &str| {
            node!(
                PGM::Group,
                name.to_string(),
                None,
                GroupType::Flow,
                Some(FlowID::from_str(id))
            )
        };
        let mut vmin = group("Vmin 800mV", "vmin");
        vmin.add_child(
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["E".to_string()]) =>
                node!(PGM::TestStr, "t1".to_string(), FlowID::from_str("t1"), None, None, None)
            ),
        );
        vmin.add_child(node!(PGM::SetFlag, "OUT".to_string(), true, false));
        vmin.add_child(node!(PGM::OnFailed, FlowID::from_str("vmin") =>
            node!(PGM::SetFlag, "VMIN_FAILED".to_string(), true, false)
        ));
        let mut again = group("VMIN_800MV", "again");
        again.add_child(node!(
            PGM::TestStr,
            "t2".to_string(),
            FlowID::from_str("t2"),
            None,
            None,
            None
        ));
        let mut bypassed = group("Vmin_800mV", "bypassed");
        bypassed.add_child(node!(
            PGM::TestStr,
            "t3".to_string(),
            FlowID::from_str("t3"),
            None,
            None,
            None
        ));
        node!(PGM::Flow, "main".to_string() =>
            vmin,
            again,
            node!(PGM::BypassSubFlows => bypassed),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["OUT".to_string()]) =>
                node!(PGM::TestStr, "t4".to_string(), FlowID::from_str("t4"), None, None, None)
            )
        )
    }

    fn render_with(
        flow: crate::ast::Node<PGM>,
        options: &Options,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let (_model, files) = run_with_options(&ast, output_dir.path(), model, options)?;
        let mut flows = std::collections::HashMap::new();
        for path in files {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".flow") {
                flows.insert(name, fs::read_to_string(&path)?);
            }
        }
        Ok(flows)
    }

    #[test]
    fn sub_flow_instance_names_keep_their_case_when_asked() -> crate::Result<()> {
        let flows = render_with(
            instance_case_example(),
            &Options {
                keep_sub_flow_instance_case: true,
                ..Default::default()
            },
        )?;
        let mut files: Vec<&String> = flows.keys().collect();
        files.sort();
        assert_eq!(
            files,
            vec![
                "MAIN.flow",
                "VMIN_800MV.flow",
                "VMIN_800MV_1.flow",
                "VMIN_800MV_2.flow"
            ]
        );
        let main = &flows["MAIN.flow"];
        for line in [
            "        flow Vmin_800mV calls flows.main.VMIN_800MV { }\n",
            "        flow VMIN_800MV_1 calls flows.main.VMIN_800MV_1 { }\n",
            "        flow Vmin_800mV_2 calls flows.main.VMIN_800MV_2 {\n            bypass = true;\n",
            "        Vmin_800mV.E = E;\n        Vmin_800mV.execute();\n",
            "        OUT = Vmin_800mV.OUT;\n",
            "        if (!Vmin_800mV.pass) {\n",
            "        VMIN_800MV_1.execute();\n",
            "        Vmin_800mV_2.execute();\n",
        ] {
            assert!(main.contains(line), "{}: {}", line, main);
        }
        assert!(!main.contains("VMIN_800MV.execute"), "{}", main);
        // The flows' definitions are upper case
        assert!(flows["VMIN_800MV.flow"].starts_with("flow VMIN_800MV {"));
        assert!(flows["VMIN_800MV_2.flow"].starts_with("flow VMIN_800MV_2 {"));

        // And with Origen 1 formatting, its comments name the instance
        let flows = render_with(
            instance_case_example(),
            &Options {
                keep_sub_flow_instance_case: true,
                o1_formatting: true,
                ..Default::default()
            },
        )?;
        let main = &flows["MAIN.flow"];
        assert!(
            main.contains("        // Vmin_800mV sub-flow input variables\n"),
            "{}",
            main
        );
        assert!(
            main.contains("        // Vmin_800mV sub-flow output variables\n"),
            "{}",
            main
        );
        Ok(())
    }

    #[test]
    fn sub_flow_instance_names_are_upper_case_by_default() -> crate::Result<()> {
        let flows = render_with(instance_case_example(), &Options::default())?;
        let main = &flows["MAIN.flow"];
        assert!(
            main.contains("        flow VMIN_800MV calls flows.main.VMIN_800MV { }\n"),
            "{}",
            main
        );
        assert!(
            main.contains("        flow VMIN_800MV_2 calls flows.main.VMIN_800MV_2 {\n"),
            "{}",
            main
        );
        assert!(
            main.contains("        VMIN_800MV.E = E;\n        VMIN_800MV.execute();\n"),
            "{}",
            main
        );
        assert!(
            main.contains("        if (!VMIN_800MV.pass) {\n"),
            "{}",
            main
        );
        assert!(!main.contains("Vmin"), "{}", main);
        Ok(())
    }

    #[test]
    fn a_test_path_is_made_of_the_sub_flow_instance_names() -> crate::Result<()> {
        let output_dir = tempdir()?;
        for (keep_case, expected) in [(false, "VMIN_800MV"), (true, "Vmin_800mV")] {
            let mut generator = FlowGenerator::new(
                output_dir.path(),
                Model::new(SupportedTester::V93KSMT8),
                &Options {
                    keep_sub_flow_instance_case: keep_case,
                    ..Default::default()
                },
            );
            generator.open_flow_file("main", Default::default())?;
            generator.open_flow_file("Vmin 800mV", Default::default())?;
            assert_eq!(generator.current_flow_path().as_deref(), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn a_sub_flow_instance_named_as_a_suite_is_an_error() {
        let mut flow = super::FlowFile {
            name: "MAIN".to_string(),
            ..Default::default()
        };
        flow.test_ids.push(("Vmin".to_string(), 1));
        flow.sub_flows.push((
            "VMIN".to_string(),
            super::SubFlowTarget::Local("VMIN".to_string()),
        ));
        assert!(flow.check_instance_names(true).is_ok());
        flow.sub_flows.push((
            "Vmin".to_string(),
            super::SubFlowTarget::Local("VMIN_1".to_string()),
        ));
        let error = flow.check_instance_names(true).unwrap_err().to_string();
        assert!(
            error
                .contains("the test suite 'Vmin' and the sub-flow (or flow group) instance 'Vmin'"),
            "{}",
            error
        );
        assert!(error.contains("SMT8 flow 'MAIN'"), "{}", error);
    }

    #[test]
    fn a_suite_and_a_group_with_the_same_kept_case_name_are_an_error() -> crate::Result<()> {
        // The test method is added to the model directly, rather than from a template on the
        // load path, which is global
        let model = || {
            let mut model = Model::new(SupportedTester::V93KSMT8);
            let mut method =
                crate::prog_gen::model::Test::new("vmin_tm", 1, SupportedTester::V93KSMT8);
            method.class_name = Some("instance_case_lib.T".to_string());
            model.tests.insert(1, method);
            model
        };
        let flow = || {
            node!(PGM::Flow, "main".to_string() =>
                node!(PGM::DefTestInv, 2, "Vmin".to_string(), SupportedTester::V93KSMT8),
                node!(PGM::AssignTestToInv, 2, 1),
                node!(PGM::SetAttr, 2, "name".to_string(), Some(ParamValue::Any("Vmin".to_string())), false),
                node!(PGM::Test, 2, FlowID::from_str("vmin_suite")),
                node!(PGM::Group, "Vmin".to_string(), None, GroupType::Flow, Some(FlowID::from_str("child")) =>
                    node!(PGM::TestStr, "t1".to_string(), FlowID::from_str("t1"), None, None, None)
                )
            )
        };
        let render = |options: &Options| -> crate::Result<String> {
            let mut flow_ast = crate::ast::AST::new();
            flow_ast.start(flow());
            let (ast, model) = process_flow(&flow_ast, model(), SupportedTester::V93KSMT8, true)?;
            let output_dir = tempdir()?;
            let (_model, files) = run_with_options(&ast, output_dir.path(), model, options)?;
            let main = files
                .iter()
                .find(|path| path.file_name().and_then(|n| n.to_str()) == Some("MAIN.flow"))
                .unwrap();
            Ok(fs::read_to_string(main)?)
        };

        let error = render(&Options {
            keep_sub_flow_instance_case: true,
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
        assert!(
            error
                .contains("the test suite 'Vmin' and the sub-flow (or flow group) instance 'Vmin'"),
            "{}",
            error
        );
        let main = render(&Options::default())?;
        assert!(
            main.contains("        suite Vmin calls instance_case_lib.T {"),
            "{}",
            main
        );
        assert!(
            main.contains("        flow VMIN calls flows.main.VMIN { }"),
            "{}",
            main
        );
        Ok(())
    }

    /// The flow 'top' with the given content, preceded by the definition of the test suite
    /// 'check', see check_test
    fn check_flow(children: Vec<crate::ast::Node<PGM>>) -> crate::ast::Node<PGM> {
        let mut nodes = vec![
            node!(
                PGM::DefTestInv,
                2,
                "check".to_string(),
                SupportedTester::V93KSMT8
            ),
            node!(PGM::AssignTestToInv, 2, 1),
            node!(
                PGM::SetAttr,
                2,
                "name".to_string(),
                Some(ParamValue::Any("check".to_string())),
                false
            ),
        ];
        nodes.extend(children);
        crate::ast::Node::new_with_children(PGM::Flow("top".to_string()), nodes)
    }

    /// Runs the test suite 'check', continuing when it fails
    fn check_test() -> Vec<crate::ast::Node<PGM>> {
        vec![
            node!(PGM::Test, 2, FlowID::from_str("check")),
            node!(PGM::OnFailed, FlowID::from_str("check") => node!(PGM::Continue)),
        ]
    }

    /// Sets the flags RESULT_PASSED and RESULT_FAILED from the result of the test 'check',
    /// optionally declaring them local first
    fn check_result_reader(local: bool) -> Vec<crate::ast::Node<PGM>> {
        let mut nodes = result_declarations(local);
        nodes.push(
            node!(PGM::Condition, FlowCondition::IfPassed(vec![FlowID::from_str("check")]) =>
                node!(PGM::SetFlag, "result_passed".to_string(), true, false)
            ),
        );
        nodes.push(
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("check")]) =>
                node!(PGM::SetFlag, "result_failed".to_string(), true, false)
            ),
        );
        nodes
    }

    /// Declares the flags RESULT_PASSED and RESULT_FAILED local, when local
    fn result_declarations(local: bool) -> Vec<crate::ast::Node<PGM>> {
        if local {
            vec![
                node!(PGM::LocalFlag, "result_passed".to_string()),
                node!(PGM::LocalFlag, "result_failed".to_string()),
            ]
        } else {
            vec![]
        }
    }

    /// Renders the given flow for SMT8, with a test method for the suite 'check', and returns the
    /// content of every flow file by its name
    fn render_check_flows(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut method =
            crate::prog_gen::model::Test::new("check_tm", 1, SupportedTester::V93KSMT8);
        method.class_name = Some("result_lib.T".to_string());
        model.tests.insert(1, method);
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let (_model, files) = run_with_options(&ast, output_dir.path(), model, &o1(o1_formatting))?;
        let mut flows = std::collections::HashMap::new();
        for path in files {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".flow") {
                flows.insert(name, fs::read_to_string(&path)?);
            }
        }
        Ok(flows)
    }

    #[test]
    fn a_test_result_read_in_the_flow_of_the_test_is_one_branch_on_it() -> crate::Result<()> {
        for local in [false, true] {
            // Declared at the start of the flow, as a flow declares its local flags
            let mut inner = result_declarations(local);
            inner.extend(check_test());
            inner.extend(check_result_reader(false));
            let flow = check_flow(vec![flow_group("outer", vec![flow_group("inner", inner)])]);
            let flows = render_check_flows(flow, false)?;
            let inner = &flows["INNER.flow"];
            assert!(
                inner.contains(
                    "        check.execute();\n        if (check.pass) {\n            RESULT_PASSED = 1;\n        } else {\n            RESULT_FAILED = 1;\n        }\n"
                ),
                "{}",
                inner
            );
            for name in ["TOP.flow", "OUTER.flow", "INNER.flow"] {
                assert!(!flows[name].contains("CHECK_"), "{}", flows[name]);
            }
            if local {
                assert!(
                    !flows["OUTER.flow"].contains("RESULT_"),
                    "{}",
                    flows["OUTER.flow"]
                );
                assert!(
                    !flows["TOP.flow"].contains("RESULT_"),
                    "{}",
                    flows["TOP.flow"]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_test_result_read_by_a_sibling_flow_is_passed_to_it() -> crate::Result<()> {
        for local in [false, true] {
            for o1_formatting in [false, true] {
                let flow = check_flow(vec![flow_group(
                    "outer",
                    vec![
                        flow_group("inner", check_test()),
                        flow_group("setter", check_result_reader(local)),
                    ],
                )]);
                let flows = render_check_flows(flow, o1_formatting)?;
                let inner = &flows["INNER.flow"];
                assert!(
                    inner.contains("    out CHECK_FAILED = -1;\n    out CHECK_PASSED = -1;\n"),
                    "{}",
                    inner
                );
                let outer = &flows["OUTER.flow"];
                let (copy, pass) = if o1_formatting {
                    (
                        "        // INNER sub-flow output variables\n        {\n            CHECK_FAILED = INNER.CHECK_FAILED;\n            CHECK_PASSED = INNER.CHECK_PASSED;\n        }\n",
                        "        // SETTER sub-flow input variables\n        {\n            SETTER.CHECK_FAILED = CHECK_FAILED;\n            SETTER.CHECK_PASSED = CHECK_PASSED;\n        }\n",
                    )
                } else {
                    (
                        "        CHECK_FAILED = INNER.CHECK_FAILED;\n        CHECK_PASSED = INNER.CHECK_PASSED;\n",
                        "        SETTER.CHECK_FAILED = CHECK_FAILED;\n        SETTER.CHECK_PASSED = CHECK_PASSED;\n",
                    )
                };
                assert!(
                    outer.contains(&format!("        INNER.execute();\n{}{}", copy, pass)),
                    "{}",
                    outer
                );
                assert!(!outer.contains("in CHECK_"), "{}", outer);
                assert!(
                    !flows["TOP.flow"].contains("CHECK_"),
                    "{}",
                    flows["TOP.flow"]
                );
                let setter = &flows["SETTER.flow"];
                assert!(setter.contains("    in CHECK_PASSED = -1;\n"), "{}", setter);
                assert!(
                    setter.contains("        if (CHECK_PASSED == 1) {\n"),
                    "{}",
                    setter
                );
                if local {
                    assert!(!outer.contains("RESULT_"), "{}", outer);
                    assert!(
                        !flows["TOP.flow"].contains("RESULT_"),
                        "{}",
                        flows["TOP.flow"]
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_test_result_read_within_a_sibling_flow_is_passed_down_to_its_reader() -> crate::Result<()>
    {
        let flow = check_flow(vec![flow_group(
            "outer",
            vec![
                flow_group("inner", check_test()),
                flow_group(
                    "wrapper",
                    vec![flow_group("setter", check_result_reader(false))],
                ),
            ],
        )]);
        let flows = render_check_flows(flow, false)?;
        assert!(
            flows["INNER.flow"].contains("    out CHECK_PASSED = -1;\n"),
            "{}",
            flows["INNER.flow"]
        );
        let outer = &flows["OUTER.flow"];
        assert!(
            outer.contains("        CHECK_PASSED = INNER.CHECK_PASSED;\n"),
            "{}",
            outer
        );
        assert!(
            outer.contains("        WRAPPER.CHECK_PASSED = CHECK_PASSED;\n"),
            "{}",
            outer
        );
        assert!(!outer.contains("in CHECK_"), "{}", outer);
        let wrapper = &flows["WRAPPER.flow"];
        assert!(
            wrapper.contains("    in CHECK_PASSED = -1;\n"),
            "{}",
            wrapper
        );
        assert!(
            wrapper.contains("        SETTER.CHECK_PASSED = CHECK_PASSED;\n"),
            "{}",
            wrapper
        );
        assert!(
            !flows["TOP.flow"].contains("CHECK_"),
            "{}",
            flows["TOP.flow"]
        );
        Ok(())
    }

    #[test]
    fn a_test_result_is_held_by_the_highest_flow_with_another_reader() -> crate::Result<()> {
        let flow = check_flow(vec![
            flow_group("producer", vec![flow_group("inner", check_test())]),
            flow_group(
                "consumer",
                vec![flow_group("setter", check_result_reader(false))],
            ),
        ]);
        let flows = render_check_flows(flow, false)?;
        assert!(
            flows["INNER.flow"].contains("    out CHECK_PASSED = -1;\n"),
            "{}",
            flows["INNER.flow"]
        );
        let producer = &flows["PRODUCER.flow"];
        assert!(
            producer.contains("    out CHECK_PASSED = -1;\n"),
            "{}",
            producer
        );
        assert!(
            producer.contains("        CHECK_PASSED = INNER.CHECK_PASSED;\n"),
            "{}",
            producer
        );
        let top = &flows["TOP.flow"];
        assert!(
            top.contains("        CHECK_PASSED = PRODUCER.CHECK_PASSED;\n"),
            "{}",
            top
        );
        assert!(
            top.contains("        CONSUMER.CHECK_PASSED = CHECK_PASSED;\n"),
            "{}",
            top
        );
        assert!(!top.contains("in CHECK_"), "{}", top);
        assert!(
            flows["CONSUMER.flow"].contains("    in CHECK_PASSED = -1;\n"),
            "{}",
            flows["CONSUMER.flow"]
        );
        Ok(())
    }

    #[test]
    fn a_test_result_held_for_a_reader_is_initialized_when_its_test_may_not_run(
    ) -> crate::Result<()> {
        // The flow which runs the test is skipped unless enabled, the reader isn't
        for o1_formatting in [false, true] {
            let flow = check_flow(vec![flow_group(
                "outer",
                vec![
                    node!(PGM::Condition, FlowCondition::IfEnable(vec!["do_check".to_string()]) =>
                        flow_group("inner", check_test())
                    ),
                    flow_group("setter", check_result_reader(false)),
                ],
            )]);
            let flows = render_check_flows(flow, o1_formatting)?;
            let outer = &flows["OUTER.flow"];
            assert!(
                outer.contains(
                    "    execute {\n        CHECK_FAILED = -1;\n        CHECK_PASSED = -1;\n"
                ),
                "{}",
                outer
            );
            assert!(!outer.contains("in CHECK_"), "{}", outer);
        }
        Ok(())
    }

    #[test]
    fn a_value_passed_in_under_a_test_result_name_is_kept_for_a_reader_before_the_test(
    ) -> crate::Result<()> {
        // The value is read by the earlier sub-flow as a flag, in an expression or as an enable
        let conditions = [
            FlowCondition::IfFlag(vec!["check_passed".to_string()]),
            FlowCondition::IfExpr("CHECK_PASSED == 1".to_string()),
            FlowCondition::IfEnable(vec!["CHECK_PASSED".to_string()]),
        ];
        for (condition, o1_formatting) in conditions
            .iter()
            .flat_map(|c| [(c.clone(), false), (c.clone(), true)])
        {
            let flow = check_flow(vec![flow_group(
                "outer",
                vec![
                    flow_group(
                        "early",
                        vec![node!(PGM::Condition, condition =>
                            node!(PGM::SetFlag, "early_seen".to_string(), true, false)
                        )],
                    ),
                    flow_group("inner", check_test()),
                    flow_group("setter", check_result_reader(false)),
                ],
            )]);
            let flows = render_check_flows(flow, o1_formatting)?;
            let outer = &flows["OUTER.flow"];
            // The value passed in reaches the earlier reader, the test's result the later one
            assert!(outer.contains("    in CHECK_PASSED = -1;\n"), "{}", outer);
            assert!(!outer.contains("        CHECK_PASSED = -1;\n"), "{}", outer);
            assert!(
                outer.contains("EARLY.CHECK_PASSED = CHECK_PASSED;\n"),
                "{}",
                outer
            );
            assert!(
                outer.contains("CHECK_PASSED = INNER.CHECK_PASSED;\n"),
                "{}",
                outer
            );
            assert!(
                outer.contains("SETTER.CHECK_PASSED = CHECK_PASSED;\n"),
                "{}",
                outer
            );
            let early = outer.find("EARLY.execute();").unwrap();
            let copy = outer.find("CHECK_PASSED = INNER.CHECK_PASSED;").unwrap();
            assert!(early < copy, "{}", outer);
        }
        Ok(())
    }

    #[test]
    fn a_flow_which_only_assigns_a_variable_of_a_test_result_name_does_not_read_it(
    ) -> crate::Result<()> {
        // Whether the test ran is read in its own flow, and only assigned by another
        let mut inner = check_test();
        inner.push(
            node!(PGM::Condition, FlowCondition::IfRan(vec![FlowID::from_str("check")]) =>
                node!(PGM::SetFlag, "ran_seen".to_string(), true, false)
            ),
        );
        let flow = check_flow(vec![flow_group(
            "outer",
            vec![
                flow_group("inner", inner),
                flow_group(
                    "writer",
                    vec![node!(
                        PGM::SetVariable,
                        "CHECK_RAN".to_string(),
                        "2".to_string()
                    )],
                ),
            ],
        )]);
        let flows = render_check_flows(flow, false)?;
        assert!(
            flows["INNER.flow"].contains("CHECK_RAN = 1;"),
            "{}",
            flows["INNER.flow"]
        );
        assert!(
            !flows["INNER.flow"].contains("out CHECK_RAN"),
            "{}",
            flows["INNER.flow"]
        );
        let outer = &flows["OUTER.flow"];
        assert!(!outer.contains("INNER.CHECK_RAN"), "{}", outer);
        Ok(())
    }

    /// Renders the given flow with the given options and returns the content of its flow file
    fn render_main_flow(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
        empty_else: bool,
    ) -> crate::Result<String> {
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_dir = tempdir()?;
        let options = Options {
            o1_formatting,
            empty_else,
            ..Default::default()
        };
        let (_model, files) = run_with_options(&ast, output_dir.path(), model, &options)?;
        let path = files
            .iter()
            .find(|p| p.file_name().unwrap().to_str().unwrap() == "MAIN.flow")
            .unwrap();
        Ok(fs::read_to_string(path)?)
    }

    fn whenever_flow() -> crate::ast::Node<PGM> {
        node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("A == 1 || B == 1".to_string()) =>
                test_str("any_of")
            ).with_whenever(true),
            node!(PGM::Condition, FlowCondition::UnlessExpr("C == 1".to_string()) =>
                test_str("not_c")
            ).with_whenever(true),
            node!(PGM::Condition, FlowCondition::IfExpr("mode == 6".to_string()) =>
                test_str("when_6")
            ).with_whenever(true),
            node!(PGM::Condition, FlowCondition::UnlessExpr("mode == 6".to_string()) =>
                test_str("unless_6")
            ).with_whenever(true),
            node!(PGM::Condition, FlowCondition::IfExpr("D == 1".to_string()) =>
                test_str("plain")
            ),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["E".to_string()]) =>
                test_str("flagged")
            ).with_list_form(true),
            node!(PGM::Loop, Some(LoopCount::Fixed(3)), None, false, 1 =>
                test_str("looped")
            ),
            node!(PGM::Loop, Some(LoopCount::Variable("count".to_string())), Some("i".to_string()), true, 1 =>
                test_str("counted")
            ),
            // Nested in a condition, and the first of a combined pair being a whenever
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["OUTER".to_string()]) =>
                node!(PGM::Condition, FlowCondition::IfExpr("F == 1".to_string()) =>
                    test_str("nested")
                ).with_whenever(true)
            ),
            node!(PGM::Condition, FlowCondition::IfExpr("G == 1".to_string()) =>
                test_str("when_g")
            ).with_whenever(true),
            node!(PGM::Condition, FlowCondition::UnlessExpr("G == 1".to_string()) =>
                test_str("unless_g")
            )
        )
    }

    #[test]
    fn whenever_conditions_and_loops_have_their_braces_on_their_own_lines_as_origen_1_writes_them(
    ) -> crate::Result<()> {
        for empty_else in [true, false] {
            let flow = render_main_flow(whenever_flow(), true, empty_else)?;
            let any_of = if empty_else {
                "        if (A == 1 || B == 1)\n        {\n            any_of.execute();\n        }\n        else\n        {\n        }\n"
            } else {
                "        if (A == 1 || B == 1)\n        {\n            any_of.execute();\n        }\n        if (C == 1)\n"
            };
            assert!(flow.contains(any_of), "{}", flow);
            // An else branch with content is laid out the same, whether or not empty ones are
            assert!(
                flow.contains(
                    "        if (C == 1)\n        {\n        }\n        else\n        {\n            not_c.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        if (mode == 6)\n        {\n            when_6.execute();\n        }\n        else\n        {\n            unless_6.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            // A condition which is not a whenever, and a list of flags, are as before
            assert!(
                flow.contains("        if (D == 1) {\n            plain.execute();\n        }"),
                "{}",
                flow
            );
            assert!(flow.contains("        if ((E == 1)) {\n"), "{}", flow);
            assert!(
                flow.contains(
                    "        for (index : 1..3)\n        {\n            looped.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        for (i : count .. 1)\n        {\n            counted.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        if (OUTER == 1) {\n            if (F == 1)\n            {\n                nested.execute();\n            }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        if (G == 1)\n        {\n            when_g.execute();\n        }\n        else\n        {\n            unless_g.execute();\n        }\n"
                ),
                "{}",
                flow
            );
        }
        Ok(())
    }

    #[test]
    fn whenever_conditions_and_loops_are_unchanged_unless_formatted_as_origen_1_does(
    ) -> crate::Result<()> {
        for empty_else in [true, false] {
            let flow = render_main_flow(whenever_flow(), false, empty_else)?;
            let any_of = if empty_else {
                "        if (A == 1 || B == 1) {\n            any_of.execute();\n        } else {\n        }\n"
            } else {
                "        if (A == 1 || B == 1) {\n            any_of.execute();\n        }\n"
            };
            assert!(flow.contains(any_of), "{}", flow);
            assert!(
                flow.contains(
                    "        if (C == 1) {\n        } else {\n            not_c.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        if (mode == 6) {\n            when_6.execute();\n        } else {\n            unless_6.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(flow.contains("        if (E == 1) {\n"), "{}", flow);
            assert!(
                flow.contains(
                    "        for (index : 1..3) {\n            looped.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(
                flow.contains(
                    "        for (i : count .. 1) {\n            counted.execute();\n        }\n"
                ),
                "{}",
                flow
            );
            assert!(!flow.contains("\n        {\n"), "{}", flow);
            assert!(!flow.contains("\n        else\n"), "{}", flow);
        }
        Ok(())
    }

    #[test]
    fn the_whenever_mark_of_a_condition_is_kept_by_node_copies() {
        let node =
            node!(PGM::Condition, FlowCondition::IfExpr("A == 1".to_string())).with_whenever(true);
        assert!(node.whenever());
        assert!(node.updated(None, Some(vec![]), None).whenever());
        assert!(node.without_children().whenever());
        assert!(node.replace_attrs(PGM::Else).whenever());
        assert!(!node!(PGM::Condition, FlowCondition::IfExpr("A == 1".to_string())).whenever());
    }

    #[test]
    fn parameters_are_sorted_by_their_names_camelized_as_origen_1_does() {
        use super::o1_param_sort_key;
        assert_eq!(
            o1_param_sort_key("specSearch.valid_allF"),
            "specSearch.validAllf"
        );
        assert_eq!(
            o1_param_sort_key("specSearch.valid_F2P"),
            "specSearch.validF2p"
        );
        assert_eq!(o1_param_sort_key("a__b"), "aB");
        assert_eq!(o1_param_sort_key("a/b_c"), "a::BC");
        assert_eq!(o1_param_sort_key("Zed"), "Zed");
        assert_eq!(o1_param_sort_key("trailing_"), "trailing");
    }

    #[test]
    fn parameters_given_to_render_by_default_are_rendered_when_their_values_are_their_defaults(
    ) -> crate::Result<()> {
        let mut values = indexmap::IndexMap::new();
        let mut defaults = indexmap::IndexMap::new();
        for (name, value, default) in [
            ("specSearch.allPass", 1.0, 1.0),
            ("specSearch.start", 2.0, 1.0),
            ("specSearch.step", 1.0, 1.0),
        ] {
            values.insert(name.to_string(), ParamValue::Float(value));
            defaults.insert(name.to_string(), ParamValue::Float(default));
        }
        let mut render_defaults = indexmap::IndexSet::new();
        render_defaults.insert("specSearch.allPass".to_string());
        let render = |all_defaults: bool,
                      selected: Option<&indexmap::IndexSet<String>>|
         -> crate::Result<Vec<String>> {
            let output_dir = tempdir()?;
            let mut generator = FlowGenerator::new(
                output_dir.path(),
                Model::new(SupportedTester::V93KSMT8),
                &o1(false),
            );
            generator.options.render_default_tmparams = all_defaults;
            let mut rendered: Vec<u8> = vec![];
            generator.render_sorted_contents(
                &mut rendered,
                0,
                None,
                &values,
                &defaults,
                selected,
                &indexmap::IndexMap::new(),
            )?;
            Ok(String::from_utf8(rendered)
                .unwrap()
                .lines()
                .map(|l| l.split(' ').next().unwrap().to_string())
                .collect())
        };
        assert_eq!(
            render(false, Some(&render_defaults))?,
            vec!["specSearch.allPass", "specSearch.start"]
        );
        assert_eq!(render(false, None)?, vec!["specSearch.start"]);
        assert_eq!(
            render(true, None)?,
            vec!["specSearch.allPass", "specSearch.start", "specSearch.step"]
        );
        Ok(())
    }

    /// Builds a test method + suite definition nodes for SMT8 unit tests
    fn suite_def_nodes(
        inv_id: usize,
        method_id: usize,
        name: &str,
        pattern: Option<&str>,
        spec: Option<&str>,
        bypass: Option<Option<bool>>,
    ) -> Vec<crate::ast::Node<PGM>> {
        let mut nodes = vec![
            node!(
                PGM::DefTestInv,
                inv_id,
                name.to_string(),
                SupportedTester::V93KSMT8
            ),
            node!(PGM::AssignTestToInv, inv_id, method_id),
            node!(
                PGM::SetAttr,
                inv_id,
                "name".to_string(),
                Some(ParamValue::String(name.to_string())),
                false
            ),
        ];
        if let Some(pattern) = pattern {
            nodes.push(node!(
                PGM::SetAttr,
                inv_id,
                "pattern".to_string(),
                Some(ParamValue::String(pattern.to_string())),
                false
            ));
        }
        if let Some(spec) = spec {
            nodes.push(node!(
                PGM::SetAttr,
                inv_id,
                "spec".to_string(),
                Some(ParamValue::String(spec.to_string())),
                false
            ));
        }
        if let Some(bypass) = bypass {
            nodes.push(node!(
                PGM::SetAttr,
                inv_id,
                "bypass".to_string(),
                bypass.map(ParamValue::Bool),
                false
            ));
        }
        nodes
    }

    fn render_suite_flows(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        render_suite_files(flow, o1_formatting, false)
    }

    fn render_suite_files(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
        create_limits_file: bool,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        render_suite_files_with_bypass(flow, o1_formatting, create_limits_file, true)
    }

    /// As render_suite_files, with the emit_suite_bypass option given
    fn render_suite_files_with_bypass(
        flow: crate::ast::Node<PGM>,
        o1_formatting: bool,
        create_limits_file: bool,
        emit_suite_bypass: bool,
    ) -> crate::Result<std::collections::HashMap<String, String>> {
        let mut model = Model::new(SupportedTester::V93KSMT8);
        let mut method =
            crate::prog_gen::model::Test::new("sample_tm", 1, SupportedTester::V93KSMT8);
        method.class_name = Some("sample_lib.SampleTest".to_string());
        method.add_param(
            "pinList",
            crate::prog_gen::ParamType::String,
            None,
            None,
            None,
        )?;
        method.set(
            "pinList",
            Some(ParamValue::String("VDD".to_string())),
            false,
        )?;
        model.tests.insert(1, method);

        let mut empty_method =
            crate::prog_gen::model::Test::new("empty_tm", 2, SupportedTester::V93KSMT8);
        empty_method.class_name = Some("sample_lib.EmptyTest".to_string());
        model.tests.insert(2, empty_method);

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(&flow_ast, model, SupportedTester::V93KSMT8, true)?;
        let output_dir = tempdir()?;
        let flows_dir = output_dir.path().join("flows");
        fs::create_dir_all(&flows_dir)?;
        let mut options = o1(o1_formatting);
        options.create_limits_file = Some(create_limits_file);
        options.emit_suite_bypass = emit_suite_bypass;
        let (_model, files) = run_with_options(&ast, &flows_dir, model, &options)?;
        let mut rendered = std::collections::HashMap::new();
        for path in files {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".flow") || name.ends_with(".csv") {
                rendered.insert(name, fs::read_to_string(&path)?);
            }
        }
        Ok(rendered)
    }

    #[test]
    fn suite_bypass_renders_only_when_true_and_preserves_formatting() -> crate::Result<()> {
        for o1_formatting in [false, true] {
            let mut baseline_nodes =
                suite_def_nodes(10, 1, "check_a", Some("pat_a"), Some("spec_a"), None);
            baseline_nodes.push(node!(PGM::Test, 10, FlowID::from_str("a")));
            let baseline = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), baseline_nodes),
                o1_formatting,
            )?["MAIN.flow"]
                .clone();

            let mut false_nodes = suite_def_nodes(
                10,
                1,
                "check_a",
                Some("pat_a"),
                Some("spec_a"),
                Some(Some(false)),
            );
            false_nodes.push(node!(PGM::Test, 10, FlowID::from_str("a")));
            let with_false = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), false_nodes),
                o1_formatting,
            )?["MAIN.flow"]
                .clone();
            assert_eq!(with_false, baseline);
            assert!(!baseline.contains("bypass"), "{}", baseline);

            // Setting bypass=true then clearing it with None produces byte-identical output
            let mut cleared_nodes = suite_def_nodes(
                10,
                1,
                "check_a",
                Some("pat_a"),
                Some("spec_a"),
                Some(Some(true)),
            );
            cleared_nodes.push(node!(PGM::SetAttr, 10, "bypass".to_string(), None, false));
            cleared_nodes.push(node!(PGM::Test, 10, FlowID::from_str("a")));
            let cleared = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), cleared_nodes),
                o1_formatting,
            )?["MAIN.flow"]
                .clone();
            assert_eq!(cleared, baseline);

            // bypass=true renders at the end of the suite block, including when no params exist
            let mut bypassed_nodes = suite_def_nodes(
                10,
                1,
                "check_a",
                Some("pat_a"),
                Some("spec_a"),
                Some(Some(true)),
            );
            bypassed_nodes.extend(suite_def_nodes(
                11,
                2,
                "empty_bypass",
                None,
                None,
                Some(Some(true)),
            ));
            bypassed_nodes.push(node!(PGM::Test, 10, FlowID::from_str("a")));
            bypassed_nodes.push(node!(PGM::Test, 11, FlowID::from_str("b")));
            let bypassed = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), bypassed_nodes),
                o1_formatting,
            )?["MAIN.flow"]
                .clone();
            let expected_check = concat!(
                "        suite check_a calls sample_lib.SampleTest {\n",
                "            measurement.pattern = setupRef(patterns.pat_a);\n",
                "            measurement.specification = setupRef(specs.spec_a);\n",
                "            pinList = \"VDD\";\n",
                "            bypass = true;\n",
                "        }\n",
            );
            assert!(bypassed.contains(expected_check), "{}", bypassed);
            let expected_empty = concat!(
                "        suite empty_bypass calls sample_lib.EmptyTest {\n",
                "            bypass = true;\n",
                "        }\n",
            );
            assert!(bypassed.contains(expected_empty), "{}", bypassed);
        }
        Ok(())
    }

    #[test]
    fn suite_bypass_is_not_rendered_unless_emit_suite_bypass_is_enabled() -> crate::Result<()> {
        assert!(!Options::default().emit_suite_bypass);
        for o1_formatting in [false, true] {
            let mut nodes = suite_def_nodes(
                10,
                1,
                "check_a",
                Some("pat_a"),
                Some("spec_a"),
                Some(Some(true)),
            );
            nodes.extend(suite_def_nodes(
                11,
                2,
                "empty_bypass",
                None,
                None,
                Some(Some(true)),
            ));
            nodes.push(node!(PGM::Test, 10, FlowID::from_str("a")));
            nodes.push(node!(PGM::Test, 11, FlowID::from_str("b")));
            let flow = crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes);
            let main = render_suite_files_with_bypass(flow.clone(), o1_formatting, false, false)?
                ["MAIN.flow"]
                .clone();
            assert!(!main.contains("bypass = true;"), "{}", main);
            assert!(
                main.contains(
                    "        suite empty_bypass calls sample_lib.EmptyTest {\n        }\n"
                ),
                "{}",
                main
            );
            let emitted = render_suite_files_with_bypass(flow, o1_formatting, false, true)?
                ["MAIN.flow"]
                .clone();
            assert_eq!(emitted.matches("bypass = true;").count(), 2, "{}", emitted);
        }
        Ok(())
    }

    #[test]
    fn repeated_suite_executes_without_numbered_duplicate_while_default_is_unchanged(
    ) -> crate::Result<()> {
        // Default (non-repeat) still creates numbered duplicates check and check_1
        let mut default_nodes = suite_def_nodes(10, 1, "check", None, None, None);
        default_nodes.extend(suite_def_nodes(11, 1, "check", None, None, None));
        default_nodes.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        default_nodes.push(node!(PGM::Test, 11, FlowID::from_str("t2")));
        let default_main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), default_nodes),
            false,
        )?["MAIN.flow"]
            .clone();
        assert!(
            default_main.contains("suite check calls "),
            "{}",
            default_main
        );
        assert!(
            default_main.contains("suite check_1 calls "),
            "{}",
            default_main
        );
        assert!(
            default_main.contains("        check.execute();\n        check_1.execute();\n"),
            "{}",
            default_main
        );

        // Repeat by same invocation ID, by a second invocation with the same name, and by name string
        let mut repeat_nodes = suite_def_nodes(10, 1, "check", None, None, None);
        repeat_nodes.extend(suite_def_nodes(11, 1, "check", None, None, None));
        repeat_nodes.extend(suite_def_nodes(12, 1, "check", None, None, None));
        repeat_nodes.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        repeat_nodes.push(node!(PGM::Test, 10, FlowID::from_str("t2")).with_repeat(true));
        repeat_nodes.push(node!(PGM::Test, 11, FlowID::from_str("t3")).with_repeat(true));
        repeat_nodes.push(
            node!(
                PGM::TestStr,
                "check".to_string(),
                FlowID::from_str("t4"),
                None,
                None,
                None
            )
            .with_repeat(true),
        );
        // A subsequent non-repeat gets check_1 (no skipped number) and repeating that invocation ID runs check_1
        repeat_nodes.push(node!(PGM::Test, 12, FlowID::from_str("t5")));
        repeat_nodes.push(node!(PGM::Test, 12, FlowID::from_str("t6")).with_repeat(true));
        let repeated_main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), repeat_nodes),
            false,
        )?["MAIN.flow"]
            .clone();
        assert_eq!(
            repeated_main.matches("suite check calls ").count(),
            1,
            "{}",
            repeated_main
        );
        assert_eq!(
            repeated_main.matches("suite check_1 calls ").count(),
            1,
            "{}",
            repeated_main
        );
        assert!(!repeated_main.contains("check_2"), "{}", repeated_main);
        assert!(
            repeated_main.contains(concat!(
                "        check.execute();\n",
                "        check.execute();\n",
                "        check.execute();\n",
                "        check.execute();\n",
                "        check_1.execute();\n",
                "        check_1.execute();\n",
            )),
            "{}",
            repeated_main
        );
        Ok(())
    }

    #[test]
    fn repeated_suite_preserves_conditions_result_branches_and_if_combining() -> crate::Result<()> {
        let mut nodes = suite_def_nodes(10, 1, "probe", None, None, None);
        nodes.extend(suite_def_nodes(11, 1, "probe", None, None, None));
        // First execution with continue on fail
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("first")));
        nodes.push(node!(PGM::OnFailed, FlowID::from_str("first") => node!(PGM::Continue)));
        // Conditional retry on fail, with its own pass/fail branches
        nodes.push(
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("first")]) =>
                node!(PGM::Test, 11, FlowID::from_str("retry")).with_repeat(true),
                node!(PGM::OnPassed, FlowID::from_str("retry") =>
                    node!(PGM::SetFlag, "retry_ok".to_string(), true, false)
                ),
                node!(PGM::OnFailed, FlowID::from_str("retry") =>
                    node!(PGM::Continue),
                    node!(PGM::SetFlag, "retry_bad".to_string(), true, false)
                )
            ),
        );
        // Downstream condition reading the repeated test's result
        nodes.push(
            node!(PGM::Condition, FlowCondition::IfRan(vec![FlowID::from_str("retry")]) =>
                node!(PGM::SetFlag, "retry_ran".to_string(), true, false)
            ),
        );
        // Opposite expressions where the first branch repeats probe must NOT be combined into else
        nodes.push(
            node!(PGM::Condition, FlowCondition::IfExpr("probe.pass".to_string()) =>
                node!(PGM::Test, 11, FlowID::from_str("recheck")).with_repeat(true)
            ),
        );
        nodes.push(
            node!(PGM::Condition, FlowCondition::UnlessExpr("probe.pass".to_string()) =>
                node!(PGM::SetFlag, "final_fail".to_string(), true, false)
            ),
        );

        let main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
        )?["MAIN.flow"]
            .clone();
        assert_eq!(main.matches("suite probe calls ").count(), 1, "{}", main);
        assert!(!main.contains("probe_1"), "{}", main);
        assert!(
            main.contains(concat!(
                "        probe.execute();\n",
                "        if (!probe.pass) {\n",
                "            probe.execute();\n",
                "            if (probe.pass) {\n",
                "                RETRY_OK = 1;\n",
                "            } else {\n",
                "                RETRY_BAD = 1;\n",
                "            }\n",
                "            RETRY_RAN = 1;\n",
                "        }\n",
            )),
            "{}",
            main
        );
        // Adjacent opposite conditions on probe.pass were not combined because branch 1 repeats probe
        assert!(
            main.contains(concat!(
                "        if (probe.pass) {\n",
                "            probe.execute();\n",
                "        } else {\n",
                "        }\n",
                "        if (probe.pass) {\n",
                "        } else {\n",
                "            FINAL_FAIL = 1;\n",
                "        }\n",
            )),
            "{}",
            main
        );
        Ok(())
    }

    #[test]
    fn repeated_suite_enforces_flow_scope_and_supports_resources() -> crate::Result<()> {
        // Repeating a suite never declared in the flow is an error
        let mut undeclared = suite_def_nodes(10, 1, "missing", None, None, None);
        undeclared.push(node!(PGM::Test, 10, FlowID::from_str("r1")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), undeclared),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("cannot repeat test suite 'missing'"),
            "{}",
            err
        );

        // Repeating a suite declared only in parent flow inside a sub-flow is an error
        let mut cross_flow = suite_def_nodes(10, 1, "shared", None, None, None);
        cross_flow.push(node!(PGM::Test, 10, FlowID::from_str("parent_run")));
        cross_flow.push(flow_group(
            "child",
            vec![node!(PGM::Test, 10, FlowID::from_str("child_repeat")).with_repeat(true)],
        ));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), cross_flow),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("SMT8 flow 'CHILD'"), "{}", err);
        assert!(err.contains("cannot repeat test suite 'shared'"), "{}", err);

        // Declaring in resources and executing via RepeatTest, plus independent repeat in sub-flow
        let mut scoped = suite_def_nodes(10, 1, "shared", None, None, Some(Some(true)));
        scoped.extend(suite_def_nodes(11, 1, "shared", None, None, None));
        scoped.push(node!(PGM::Resources =>
            node!(PGM::Test, 10, FlowID::from_str("res_decl"))
        ));
        scoped.push(node!(PGM::Test, 10, FlowID::from_str("main_run")).with_repeat(true));
        scoped.push(flow_group(
            "child",
            vec![
                node!(PGM::Test, 11, FlowID::from_str("child_decl")),
                node!(PGM::Test, 11, FlowID::from_str("child_run")).with_repeat(true),
            ],
        ));
        let flows = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), scoped),
            false,
        )?;
        let main = &flows["MAIN.flow"];
        assert_eq!(main.matches("suite shared calls ").count(), 1, "{}", main);
        assert!(main.contains("            bypass = true;\n"), "{}", main);
        assert_eq!(main.matches("shared.execute();").count(), 1, "{}", main);
        let child = &flows["CHILD.flow"];
        assert_eq!(child.matches("suite shared calls ").count(), 1, "{}", child);
        assert!(!child.contains("bypass = true;"), "{}", child);
        assert_eq!(child.matches("shared.execute();").count(), 2, "{}", child);
        Ok(())
    }

    #[test]
    fn repeated_suite_rejects_conflicting_explicit_bypass() -> crate::Result<()> {
        // Original bypassed, repeat explicitly bypass=false -> error
        let mut conflict_a = suite_def_nodes(10, 1, "check", None, None, Some(Some(true)));
        conflict_a.extend(suite_def_nodes(
            11,
            1,
            "check",
            None,
            None,
            Some(Some(false)),
        ));
        conflict_a.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        conflict_a.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), conflict_a),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("conflicts with the already-declared suite"),
            "{}",
            err
        );

        // Original not bypassed, repeat explicitly bypass=true -> error
        let mut conflict_b = suite_def_nodes(10, 1, "check", None, None, None);
        conflict_b.extend(suite_def_nodes(
            11,
            1,
            "check",
            None,
            None,
            Some(Some(true)),
        ));
        conflict_b.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        conflict_b.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), conflict_b),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("conflicts with the already-declared suite"),
            "{}",
            err
        );

        // Original bypassed, repeat with unset bypass inherits declared suite cleanly
        let mut inherit = suite_def_nodes(10, 1, "check", None, None, Some(Some(true)));
        inherit.extend(suite_def_nodes(11, 1, "check", None, None, None));
        inherit.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        inherit.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), inherit),
            false,
        )?["MAIN.flow"]
            .clone();
        assert_eq!(main.matches("suite check calls ").count(), 1, "{}", main);
        assert!(main.contains("            bypass = true;\n"), "{}", main);
        assert_eq!(main.matches("check.execute();").count(), 2, "{}", main);
        Ok(())
    }

    #[test]
    fn repeated_suite_resolves_limits_consistently_and_rejects_conflicts() -> crate::Result<()> {
        use crate::prog_gen::{BinType, Limit, LimitSelector, LimitType};

        let lo = Limit {
            kind: LimitType::GTE,
            value: ParamValue::Int(2),
            unit: None,
        };
        let hi = Limit {
            kind: LimitType::LTE,
            value: ParamValue::Int(10),
            unit: None,
        };

        // Comparing name-based repeat and object-based repeat with nonzero limits and a hard bin
        let mut nodes = suite_def_nodes(10, 1, "probe", Some("pat_a"), None, None);
        nodes.push(node!(
            PGM::SetLimit,
            None,
            Some(10),
            LimitSelector::Lo,
            Some(lo.clone())
        ));
        nodes.push(node!(
            PGM::SetLimit,
            None,
            Some(10),
            LimitSelector::Hi,
            Some(hi.clone())
        ));
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        // Object-based repeat with hard bin 5
        nodes.push(
            node!(PGM::Test, 10, FlowID::from_str("t2") =>
                node!(PGM::OnFailed, FlowID::from_str("t2") =>
                    node!(PGM::Bin, 5, None, BinType::Bad)
                )
            )
            .with_repeat(true),
        );
        // Name-based repeat with hard bin 5
        nodes.push(
            node!(
                PGM::TestStr,
                "probe".to_string(),
                FlowID::from_str("t3"),
                Some(5),
                None,
                None
            )
            .with_repeat(true),
        );

        let files = render_suite_files(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
            true,
        )?;
        let limits = &files["Main.MAIN_Tests.csv"];
        let rows: Vec<&str> = limits.lines().collect();
        assert_eq!(rows[2], "probe,probe,,probe,2,10,,", "{}", limits);
        assert_eq!(rows[3], "probe,probe,,probe,2,10,,5", "{}", limits);
        assert_eq!(rows[4], "probe,probe,,probe,2,10,,5", "{}", limits);

        // Conflicting pattern on separate same-name object -> error
        let mut bad_pat = suite_def_nodes(10, 1, "probe", Some("pat_a"), None, None);
        bad_pat.extend(suite_def_nodes(11, 1, "probe", Some("pat_b"), None, None));
        bad_pat.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        bad_pat.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), bad_pat),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("sets pattern = 'pat_b'"), "{}", err);

        // Conflicting limits on separate same-name object -> error
        let mut bad_lim = suite_def_nodes(10, 1, "probe", Some("pat_a"), None, None);
        bad_lim.push(node!(
            PGM::SetLimit,
            None,
            Some(10),
            LimitSelector::Lo,
            Some(lo.clone())
        ));
        bad_lim.extend(suite_def_nodes(11, 1, "probe", Some("pat_a"), None, None));
        bad_lim.push(node!(
            PGM::SetLimit,
            None,
            Some(11),
            LimitSelector::Lo,
            Some(Limit {
                kind: LimitType::GTE,
                value: ParamValue::Int(99),
                unit: None,
            })
        ));
        bad_lim.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        bad_lim.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), bad_lim),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("low limit that conflicts"), "{}", err);

        // Conflicting test method class on separate same-name object -> error
        let mut bad_tm = suite_def_nodes(10, 1, "probe", None, None, None);
        bad_tm.extend(suite_def_nodes(11, 2, "probe", None, None, None));
        bad_tm.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        bad_tm.push(node!(PGM::Test, 11, FlowID::from_str("t2")).with_repeat(true));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), bad_tm),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("test method class"), "{}", err);
        Ok(())
    }

    /// A repeat of the suite `name`, `PGM::TestStr` when no invocation ID is given
    fn repeat_of(name: &str, id: Option<usize>, flow_id: &str) -> crate::ast::Node<PGM> {
        match id {
            Some(id) => node!(PGM::Test, id, FlowID::from_str(flow_id)),
            None => node!(
                PGM::TestStr,
                name.to_string(),
                FlowID::from_str(flow_id),
                None,
                None,
                None
            ),
        }
        .with_repeat(true)
    }

    /// `chain`, whose fail branch declares `full` and whose pass branch, which is rendered first,
    /// repeats it
    fn repeat_in_pass_branch_of_suite_declared_in_fail_branch(
        repeat: crate::ast::Node<PGM>,
    ) -> crate::ast::Node<PGM> {
        node!(PGM::Test, 10, FlowID::from_str("chain") =>
            node!(PGM::OnFailed, FlowID::from_str("chain") =>
                node!(PGM::Test, 11, FlowID::from_str("full"))
            ),
            node!(PGM::OnPassed, FlowID::from_str("chain") => repeat)
        )
    }

    #[test]
    fn a_repeat_may_be_rendered_before_the_suite_it_repeats() -> crate::Result<()> {
        // By name, by the declaring invocation, and by another invocation of the same name
        for repeat in [
            repeat_of("full", None, "full_again"),
            repeat_of("full", Some(11), "full_again"),
            repeat_of("full", Some(12), "full_again"),
        ] {
            let mut nodes = suite_def_nodes(10, 1, "chain", None, None, None);
            nodes.extend(suite_def_nodes(11, 1, "full", None, None, None));
            nodes.extend(suite_def_nodes(12, 1, "full", None, None, None));
            nodes.push(repeat_in_pass_branch_of_suite_declared_in_fail_branch(
                repeat,
            ));
            let main = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
                false,
            )?["MAIN.flow"]
                .clone();
            assert_eq!(main.matches("suite full calls ").count(), 1, "{}", main);
            assert!(!main.contains("full_1"), "{}", main);
            assert!(
                main.contains(concat!(
                    "        chain.execute();\n",
                    "        if (chain.pass) {\n",
                    "            full.execute();\n",
                    "        } else {\n",
                    "            full.execute();\n",
                    "        }\n",
                )),
                "{}",
                main
            );
            assert!(!main.contains('\u{1}'), "{}", main);
        }
        Ok(())
    }

    #[test]
    fn a_repeat_rendered_before_a_numbered_suite_executes_it_by_its_number() -> crate::Result<()> {
        // `check` (10) is declared first, then its pass branch repeats 11, which its fail branch
        // declares as check_1
        let mut nodes = suite_def_nodes(10, 1, "check", None, None, None);
        nodes.extend(suite_def_nodes(11, 1, "check", None, None, None));
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("first") =>
            node!(PGM::OnFailed, FlowID::from_str("first") =>
                node!(PGM::Test, 11, FlowID::from_str("second"))
            ),
            node!(PGM::OnPassed, FlowID::from_str("first") =>
                repeat_of("check", Some(11), "second_again")
            )
        ));
        let main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
        )?["MAIN.flow"]
            .clone();
        // As when the declaration is rendered first, the repeat of 11 finds the suite `check`
        // by name since 11 has not been declared when it is reached
        assert!(
            main.contains(concat!(
                "        check.execute();\n",
                "        if (check.pass) {\n",
                "            check.execute();\n",
                "        } else {\n",
                "            check_1.execute();\n",
                "        }\n",
            )),
            "{}",
            main
        );

        // Repeating an ID first declared later as check_1, with no suite named after the
        // invocation declared before it
        let mut nodes = suite_def_nodes(10, 1, "other", None, None, None);
        nodes.extend(suite_def_nodes(11, 1, "check", None, None, None));
        nodes.extend(suite_def_nodes(12, 1, "check", None, None, None));
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("first") =>
            node!(PGM::OnFailed, FlowID::from_str("first") =>
                node!(PGM::Test, 11, FlowID::from_str("a")),
                node!(PGM::Test, 12, FlowID::from_str("b"))
            ),
            node!(PGM::OnPassed, FlowID::from_str("first") =>
                repeat_of("check", Some(12), "b_again")
            )
        ));
        let main = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
        )?["MAIN.flow"]
            .clone();
        assert!(
            main.contains(concat!(
                "        other.execute();\n",
                "        if (other.pass) {\n",
                "            check_1.execute();\n",
                "        } else {\n",
                "            check.execute();\n",
                "            check_1.execute();\n",
                "        }\n",
            )),
            "{}",
            main
        );
        Ok(())
    }

    #[test]
    fn a_repeat_rendered_before_the_suite_it_repeats_is_checked_against_it() -> crate::Result<()> {
        let mut nodes = suite_def_nodes(10, 1, "chain", None, None, None);
        nodes.extend(suite_def_nodes(11, 1, "full", Some("pat_a"), None, None));
        nodes.extend(suite_def_nodes(12, 1, "full", Some("pat_b"), None, None));
        nodes.push(repeat_in_pass_branch_of_suite_declared_in_fail_branch(
            repeat_of("full", Some(12), "full_again"),
        ));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("In SMT8 flow 'MAIN'"), "{}", err);
        assert!(err.contains("sets pattern = 'pat_b'"), "{}", err);
        Ok(())
    }

    #[test]
    fn a_repeat_rendered_before_the_suite_it_repeats_has_its_limits() -> crate::Result<()> {
        use crate::prog_gen::{Limit, LimitSelector, LimitType};

        for repeat in [
            node!(
                PGM::TestStr,
                "full".to_string(),
                FlowID::from_str("full_again"),
                Some(5),
                None,
                Some(77)
            )
            .with_repeat(true),
            repeat_of("full", Some(11), "full_again")
                .with_repeat_number(Some(77))
                .with_repeat_softbin(Some(5)),
        ] {
            let mut nodes = suite_def_nodes(10, 1, "chain", None, None, None);
            nodes.extend(suite_def_nodes(11, 1, "full", None, None, None));
            for (selector, kind, value) in [
                (LimitSelector::Lo, LimitType::GTE, 2),
                (LimitSelector::Hi, LimitType::LTE, 10),
            ] {
                nodes.push(node!(
                    PGM::SetLimit,
                    None,
                    Some(11),
                    selector,
                    Some(Limit {
                        kind,
                        value: ParamValue::Int(value),
                        unit: None,
                    })
                ));
            }
            // In a group, so that the rows have a flow path
            nodes.push(flow_group(
                "child",
                vec![repeat_in_pass_branch_of_suite_declared_in_fail_branch(
                    repeat,
                )],
            ));
            let files = render_suite_files(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
                false,
                true,
            )?;
            let limits = &files["Main.MAIN_Tests.csv"];
            let rows: Vec<&str> = limits.lines().collect();
            assert_eq!(rows.len(), 5, "{}", limits);
            assert_eq!(rows[2], "CHILD.chain,chain,,chain,,,,", "{}", limits);
            assert_eq!(rows[3], "CHILD.full,full,77,full,2,10,,5", "{}", limits);
            assert_eq!(rows[4], "CHILD.full,full,,full,2,10,,", "{}", limits);
        }
        Ok(())
    }

    #[test]
    fn the_limits_rows_of_forward_repeats_are_resolved_by_their_own_flows() -> crate::Result<()> {
        // main repeats `full` before declaring it, and within that the group `child`, which
        // main's placeholder row comes before, repeats `inner` before declaring it
        let mut nodes = suite_def_nodes(10, 1, "chain", None, None, None);
        nodes.extend(suite_def_nodes(11, 1, "full", None, None, None));
        nodes.extend(suite_def_nodes(12, 1, "inner_chain", None, None, None));
        nodes.extend(suite_def_nodes(13, 1, "inner", None, None, None));
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("chain") =>
            node!(PGM::OnFailed, FlowID::from_str("chain") =>
                flow_group(
                    "child",
                    vec![node!(PGM::Test, 12, FlowID::from_str("inner_chain") =>
                        node!(PGM::OnFailed, FlowID::from_str("inner_chain") =>
                            node!(PGM::Test, 13, FlowID::from_str("inner"))
                        ),
                        node!(PGM::OnPassed, FlowID::from_str("inner_chain") =>
                            repeat_of("inner", None, "inner_again").with_repeat_number(Some(2))
                        )
                    )],
                ),
                node!(PGM::Test, 11, FlowID::from_str("full"))
            ),
            node!(PGM::OnPassed, FlowID::from_str("chain") =>
                repeat_of("full", None, "full_again").with_repeat_number(Some(1))
            )
        ));
        let files = render_suite_files(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
            true,
        )?;
        let limits = &files["Main.MAIN_Tests.csv"];
        let rows: Vec<&str> = limits.lines().skip(2).collect();
        assert_eq!(
            rows,
            vec![
                "chain,chain,,chain,,,,",
                "full,full,1,full,,,,",
                "CHILD.inner_chain,inner_chain,,inner_chain,,,,",
                "CHILD.inner,inner,2,inner,,,,",
                "CHILD.inner,inner,,inner,,,,",
                "full,full,,full,,,,",
            ],
            "{}",
            limits
        );
        Ok(())
    }

    #[test]
    fn placeholders_are_replaced_in_one_pass_leaving_unknown_ones() {
        let m = super::PendingSuiteRepeat::MARKER;
        let a = format!("{}A{}", m, m);
        let b = format!("{}B{}", m, m);
        let values: std::collections::HashMap<String, String> =
            [(a.clone(), "a_1".to_string())].into();
        assert_eq!(
            super::PendingSuiteRepeat::replace_placeholders(
                &format!("x{}.execute();{}{} y {}", a, b, a, m),
                &values
            ),
            format!("xa_1.execute();{}a_1 y {}", b, m)
        );
        assert_eq!(
            super::PendingSuiteRepeat::replace_placeholders("no placeholders", &values),
            "no placeholders"
        );
    }

    #[test]
    fn repeats_rendered_before_the_suites_they_repeat_in_a_fallback_chain() -> crate::Result<()> {
        // As amd_scan_tp's incremental fallback: when the chain test of a step fails, that of
        // the next step runs, and when it passes, the step's full test, and when that fails, the
        // full test of the next step. The full tests of the later steps are declared first,
        // under the fail branches of the earlier chain tests, and the full tests of the earlier
        // steps, which are rendered first, under their pass branches, repeat them.
        let suffixes = ["", "_fb1", "_fb2"];
        let mut nodes = vec![];
        for (i, suffix) in suffixes.iter().enumerate() {
            nodes.extend(suite_def_nodes(
                10 + i,
                1,
                &format!("chain{}", suffix),
                None,
                None,
                None,
            ));
            nodes.extend(suite_def_nodes(
                20 + i,
                1,
                &format!("full{}", suffix),
                None,
                None,
                None,
            ));
        }
        fn bin_out(flow_id: &str) -> crate::ast::Node<PGM> {
            node!(PGM::OnFailed, FlowID::from_str(flow_id) =>
                node!(PGM::Bin, 9, None, crate::prog_gen::BinType::Bad)
            )
        }
        fn full_test(
            index: usize,
            suffixes: &[&str],
            run: &mut std::collections::HashSet<String>,
        ) -> crate::ast::Node<PGM> {
            let name = format!("full{}", suffixes[index]);
            let flow_id = format!("{}_{}", name, run.len());
            let mut test = if run.contains(&name) {
                repeat_of(&name, None, &flow_id)
            } else {
                node!(PGM::Test, 20 + index, FlowID::from_str(&flow_id))
            };
            run.insert(name);
            if index < suffixes.len() - 1 {
                test.add_child(node!(PGM::OnFailed, FlowID::from_str(&flow_id) =>
                    full_test(index + 1, suffixes, run)
                ));
            } else {
                test.add_child(bin_out(&flow_id));
            }
            test
        }
        fn chain_test(
            index: usize,
            suffixes: &[&str],
            run: &mut std::collections::HashSet<String>,
        ) -> crate::ast::Node<PGM> {
            let flow_id = format!("chain{}", suffixes[index]);
            let mut test = node!(PGM::Test, 10 + index, FlowID::from_str(&flow_id));
            if index < suffixes.len() - 1 {
                test.add_child(node!(PGM::OnFailed, FlowID::from_str(&flow_id) =>
                    chain_test(index + 1, suffixes, run)
                ));
            } else {
                test.add_child(bin_out(&flow_id));
            }
            test.add_child(node!(PGM::OnPassed, FlowID::from_str(&flow_id) =>
                full_test(index, suffixes, run)
            ));
            test
        }
        nodes.push(chain_test(
            0,
            &suffixes,
            &mut std::collections::HashSet::new(),
        ));
        let files = render_suite_files(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
            true,
        )?;
        let main = &files["MAIN.flow"];
        for (i, suffix) in suffixes.iter().enumerate() {
            for name in [format!("chain{}", suffix), format!("full{}", suffix)] {
                assert_eq!(
                    main.matches(&format!("suite {} calls ", name)).count(),
                    1,
                    "{}",
                    main
                );
                assert!(!main.contains(&format!("{}_1", name)), "{}", main);
            }
            // The full test of each step runs once for it and each earlier step
            assert_eq!(
                main.matches(&format!("full{}.execute();", suffix)).count(),
                i + 1,
                "{}",
                main
            );
        }
        assert!(!main.contains('\u{1}'), "{}", main);
        let limits = &files["Main.MAIN_Tests.csv"];
        assert!(!limits.contains('\u{1}'), "{}", limits);
        // A row for each of the 3 chain tests and 6 full test runs
        assert_eq!(limits.lines().count(), 2 + 3 + 6, "{}", limits);
        Ok(())
    }

    #[test]
    fn a_repeat_rendered_before_a_suite_declared_by_another_flow_is_an_error() -> crate::Result<()>
    {
        // Repeated in the flow before a sub-flow declares it
        for repeat in [
            repeat_of("inner", None, "r"),
            repeat_of("inner", Some(10), "r"),
        ] {
            let mut nodes = suite_def_nodes(10, 1, "inner", None, None, None);
            nodes.push(repeat);
            nodes.push(flow_group(
                "child",
                vec![node!(PGM::Test, 10, FlowID::from_str("child_decl"))],
            ));
            let err = render_suite_flows(
                crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
                false,
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("In SMT8 flow 'MAIN'"), "{}", err);
            assert!(err.contains("cannot repeat test suite 'inner'"), "{}", err);
        }
        // Repeated in a sub-flow before the flow which calls it declares it
        let mut nodes = suite_def_nodes(10, 1, "outer", None, None, None);
        nodes.push(flow_group(
            "child",
            vec![repeat_of("outer", None, "child_repeat")],
        ));
        nodes.push(node!(PGM::Test, 10, FlowID::from_str("parent_decl")));
        let err = render_suite_flows(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), nodes),
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("In SMT8 flow 'CHILD'"), "{}", err);
        assert!(err.contains("cannot repeat test suite 'outer'"), "{}", err);
        Ok(())
    }

    #[test]
    fn repeated_suite_str_preserves_explicit_bin_and_honors_continue_on_fail() -> crate::Result<()>
    {
        let mut children = suite_def_nodes(10, 1, "probe", Some("pat_a"), None, None);
        children.push(node!(PGM::Test, 10, FlowID::from_str("t1")));
        // Direct Rust repeat_test_str with explicit bin/softbin and no continue_on_fail keeps bin
        children.push(
            node!(
                PGM::TestStr,
                "probe".to_string(),
                FlowID::from_str("t2"),
                Some(7),
                Some(70),
                Some(200)
            )
            .with_repeat(true),
        );
        // Repeat with OnFailed + Continue suppresses explicit bin/softbin while keeping number
        children.push(
            node!(
                PGM::TestStr,
                "probe".to_string(),
                FlowID::from_str("t3"),
                Some(7),
                Some(70),
                Some(201)
            )
            .with_repeat(true),
        );
        children.push(crate::ast::Node::new_with_children(
            PGM::OnFailed(FlowID::from_str("t3")),
            vec![
                node!(PGM::Bin, 7, Some(70), crate::prog_gen::BinType::Bad),
                node!(PGM::Continue),
            ],
        ));
        let files = render_suite_files(
            crate::ast::Node::new_with_children(PGM::Flow("main".to_string()), children),
            false,
            true,
        )?;
        let limits_lines: Vec<&str> = files["Main.MAIN_Tests.csv"].lines().collect();
        assert_eq!(limits_lines[2], "probe,probe,,probe,,,,");
        assert_eq!(limits_lines[3], "probe,probe,200,probe,,,,70");
        assert_eq!(limits_lines[4], "probe,probe,201,probe,,,,");
        Ok(())
    }

    #[test]
    fn external_flow_calls_render_without_child_files_and_deduplicate_declarations(
    ) -> crate::Result<()> {
        use crate::prog_gen::flow_api::external_flow_node;

        let mut ext_with_results = external_flow_node(
            "pkg.flows.CHILD",
            Some("EXT_CHILD"),
            vec![
                ("input.value".to_string(), "\"literal\"".to_string()),
                ("if_enabled".to_string(), "RUN_FLAG".to_string()),
            ],
            Some(FlowID::from_str("ext_child")),
            None,
        )?;
        ext_with_results.add_child(node!(PGM::OnPassed, FlowID::from_str("ext_child") =>
            node!(PGM::SetFlag, "CHILD_OK".to_string(), true, false),
        ));
        ext_with_results.add_child(node!(PGM::OnFailed, FlowID::from_str("ext_child") =>
            node!(PGM::Bin, 10, Some(105), crate::prog_gen::BinType::Bad),
        ));

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Namespace, "local_ns".to_string()),
            node!(PGM::Group, "local_sub".to_string(), None, GroupType::Flow, Some(FlowID::from_str("local_sub")) =>
                node!(PGM::Log, "in local".to_string()),
            ),
            external_flow_node(
                "common.flows.POWERDOWN",
                None,
                vec![
                    ("$ALARM".to_string(), "$ALARM".to_string()),
                    ("timeout_ms".to_string(), "10".to_string()),
                    ("enabled".to_string(), "true".to_string()),
                    ("mode".to_string(), "FAST_MODE".to_string()),
                ],
                None,
                None,
            )?,
            ext_with_results,
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["run_pd".to_string()]) =>
                external_flow_node("common.flows.POWERDOWN", None, vec![], None, None)?,
            ),
            node!(PGM::BypassSubFlows =>
                external_flow_node("common.flows.SKIP_EXT", None, vec![], None, None)?,
            ),
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_root = tempdir()?;
        let flows_dir = output_root.path().join("flows");
        fs::create_dir_all(&flows_dir)?;
        let (_model, files) = run(&ast, &flows_dir, model)?;
        let mut rel_files: Vec<String> = files
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("flow"))
            .map(|p| {
                p.strip_prefix(&flows_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        rel_files.sort();
        // Only MAIN.flow and the local sub-flow are emitted; no files for external flows
        assert_eq!(rel_files, vec!["MAIN.flow", "main/LOCAL_SUB.flow"]);

        let main_flow = fs::read_to_string(flows_dir.join("MAIN.flow"))?;
        assert!(main_flow.contains("flow LOCAL_SUB calls local_ns.flows.main.LOCAL_SUB { }"));
        assert_eq!(
            main_flow
                .matches("flow POWERDOWN calls common.flows.POWERDOWN { }")
                .count(),
            1
        );
        assert!(main_flow.contains("flow EXT_CHILD calls pkg.flows.CHILD { }"));
        assert!(main_flow.contains(
            "        flow SKIP_EXT calls common.flows.SKIP_EXT {\n            bypass = true;\n        }"
        ));
        assert!(main_flow.contains("        POWERDOWN.$ALARM = $ALARM;\n"));
        assert!(main_flow.contains("        POWERDOWN.timeout_ms = 10;\n"));
        assert!(main_flow.contains("        POWERDOWN.enabled = true;\n"));
        assert!(main_flow.contains("        POWERDOWN.mode = FAST_MODE;\n"));
        assert_eq!(main_flow.matches("POWERDOWN.execute();").count(), 2);
        assert!(main_flow.contains("        EXT_CHILD.input.value = \"literal\";\n"));
        assert!(main_flow.contains("        EXT_CHILD.if_enabled = RUN_FLAG;\n"));
        assert!(main_flow.contains(
            "        EXT_CHILD.execute();\n        if (EXT_CHILD.pass) {\n            CHILD_OK = 1;\n        } else {\n            addBin(105);\n        }\n"
        ));
        Ok(())
    }

    #[test]
    fn external_flow_errors_on_conflicting_paths_bypass_or_collisions() -> crate::Result<()> {
        use crate::prog_gen::flow_api::external_flow_node;

        // Conflicting paths for same instance name
        let conflict_paths = node!(PGM::Flow, "main".to_string() =>
            external_flow_node("pkg.a.POWERDOWN", None, vec![], None, None)?,
            external_flow_node("pkg.b.POWERDOWN", None, vec![], None, None)?,
        );
        let err = render_flow_file(conflict_paths, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("both called 'POWERDOWN'"), "{}", err);

        // Conflicting bypass setting for same external flow
        let conflict_bypass = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::BypassSubFlows =>
                external_flow_node("pkg.a.POWERDOWN", None, vec![], None, None)?,
            ),
            external_flow_node("pkg.a.POWERDOWN", None, vec![], None, None)?,
        );
        let err = render_flow_file(conflict_bypass, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("both with and without bypass"), "{}", err);

        // Collision with local sub-flow
        let conflict_local = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Group, "powerdown".to_string(), None, GroupType::Flow, Some(FlowID::from_str("pd")) =>
                node!(PGM::Log, "local".to_string()),
            ),
            external_flow_node("pkg.a.POWERDOWN", None, vec![], None, None)?,
        );
        let err = render_flow_file(conflict_local, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("same instance name as a sub-flow"), "{}", err);

        // Invalid paths / names / param names rejected at node construction
        assert!(external_flow_node("pkg/flows/A", None, vec![], None, None).is_err());
        assert!(external_flow_node("pkg.flows.A", Some("BAD-NAME"), vec![], None, None).is_err());
        assert!(external_flow_node(
            "pkg.flows.A",
            None,
            vec![("BAD-PARAM".to_string(), "1".to_string())],
            None,
            None,
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn repeated_sub_flow_reexecutes_declared_instance_with_vars_results_and_formatting(
    ) -> crate::Result<()> {
        use crate::prog_gen::flow_api::repeat_sub_flow_node;

        let build_flow = || -> crate::Result<crate::ast::Node<PGM>> {
            Ok(node!(PGM::Flow, "parent".to_string() =>
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["first_path".to_string()]) =>
                    node!(PGM::Group, "Shared_800mV".to_string(), None, GroupType::Flow, Some(FlowID::from_str("shared")) =>
                        node!(PGM::InputVariable, "inVar".to_string()),
                        node!(PGM::OutputVariable, "outVar".to_string()),
                        node!(PGM::Log, "in shared".to_string()),
                    ),
                    node!(PGM::BypassSubFlows =>
                        node!(PGM::Group, "skipped".to_string(), None, GroupType::Flow, Some(FlowID::from_str("skipped")) =>
                            node!(PGM::Log, "in skipped".to_string()),
                        ),
                    ),
                ),
                node!(PGM::Condition, FlowCondition::IfEnable(vec!["second_path".to_string()]) =>
                    repeat_sub_flow_node("shared_800MV", None, None)?,
                    repeat_sub_flow_node("skipped", None, None)?,
                ),
                node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("shared")]) =>
                    node!(PGM::Log, "after fail".to_string()),
                ),
                node!(PGM::Condition, FlowCondition::IfPassed(vec![FlowID::from_str("shared")]) =>
                    node!(PGM::Log, "after pass".to_string()),
                ),
            ))
        };

        // Default formatting + keep_sub_flow_instance_case = true
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(build_flow()?);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let output_root = tempdir()?;
        let flows_dir = output_root.path().join("flows");
        fs::create_dir_all(&flows_dir)?;
        let options = Options {
            keep_sub_flow_instance_case: true,
            ..Options::default()
        };
        let (_model, files) = run_with_options(&ast, &flows_dir, model, &options)?;
        let mut rel_files: Vec<String> = files
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("flow"))
            .map(|p| {
                p.strip_prefix(&flows_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        rel_files.sort();
        assert_eq!(
            rel_files,
            vec![
                "PARENT.flow",
                "parent/SHARED_800MV.flow",
                "parent/SKIPPED.flow"
            ]
        );
        let parent = fs::read_to_string(flows_dir.join("PARENT.flow"))?;
        assert_eq!(
            parent
                .matches("flow Shared_800mV calls flows.parent.SHARED_800MV { }")
                .count(),
            1
        );
        assert!(!parent.contains("SHARED_800MV_1"));
        assert!(!parent.contains("SKIPPED_1"));
        assert_eq!(parent.matches("Shared_800mV.execute();").count(), 2);
        assert_eq!(parent.matches("skipped.execute();").count(), 2);
        assert_eq!(parent.matches("Shared_800mV.inVar = inVar;").count(), 2);
        assert_eq!(parent.matches("outVar = Shared_800mV.outVar;").count(), 2);
        // Repeat resets result flags before re-executing
        assert!(parent.contains(
            "            SHARED_PASSED = -1;\n            SHARED_FAILED = -1;\n            Shared_800mV.inVar = inVar;\n            Shared_800mV.execute();\n            outVar = Shared_800mV.outVar;\n            if (Shared_800mV.pass) {\n                SHARED_PASSED = 1;\n            } else {\n                SHARED_FAILED = 1;\n            }\n"
        ));

        // With o1_formatting = true
        let output_dir_o1 = tempdir()?;
        let (ast_o1, model_o1) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let o1_options = Options {
            o1_formatting: true,
            ..Options::default()
        };
        let (_model, _files) =
            run_with_options(&ast_o1, output_dir_o1.path(), model_o1, &o1_options)?;
        let parent_o1 = fs::read_to_string(output_dir_o1.path().join("PARENT.flow"))?;
        assert_eq!(
            parent_o1
                .matches("// SHARED_800MV sub-flow input variables")
                .count(),
            2
        );
        assert_eq!(
            parent_o1
                .matches("// SHARED_800MV sub-flow output variables")
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn repeated_sub_flow_validates_scope_ambiguity_and_body_and_supports_kept_flows(
    ) -> crate::Result<()> {
        use crate::prog_gen::flow_api::repeat_sub_flow_node;

        // Repeating a flow kept in ResourcesKeepFlows (declared, not originally executed)
        let kept_flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::ResourcesKeepFlows =>
                node!(PGM::Group, "shared".to_string(), None, GroupType::Flow, Some(FlowID::from_str("shared")) =>
                    node!(PGM::InputVariable, "x".to_string()),
                    node!(PGM::OutputVariable, "y".to_string()),
                ),
            ),
            repeat_sub_flow_node("shared", None, None)?,
            node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("shared")]) =>
                node!(PGM::Log, "failed".to_string()),
            ),
        );
        let main_text = render_flow_file(kept_flow, "MAIN.flow")?;
        assert_eq!(
            main_text
                .matches("flow SHARED calls flows.main.SHARED { }")
                .count(),
            1
        );
        assert_eq!(main_text.matches("SHARED.execute();").count(), 1);
        assert!(main_text.contains("SHARED_FAILED = -1;"));
        assert!(main_text.contains("SHARED.x = x;"));
        assert!(main_text.contains("y = SHARED.y;"));
        assert!(main_text.contains("if (!SHARED.pass) {"));

        // Undeclared sub-flow is an error
        let missing = node!(PGM::Flow, "main".to_string() =>
            repeat_sub_flow_node("missing", None, None)?,
        );
        let err = render_flow_file(missing, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("no sub-flow or flow group with that name"),
            "{}",
            err
        );

        // Ambiguous repeat when two sub-flows share the base name
        let ambiguous = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Group, "dup".to_string(), None, GroupType::Flow, Some(FlowID::from_str("d1")) =>
                node!(PGM::Log, "one".to_string()),
            ),
            node!(PGM::Group, "dup".to_string(), None, GroupType::Flow, Some(FlowID::from_str("d2")) =>
                node!(PGM::Log, "two".to_string()),
            ),
            repeat_sub_flow_node("dup", None, None)?,
        );
        let err = render_flow_file(ambiguous, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("2 sub-flows with that name"), "{}", err);

        // Repeating with executable children inside the repeat block is an error
        let mut non_empty = repeat_sub_flow_node("shared", None, None)?;
        non_empty.add_child(node!(PGM::Log, "illegal".to_string()));
        let invalid_body = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Group, "shared".to_string(), None, GroupType::Flow, Some(FlowID::from_str("s")) =>
                node!(PGM::Log, "ok".to_string()),
            ),
            non_empty,
        );
        let err = render_flow_file(invalid_body, "MAIN.flow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot contain tests, sub-flows"), "{}", err);
        Ok(())
    }

    #[test]
    fn a_sub_flow_declared_when_passed_can_be_repeated_when_failed_whatever_their_order(
    ) -> crate::Result<()> {
        use crate::prog_gen::flow_api::repeat_sub_flow_node;

        // The failed branch comes first in the AST, as it does for a test given automatic
        // checks, but the passed branch, which declares the sub-flow, is written first
        let mut check = test_str("check");
        check.add_child(node!(PGM::OnFailed, FlowID::from_str("check") =>
            repeat_sub_flow_node("shared", None, None)?,
        ));
        check.add_child(node!(PGM::OnPassed, FlowID::from_str("check") =>
            flow_group("shared", vec![node!(PGM::Log, "shared".to_string())]),
        ));
        let main = render_flow_file(node!(PGM::Flow, "main".to_string() => check), "MAIN.flow")?;
        assert_eq!(
            main.matches("flow SHARED calls flows.main.SHARED").count(),
            1,
            "{}",
            main
        );
        assert_eq!(main.matches("SHARED.execute();").count(), 2, "{}", main);
        let passed = main.find("if (check.pass) {").expect(&main);
        let failed = main.find("} else {").expect(&main);
        assert!(passed < failed, "{}", main);
        Ok(())
    }

    #[test]
    fn external_and_repeated_flows_are_rejected_on_smt7_and_ultraflex_and_pickle_compatibly(
    ) -> crate::Result<()> {
        use crate::prog_gen::flow_api::{external_flow_node, repeat_sub_flow_node};

        let ext = external_flow_node(
            "pkg.flows.POWERDOWN",
            None,
            vec![("timeout_ms".to_string(), "10".to_string())],
            None,
            None,
        )?;
        let plain = node!(PGM::SubFlow, "POWERDOWN".to_string(), None);
        // Non-serialized metadata does not alter pickle bytes
        assert_eq!(ext.to_pickle(), plain.to_pickle());

        let rep = repeat_sub_flow_node("SHARED", None, None)?;
        let plain_rep = node!(PGM::SubFlow, "SHARED".to_string(), None);
        assert_eq!(rep.to_pickle(), plain_rep.to_pickle());

        // Rejected on SMT7
        for bad_node in [ext.clone(), rep.clone()] {
            let mut ast = crate::ast::AST::new();
            ast.start(node!(PGM::Flow, "main".to_string() => bad_node));
            let (processed, model) = process_flow(
                &ast,
                Model::new(SupportedTester::V93KSMT7),
                SupportedTester::V93KSMT7,
                true,
            )?;
            let dir = tempdir()?;
            let err = crate::prog_gen::advantest::smt7::processors::flow_generator::run(
                &processed,
                dir.path(),
                model,
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("only supported for V93KSMT8"), "{}", err);
        }

        Ok(())
    }

    #[test]
    fn flow_file_placement_naming_and_package_prefixing() -> crate::Result<()> {
        use crate::ast::FlowFileOptions;
        use crate::prog_gen::flow_api::external_flow_node;
        use std::collections::HashSet;

        let grandchild = node!(
            PGM::Group,
            "grandchild".to_string(),
            None,
            GroupType::Flow,
            Some(FlowID::from_str("gc")) =>
                node!(PGM::Log, "gc".to_string())
        );
        let beside_sub = node!(PGM::SubFlow, "beside_sub".to_string(), None =>
            node!(PGM::Log, "beside_sub".to_string())
        )
        .with_flow_file_options(FlowFileOptions {
            file_beside_caller: true,
            file_name: Some("BESIDE_FILE".to_string()),
            omit_if_empty: false,
        });
        let sub = node!(
            PGM::Group,
            "sub".to_string(),
            None,
            GroupType::Flow,
            Some(FlowID::from_str("sub")) =>
                grandchild,
                beside_sub
        )
        .with_flow_file_options(FlowFileOptions {
            file_beside_caller: true,
            file_name: Some("RENAMED_SUB".to_string()),
            omit_if_empty: false,
        });
        let caller = node!(
            PGM::Group,
            "caller".to_string(),
            None,
            GroupType::Flow,
            Some(FlowID::from_str("caller")) =>
                sub
        );
        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Namespace, "ns".to_string()),
            caller,
            external_flow_node("ext.pkg.POWERDOWN", None, vec![], None, None)?
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let program_dir = tempdir()?;
        let options = Options {
            flow_path: Some("pkg.sub.flows".to_string()),
            calls_package_prefix: Some("mod_a.ws1".to_string()),
            keep_sub_flow_instance_case: true,
            ..Default::default()
        };
        let flow_root = options.flow_root_dir(program_dir.path());
        let limits_dir = program_dir.path().join("limits");
        let mut written_paths = HashSet::new();
        let (_model, files) = super::run_with_layout(
            &ast,
            &flow_root,
            &limits_dir,
            model,
            &options,
            &mut written_paths,
        )?;

        assert!(!program_dir.path().join("flows").exists());
        let mut rel_files: Vec<String> = files
            .iter()
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("flow"))
            .map(|p| {
                p.strip_prefix(&flow_root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        rel_files.sort();
        assert_eq!(
            rel_files,
            vec![
                "MAIN.flow",
                "main/BESIDE_FILE.flow",
                "main/CALLER.flow",
                "main/RENAMED_SUB.flow",
                "main/caller/sub/GRANDCHILD.flow",
            ]
        );

        let main = fs::read_to_string(flow_root.join("MAIN.flow"))?;
        assert!(main.contains("flow caller calls mod_a.ws1.ns.pkg.sub.flows.main.CALLER { }"));
        assert!(main.contains("flow POWERDOWN calls ext.pkg.POWERDOWN { }"));

        let caller_text = fs::read_to_string(flow_root.join("main/CALLER.flow"))?;
        assert!(
            caller_text.contains("flow sub calls mod_a.ws1.ns.pkg.sub.flows.main.RENAMED_SUB { }")
        );

        let sub_text = fs::read_to_string(flow_root.join("main/RENAMED_SUB.flow"))?;
        assert!(sub_text.starts_with("flow RENAMED_SUB {"));
        assert!(sub_text.contains(
            "flow grandchild calls mod_a.ws1.ns.pkg.sub.flows.main.caller.sub.GRANDCHILD { }"
        ));
        assert!(sub_text
            .contains("flow beside_sub calls mod_a.ws1.ns.pkg.sub.flows.main.BESIDE_FILE { }"));

        let beside_text = fs::read_to_string(flow_root.join("main/BESIDE_FILE.flow"))?;
        assert!(beside_text.starts_with("flow BESIDE_FILE {"));
        Ok(())
    }

    #[test]
    fn omit_if_empty_suppresses_only_empty_top_level_flows() -> crate::Result<()> {
        use crate::ast::{FlowFileOptions, Node};
        use std::collections::HashSet;

        let render_one = |node: Node<PGM>| -> crate::Result<(Vec<String>, bool, bool)> {
            let mut flow_ast = crate::ast::AST::new();
            flow_ast.start(node);
            let (ast, model) = process_flow(
                &flow_ast,
                Model::new(SupportedTester::V93KSMT8),
                SupportedTester::V93KSMT8,
                true,
            )?;
            let dir = tempdir()?;
            let flows_dir = dir.path().join("flows");
            let limits_dir = dir.path().join("limits");
            let mut written_paths = HashSet::new();
            let (_m, files) = super::run_with_layout(
                &ast,
                &flows_dir,
                &limits_dir,
                model,
                &Options::default(),
                &mut written_paths,
            )?;
            let mut rel: Vec<String> = files
                .iter()
                .map(|p| {
                    p.strip_prefix(dir.path())
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            rel.sort();
            Ok((rel, flows_dir.exists(), limits_dir.exists()))
        };

        let empty_omitted =
            node!(PGM::Flow, "empty".to_string()).with_flow_file_options(FlowFileOptions {
                omit_if_empty: true,
                ..Default::default()
            });
        let (files, flows_exists, limits_exists) = render_one(empty_omitted)?;
        assert!(files.is_empty());
        assert!(!flows_exists);
        assert!(!limits_exists);

        let empty_default = node!(PGM::Flow, "empty".to_string());
        let (files, flows_exists, limits_exists) = render_one(empty_default)?;
        assert_eq!(
            files,
            vec!["flows/EMPTY.flow", "limits/Main.EMPTY_Tests.csv"]
        );
        assert!(flows_exists);
        assert!(limits_exists);

        let non_empty_sub = node!(PGM::Flow, "top".to_string() =>
            node!(PGM::SubFlow, "child".to_string(), None).with_flow_file_options(FlowFileOptions {
                file_beside_caller: true,
                omit_if_empty: true,
                ..Default::default()
            })
        )
        .with_flow_file_options(FlowFileOptions {
            omit_if_empty: true,
            ..Default::default()
        });
        let (files, flows_exists, limits_exists) = render_one(non_empty_sub)?;
        assert_eq!(
            files,
            vec![
                "flows/CHILD.flow",
                "flows/TOP.flow",
                "limits/Main.TOP_Tests.csv"
            ]
        );
        assert!(flows_exists);
        assert!(limits_exists);
        Ok(())
    }

    #[test]
    fn flow_file_collisions_are_detected() -> crate::Result<()> {
        use crate::ast::FlowFileOptions;

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Group, "parent".to_string(), None, GroupType::Flow, Some(FlowID::from_str("p")) =>
                node!(PGM::Group, "parent".to_string(), None, GroupType::Flow, Some(FlowID::from_str("c")))
                    .with_flow_file_options(FlowFileOptions {
                        file_beside_caller: true,
                        ..Default::default()
                    })
            )
        );
        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let dir = tempdir()?;
        let err = run(&ast, &dir.path().join("flows"), model)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already writes that path"), "{}", err);
        Ok(())
    }

    #[test]
    fn external_flow_param_variables_are_routed_from_parent_to_nested_sub_flow() -> crate::Result<()>
    {
        use crate::prog_gen::flow_api::external_flow_node;

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::LocalVariable, "vdd".to_string()),
            node!(PGM::SetVariable, "vdd".to_string(), "1.0".to_string()),
            node!(PGM::SetVariable, "margin".to_string(), "0.05".to_string()),
            node!(PGM::Group, "caller".to_string(), None, GroupType::Flow, Some(FlowID::from_str("caller")) =>
                external_flow_node(
                    "pkg.flows.Configure",
                    None,
                    vec![
                        ("voltage".to_string(), "vdd".to_string()),
                        ("adjusted".to_string(), "vdd + margin".to_string()),
                        ("label".to_string(), "\"nom\"".to_string()),
                        ("other_ref".to_string(), "other.val".to_string()),
                    ],
                    None,
                    None,
                )?,
            ),
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let dir = tempdir()?;
        let flows_dir = dir.path().join("flows");
        let (_model, _files) = run(&ast, &flows_dir, model)?;

        let main_flow = fs::read_to_string(flows_dir.join("MAIN.flow"))?;
        assert!(main_flow.contains("    in margin = -1;\n"), "{}", main_flow);
        assert!(!main_flow.contains("    in vdd = -1;\n"), "{}", main_flow);
        assert!(main_flow.contains("        vdd = 1.0;\n"), "{}", main_flow);
        assert!(
            main_flow.contains("        CALLER.vdd = vdd;\n"),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains("        CALLER.margin = margin;\n"),
            "{}",
            main_flow
        );

        let caller_flow = fs::read_to_string(flows_dir.join("main/CALLER.flow"))?;
        assert!(
            caller_flow.contains("    in vdd = -1;\n"),
            "{}",
            caller_flow
        );
        assert!(
            caller_flow.contains("    in margin = -1;\n"),
            "{}",
            caller_flow
        );
        assert!(!caller_flow.contains("in nom"), "{}", caller_flow);
        assert!(!caller_flow.contains("in other"), "{}", caller_flow);
        assert!(!caller_flow.contains("in val"), "{}", caller_flow);
        assert!(
            caller_flow.contains("        Configure.voltage = vdd;\n"),
            "{}",
            caller_flow
        );
        assert!(
            caller_flow.contains("        Configure.adjusted = vdd + margin;\n"),
            "{}",
            caller_flow
        );
        Ok(())
    }

    #[test]
    fn numbered_repeat_sub_flow_modifying_guard_keeps_independent_conditions() -> crate::Result<()>
    {
        use crate::prog_gen::flow_api::repeat_sub_flow_node;

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::SetFlag, "READY".to_string(), true, false),
            node!(PGM::Group, "check".to_string(), None, GroupType::Flow, Some(FlowID::from_str("c0")) =>
                node!(PGM::Log, "first".to_string()),
            ),
            node!(PGM::Group, "check".to_string(), None, GroupType::Flow, Some(FlowID::from_str("c1")) =>
                node!(PGM::SetFlag, "READY".to_string(), false, false),
            ),
            node!(PGM::Condition, FlowCondition::IfFlag(vec!["READY".to_string()]) =>
                repeat_sub_flow_node("CHECK_1", None, None)?,
            ),
            node!(PGM::Condition, FlowCondition::UnlessFlag(vec!["READY".to_string()]) =>
                node!(PGM::SetFlag, "FALLBACK".to_string(), true, false),
            ),
        );

        let main_flow = render_flow_file(flow, "MAIN.flow")?;
        assert!(
            main_flow.contains(
                "        if (READY == 1) {\n            CHECK_1.execute();\n            READY = CHECK_1.READY;\n        } else {\n        }\n        if (READY == 1) {\n        } else {\n            FALLBACK = 1;\n        }\n"
            ),
            "{}",
            main_flow
        );
        assert_eq!(
            main_flow.matches("if (READY == 1)").count(),
            2,
            "{}",
            main_flow
        );
        Ok(())
    }

    #[test]
    fn omit_if_empty_excludes_omitted_flows_from_collisions_in_either_order() -> crate::Result<()> {
        use crate::ast::{FlowFileOptions, Node};
        use std::collections::HashSet;

        let render_pair = |first: Node<PGM>, second: Node<PGM>| -> crate::Result<Vec<String>> {
            let dir = tempdir()?;
            let flows_dir = dir.path().join("flows");
            let limits_dir = dir.path().join("limits");
            let mut written_paths = HashSet::new();
            let mut emitted = vec![];
            for node in [first, second] {
                let mut flow_ast = crate::ast::AST::new();
                flow_ast.start(node);
                let (ast, model) = process_flow(
                    &flow_ast,
                    Model::new(SupportedTester::V93KSMT8),
                    SupportedTester::V93KSMT8,
                    true,
                )?;
                let (_m, files) = super::run_with_layout(
                    &ast,
                    &flows_dir,
                    &limits_dir,
                    model,
                    &Options::default(),
                    &mut written_paths,
                )?;
                for p in files {
                    if p.extension().and_then(|e| e.to_str()) == Some("flow") {
                        emitted.push(
                            p.strip_prefix(&flows_dir)
                                .unwrap()
                                .to_string_lossy()
                                .replace('\\', "/"),
                        );
                    }
                }
            }
            emitted.sort();
            Ok(emitted)
        };

        let make_empty = |name: &str| {
            node!(PGM::Flow, name.to_string()).with_flow_file_options(FlowFileOptions {
                file_name: Some("ENTRY".to_string()),
                omit_if_empty: true,
                ..Default::default()
            })
        };
        let make_populated = |name: &str, msg: &str| {
            node!(PGM::Flow, name.to_string() =>
                node!(PGM::Log, msg.to_string()),
            )
            .with_flow_file_options(FlowFileOptions {
                file_name: Some("ENTRY".to_string()),
                omit_if_empty: true,
                ..Default::default()
            })
        };

        // Empty omitted flow first, then populated flow
        assert_eq!(
            render_pair(make_empty("f1"), make_populated("f2", "active"))?,
            vec!["ENTRY.flow"]
        );

        // Populated flow first, then empty omitted flow
        assert_eq!(
            render_pair(make_populated("f1", "active"), make_empty("f2"))?,
            vec!["ENTRY.flow"]
        );

        // Two emitting flows with the same file_name still collide
        let err = render_pair(make_populated("f1", "one"), make_populated("f2", "two"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("already writes that path"), "{}", err);
        Ok(())
    }

    #[test]
    fn declaration_only_and_bypassed_external_flows_do_not_set_ran_flags() -> crate::Result<()> {
        use crate::prog_gen::flow_api::external_flow_node;

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::ResourcesKeepFlows =>
                external_flow_node(
                    "pkg.flows.DECLARE_ONLY",
                    Some("DECLARE_ONLY"),
                    vec![],
                    Some(FlowID::from_str("declare_only")),
                    None,
                )?,
            ),
            node!(PGM::BypassSubFlows =>
                external_flow_node(
                    "pkg.flows.SKIP_EXT",
                    Some("SKIP_EXT"),
                    vec![],
                    Some(FlowID::from_str("skip_ext")),
                    None,
                )?,
            ),
            external_flow_node(
                "pkg.flows.EXEC_CALL",
                Some("EXEC_CALL"),
                vec![],
                Some(FlowID::from_str("exec_call")),
                None,
            )?,
            node!(PGM::Condition, FlowCondition::IfRan(vec![FlowID::from_str("declare_only")]) =>
                node!(PGM::SetFlag, "DECL_SEEN".to_string(), true, false),
            ),
            node!(PGM::Condition, FlowCondition::IfRan(vec![FlowID::from_str("skip_ext")]) =>
                node!(PGM::SetFlag, "SKIP_SEEN".to_string(), true, false),
            ),
            node!(PGM::Condition, FlowCondition::IfRan(vec![FlowID::from_str("exec_call")]) =>
                node!(PGM::SetFlag, "EXEC_SEEN".to_string(), true, false),
            ),
        );

        let main_flow = render_flow_file(flow, "MAIN.flow")?;
        assert!(
            main_flow.contains("flow DECLARE_ONLY calls pkg.flows.DECLARE_ONLY { }"),
            "{}",
            main_flow
        );
        assert!(
            !main_flow.contains("DECLARE_ONLY.execute();"),
            "{}",
            main_flow
        );
        assert!(
            !main_flow.contains("DECLARE_ONLY_RAN = 1;"),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains(
                "flow SKIP_EXT calls pkg.flows.SKIP_EXT {\n            bypass = true;\n        }"
            ),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains("        SKIP_EXT.execute();\n"),
            "{}",
            main_flow
        );
        assert!(!main_flow.contains("SKIP_EXT_RAN = 1;"), "{}", main_flow);
        assert!(
            main_flow.contains("        EXEC_CALL.execute();\n        EXEC_CALL_RAN = 1;\n"),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains("if (DECLARE_ONLY_RAN == 1)"),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains("if (SKIP_EXT_RAN == 1)"),
            "{}",
            main_flow
        );
        assert!(
            main_flow.contains("if (EXEC_CALL_RAN == 1)"),
            "{}",
            main_flow
        );
        Ok(())
    }

    #[test]
    fn external_flow_dollar_prefixed_param_variable_routes_with_prefix() -> crate::Result<()> {
        use crate::prog_gen::flow_api::external_flow_node;

        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::SetFlag, "$ALARM".to_string(), true, false),
            node!(PGM::Group, "caller".to_string(), None, GroupType::Flow, Some(FlowID::from_str("caller")) =>
                external_flow_node(
                    "pkg.flows.POWERDOWN",
                    None,
                    vec![("$ALARM".to_string(), "$ALARM".to_string())],
                    None,
                    None,
                )?,
            ),
        );

        let mut flow_ast = crate::ast::AST::new();
        flow_ast.start(flow);
        let (ast, model) = process_flow(
            &flow_ast,
            Model::new(SupportedTester::V93KSMT8),
            SupportedTester::V93KSMT8,
            true,
        )?;
        let dir = tempdir()?;
        let flows_dir = dir.path().join("flows");
        let (_model, _files) = run(&ast, &flows_dir, model)?;

        let main_flow = fs::read_to_string(flows_dir.join("MAIN.flow"))?;
        let caller_flow = fs::read_to_string(flows_dir.join("main/CALLER.flow"))?;
        assert!(!main_flow.contains("in ALARM"), "{}", main_flow);
        assert!(!main_flow.contains("CALLER.ALARM"), "{}", main_flow);
        assert!(
            main_flow.contains("        CALLER.$ALARM = $ALARM;\n"),
            "{}",
            main_flow
        );
        assert!(!caller_flow.contains("in ALARM"), "{}", caller_flow);
        assert!(
            caller_flow.contains("    in $ALARM = -1;\n"),
            "{}",
            caller_flow
        );
        assert!(
            caller_flow.contains("        POWERDOWN.$ALARM = $ALARM;\n"),
            "{}",
            caller_flow
        );
        Ok(())
    }
}

fn extract_bin(nodes: &Vec<Box<Node<PGM>>>) -> (Option<usize>, Option<usize>) {
    for n in nodes {
        match &n.attrs {
            PGM::OnFailed(_) => {
                for n in &n.children {
                    if let PGM::Bin(bin, softbin, _) = n.attrs {
                        return (Some(bin), softbin);
                    }
                }
            }
            _ => {}
        }
    }
    (None, None)
}
