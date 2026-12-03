use super::template_loader::load_test_from_lib;
use super::{
    Flow, Limit, ParamValue, Pattern, PatternReferenceType, PatternType, ResourcesType,
    SetupRefValue, SubTest, Test, TestCollectionItem, Variable, VariableOperation, VariableType,
};
use crate::prog_gen::model::test::TEST_NUMBER_ALIASES;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::Result;
use indexmap::IndexMap;
use std::collections::HashSet;

/// The test program model contains tests, test invocations, patterns, bins, etc. that have been
/// extracted from a flow AST into a generic data structure that can be consumed by all tester
/// targets.
#[derive(Debug)]
pub struct Model {
    pub tester: SupportedTester,
    /// Test objects, stored by their internal ID.
    /// These map to test instances for IG-XL and test methods for V93K.
    pub tests: IndexMap<usize, Test>,
    /// Test invocation objects, stored by their internal ID.
    /// These map to test flow lines for IG-XL and test suites for V93K.
    pub test_invocations: IndexMap<usize, Test>,
    /// Internal IDs of test invocations created without an explicit name.
    pub unnamed_test_invocations: HashSet<usize>,
    /// IG-XL test-instance group name to member test IDs.
    pub test_instance_groups: IndexMap<String, Vec<usize>>,
    /// Collection item objects referenced by test methods and nested collection items.
    pub test_collection_items: IndexMap<usize, TestCollectionItem>,
    /// Tests can store a single limit, but if a test has multiple limits then they are represented as sub-tests
    pub sub_tests: Vec<SubTest>,
    /// All pattern references made in the test program, flows and pattern_collections make reference to these
    /// via their ID (their vector index number)
    pub patterns: Vec<Pattern>,
    /// All variable references made in the test program, flows and variable_collections make reference to these
    /// via their ID (their vector index number)
    pub variables: Vec<Variable>,
    pub flows: IndexMap<String, Flow>,
    pub pattern_collections: IndexMap<String, Vec<usize>>,
    pub variable_collections: IndexMap<String, Vec<usize>>,
    /// Generic key-value metadata for use by importers and exporters.
    /// Provides a place to store format-level data (version strings, schema tags, etc.)
    /// that does not fit the structured model fields.
    /// Processors ignore this field; it is for import/export tooling only.
    pub custom_data: IndexMap<String, String>,
    /// Templates which have been loaded into Test objects, organized by:
    ///   * Library Name
    ///     * Test Name
    templates: IndexMap<String, IndexMap<String, Test>>,
    current_flow: String,
    current_resource: String,
    current_pattern_resource: Option<String>,
    current_variable_resource: Option<String>,
}

impl Model {
    pub fn new(tester: SupportedTester) -> Self {
        Self {
            tester: tester,
            current_flow: "".to_string(),
            current_resource: "global".to_string(),
            current_pattern_resource: None,
            current_variable_resource: None,
            tests: IndexMap::new(),
            test_invocations: IndexMap::new(),
            unnamed_test_invocations: HashSet::new(),
            test_instance_groups: IndexMap::new(),
            test_collection_items: IndexMap::new(),
            sub_tests: vec![],
            templates: IndexMap::new(),
            patterns: vec![],
            variables: vec![],
            flows: IndexMap::new(),
            pattern_collections: IndexMap::new(),
            variable_collections: IndexMap::new(),
            custom_data: IndexMap::new(),
        }
    }
}

impl Default for Model {
    /// Creates a model not tied to a specific tester.
    /// Useful for import pipelines and unit tests.
    fn default() -> Self {
        Self::new(SupportedTester::ALL)
    }
}

impl Model {
    pub fn set_resources_filename(&mut self, name: String, kind: &ResourcesType) {
        match kind {
            ResourcesType::All => {
                self.current_resource = name;
                self.current_pattern_resource = None;
                self.current_variable_resource = None;
            }
            ResourcesType::Patterns => {
                self.current_pattern_resource = Some(name);
            }
            ResourcesType::Variables => {
                self.current_variable_resource = Some(name);
            }
        }
    }

    pub fn patterns_from_ids(&self, ids: &Vec<usize>, sort: bool, uniq: bool) -> Vec<&Pattern> {
        let mut pats: Vec<&Pattern> = ids.iter().map(|id| &self.patterns[*id]).collect();
        if uniq {
            let mut existing = HashSet::new();
            pats.retain(|&p| {
                if existing.contains(p) {
                    false
                } else {
                    existing.insert(p);
                    true
                }
            });
        }
        if sort {
            pats.sort_by_key(|p| &p.path);
        }
        pats
    }

    pub fn variables_from_ids(&self, ids: &Vec<usize>, sort: bool, uniq: bool) -> Vec<&Variable> {
        let mut vars: Vec<&Variable> = ids.iter().map(|id| &self.variables[*id]).collect();
        if uniq {
            let mut existing = HashSet::new();
            vars.retain(|&v| {
                if existing.contains(v) {
                    false
                } else {
                    existing.insert(v);
                    true
                }
            });
        }
        if sort {
            vars.sort_by_key(|v| &v.name);
        }
        vars
    }

    /// Set the current flow (default flow operated on by some of the model's methods), returns an error
    /// if the model doesn't contain a flow with the given name
    pub fn select_flow(&mut self, name: &str) -> Result<()> {
        if !self.flows.contains_key(name) {
            bail!("The test program doesn't contains a flow called '{}'", name);
        }
        self.current_flow = name.to_string();
        Ok(())
    }

    /// Creates a new flow within the model and selects it as the current flow.
    /// An error will be returned if a flow of the given name already exists.
    pub fn create_flow(&mut self, name: &str) -> Result<()> {
        let flow = Flow::new();
        if self.flows.contains_key(name) {
            bail!(
                "The test program model already contains a flow called '{}'",
                name
            );
        }
        self.flows.insert(name.to_string(), flow);
        self.current_flow = name.to_string();
        Ok(())
    }

    /// Get a reference to the current or given flow
    pub fn get_flow(&self, name: Option<&str>) -> Option<&Flow> {
        let name = match name {
            Some(n) => n,
            None => &self.current_flow,
        };
        self.flows.get(name)
    }

    /// Get a mutable reference to the current or given flow, will create it if it doesn't exist yet
    pub fn get_flow_mut(&mut self, name: Option<&str>) -> &mut Flow {
        let name = match name {
            Some(n) => n,
            None => &self.current_flow,
        };
        if !self.flows.contains_key(name) {
            self.flows.insert(name.to_string(), Flow::new());
        }
        self.flows.get_mut(name).unwrap()
    }

    pub fn current_pattern_collection_name(&self) -> &str {
        match &self.current_pattern_resource {
            Some(n) => n,
            None => &self.current_resource,
        }
    }

    /// Get a reference to the current or given pattern collection
    pub fn get_pattern_collection(&self, name: Option<&str>) -> Option<&Vec<usize>> {
        let name = match name {
            Some(n) => n,
            None => self.current_pattern_collection_name(),
        };
        self.pattern_collections.get(name)
    }

    /// Get a mutable reference to the current or given resource, will create it if it doesn't exist yet
    pub fn get_pattern_collection_mut(&mut self, name: Option<&str>) -> &mut Vec<usize> {
        let name = match name {
            Some(n) => n,
            // Had to inline current_pattern_collection_name here to satisfy the borrow checker
            None => match &self.current_pattern_resource {
                Some(n) => n,
                None => &self.current_resource,
            },
        };
        if !self.pattern_collections.contains_key(name) {
            self.pattern_collections.insert(name.to_string(), vec![]);
        }
        self.pattern_collections.get_mut(name).unwrap()
    }

    /// Record a pattern reference and allocate to the current flow and pattern collection
    pub fn record_pattern_reference(
        &mut self,
        path: String,
        pattern_type: Option<PatternType>,
        reference_type: Option<PatternReferenceType>,
    ) {
        let p = Pattern::new(path, pattern_type, reference_type);
        let id = self.patterns.len();
        self.patterns.push(p);
        let flow = self.get_flow_mut(None);
        flow.patterns.push(id);
        self.get_pattern_collection_mut(None).push(id);
    }

    pub fn current_variable_collection_name(&self) -> &str {
        match &self.current_variable_resource {
            Some(n) => n,
            None => &self.current_resource,
        }
    }

    /// Get a reference to the current or given variable collection
    pub fn get_variable_collection(&self, name: Option<&str>) -> Option<&Vec<usize>> {
        let name = match name {
            Some(n) => n,
            None => self.current_variable_collection_name(),
        };
        self.variable_collections.get(name)
    }

    /// Get a mutable reference to the current or given resource, will create it if it doesn't exist yet
    pub fn get_variable_collection_mut(&mut self, name: Option<&str>) -> &mut Vec<usize> {
        let name = match name {
            Some(n) => n,
            // Had to inline current_variable_collection_name here to satisfy the borrow checker
            None => match &self.current_variable_resource {
                Some(n) => n,
                None => &self.current_resource,
            },
        };
        if !self.variable_collections.contains_key(name) {
            self.variable_collections.insert(name.to_string(), vec![]);
        }
        self.variable_collections.get_mut(name).unwrap()
    }

    /// Record a variable reference and allocate to the current flow and variable collection
    pub fn record_variable_reference(
        &mut self,
        name: String,
        variable_type: VariableType,
        operation: VariableOperation,
    ) {
        let v = Variable::new(name, variable_type, operation);
        let id = self.variables.len();
        self.variables.push(v);
        let flow = self.get_flow_mut(None);
        flow.variables.push(id);
        self.get_variable_collection_mut(None).push(id);
    }

    /// Create a new test within the model from the given template reference.
    /// An error will be returned if the given template can not be found, or if a test alraedy
    /// exists with the given ID.
    pub fn add_test_from_template(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
        template_name: &str,
        library_name: Option<&str>,
    ) -> Result<()> {
        let library_name = match library_name {
            Some(d) => d,
            None => "std",
        };
        if !self.templates.contains_key(library_name) {
            self.templates
                .insert(library_name.to_string(), IndexMap::new());
        }
        if let None = self.templates[library_name].get(template_name) {
            let mut test = Test::new(template_name, 0, tester.to_owned());

            if matches!(tester, SupportedTester::J750 | SupportedTester::ULTRAFLEX) {
                let base_template = load_test_from_lib(tester, "_internal", "test_instance")?;
                test.import_test_template(&base_template)?;
            }

            let test_template = load_test_from_lib(tester, library_name, template_name)?;
            test.import_test_template(&test_template)?;
            self.templates
                .get_mut(library_name)
                .unwrap()
                .insert(template_name.to_owned(), test);
        }
        let mut test = self.templates[library_name][template_name].clone();
        if *tester != SupportedTester::V93KSMT8 && test.has_setup_ref_usage() {
            bail!(
                "SetupRef parameters or values in test template '{}.{}' are only supported when rendering for V93KSMT8 (target '{}')",
                library_name,
                template_name,
                tester
            );
        }
        test.name = name;
        test.id = id;
        test.template_library = Some(library_name.to_string());
        test.template_name = Some(template_name.to_string());
        if self.tests.contains_key(&id) {
            bail!("Something has gone wrong, two tests have been generated with the same internal ID in flow '{}': \nFirst:\n\n{:?}\n\nSecond:\n\n{:?}", &self.current_flow, &self.tests[&id], &test)
        } else {
            self.tests.insert(id, test);
            self.get_flow_mut(None).tests.push(id);
            Ok(())
        }
    }

    pub fn add_test_to_instance_group(&mut self, group: &str, test_id: usize) {
        self.test_instance_groups
            .entry(group.to_string())
            .or_insert_with(Vec::new)
            .push(test_id);
    }

    pub fn test_instance_group_name(&self, test_id: usize) -> Option<&str> {
        self.test_instance_groups
            .iter()
            .find_map(|(name, members)| {
                if members.contains(&test_id) {
                    Some(name.as_str())
                } else {
                    None
                }
            })
    }

    /// Create a new test invocation within the model from the given tester reference.
    /// An error will be returned if a test invocation alraedy exists with the given ID.
    pub fn add_test_invocation(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
    ) -> Result<()> {
        if !self.templates.contains_key("_internal") {
            self.templates
                .insert("_internal".to_string(), IndexMap::new());
        }
        let template_name = match tester {
            SupportedTester::J750 | SupportedTester::ULTRAFLEX => Some("flow_line"),
            SupportedTester::V93KSMT7 | SupportedTester::V93KSMT8 => Some("test_suite"),
            _ => None,
        };
        let test = match template_name {
            Some(template_name) => {
                if let None = self.templates["_internal"].get(template_name) {
                    let test_template = load_test_from_lib(tester, "_internal", template_name)?;
                    let mut t = Test::new(template_name, 0, tester.to_owned());
                    t.import_test_template(&test_template)?;
                    self.templates
                        .get_mut("_internal")
                        .unwrap()
                        .insert(template_name.to_owned(), t);
                }
                let mut test = self.templates["_internal"][template_name].clone();
                test.name = name;
                test.id = id;
                test
            }
            None => Test::new(&name, id, tester.to_owned()),
        };
        if self.test_invocations.contains_key(&id) {
            bail!("Something has gone wrong, two test invocations have been generated with the same internal ID in flow '{}': \nFirst:\n\n{:?}\n\nSecond:\n\n{:?}", &self.current_flow, &self.test_invocations[&id], &test)
        } else {
            self.test_invocations.insert(id, test);
            self.get_flow_mut(None).test_invocations.push(id);
            Ok(())
        }
    }

    /// Create a new unnamed test invocation within the model while keeping its public name.
    pub fn add_unnamed_test_invocation(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
    ) -> Result<()> {
        self.add_test_invocation(id, name, tester)?;
        self.unnamed_test_invocations.insert(id);
        Ok(())
    }

    /// Assign the given test to the given invocation, returns an error if neither exists.
    /// Currently, no error will be raised if a test is already assigned to the invocation, it will
    /// be replaced.
    pub fn assign_test_to_inv(&mut self, inv_id: usize, test_id: usize) -> Result<()> {
        if !self.test_invocations.contains_key(&inv_id) {
            bail!(
                "Something has gone wrong, no test invocation exists with ID '{}'",
                inv_id
            );
        }
        if !self.tests.contains_key(&test_id) {
            bail!(
                "Something has gone wrong, no test exists with ID '{}'",
                test_id
            );
        }
        let updated_setup_refs = {
            let inv = &self.test_invocations[&inv_id];
            let test = &self.tests[&test_id];
            inv.prepare_invocation_setup_refs_for_test(test)?
        };
        let inv = self.test_invocations.get_mut(&inv_id).unwrap();
        inv.setup_refs = updated_setup_refs;
        inv.test_id = Some(test_id);
        let test = self.tests.get_mut(&test_id).unwrap();
        test.test_id = Some(inv_id);
        Ok(())
    }

    pub fn add_sub_test(
        &mut self,
        test_id: usize,
        name: String,
        number: Option<usize>,
        lo_limit: Option<Limit>,
        hi_limit: Option<Limit>,
    ) -> Result<()> {
        let test = self.tests.get_mut(&test_id).ok_or_else(|| {
            crate::Error::new(&format!(
                "No test with ID '{}' exists for sub-test '{}'",
                test_id, name
            ))
        })?;
        let id = self.sub_tests.len();
        self.sub_tests
            .push(SubTest::new(test_id, name, number, lo_limit, hi_limit));
        test.sub_tests.push(id);
        Ok(())
    }

    /// Set the value of the given test attribute.
    /// If the given ID refers to a test invocation then both the invocation and the test will be
    /// checked for a matching attribute.
    /// Currently, if no matching attribute is found then nothing happens.
    /// An error is returned if the test doesn't exist or if the value is the wrong type for the
    /// given parameter.
    /// Calling with value = None will cause all existing settings for the given attribute to be removed.
    pub fn set_test_attr(
        &mut self,
        id: usize,
        name: &str,
        value: Option<ParamValue>,
        allow_missing: bool,
    ) -> Result<()> {
        if self.test_invocations.contains_key(&id) {
            let inv = self.test_invocations.get_mut(&id).unwrap();
            if name.to_lowercase().as_str() == "tname" {
                inv.tname = value.as_ref().and_then(|v| match v {
                    ParamValue::String(s) => Some(s.to_owned()),
                    _ => None,
                });
            } else if TEST_NUMBER_ALIASES.contains(&name.to_lowercase().as_str()) {
                // Special case for test number aliases
                match value {
                    Some(ParamValue::Int(n)) => {
                        inv.number = Some(n as usize);
                    }
                    Some(ParamValue::UInt(n)) => {
                        inv.number = Some(n as usize);
                    }
                    Some(ParamValue::String(s)) => {
                        let parsed = s.parse::<usize>();
                        match parsed {
                            Ok(n) => {
                                inv.number = Some(n);
                            }
                            Err(_) => {
                                bail!("Invalid value '{}' for test number attribute, must be an integer", s);
                            }
                        }
                    }
                    None => {
                        inv.number = None;
                    }
                    _ => {
                        bail!("Invalid value for test number attribute, must be an integer or string representing an integer");
                    }
                }
            } else if inv.has_param(name) {
                let canonical = inv.to_param_name(name).ok().map(|s| s.to_owned());
                inv.set(name, value, true)?;
                inv.setup_refs.shift_remove(name);
                if let Some(canonical) = canonical {
                    inv.setup_refs.shift_remove(&canonical);
                }
            } else {
                let tid = inv.test_id;
                let mut canonical_method_param = None;
                if let Some(tid) = tid {
                    if let Some(test) = self.tests.get_mut(&tid) {
                        if test.has_param(name) {
                            canonical_method_param =
                                test.to_param_name(name).ok().map(|s| s.to_owned());
                        }
                        test.set(name, value, true)?;
                    } else {
                        bail!("Something has gone wrong, no test exists with ID '{}', it was referened by this test invocation: \n{:?}", id, inv);
                    }
                }
                let inv = self.test_invocations.get_mut(&id).unwrap();
                inv.setup_refs.shift_remove(name);
                if let (Some(tid), Some(canonical)) = (tid, canonical_method_param) {
                    let test = &self.tests[&tid];
                    inv.setup_refs.retain(|k, _| {
                        inv.definition.params.contains_key(k)
                            || !test.has_param(k)
                            || test.to_param_name(k).ok() != Some(canonical.as_str())
                    });
                }
            }
            return Ok(());
        }
        if self.tests.contains_key(&id) {
            let test = self.tests.get_mut(&id).unwrap();
            test.set(name, value, allow_missing)?;
            return Ok(());
        }
        if self.test_collection_items.contains_key(&id) {
            let item = self.test_collection_items.get_mut(&id).unwrap();
            item.set(name, value, allow_missing)?;
            return Ok(());
        }
        bail!(
            "Something has gone wrong, no test or invocation exists with ID '{}'",
            id
        )
    }

    /// Renders the given attribute of the given test (method) even when its value is its
    /// default, see Test::render_defaults. An attribute which the test does not have is ignored,
    /// as its value is: set_test_attr() reports it, unless it was set with allow_missing, which
    /// drops both. Only a test's attributes are rendered this way, the ID of anything else, e.g.
    /// an invocation, is an error.
    pub fn render_test_attr_default(&mut self, id: usize, name: &str) -> Result<()> {
        match self.tests.get_mut(&id) {
            Some(test) => {
                if test.has_param(name) {
                    test.render_default(name)?;
                }
                Ok(())
            }
            None => bail!(
                "The attribute '{}' cannot be rendered at its default, ID '{}' is not a test method",
                name,
                id
            ),
        }
    }

    /// Set a typed setupRef attribute (or list containing setupRefs) on a test, invocation, or
    /// collection item. Only supported when rendering for V93KSMT8.
    pub fn set_test_setup_ref_attr(
        &mut self,
        id: usize,
        name: &str,
        value: SetupRefValue,
        allow_missing: bool,
    ) -> Result<()> {
        if self.tester != SupportedTester::V93KSMT8 {
            bail!(
                "SetupRef values are only supported when rendering for V93KSMT8 (attribute '{}' on target '{}')",
                name,
                self.tester
            );
        }
        if self.test_invocations.contains_key(&id) {
            let tid = self.test_invocations[&id].test_id;
            let attached_test = match tid {
                Some(tid) => match self.tests.get(&tid) {
                    Some(test) => Some(test),
                    None => {
                        let inv = &self.test_invocations[&id];
                        bail!("Something has gone wrong, no test exists with ID '{}', it was referened by this test invocation: \n{:?}", id, inv);
                    }
                },
                None => None,
            };
            let inv = self.test_invocations.get_mut(&id).unwrap();
            inv.set_invocation_setup_ref(name, value, attached_test)?;
            return Ok(());
        }
        if self.tests.contains_key(&id) {
            let test = self.tests.get_mut(&id).unwrap();
            test.set_setup_ref(name, value, allow_missing)?;
            return Ok(());
        }
        if self.test_collection_items.contains_key(&id) {
            let item = self.test_collection_items.get_mut(&id).unwrap();
            item.set_setup_ref(name, value, allow_missing)?;
            return Ok(());
        }
        bail!(
            "Something has gone wrong, no test or invocation exists with ID '{}'",
            id
        )
    }

    /// Validate that no typed setupRef values or parameters are present when targeting a
    /// renderer that cannot consume them.
    pub fn validate_setup_refs_for_target(&self) -> Result<()> {
        if self.tester == SupportedTester::V93KSMT8 {
            return Ok(());
        }
        for inv in self.test_invocations.values() {
            if inv.has_setup_ref_usage() {
                bail!(
                    "SetupRef values on test invocation '{}' are only supported when rendering for V93KSMT8 (target '{}')",
                    inv.name,
                    self.tester
                );
            }
        }
        for test in self.tests.values() {
            if test.has_setup_ref_usage() {
                bail!(
                    "SetupRef values on test '{}' are only supported when rendering for V93KSMT8 (target '{}')",
                    test.name,
                    self.tester
                );
            }
        }
        for item in self.test_collection_items.values() {
            if item.has_setup_ref_usage() {
                bail!(
                    "SetupRef values on collection item '{}[{}]' are only supported when rendering for V93KSMT8 (target '{}')",
                    item.collection_name,
                    item.instance_id,
                    self.tester
                );
            }
        }
        Ok(())
    }

    pub fn add_test_collection_item(
        &mut self,
        parent_id: usize,
        item_id: usize,
        collection_name: &str,
        instance_id: &str,
        allow_missing: bool,
    ) -> Result<()> {
        if self.test_collection_items.contains_key(&item_id) {
            bail!(
                "Something has gone wrong, two collection items have been generated with the same internal ID '{}' in flow '{}'",
                item_id,
                &self.current_flow
            );
        }

        let item = if self.tests.contains_key(&parent_id) {
            let test = self.tests.get_mut(&parent_id).unwrap();
            let schema = test
                .definition
                .collection_defs
                .get(collection_name)
                .cloned();
            let meta = test
                .definition
                .collection_setup_ref_meta
                .get(collection_name)
                .cloned();
            let item = match schema {
                Some(schema) => TestCollectionItem::from_collection_with_meta(
                    item_id,
                    parent_id,
                    instance_id,
                    &schema,
                    meta.as_ref(),
                ),
                None if allow_missing => TestCollectionItem::unavailable(
                    item_id,
                    parent_id,
                    collection_name,
                    instance_id,
                ),
                None => {
                    bail!(
                        "Test '{}' does not have a collection named '{}'",
                        test.name,
                        collection_name
                    );
                }
            };
            test.collections
                .entry(item.collection_name.clone())
                .or_insert_with(Vec::new)
                .push(item_id);
            item
        } else if self.test_collection_items.contains_key(&parent_id) {
            let parent = self.test_collection_items.get_mut(&parent_id).unwrap();
            let schema = if parent.available {
                parent.collection_defs.get(collection_name).cloned()
            } else {
                None
            };
            let meta = if parent.available {
                parent
                    .collection_setup_ref_meta
                    .get(collection_name)
                    .cloned()
            } else {
                None
            };
            let item = match schema {
                Some(schema) => TestCollectionItem::from_collection_with_meta(
                    item_id,
                    parent_id,
                    instance_id,
                    &schema,
                    meta.as_ref(),
                ),
                None if allow_missing || !parent.available => TestCollectionItem::unavailable(
                    item_id,
                    parent_id,
                    collection_name,
                    instance_id,
                ),
                None => {
                    bail!(
                        "Collection item '{}[{}]' does not have a collection named '{}'",
                        parent.collection_name,
                        parent.instance_id,
                        collection_name
                    );
                }
            };
            parent
                .collections
                .entry(item.collection_name.clone())
                .or_insert_with(Vec::new)
                .push(item_id);
            item
        } else {
            bail!(
                "Something has gone wrong, no test or collection item exists with ID '{}'",
                parent_id
            );
        };

        self.test_collection_items.insert(item_id, item);
        Ok(())
    }
}
