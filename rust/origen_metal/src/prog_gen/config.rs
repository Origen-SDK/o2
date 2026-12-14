use super::{flow_api, UniquenessOption};
use parking_lot::RwLock;
use std::path::PathBuf;

/// The UltraFLEX flow opcodes that a log message can be written with, see
/// `Config::set_ultraflex_log_opcode`
pub const ULTRAFLEX_LOG_OPCODES: [&str; 3] = ["logprint", "print", "error-print"];

/// The versions of the classic UltraFLEX flow table that a flow can be written as, see
/// `Config::set_ultraflex_classic_flow_table_version`
pub const ULTRAFLEX_CLASSIC_FLOW_TABLE_VERSIONS: [&str; 2] = ["2.2", "3.0"];

/// Returns an error unless `opcode` is one of `ULTRAFLEX_LOG_OPCODES`, see
/// `Config::set_ultraflex_log_opcode`
pub fn check_ultraflex_log_opcode(opcode: &str) -> crate::Result<()> {
    if !ULTRAFLEX_LOG_OPCODES.contains(&opcode) {
        bail!(
            "UltraFLEX log_opcode must be one of {}, got '{}'",
            ULTRAFLEX_LOG_OPCODES.join(", "),
            opcode
        );
    }
    Ok(())
}

/// Returns an error unless `version` is one of `ULTRAFLEX_CLASSIC_FLOW_TABLE_VERSIONS`, see
/// `Config::set_ultraflex_classic_flow_table_version`
pub fn check_ultraflex_classic_flow_table_version(version: &str) -> crate::Result<()> {
    if !ULTRAFLEX_CLASSIC_FLOW_TABLE_VERSIONS.contains(&version) {
        bail!(
            "UltraFLEX classic_flow_table_version must be one of {}, got '{}'",
            ULTRAFLEX_CLASSIC_FLOW_TABLE_VERSIONS.join(", "),
            version
        );
    }
    Ok(())
}

/// Configuration for the program generator, an singleton is instantiated as
/// `PROG_GEN_CONFIG` in `lib.rs`
#[derive(Debug)]
pub struct Config {
    app_name: RwLock<Option<String>>,
    unique_id: RwLock<usize>,
    debug_enabled: RwLock<bool>,
    src_files: RwLock<Vec<PathBuf>>,
    /// The test template load path, with a revision which advances each time it is changed
    test_template_load_path: RwLock<(usize, Vec<PathBuf>)>,
    flow_visualization_enabled: RwLock<bool>,
    uniqueness_option: RwLock<Option<UniquenessOption>>,
    smt7: RwLock<SMT7Config>,
    smt8: RwLock<SMT8Config>,
    /// Render an empty else branch of a V93K SMT8 condition
    smt8_empty_else: RwLock<bool>,
    /// Format V93K SMT8 flows as Origen 1 (origen_testers) writes them
    smt8_o1_formatting: RwLock<bool>,
    /// Keep the case of V93K SMT8 sub-flow instance names
    smt8_keep_sub_flow_instance_case: RwLock<bool>,
    /// Write `bypass = true;` in the block of a V93K SMT8 test suite which is bypassed
    smt8_emit_suite_bypass: RwLock<bool>,
    /// Render UltraFLEX flows as Basic flow tables, with their test instances inline
    ultraflex_basic_flow_tables: RwLock<bool>,
    /// Leave TName blank for unnamed UltraFLEX flow lines; `None` follows
    /// `ultraflex_basic_flow_tables`
    ultraflex_blank_unnamed_tname: RwLock<Option<bool>>,
    /// Write the `Vcl_default`, `Vch_default` and `Vph_default` rows at the top of each
    /// UltraFLEX global spec sheet
    ultraflex_global_spec_defaults: RwLock<bool>,
    /// Sort the rows of each UltraFLEX global spec sheet by symbol, rather than keep the
    /// order in which they were defined
    ultraflex_sort_global_specs: RwLock<bool>,
    /// Write UltraFLEX spec values as they were given, without the `=` that makes each one a
    /// formula
    ultraflex_spec_values_as_given: RwLock<bool>,
    /// Write UltraFLEX enable words as expressions: `A || B` for any of several, and
    /// `A && B` for nested conditions, instead of a comma-separated list
    ultraflex_enable_expressions: RwLock<bool>,
    /// The UltraFLEX flow opcode of a log message: `logprint`, `print` or `error-print`
    ultraflex_log_opcode: RwLock<String>,
    /// Write the text of an UltraFLEX log message in double quotes
    ultraflex_quote_log_text: RwLock<bool>,
    /// The UltraFLEX flows written as classic flow tables when the others are Basic ones
    ultraflex_classic_flows: RwLock<Vec<String>>,
    /// The version of the classic UltraFLEX flow table: `2.2` or `3.0`
    ultraflex_classic_flow_table_version: RwLock<String>,
    /// Leave out a flow's UltraFLEX pattern set or test instance sheet that would be empty
    ultraflex_omit_empty_sheets: RwLock<bool>,
    /// Custom relative flow package/path for V93K SMT8 flows instead of `flows`
    smt8_flow_path: RwLock<Option<String>>,
    /// Package prefix prepended to V93K SMT8 `calls` references for generated flows
    smt8_calls_package_prefix: RwLock<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct SMT8Config {
    pub create_limits_file: bool,
    pub render_default_tmparams: bool,
}

#[derive(Debug, Clone)]
pub struct SMT7Config {
    pub render_default_tmparams: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            app_name: RwLock::new(None),
            unique_id: RwLock::new(0),
            debug_enabled: RwLock::new(false),
            src_files: RwLock::new(vec![]),
            test_template_load_path: RwLock::new((0, vec![])),
            flow_visualization_enabled: RwLock::new(false),
            uniqueness_option: RwLock::new(None),
            smt7: RwLock::new(SMT7Config {
                render_default_tmparams: true,
            }),
            smt8: RwLock::new(SMT8Config {
                create_limits_file: true,
                render_default_tmparams: true,
            }),
            smt8_empty_else: RwLock::new(true),
            smt8_o1_formatting: RwLock::new(false),
            smt8_keep_sub_flow_instance_case: RwLock::new(false),
            smt8_emit_suite_bypass: RwLock::new(false),
            ultraflex_basic_flow_tables: RwLock::new(false),
            ultraflex_blank_unnamed_tname: RwLock::new(None),
            ultraflex_global_spec_defaults: RwLock::new(true),
            ultraflex_sort_global_specs: RwLock::new(true),
            ultraflex_spec_values_as_given: RwLock::new(false),
            ultraflex_enable_expressions: RwLock::new(false),
            ultraflex_log_opcode: RwLock::new("logprint".to_string()),
            ultraflex_quote_log_text: RwLock::new(false),
            ultraflex_classic_flows: RwLock::new(vec![]),
            ultraflex_classic_flow_table_version: RwLock::new("2.2".to_string()),
            ultraflex_omit_empty_sheets: RwLock::new(false),
            smt8_flow_path: RwLock::new(None),
            smt8_calls_package_prefix: RwLock::new(None),
        }
    }
}

impl Config {
    pub fn debug_enabled(&self) -> bool {
        *self.debug_enabled.read()
    }

    pub fn set_debug_enabled(&self, enabled: bool) {
        *self.debug_enabled.write() = enabled;
    }

    pub fn app_name(&self) -> Option<String> {
        self.app_name.read().clone()
    }

    pub fn set_app_name(&self, name: String) {
        *self.app_name.write() = Some(name);
    }

    /// Returns an ID that it guaranteed unique across threads and within the lifetime of an Origen
    /// invocation
    pub fn generate_unique_id(&self) -> usize {
        let mut unique_id = self.unique_id.write();
        *unique_id += 1;
        *unique_id
    }

    pub fn start_src_file(&self, file: PathBuf) -> crate::Result<()> {
        let mut src_files = self.src_files.write();
        src_files.push(file);
        Ok(())
    }

    pub fn end_src_file(&self) {
        let mut src_files = self.src_files.write();
        src_files.pop();
    }

    pub fn current_src_file(&self) -> Option<PathBuf> {
        let src_files = self.src_files.read();
        src_files.last().cloned()
    }

    pub fn set_test_template_load_path(&self, paths: Vec<PathBuf>) {
        let mut lp = self.test_template_load_path.write();
        if lp.1 != paths {
            lp.0 += 1;
        }
        // The paths as given are kept, even when they are the same directories
        lp.1 = paths;
    }

    pub fn test_template_load_path(&self) -> Vec<PathBuf> {
        self.test_template_load_path.read().1.clone()
    }

    /// Returns the test template load path with its revision, which advances each time the load
    /// path is changed, read together
    pub(crate) fn test_template_load_path_revision(&self) -> (usize, Vec<PathBuf>) {
        self.test_template_load_path.read().clone()
    }

    pub fn set_flow_visualization_enabled(&self, enabled: bool) {
        *self.flow_visualization_enabled.write() = enabled;
    }

    pub fn flow_visualization_enabled(&self) -> bool {
        *self.flow_visualization_enabled.read()
    }

    pub fn set_uniqueness_option(&self, option: UniquenessOption) {
        *self.uniqueness_option.write() = Some(option);
    }

    pub fn uniqueness_option(&self) -> Option<UniquenessOption> {
        self.uniqueness_option.read().clone()
    }

    pub fn set_smt7_options(&self, render_default_tmparams: bool) {
        *self.smt7.write() = SMT7Config {
            render_default_tmparams,
        };
    }

    pub fn smt7_options(&self) -> SMT7Config {
        self.smt7.read().clone()
    }

    pub fn set_smt8_options(&self, create_limits_file: bool, render_default_tmparams: bool) {
        *self.smt8.write() = SMT8Config {
            create_limits_file,
            render_default_tmparams,
        };
    }

    pub fn smt8_options(&self) -> SMT8Config {
        self.smt8.read().clone()
    }

    /// Set whether a V93K SMT8 condition renders its else branch when it has no content, as
    /// `if (...) { ... } else { }`, which it does by default. When false, the else is left out,
    /// `if (...) { ... }`.
    pub fn set_smt8_empty_else(&self, empty_else: bool) {
        *self.smt8_empty_else.write() = empty_else;
    }

    /// Returns true if a V93K SMT8 condition renders its else branch when it has no content
    pub fn smt8_empty_else(&self) -> bool {
        *self.smt8_empty_else.read()
    }

    /// Set whether V93K SMT8 flows are formatted as Origen 1 (origen_testers) writes them, which is
    /// off by default. When on:
    /// * a sub-flow's input assignments, and its output copies, are each grouped in a block
    ///   headed by a `// <NAME> sub-flow input variables` (or `output`) comment;
    /// * only the flags which a flow sets itself are initialized to -1 at the start of it, not
    ///   those which only its sub-flows set;
    /// * a test suite's parameters are ordered by the byte order of their names camelized as
    ///   Origen 1 does, e.g. `valid_allF`, `valid_allP`, `valid_F2P`, `valid_P2F`;
    /// * a condition given as a `whenever` (e.g. `if_expr(..., whenever=True)`) is laid out as
    ///   Origen 1 lays out a `whenever` block, `if (...)` with `{`, and `}`, `else`, `{`, each
    ///   on its own line;
    /// * a loop's opening brace is on its own line.
    pub fn set_smt8_o1_formatting(&self, o1_formatting: bool) {
        *self.smt8_o1_formatting.write() = o1_formatting;
    }

    /// Returns true if V93K SMT8 flows are formatted as Origen 1 (origen_testers) writes them
    pub fn smt8_o1_formatting(&self) -> bool {
        *self.smt8_o1_formatting.read()
    }

    /// Set whether a V93K SMT8 sub-flow (or flow group) instance name keeps the case it is given,
    /// which it does not by default. The instance name is the one the calling flow declares
    /// (`flow <instance> calls ...`) and refers to (`<instance>.execute();`), and which the tester
    /// logs in the flow path of a test. The flow's own name, of its file and its definition,
    /// is upper case either way.
    pub fn set_smt8_keep_sub_flow_instance_case(&self, keep_case: bool) {
        *self.smt8_keep_sub_flow_instance_case.write() = keep_case;
    }

    /// Returns true if a V93K SMT8 sub-flow instance name keeps the case it is given
    pub fn smt8_keep_sub_flow_instance_case(&self) -> bool {
        *self.smt8_keep_sub_flow_instance_case.read()
    }

    /// Set whether a V93K SMT8 test suite whose `bypass` attribute is true is written with
    /// `bypass = true;` at the end of its block, which it is not by default. It is opt-in since
    /// an application may already add that line to the flow files it generates itself.
    pub fn set_smt8_emit_suite_bypass(&self, emit: bool) {
        *self.smt8_emit_suite_bypass.write() = emit;
    }

    /// Returns true if a bypassed V93K SMT8 test suite is written with `bypass = true;`
    pub fn smt8_emit_suite_bypass(&self) -> bool {
        *self.smt8_emit_suite_bypass.read()
    }

    /// Set whether UltraFLEX flows are rendered as Basic flow tables, which they are not by
    /// default. A Basic flow table (IG-XL's `DTFlowtableBasicSheet`) holds each test's instance
    /// on its flow line, in the Test Procedure, spec, sheet parameter and Arg columns after the
    /// flow columns, so that no separate test instance sheet is written for the flow.
    pub fn set_ultraflex_basic_flow_tables(&self, basic: bool) {
        *self.ultraflex_basic_flow_tables.write() = basic;
    }

    /// Returns true if UltraFLEX flows are rendered as Basic flow tables
    pub fn ultraflex_basic_flow_tables(&self) -> bool {
        *self.ultraflex_basic_flow_tables.read()
    }

    /// Set whether unnamed UltraFLEX flow lines leave their TName column blank. When `None`
    /// (the default), this follows `ultraflex_basic_flow_tables()` — blank in Basic flow tables,
    /// and `"_"` in classic flow tables.
    pub fn set_ultraflex_blank_unnamed_tname(&self, blank: Option<bool>) {
        *self.ultraflex_blank_unnamed_tname.write() = blank;
    }

    /// Returns true if unnamed UltraFLEX flow lines leave their TName column blank
    pub fn ultraflex_blank_unnamed_tname(&self) -> bool {
        self.ultraflex_blank_unnamed_tname
            .read()
            .unwrap_or_else(|| self.ultraflex_basic_flow_tables())
    }

    /// Set whether each UltraFLEX global spec sheet starts with the `Vcl_default`,
    /// `Vch_default` and `Vph_default` rows, which it does by default. Without them a sheet
    /// holds only the specs that were defined, e.g. a test program's sheet of one insertion's
    /// values, with the defaults defined as specs of a sheet that every insertion loads.
    pub fn set_ultraflex_global_spec_defaults(&self, defaults: bool) {
        *self.ultraflex_global_spec_defaults.write() = defaults;
    }

    /// Returns true if each UltraFLEX global spec sheet starts with the default clamp rows
    pub fn ultraflex_global_spec_defaults(&self) -> bool {
        *self.ultraflex_global_spec_defaults.read()
    }

    /// Set whether the rows of each UltraFLEX global spec sheet are sorted by symbol, which
    /// they are by default, or kept in the order in which they were defined
    pub fn set_ultraflex_sort_global_specs(&self, sort: bool) {
        *self.ultraflex_sort_global_specs.write() = sort;
    }

    /// Returns true if the rows of each UltraFLEX global spec sheet are sorted by symbol
    pub fn ultraflex_sort_global_specs(&self) -> bool {
        *self.ultraflex_sort_global_specs.read()
    }

    /// Set whether UltraFLEX global, AC and DC spec values are written as they were given,
    /// e.g. `1.7` or `=_VDD_CORE_amps * 25`, which they are not by default: a value that doesn't
    /// start with `=` is then written as a formula, `=1.7`. Values given as numbers are
    /// formatted as before.
    pub fn set_ultraflex_spec_values_as_given(&self, as_given: bool) {
        *self.ultraflex_spec_values_as_given.write() = as_given;
    }

    /// Returns true if UltraFLEX spec values are written as they were given
    pub fn ultraflex_spec_values_as_given(&self) -> bool {
        *self.ultraflex_spec_values_as_given.read()
    }

    /// Set whether the Enable column of an UltraFLEX flow line is written as an expression,
    /// which it is not by default. A condition on any of several enable words is then
    /// `A || B`, and a line within nested conditions `A && B`, e.g. `(A || B) && C`; by
    /// default both are a comma-separated list, `A,B,C`, which IG-XL reads as any of them.
    pub fn set_ultraflex_enable_expressions(&self, expressions: bool) {
        *self.ultraflex_enable_expressions.write() = expressions;
    }

    /// Returns true if the Enable column of an UltraFLEX flow line is written as an expression
    pub fn ultraflex_enable_expressions(&self) -> bool {
        *self.ultraflex_enable_expressions.read()
    }

    /// Set the UltraFLEX flow opcode of a log message, `logprint` by default. IG-XL writes
    /// each to the datalog when datalogging is enabled; otherwise `print` and `error-print`
    /// write to the Test Program Output window in debug mode, and `logprint` nowhere.
    pub fn set_ultraflex_log_opcode(&self, opcode: &str) -> crate::Result<()> {
        check_ultraflex_log_opcode(opcode)?;
        *self.ultraflex_log_opcode.write() = opcode.to_string();
        Ok(())
    }

    /// Returns the UltraFLEX flow opcode of a log message
    pub fn ultraflex_log_opcode(&self) -> String {
        self.ultraflex_log_opcode.read().clone()
    }

    /// Set whether the text of an UltraFLEX log message is written in double quotes, e.g.
    /// `print "Main flow"`, which it is not by default. A message that contains a double
    /// quote is then an error when the flow is rendered: IG-XL's print opcodes take literal
    /// text, with no way to escape one.
    pub fn set_ultraflex_quote_log_text(&self, quote: bool) {
        *self.ultraflex_quote_log_text.write() = quote;
    }

    /// Returns true if the text of an UltraFLEX log message is written in double quotes
    pub fn ultraflex_quote_log_text(&self) -> bool {
        *self.ultraflex_quote_log_text.read()
    }

    /// Set the UltraFLEX flows that are written as classic flow tables, with a test instance
    /// sheet, when the others are written as Basic flow tables, see
    /// `set_ultraflex_basic_flow_tables`. A flow is named as it was created; names of flows
    /// that the program doesn't have are ignored, with a warning when the program is rendered.
    /// No flows by default.
    pub fn set_ultraflex_classic_flows(&self, flows: Vec<String>) {
        *self.ultraflex_classic_flows.write() = flows;
    }

    /// Returns the UltraFLEX flows that are written as classic flow tables in Basic mode
    pub fn ultraflex_classic_flows(&self) -> Vec<String> {
        self.ultraflex_classic_flows.read().clone()
    }

    /// Set the version of the classic UltraFLEX flow table, `2.2` by default. Version `3.0`,
    /// as IG-XL 10 writes it, has the CT Profile Data columns before the Comment column, and
    /// names the Action and Datalog Display Scale columns as IG-XL 10 does.
    pub fn set_ultraflex_classic_flow_table_version(&self, version: &str) -> crate::Result<()> {
        check_ultraflex_classic_flow_table_version(version)?;
        *self.ultraflex_classic_flow_table_version.write() = version.to_string();
        Ok(())
    }

    /// Returns the version of the classic UltraFLEX flow table
    pub fn ultraflex_classic_flow_table_version(&self) -> String {
        self.ultraflex_classic_flow_table_version.read().clone()
    }

    /// Set whether the pattern set sheet of an UltraFLEX flow that has no pattern sets, and
    /// the test instance sheet of a classic flow table that has no tests, are left out, as
    /// its pattern group and subroutine sheets are, rather than written with only their
    /// headers, which they are by default. A Job List reference to a sheet that is left out
    /// is removed.
    pub fn set_ultraflex_omit_empty_sheets(&self, omit: bool) {
        *self.ultraflex_omit_empty_sheets.write() = omit;
    }

    /// Returns true if an UltraFLEX flow's empty pattern set and test instance sheets are
    /// left out
    pub fn ultraflex_omit_empty_sheets(&self) -> bool {
        *self.ultraflex_omit_empty_sheets.read()
    }

    /// Set a custom relative flow package/path for V93K SMT8 flows instead of the default `flows`,
    /// e.g. `pkg.sub.flows` or `pkg/sub/flows`. Stored normalized as a dotted package path.
    pub fn set_smt8_flow_path(&self, flow_path: Option<String>) -> crate::Result<()> {
        let normalized = match flow_path {
            Some(path) => Some(flow_api::normalize_smt8_flow_path(&path)?.join(".")),
            None => None,
        };
        *self.smt8_flow_path.write() = normalized;
        Ok(())
    }

    /// Returns the custom V93K SMT8 flow package path (dotted), or `None` for the default `flows`
    pub fn smt8_flow_path(&self) -> Option<String> {
        self.smt8_flow_path.read().clone()
    }

    /// Set a package prefix prepended to V93K SMT8 `calls` references for generated flows,
    /// e.g. `pkg.dir` (an optional trailing dot is normalized away).
    pub fn set_smt8_calls_package_prefix(&self, prefix: Option<String>) -> crate::Result<()> {
        let normalized = match prefix {
            Some(p) => Some(flow_api::normalize_smt8_calls_package_prefix(&p)?),
            None => None,
        };
        *self.smt8_calls_package_prefix.write() = normalized;
        Ok(())
    }

    /// Returns the V93K SMT8 `calls` package prefix (without trailing dot), if set
    pub fn smt8_calls_package_prefix(&self) -> Option<String> {
        self.smt8_calls_package_prefix.read().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_path_is_kept_as_given_and_its_revision_advances_when_it_changes() {
        let config = Config::default();
        config.set_test_template_load_path(vec![PathBuf::from("templates//version")]);
        let (revision, _) = config.test_template_load_path_revision();
        // The same directory, spelled differently
        config.set_test_template_load_path(vec![PathBuf::from("templates/version")]);
        let (same_revision, paths) = config.test_template_load_path_revision();
        assert_eq!(same_revision, revision);
        assert_eq!(paths[0].as_os_str(), "templates/version");
        assert_eq!(
            config.test_template_load_path()[0].as_os_str(),
            "templates/version"
        );
        config.set_test_template_load_path(vec![PathBuf::from("other")]);
        assert_eq!(config.test_template_load_path_revision().0, revision + 1);
    }

    #[test]
    fn ultraflex_blank_unnamed_tname_follows_basic_mode_unless_overridden() {
        let config = Config::default();
        assert!(!config.ultraflex_basic_flow_tables());
        assert!(!config.ultraflex_blank_unnamed_tname());

        config.set_ultraflex_basic_flow_tables(true);
        assert!(config.ultraflex_blank_unnamed_tname());

        config.set_ultraflex_blank_unnamed_tname(Some(false));
        assert!(!config.ultraflex_blank_unnamed_tname());

        config.set_ultraflex_basic_flow_tables(false);
        config.set_ultraflex_blank_unnamed_tname(Some(true));
        assert!(config.ultraflex_blank_unnamed_tname());

        config.set_ultraflex_blank_unnamed_tname(None);
        assert!(!config.ultraflex_blank_unnamed_tname());
    }

    #[test]
    fn smt8_flow_path_and_calls_package_prefix_validate_and_normalize() {
        let config = Config::default();
        assert_eq!(config.smt8_flow_path(), None);
        assert_eq!(config.smt8_calls_package_prefix(), None);

        config
            .set_smt8_flow_path(Some("pkg/sub/flows".to_string()))
            .unwrap();
        assert_eq!(config.smt8_flow_path().as_deref(), Some("pkg.sub.flows"));
        assert!(config
            .set_smt8_flow_path(Some("../escape".to_string()))
            .is_err());
        // Failed update leaves previous value intact
        assert_eq!(config.smt8_flow_path().as_deref(), Some("pkg.sub.flows"));
        config.set_smt8_flow_path(None).unwrap();
        assert_eq!(config.smt8_flow_path(), None);

        config
            .set_smt8_calls_package_prefix(Some("mod_a.ws1.".to_string()))
            .unwrap();
        assert_eq!(
            config.smt8_calls_package_prefix().as_deref(),
            Some("mod_a.ws1")
        );
        assert!(config
            .set_smt8_calls_package_prefix(Some("mod_a..ws1".to_string()))
            .is_err());
        assert_eq!(
            config.smt8_calls_package_prefix().as_deref(),
            Some("mod_a.ws1")
        );
    }
}
