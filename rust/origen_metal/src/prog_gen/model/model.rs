use super::template_loader::load_test_from_lib_with_load_path;
use super::{
    Flow, Limit, ParamValue, Pattern, PatternReferenceType, PatternType, ResourcesType, SubTest,
    Test, TestCollectionItem, Variable, VariableOperation, VariableType,
};
use crate::prog_gen::config::ConfigSnapshot;
use crate::prog_gen::model::test::TEST_NUMBER_ALIASES;
use crate::prog_gen::supported_testers::SupportedTester;
use crate::Result;
use indexmap::IndexMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
        let (revision, load_path) = crate::PROG_GEN_CONFIG.test_template_load_path_revision();
        let current_dir = std::env::current_dir().ok();
        self.add_test_from_template_with_load_path(
            id,
            name,
            tester,
            template_name,
            library_name,
            revision,
            &load_path,
            current_dir.as_deref(),
        )
    }

    pub(crate) fn add_test_from_template_with_config(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
        template_name: &str,
        library_name: Option<&str>,
        config: &ConfigSnapshot,
    ) -> Result<()> {
        self.add_test_from_template_with_load_path(
            id,
            name,
            tester,
            template_name,
            library_name,
            config.test_template_load_path_revision,
            &config.test_template_load_path,
            config.current_dir.as_deref(),
        )
    }

    fn add_test_from_template_with_load_path(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
        template_name: &str,
        library_name: Option<&str>,
        revision: usize,
        load_path: &[PathBuf],
        current_dir: Option<&Path>,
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
                let base_template = load_test_from_lib_with_load_path(
                    tester,
                    "_internal",
                    "test_instance",
                    revision,
                    load_path,
                    current_dir,
                )?;
                test.import_test_template(&base_template)?;
            }

            let test_template = load_test_from_lib_with_load_path(
                tester,
                library_name,
                template_name,
                revision,
                load_path,
                current_dir,
            )?;
            test.import_test_template(&test_template)?;
            self.templates
                .get_mut(library_name)
                .unwrap()
                .insert(template_name.to_owned(), test);
        }
        let mut test = self.templates[library_name][template_name].clone();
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
        let (revision, load_path) = crate::PROG_GEN_CONFIG.test_template_load_path_revision();
        let current_dir = std::env::current_dir().ok();
        self.add_test_invocation_with_load_path(
            id,
            name,
            tester,
            revision,
            &load_path,
            current_dir.as_deref(),
        )
    }

    pub(crate) fn add_test_invocation_with_config(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
        config: &ConfigSnapshot,
    ) -> Result<()> {
        self.add_test_invocation_with_load_path(
            id,
            name,
            tester,
            config.test_template_load_path_revision,
            &config.test_template_load_path,
            config.current_dir.as_deref(),
        )
    }

    fn add_test_invocation_with_load_path(
        &mut self,
        id: usize,
        name: String,
        tester: &SupportedTester,
        revision: usize,
        load_path: &[PathBuf],
        current_dir: Option<&Path>,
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
                    let test_template = load_test_from_lib_with_load_path(
                        tester,
                        "_internal",
                        template_name,
                        revision,
                        load_path,
                        current_dir,
                    )?;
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
        let inv = self.test_invocations.get_mut(&inv_id).unwrap();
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
                inv.set(name, value, true)?;
            } else {
                if let Some(tid) = inv.test_id {
                    if let Some(test) = self.tests.get_mut(&tid) {
                        test.set(name, value, true)?;
                    } else {
                        bail!("Something has gone wrong, no test exists with ID '{}', it was referened by this test invocation: \n{:?}", id, inv);
                    }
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
            let item = match schema {
                Some(schema) => {
                    TestCollectionItem::from_collection(item_id, parent_id, instance_id, &schema)
                }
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
            let item = match schema {
                Some(schema) => {
                    TestCollectionItem::from_collection(item_id, parent_id, instance_id, &schema)
                }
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

    /// Merges another single-flow model into `self`, remapping vector-backed indices
    /// (`sub_tests`, `patterns`, `variables`) so that merged flows remain self-consistent.
    pub(crate) fn merge(&mut self, other: Model) -> Result<()> {
        let sub_test_offset = self.sub_tests.len();
        let pattern_offset = self.patterns.len();
        let variable_offset = self.variables.len();

        self.sub_tests.extend(other.sub_tests);
        self.patterns.extend(other.patterns);
        self.variables.extend(other.variables);

        for (id, mut test) in other.tests {
            for st_id in &mut test.sub_tests {
                *st_id += sub_test_offset;
            }
            if self.tests.contains_key(&id) {
                bail!(
                    "Something has gone wrong, two tests have been generated with the same internal ID '{}'",
                    id
                );
            }
            self.tests.insert(id, test);
        }

        for (id, mut inv) in other.test_invocations {
            for st_id in &mut inv.sub_tests {
                *st_id += sub_test_offset;
            }
            if self.test_invocations.contains_key(&id) {
                bail!(
                    "Something has gone wrong, two test invocations have been generated with the same internal ID '{}'",
                    id
                );
            }
            self.test_invocations.insert(id, inv);
        }

        for (group, ids) in other.test_instance_groups {
            self.test_instance_groups
                .entry(group)
                .or_default()
                .extend(ids);
        }

        for (id, item) in other.test_collection_items {
            if self.test_collection_items.contains_key(&id) {
                bail!(
                    "Something has gone wrong, two collection items have been generated with the same internal ID '{}'",
                    id
                );
            }
            self.test_collection_items.insert(id, item);
        }

        for (name, mut flow) in other.flows {
            for pid in &mut flow.patterns {
                *pid += pattern_offset;
            }
            for vid in &mut flow.variables {
                *vid += variable_offset;
            }
            self.current_flow = name.clone();
            self.flows.insert(name, flow);
        }

        for (name, ids) in other.pattern_collections {
            self.pattern_collections
                .entry(name)
                .or_default()
                .extend(ids.into_iter().map(|id| id + pattern_offset));
        }

        for (name, ids) in other.variable_collections {
            self.variable_collections
                .entry(name)
                .or_default()
                .extend(ids.into_iter().map(|id| id + variable_offset));
        }

        self.custom_data.extend(other.custom_data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_remaps_pattern_variable_and_sub_test_indices() -> Result<()> {
        let mut m1 = Model::new(SupportedTester::V93KSMT8);
        m1.create_flow("f1")?;
        m1.tests
            .insert(1, Test::new("t1", 1, SupportedTester::V93KSMT8));
        m1.add_sub_test(1, "s1".to_string(), Some(10), None, None)?;
        m1.record_pattern_reference("p1".to_string(), None, None);
        m1.record_variable_reference("v1".to_string(), VariableType::Flag, VariableOperation::Set);

        let mut m2 = Model::new(SupportedTester::V93KSMT8);
        m2.create_flow("f2")?;
        m2.tests
            .insert(2, Test::new("t2", 2, SupportedTester::V93KSMT8));
        m2.add_sub_test(2, "s2".to_string(), Some(20), None, None)?;
        m2.record_pattern_reference("p2".to_string(), None, None);
        m2.record_variable_reference(
            "v2".to_string(),
            VariableType::Enable,
            VariableOperation::Reference,
        );

        m1.merge(m2)?;
        assert_eq!(m1.sub_tests.len(), 2);
        assert_eq!(m1.tests[&1].sub_tests, vec![0]);
        assert_eq!(m1.tests[&2].sub_tests, vec![1]);
        assert_eq!(
            m1.sub_tests[m1.tests[&2].sub_tests[0]].name.as_deref(),
            Some("s2")
        );
        assert_eq!(m1.flows["f1"].patterns, vec![0]);
        assert_eq!(m1.flows["f2"].patterns, vec![1]);
        assert_eq!(m1.patterns[m1.flows["f2"].patterns[0]].path, "p2");
        assert_eq!(m1.flows["f1"].variables, vec![0]);
        assert_eq!(m1.flows["f2"].variables, vec![1]);
        assert_eq!(m1.variables[m1.flows["f2"].variables[0]].name, "v2");
        assert_eq!(m1.pattern_collections["global"], vec![0, 1]);
        assert_eq!(m1.variable_collections["global"], vec![0, 1]);
        Ok(())
    }
}
