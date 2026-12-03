use super::template_loader::{TestTemplate, TestTemplateCollection, TestTemplateParameter};
use super::Model;
use super::{Constraint, Limit, ParamType, ParamValue, SetupRefListItem, SetupRefValue};
use crate::prog_gen::supported_testers::SupportedTester;
use crate::Result;
use indexmap::{IndexMap, IndexSet};
use serde::ser::SerializeStruct;
use std::str::FromStr;
use std::sync::Arc;

pub const TEST_NUMBER_ALIASES: [&str; 6] = [
    "testnumber",
    "test_number",
    "number",
    "testnum",
    "test_num",
    "tnum",
];

#[derive(Debug, Clone, Serialize)]
pub struct TestCollection {
    pub name: String,
    pub params: IndexMap<String, ParamType>,
    pub default_values: IndexMap<String, ParamValue>,
    pub aliases: IndexMap<String, String>,
    pub constraints: IndexMap<String, Vec<Constraint>>,
    pub collections: IndexMap<String, TestCollection>,
}

#[derive(Debug, Clone, Default)]
pub struct CollectionSetupRefMeta {
    pub(crate) setup_ref_params: IndexSet<String>,
    pub(crate) default_setup_refs: IndexMap<String, SetupRefValue>,
    pub(crate) collections: IndexMap<String, CollectionSetupRefMeta>,
}

impl CollectionSetupRefMeta {
    pub fn has_setup_ref_usage(&self) -> bool {
        !self.setup_ref_params.is_empty()
            || !self.default_setup_refs.is_empty()
            || self.collections.values().any(Self::has_setup_ref_usage)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TestCollectionItem {
    pub id: usize,
    pub parent_id: usize,
    pub collection_name: String,
    pub instance_id: String,
    pub available: bool,
    pub params: IndexMap<String, ParamType>,
    pub values: IndexMap<String, ParamValue>,
    pub default_values: IndexMap<String, ParamValue>,
    pub aliases: IndexMap<String, String>,
    pub constraints: IndexMap<String, Vec<Constraint>>,
    pub collection_defs: IndexMap<String, TestCollection>,
    pub collections: IndexMap<String, Vec<usize>>,
    #[serde(skip)]
    pub(crate) setup_ref_params: IndexSet<String>,
    #[serde(skip)]
    pub(crate) setup_refs: IndexMap<String, SetupRefValue>,
    #[serde(skip)]
    pub(crate) default_setup_refs: IndexMap<String, SetupRefValue>,
    #[serde(skip)]
    pub(crate) collection_setup_ref_meta: IndexMap<String, CollectionSetupRefMeta>,
    _private: (),
}

/// This is an abstract data object which is used to model test instances on Teradyne platforms
/// and both test methods and test suites on Advantest platforms.
/// A test template is modelled as a Test where indirect = true, which means that it will never be
/// rendered directly to a test program output file, however it can be referenced as a parent by
/// direct tests which are to be rendered.
/// Child tests can add additional prameters/aliases/defaults and/or inherit or override those from
/// parent tests.
///
/// The parameters, defaults, aliases, constraints and collection definitions are a
/// `TestDefinition`, which the tests made from one template share (a program can have tens of
/// thousands of them), see `definition_mut()`.
#[derive(Debug, Clone)]
pub struct Test {
    pub id: usize,
    pub name: String,
    pub tname: Option<String>, // Secondary test name, if applicable
    pub indirect: bool,
    /// The parameters, defaults, aliases, constraints and collection definitions, shared with the
    /// other tests made from the same template
    pub definition: Arc<TestDefinition>,
    pub values: IndexMap<String, ParamValue>,
    /// The parameters which are rendered even when their values are their defaults, which are
    /// otherwise left out unless all defaults are rendered, see render_default(). It only
    /// affects rendering and is not serialized.
    pub render_defaults: IndexSet<String>,
    pub(crate) setup_refs: IndexMap<String, SetupRefValue>,
    pub collections: IndexMap<String, Vec<usize>>,
    pub tester: SupportedTester,
    pub class_name: Option<String>,
    /// The template library this test method was loaded from.
    pub template_library: Option<String>,
    /// The template name within `template_library`.
    pub template_name: Option<String>,
    /// References an invocation and vice versa
    pub test_id: Option<usize>,
    pub sub_tests: Vec<usize>,
    pub number: Option<usize>,
    /// Tests can directly have a single set of limits, tests with multiple limits are modeled as sub-tests
    pub lo_limit: Option<Limit>,
    pub hi_limit: Option<Limit>,
    // Should remain private, this is to ensure there is no direct construction of test objects
    _private: (),
}

/// The part of a `Test` that comes from its template
#[derive(Debug, Clone, Default, Serialize)]
pub struct TestDefinition {
    /// Defines the names of parameters and their types. Child class can override the type of a parameter
    /// inherited from a parent by adding a parameter of the same name to their params map. Then can also
    /// add additional parameters via the same mechanism. It is not possible to delete a parameter inherited
    /// from a parent Test.
    pub params: IndexMap<String, ParamType>,
    pub default_values: IndexMap<String, ParamValue>,
    pub aliases: IndexMap<String, String>,
    pub constraints: IndexMap<String, Vec<Constraint>>,
    pub collection_defs: IndexMap<String, TestCollection>,
    #[serde(skip)]
    pub(crate) setup_ref_params: IndexSet<String>,
    #[serde(skip)]
    pub(crate) default_setup_refs: IndexMap<String, SetupRefValue>,
    #[serde(skip)]
    pub(crate) collection_setup_ref_meta: IndexMap<String, CollectionSetupRefMeta>,
}

impl serde::Serialize for Test {
    /// The fields of a test, in the order they had before the definition was shared
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let mut s = serializer.serialize_struct("Test", 21)?;
        s.serialize_field("id", &self.id)?;
        s.serialize_field("name", &self.name)?;
        s.serialize_field("tname", &self.tname)?;
        s.serialize_field("indirect", &self.indirect)?;
        s.serialize_field("params", &self.definition.params)?;
        s.serialize_field("values", &self.values)?;
        s.serialize_field("default_values", &self.definition.default_values)?;
        s.serialize_field("aliases", &self.definition.aliases)?;
        s.serialize_field("constraints", &self.definition.constraints)?;
        s.serialize_field("collection_defs", &self.definition.collection_defs)?;
        s.serialize_field("collections", &self.collections)?;
        s.serialize_field("tester", &self.tester)?;
        s.serialize_field("class_name", &self.class_name)?;
        s.serialize_field("template_library", &self.template_library)?;
        s.serialize_field("template_name", &self.template_name)?;
        s.serialize_field("test_id", &self.test_id)?;
        s.serialize_field("sub_tests", &self.sub_tests)?;
        s.serialize_field("number", &self.number)?;
        s.serialize_field("lo_limit", &self.lo_limit)?;
        s.serialize_field("hi_limit", &self.hi_limit)?;
        s.serialize_field("_private", &self._private)?;
        s.end()
    }
}

pub struct SortedParams<'a> {
    test: &'a Test,
    sorted_keys: Vec<&'a String>,
}

impl<'a> SortedParams<'a> {
    fn new(test: &'a Test) -> Self {
        let mut keys: Vec<&String> = test.definition.params.keys().collect();
        keys.sort();
        keys.reverse();
        SortedParams {
            test: test,
            sorted_keys: keys,
        }
    }
}

impl<'a> Iterator for SortedParams<'a> {
    type Item = (&'a str, &'a ParamType, Option<&'a ParamValue>);

    // Here, we define the sequence using `.curr` and `.next`.
    // The return type is `Option<T>`:
    //     * When the `Iterator` is finished, `None` is returned.
    //     * Otherwise, the next value is wrapped in `Some` and returned.
    fn next(&mut self) -> Option<(&'a str, &'a ParamType, Option<&'a ParamValue>)> {
        if let Some(k) = self.sorted_keys.pop() {
            Some((
                k,
                self.test.definition.params.get(k).unwrap(),
                self.test.get(k).unwrap(),
            ))
        } else {
            None
        }
    }
}

impl TestCollection {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            params: IndexMap::new(),
            default_values: IndexMap::new(),
            aliases: IndexMap::new(),
            constraints: IndexMap::new(),
            collections: IndexMap::new(),
        }
    }

    pub fn import_test_template(
        &mut self,
        template: &TestTemplateCollection,
        owner_name: &str,
    ) -> Result<()> {
        let mut candidate = self.clone();
        let meta = candidate.import_test_template_with_meta(template, owner_name)?;
        if meta.has_setup_ref_usage() {
            bail!(
                "Collection '{}' in '{}' uses SetupRef parameters or defaults that cannot be represented by TestCollection::import_test_template; use TestCollection::import_test_template_with_meta and TestCollectionItem::from_collection_with_meta instead",
                self.name,
                owner_name
            );
        }
        *self = candidate;
        Ok(())
    }

    pub fn import_test_template_with_meta(
        &mut self,
        template: &TestTemplateCollection,
        owner_name: &str,
    ) -> Result<CollectionSetupRefMeta> {
        let mut meta = CollectionSetupRefMeta::default();
        if let Some(params) = &template.parameters {
            let mut values = IndexMap::new();
            let mut setup_refs = IndexMap::new();
            for (name, param) in params {
                import_template_parameter(
                    name,
                    param,
                    owner_name,
                    &mut self.params,
                    &mut values,
                    &mut self.default_values,
                    &mut meta.setup_ref_params,
                    &mut setup_refs,
                    &mut meta.default_setup_refs,
                    &mut self.aliases,
                    &mut self.constraints,
                )?;
            }
        }
        if let Some(collections) = &template.collections {
            for (name, collection) in collections {
                let mut c = TestCollection::new(name);
                let child_meta = c.import_test_template_with_meta(collection, owner_name)?;
                self.collections.insert(name.to_owned(), c);
                if child_meta.has_setup_ref_usage() {
                    meta.collections.insert(name.to_owned(), child_meta);
                } else {
                    meta.collections.shift_remove(name);
                }
            }
        }
        Ok(meta)
    }
}

impl TestCollectionItem {
    pub fn from_collection(
        id: usize,
        parent_id: usize,
        instance_id: &str,
        collection: &TestCollection,
    ) -> Self {
        Self::from_collection_with_meta(id, parent_id, instance_id, collection, None)
    }

    pub fn from_collection_with_meta(
        id: usize,
        parent_id: usize,
        instance_id: &str,
        collection: &TestCollection,
        meta: Option<&CollectionSetupRefMeta>,
    ) -> Self {
        let setup_ref_params = meta.map(|m| m.setup_ref_params.clone()).unwrap_or_default();
        let default_setup_refs = meta
            .map(|m| m.default_setup_refs.clone())
            .unwrap_or_default();
        let collection_setup_ref_meta = meta.map(|m| m.collections.clone()).unwrap_or_default();
        Self {
            id,
            parent_id,
            collection_name: collection.name.clone(),
            instance_id: instance_id.to_string(),
            available: true,
            params: collection.params.clone(),
            values: collection.default_values.clone(),
            default_values: collection.default_values.clone(),
            aliases: collection.aliases.clone(),
            constraints: collection.constraints.clone(),
            collection_defs: collection.collections.clone(),
            collections: IndexMap::new(),
            setup_ref_params,
            setup_refs: default_setup_refs.clone(),
            default_setup_refs,
            collection_setup_ref_meta,
            _private: (),
        }
    }

    pub fn unavailable(
        id: usize,
        parent_id: usize,
        collection_name: &str,
        instance_id: &str,
    ) -> Self {
        Self {
            id,
            parent_id,
            collection_name: collection_name.to_string(),
            instance_id: instance_id.to_string(),
            available: false,
            params: IndexMap::new(),
            values: IndexMap::new(),
            default_values: IndexMap::new(),
            aliases: IndexMap::new(),
            constraints: IndexMap::new(),
            collection_defs: IndexMap::new(),
            collections: IndexMap::new(),
            setup_ref_params: IndexSet::new(),
            setup_refs: IndexMap::new(),
            default_setup_refs: IndexMap::new(),
            collection_setup_ref_meta: IndexMap::new(),
            _private: (),
        }
    }

    pub fn setup_refs(&self) -> &IndexMap<String, SetupRefValue> {
        &self.setup_refs
    }

    pub(crate) fn has_setup_ref_usage(&self) -> bool {
        !self.setup_refs.is_empty()
            || !self.setup_ref_params.is_empty()
            || !self.default_setup_refs.is_empty()
            || self
                .collection_setup_ref_meta
                .values()
                .any(CollectionSetupRefMeta::has_setup_ref_usage)
    }

    pub fn get_setup_ref(&self, param_name_or_alias: &str) -> Result<Option<&SetupRefValue>> {
        if !self.has_param(param_name_or_alias) {
            if let Some(value) = self.setup_refs.get(param_name_or_alias) {
                return Ok(Some(value));
            }
        }
        let param_name = self.to_param_name(param_name_or_alias)?;
        Ok(self.setup_refs.get(param_name))
    }

    pub fn set_setup_ref(
        &mut self,
        param_name_or_alias: &str,
        value: SetupRefValue,
        _allow_missing: bool,
    ) -> Result<()> {
        if !self.available {
            return Ok(());
        }
        if !self.has_param(param_name_or_alias) {
            self.add_group_param(param_name_or_alias);
        }
        if !self.has_param(param_name_or_alias) {
            validate_setup_ref_attr(param_name_or_alias)?;
            let value = validate_untyped_setup_ref_value(value)?;
            self.values.shift_remove(param_name_or_alias);
            self.setup_refs
                .insert(param_name_or_alias.to_owned(), value);
            return Ok(());
        }
        let param_name = self.to_param_name(param_name_or_alias)?.to_owned();
        let kind = self.get_type(&param_name)?.clone();
        let is_setup_ref_param = self.setup_ref_params.contains(&param_name);
        let owner_desc = format!(
            "collection item '{}[{}]'",
            self.collection_name, self.instance_id
        );
        let coerced = validate_setup_ref_value_for_param(
            &param_name,
            param_name_or_alias,
            &kind,
            is_setup_ref_param,
            self.constraints.get(&param_name),
            value,
            &owner_desc,
        )?;
        self.values.shift_remove(&param_name);
        self.setup_refs.insert(param_name, coerced);
        Ok(())
    }

    pub fn set(
        &mut self,
        param_name_or_alias: &str,
        value: Option<ParamValue>,
        allow_missing: bool,
    ) -> Result<()> {
        if !self.available {
            return Ok(());
        }
        if !self.has_param(param_name_or_alias) {
            self.add_group_param(param_name_or_alias);
        }
        if !self.has_param(param_name_or_alias) {
            if value.is_none() && self.setup_refs.shift_remove(param_name_or_alias).is_some() {
                return Ok(());
            }
            if allow_missing {
                return Ok(());
            }
        }
        let param_name = { self.to_param_name(param_name_or_alias)?.to_owned() };
        if self.setup_ref_params.contains(&param_name) {
            return match value {
                Some(ParamValue::String(s)) => {
                    let sr = SetupRefValue::setup_ref(s)?;
                    self.set_setup_ref(&param_name, sr, allow_missing)
                }
                Some(other) => bail!(
                    "The type of the given value for '{}' in collection item '{}[{}]' does not match the required type: expected SetupRef, given {:?}",
                    param_name,
                    self.collection_name,
                    self.instance_id,
                    other
                ),
                None => {
                    self.values.shift_remove(&param_name);
                    self.setup_refs.shift_remove(&param_name);
                    Ok(())
                }
            };
        }
        let kind = self.get_type(&param_name)?;
        if let Some(value) = value {
            let value = coerce_param_value(kind, value)?;
            if value.is_type(kind) || kind == &ParamType::Any {
                if let Some(constraints) = self.constraints.get(&param_name) {
                    for constraint in constraints {
                        if let Err(e) = constraint.is_satisfied(&value) {
                            bail!(
                                "Illegal value applied to attribute '{}' of collection item '{}[{}]': {}",
                                param_name_or_alias,
                                self.collection_name,
                                self.instance_id,
                                e
                            );
                        }
                    }
                }
                self.values.insert(param_name.clone(), value);
                self.setup_refs.shift_remove(&param_name);
                Ok(())
            } else {
                bail!(
                    "The type of the given value for '{}' in collection item '{}[{}]' does not match the required type: expected {:?}, given {:?}",
                    param_name,
                    self.collection_name,
                    self.instance_id,
                    kind,
                    value
                )
            }
        } else {
            self.values.shift_remove(&param_name);
            self.setup_refs.shift_remove(&param_name);
            Ok(())
        }
    }

    pub fn has_param(&self, param_name: &str) -> bool {
        self.params.contains_key(param_name) || {
            let n = clean(param_name);
            self.aliases.contains_key(&n)
        }
    }

    /// Makes a field of a parameter group, a nested collection which is written as
    /// `<group>.<field> = <value>;` lines in this item rather than as indexed items, e.g. a
    /// SpecShmoo axis's `softsetSearch.expression`, a parameter of this item named
    /// `<group>.<field>`, with the field's type, default and constraints. Returns false when
    /// the name is not `<group>.<field>` of a nested collection of this item.
    fn add_group_param(&mut self, name: &str) -> bool {
        let (group, field) = match name.split_once('.') {
            Some(parts) => parts,
            None => return false,
        };
        let definition = match self.collection_defs.get(group) {
            Some(definition) => definition,
            None => return false,
        };
        let field = if definition.params.contains_key(field) {
            field.to_string()
        } else {
            match definition.aliases.get(&clean(field)) {
                Some(field) => field.to_string(),
                None => return false,
            }
        };
        let param_name = format!("{}.{}", group, field);
        let kind = definition.params[&field].clone();
        let default = definition.default_values.get(&field).cloned();
        let constraints = definition.constraints.get(&field).cloned();
        let group_meta = self.collection_setup_ref_meta.get(group);
        let is_setup_ref = group_meta.is_some_and(|m| m.setup_ref_params.contains(&field));
        let default_setup_ref = group_meta.and_then(|m| m.default_setup_refs.get(&field).cloned());
        self.params.insert(param_name.clone(), kind);
        // Like other defaults, a value equal to it is not written, but no value is written
        // for a field which is not set
        if let Some(default) = default {
            self.default_values.insert(param_name.clone(), default);
        }
        if is_setup_ref {
            self.setup_ref_params.insert(param_name.clone());
        }
        if let Some(default_setup_ref) = default_setup_ref {
            self.default_setup_refs
                .insert(param_name.clone(), default_setup_ref);
        }
        if let Some(constraints) = constraints {
            self.constraints.insert(param_name.clone(), constraints);
        }
        if param_name != name {
            self.aliases.insert(clean(name), param_name);
        }
        true
    }

    pub fn get_type(&self, param_name_or_alias: &str) -> Result<&ParamType> {
        let param_name = self.to_param_name(param_name_or_alias)?;
        Ok(&self.params[param_name])
    }

    pub fn to_param_name<'a>(&'a self, name: &'a str) -> Result<&'a str> {
        if self.params.contains_key(name) {
            Ok(name)
        } else {
            let n = clean(name);
            if self.aliases.contains_key(&n) {
                Ok(&self.aliases[&n])
            } else {
                let available_attributes = self.params.keys().collect::<Vec<&String>>();
                let mut msg = format!(
                    "Collection item '{}[{}]' does not have an attribute named '{}'",
                    self.collection_name, self.instance_id, name
                );
                msg += "\nThe available attributes are:";
                for attr in available_attributes {
                    let attr_type: &ParamType = &self.params[attr];
                    msg += &format!("\n  - {} ({})", attr, attr_type);
                }
                bail!(&msg);
            }
        }
    }
}

impl Test {
    pub fn new(name: &str, id: usize, tester: SupportedTester) -> Test {
        let mut t = Test {
            id: id,
            name: name.to_string(),
            tname: None,
            indirect: false,
            definition: Arc::new(TestDefinition::default()),
            values: IndexMap::new(),
            render_defaults: IndexSet::new(),
            setup_refs: IndexMap::new(),
            collections: IndexMap::new(),
            tester: tester,
            class_name: None,
            template_library: None,
            template_name: None,
            // If the test is modelling an invocation then this will reflect the ID of the
            // test being invoked
            test_id: None,
            sub_tests: vec![],
            number: None,
            lo_limit: None,
            hi_limit: None,
            _private: (),
        };
        let clean_name = clean(name);
        if clean_name != name {
            t.definition_mut()
                .aliases
                .insert(clean_name, name.to_owned());
        }
        t
    }

    /// The test's definition, to change it: it is copied first if other tests share it
    pub fn definition_mut(&mut self) -> &mut TestDefinition {
        Arc::make_mut(&mut self.definition)
    }

    pub fn sorted_params(&self) -> SortedParams<'_> {
        SortedParams::new(&self)
    }

    pub fn setup_refs(&self) -> &IndexMap<String, SetupRefValue> {
        &self.setup_refs
    }

    pub(crate) fn has_setup_ref_usage(&self) -> bool {
        !self.setup_refs.is_empty()
            || !self.definition.setup_ref_params.is_empty()
            || !self.definition.default_setup_refs.is_empty()
            || self
                .definition
                .collection_setup_ref_meta
                .values()
                .any(CollectionSetupRefMeta::has_setup_ref_usage)
    }

    /// Applies the values read from a test template file (e.g. JSON) to the current test object
    pub fn import_test_template(&mut self, test_template: &TestTemplate) -> Result<()> {
        self.class_name = test_template.class_name.to_owned();
        if let Some(params) = &test_template.parameters {
            let definition: &mut TestDefinition = Arc::make_mut(&mut self.definition);
            for (name, param) in params {
                import_template_parameter(
                    name,
                    param,
                    &self.name,
                    &mut definition.params,
                    &mut self.values,
                    &mut definition.default_values,
                    &mut definition.setup_ref_params,
                    &mut self.setup_refs,
                    &mut definition.default_setup_refs,
                    &mut definition.aliases,
                    &mut definition.constraints,
                )?;
            }
        }
        if let Some(collections) = &test_template.collections {
            for (name, collection) in collections {
                let mut c = TestCollection::new(name);
                let child_meta = c.import_test_template_with_meta(collection, &self.name)?;
                let definition = self.definition_mut();
                definition.collection_defs.insert(name.to_owned(), c);
                if child_meta.has_setup_ref_usage() {
                    definition
                        .collection_setup_ref_meta
                        .insert(name.to_owned(), child_meta);
                } else {
                    definition.collection_setup_ref_meta.shift_remove(name);
                }
            }
        }
        if let Some(params) = &test_template.parameter_list {
            for (name, type_str) in params {
                let (t, is_setup_ref) = if is_setup_ref_type_name(type_str) {
                    (ParamType::String, true)
                } else {
                    match ParamType::from_str(&type_str) {
                        Err(msg) => {
                            bail!(
                                "{} (for parameter '{}' in test template '{}')",
                                msg,
                                name,
                                &self.name
                            )
                        }
                        Ok(t) => (t, false),
                    }
                };
                let definition: &mut TestDefinition = self.definition_mut();
                definition.params.insert(name.to_string(), t);
                if is_setup_ref {
                    definition.setup_ref_params.insert(name.to_string());
                } else {
                    definition.setup_ref_params.shift_remove(name);
                    definition.default_setup_refs.shift_remove(name);
                }
                let clean_name = clean(name);
                if &clean_name != name {
                    definition.aliases.insert(clean_name, name.to_owned());
                }
                if !is_setup_ref {
                    self.setup_refs.shift_remove(name);
                }
            }
        }
        if let Some(aliases) = &test_template.aliases {
            for (new, old) in aliases {
                if self.definition.params.contains_key(old) {
                    self.definition_mut()
                        .aliases
                        .insert(clean(new), old.to_owned());
                } else {
                    bail!("Invalid alias: test template '{}' has no parameter '{}' (being aliased to '{}')", &self.name, old, new);
                }
            }
        }
        if let Some(values) = &test_template.values {
            for (name, value) in values {
                let param_name = { self.to_param_name(name)?.to_owned() };
                if self.definition.setup_ref_params.contains(&param_name) {
                    let sr = import_setup_ref_value(name, &self.name, value)?;
                    self.values.shift_remove(&param_name);
                    self.setup_refs.insert(param_name, sr);
                } else {
                    let v = import_value(self.get_type(&param_name)?, name, &self.name, value)?;
                    self.setup_refs.shift_remove(&param_name);
                    self.values.insert(param_name, v);
                }
            }
        }
        if let Some(accepted_values) = &test_template.accepted_values {
            for (name, accepted_values) in accepted_values {
                let param_name = { self.to_param_name(name)?.to_owned() };
                let mut values: Vec<ParamValue> = vec![];
                if self.definition.setup_ref_params.contains(&param_name) {
                    for value in accepted_values {
                        let sr = import_setup_ref_string(name, &self.name, value)?;
                        values.push(ParamValue::String(sr));
                    }
                } else {
                    for value in accepted_values {
                        values.push(import_value(
                            self.get_type(&param_name)?,
                            name,
                            &self.name,
                            value,
                        )?);
                    }
                }
                self.definition_mut()
                    .constraints
                    .insert(param_name, vec![Constraint::In(values)]);
            }
        }
        Ok(())
    }

    /// Set the value of the given parameter to the given value, returns an error if the
    /// parameter is not found (unless allow_missing = true), if its type does match the type of the
    /// given value or if any constraints placed on the possible values is violated.
    /// Supplying None for the value will cause any existing value assignment for the given parameter
    /// to be removed.
    pub fn set(
        &mut self,
        param_name_or_alias: &str,
        value: Option<ParamValue>,
        allow_mising: bool,
    ) -> Result<()> {
        if !self.has_param(param_name_or_alias) {
            if value.is_none() && self.setup_refs.shift_remove(param_name_or_alias).is_some() {
                return Ok(());
            }
            if allow_mising {
                return Ok(());
            }
        }
        let param_name = { self.to_param_name(param_name_or_alias)?.to_owned() };
        if self.definition.setup_ref_params.contains(&param_name) {
            return match value {
                Some(ParamValue::String(s)) => {
                    let sr = SetupRefValue::setup_ref(s)?;
                    self.set_setup_ref(&param_name, sr, allow_mising)
                }
                Some(other) => bail!(
                    "The type of the given value for '{}' in test '{}' does not match the required type: expected SetupRef, given {:?}",
                    param_name,
                    &self.name,
                    other
                ),
                None => {
                    self.values.shift_remove(&param_name);
                    self.setup_refs.shift_remove(&param_name);
                    Ok(())
                }
            };
        }
        let kind = self.get_type(&param_name)?;
        if let Some(value) = value {
            let value = coerce_param_value(kind, value)?;
            if value.is_type(kind) || kind == &ParamType::Any {
                if let Some(constraints) = self.definition.constraints.get(&param_name) {
                    for constraint in constraints {
                        if let Err(e) = constraint.is_satisfied(&value) {
                            bail!(
                                "Illegal value applied to attribute '{}' of test '{}': {}",
                                param_name_or_alias,
                                &self.name,
                                e
                            );
                        }
                    }
                }
                self.values.insert(param_name.clone(), value);
                self.setup_refs.shift_remove(&param_name);
                Ok(())
            } else {
                bail!("The type of the given value for '{}' in test '{}' does not match the required type: expected {:?}, given {:?}", param_name, &self.name, kind, value)
            }
        } else {
            self.values.shift_remove(&param_name);
            self.setup_refs.shift_remove(&param_name);
            Ok(())
        }
    }

    /// Get the value of the given attribute
    pub fn get(&self, param_name_or_alias: &str) -> Result<Option<&ParamValue>> {
        let param_name = self.to_param_name(param_name_or_alias)?;
        Ok(self.values.get(param_name))
    }

    /// Get a typed setupRef value assigned to the given attribute (or alias).
    pub fn get_setup_ref(&self, param_name_or_alias: &str) -> Result<Option<&SetupRefValue>> {
        if !self.has_param(param_name_or_alias) {
            if let Some(value) = self.setup_refs.get(param_name_or_alias) {
                return Ok(Some(value));
            }
        }
        let param_name = self.to_param_name(param_name_or_alias)?;
        Ok(self.setup_refs.get(param_name))
    }

    /// Assign a typed setupRef value (or list containing setupRefs) on a test method.
    pub fn set_setup_ref(
        &mut self,
        param_name_or_alias: &str,
        value: SetupRefValue,
        _allow_missing: bool,
    ) -> Result<()> {
        if !self.has_param(param_name_or_alias) {
            validate_setup_ref_attr(param_name_or_alias)?;
            let value = validate_untyped_setup_ref_value(value)?;
            self.values.shift_remove(param_name_or_alias);
            self.setup_refs
                .insert(param_name_or_alias.to_owned(), value);
            return Ok(());
        }
        let param_name = self.to_param_name(param_name_or_alias)?.to_owned();
        let kind = self.get_type(&param_name)?.clone();
        let is_setup_ref_param = self.definition.setup_ref_params.contains(&param_name);
        let owner_desc = format!("test '{}'", &self.name);
        let coerced = validate_setup_ref_value_for_param(
            &param_name,
            param_name_or_alias,
            &kind,
            is_setup_ref_param,
            self.definition.constraints.get(&param_name),
            value,
            &owner_desc,
        )?;
        self.values.shift_remove(&param_name);
        self.setup_refs.insert(param_name, coerced);
        Ok(())
    }

    /// Assign a first-class setupRef(...) attribute on a test invocation (e.g. SMT8 test suite).
    /// Exact parameter keys in the invocation template are type-checked normally (rejecting
    /// non-string/reference fields such as `bypass` and the suite's own `name`), while arbitrary
    /// attribute names (including dotted names like `measurement.operatingSequence` or
    /// `custom.nested.ref`) are stored verbatim without template alias rewriting.
    /// If an attached test method defines a matching parameter, the value is also validated
    /// against that parameter's declared type and constraints while keeping suite-local precedence.
    pub(crate) fn set_invocation_setup_ref(
        &mut self,
        name: &str,
        value: SetupRefValue,
        attached_test: Option<&Test>,
    ) -> Result<()> {
        if name.eq_ignore_ascii_case("name") || name.eq_ignore_ascii_case("tname") {
            bail!(
                "Cannot assign a setupRef value to test suite attribute '{}'",
                name
            );
        }
        if TEST_NUMBER_ALIASES.contains(&name.to_lowercase().as_str()) {
            bail!(
                "Cannot assign a setupRef value to test number attribute '{}'",
                name
            );
        }
        if self.definition.params.contains_key(name) {
            let kind = self.get_type(name)?.clone();
            let is_setup_ref_param = self.definition.setup_ref_params.contains(name);
            let owner_desc = format!("test '{}'", &self.name);
            let coerced = validate_setup_ref_value_for_param(
                name,
                name,
                &kind,
                is_setup_ref_param,
                self.definition.constraints.get(name),
                value,
                &owner_desc,
            )?;
            self.values.shift_remove(name);
            self.setup_refs.shift_remove(name);
            self.setup_refs.insert(name.to_owned(), coerced);
            Ok(())
        } else {
            validate_setup_ref_attr(name)?;
            let (key, coerced) = if let Some(test) = attached_test {
                let coerced = test.validate_override_setup_ref(name, value)?;
                let key = if test.has_param(name) {
                    test.to_param_name(name)?.to_owned()
                } else {
                    name.to_owned()
                };
                (key, coerced)
            } else {
                (name.to_owned(), validate_untyped_setup_ref_value(value)?)
            };
            self.setup_refs.shift_remove(&key);
            self.setup_refs.insert(key, coerced);
            Ok(())
        }
    }

    /// Validate a suite-level setupRef override against this test method's parameter schema
    /// if a matching parameter exists.
    pub(crate) fn validate_override_setup_ref(
        &self,
        name: &str,
        value: SetupRefValue,
    ) -> Result<SetupRefValue> {
        if self.has_param(name) {
            let param_name = self.to_param_name(name)?.to_owned();
            let kind = self.get_type(&param_name)?.clone();
            let is_setup_ref_param = self.definition.setup_ref_params.contains(&param_name);
            let owner_desc = format!("test '{}'", &self.name);
            validate_setup_ref_value_for_param(
                &param_name,
                name,
                &kind,
                is_setup_ref_param,
                self.definition.constraints.get(&param_name),
                value,
                &owner_desc,
            )
        } else {
            validate_untyped_setup_ref_value(value)
        }
    }

    /// Re-validate any non-invocation setupRef overrides already set on this invocation
    /// against a test method's parameter schema, returning the coerced entries without
    /// mutating either object so callers can fail atomically before linking.
    pub(crate) fn prepare_invocation_setup_refs_for_test(
        &self,
        test: &Test,
    ) -> Result<IndexMap<String, SetupRefValue>> {
        let mut updated: IndexMap<String, SetupRefValue> = IndexMap::new();
        for (name, value) in &self.setup_refs {
            if self.definition.params.contains_key(name) {
                updated.shift_remove(name);
                updated.insert(name.clone(), value.clone());
            } else {
                let coerced = test.validate_override_setup_ref(name, value.clone())?;
                let key = if test.has_param(name) {
                    test.to_param_name(name)?.to_owned()
                } else {
                    name.clone()
                };
                updated.shift_remove(&key);
                updated.insert(key, coerced);
            }
        }
        Ok(updated)
    }

    /// Returns the type of the given parameter name (or alias), returns an error if the
    /// parameter is not found
    pub fn get_type(&self, param_name_or_alias: &str) -> Result<&ParamType> {
        let param_name = self.to_param_name(param_name_or_alias)?;
        Ok(&self.definition.params[param_name])
    }

    pub fn add_param(
        &mut self,
        name: &str,
        kind: ParamType,
        default_value: Option<ParamValue>,
        aliases: Option<Vec<&str>>,
        constraints: Option<Vec<Constraint>>,
    ) -> Result<()> {
        self.definition_mut().params.insert(name.to_string(), kind);
        if let Some(x) = default_value {
            self.values.insert(name.to_string(), x);
        }
        if let Some(aliases) = aliases {
            for alias in aliases {
                self.definition_mut()
                    .aliases
                    .insert(clean(name), alias.to_string());
            }
        }
        if let Some(x) = constraints {
            self.definition_mut()
                .constraints
                .insert(name.to_string(), x);
        }
        Ok(())
    }

    /// Define a simple alias for an existing parameter, returns an error if the
    /// parameter is not found
    pub fn add_alias(&mut self, alias: &str, param_name: &str) -> Result<()> {
        if self.has_param(param_name) {
            self.definition_mut()
                .aliases
                .insert(clean(alias), param_name.to_string());
            Ok(())
        } else {
            bail!(
                "Test '{}' has no parameter named '{}'",
                &self.name,
                param_name
            )
        }
    }

    /// Returns true if the test has the given parameter name or alias
    pub fn has_param(&self, param_name: &str) -> bool {
        self.definition.params.contains_key(param_name) || {
            let n = clean(param_name);
            self.definition.aliases.contains_key(&n)
        }
    }

    /// Renders the given parameter (or alias) even when its value is its default, see
    /// render_defaults
    pub fn render_default(&mut self, param_name_or_alias: &str) -> Result<()> {
        let param_name = self.to_param_name(param_name_or_alias)?.to_owned();
        self.render_defaults.insert(param_name);
        Ok(())
    }

    /// Returns true if the given parameter is rendered even when its value is its default, see
    /// render_defaults
    pub fn renders_default(&self, param_name: &str) -> bool {
        self.render_defaults.contains(param_name)
    }

    /// Resolves the given param or alias name to a param name
    pub fn to_param_name<'a>(&'a self, name: &'a str) -> Result<&'a str> {
        if self.definition.params.contains_key(name) {
            Ok(name)
        } else {
            let n = clean(name);
            if self.definition.aliases.contains_key(&n) {
                Ok(&self.definition.aliases[&n])
            } else {
                let available_attributes = self.definition.params.keys().collect::<Vec<&String>>();
                let mut msg = format!(
                    "Test '{}' does not have an attribute named '{}'",
                    self.name, name
                );
                msg += "\nThe available attributes are:";
                for attr in available_attributes {
                    let attr_type: &ParamType = &self.definition.params[attr];
                    msg += &format!("\n  - {} ({})", attr, attr_type);
                }
                bail!(&msg);
            }
        }
    }

    /// Returns the invocation for the test if there is one
    pub fn invocation<'a>(&self, model: &'a Model) -> Option<&'a Test> {
        if let Some(inv_id) = self.test_id {
            return model.test_invocations.get(&inv_id);
        }
        None
    }

    /// Returns a mutable reference to invocation for the test if there is one
    pub fn invocation_mut<'a>(&self, model: &'a mut Model) -> Option<&'a mut Test> {
        if let Some(inv_id) = self.test_id {
            return model.test_invocations.get_mut(&inv_id);
        }
        None
    }

    /// Returns the test for the invocation if there is one
    pub fn test<'a>(&self, model: &'a Model) -> Option<&'a Test> {
        if let Some(test_id) = self.test_id {
            return model.tests.get(&test_id);
        }
        None
    }

    /// Returns a mutable reference to the test for the invocation if there is one
    pub fn test_mut<'a>(&self, model: &'a mut Model) -> Option<&'a mut Test> {
        if let Some(test_id) = self.test_id {
            return model.tests.get_mut(&test_id);
        }
        None
    }
}

fn import_template_parameter(
    name: &str,
    param: &TestTemplateParameter,
    owner_name: &str,
    params: &mut IndexMap<String, ParamType>,
    values: &mut IndexMap<String, ParamValue>,
    default_values: &mut IndexMap<String, ParamValue>,
    setup_ref_params: &mut IndexSet<String>,
    setup_refs: &mut IndexMap<String, SetupRefValue>,
    default_setup_refs: &mut IndexMap<String, SetupRefValue>,
    aliases: &mut IndexMap<String, String>,
    constraints: &mut IndexMap<String, Vec<Constraint>>,
) -> Result<()> {
    let (kind, is_setup_ref) = match &param.kind {
        Some(k) if is_setup_ref_type_name(k) => (ParamType::String, true),
        Some(k) => match ParamType::from_str(k) {
            Err(msg) => {
                bail!(
                    "{} (for parameter '{}' in test template '{}')",
                    msg,
                    name,
                    owner_name
                )
            }
            Ok(t) => (t, false),
        },
        None => (ParamType::String, false),
    };
    params.insert(name.to_owned(), kind.clone());
    if is_setup_ref {
        setup_ref_params.insert(name.to_owned());
        values.shift_remove(name);
        default_values.shift_remove(name);
    } else {
        setup_ref_params.shift_remove(name);
        setup_refs.shift_remove(name);
        default_setup_refs.shift_remove(name);
    }
    let clean_name = clean(name);
    if &clean_name != name {
        aliases.insert(clean_name, name.to_owned());
    }
    if let Some(param_aliases) = &param.aliases {
        for alias in param_aliases {
            aliases.insert(clean(alias), name.to_owned());
        }
    }
    if let Some(value) = &param.value {
        if is_setup_ref {
            let v = import_setup_ref_value(name, owner_name, value)?;
            setup_refs.insert(name.to_owned(), v.clone());
            default_setup_refs.insert(name.to_owned(), v);
        } else {
            let v = import_value(&kind, name, owner_name, value)?;
            values.insert(name.to_owned(), v.clone());
            default_values.insert(name.to_owned(), v);
        }
    }
    if let Some(accepted_values) = &param.accepted_values {
        let mut accepted: Vec<ParamValue> = vec![];
        if is_setup_ref {
            for value in accepted_values {
                let sr = import_setup_ref_string(name, owner_name, value)?;
                accepted.push(ParamValue::String(sr));
            }
        } else {
            for value in accepted_values {
                accepted.push(import_value(&kind, name, owner_name, value)?);
            }
        }
        constraints.insert(name.to_owned(), vec![Constraint::In(accepted)]);
    }
    Ok(())
}

fn is_setup_ref_type_name(s: &str) -> bool {
    s.trim().to_ascii_lowercase().replace('_', "") == "setupref"
}

fn import_setup_ref_string(
    name: &str,
    owner_name: &str,
    value: &serde_json::Value,
) -> Result<String> {
    match value {
        serde_json::Value::String(x) => {
            validate_setup_ref(x)?;
            Ok(x.to_owned())
        }
        _ => bail!(
            "Value given for '{}' in test '{}' is not a setupRef string: '{:?}'",
            name,
            owner_name,
            value
        ),
    }
}

fn import_setup_ref_value(
    name: &str,
    owner_name: &str,
    value: &serde_json::Value,
) -> Result<SetupRefValue> {
    let s = import_setup_ref_string(name, owner_name, value)?;
    SetupRefValue::setup_ref(s)
}

fn validate_setup_ref(reference: &str) -> Result<()> {
    if !crate::prog_gen::is_dotted_identifier(reference) {
        bail!(
            "Invalid setupRef target '{}': must be a dotted identifier",
            reference
        );
    }
    Ok(())
}

fn validate_setup_ref_attr(name: &str) -> Result<()> {
    if !crate::prog_gen::is_dotted_identifier(name) {
        bail!(
            "Invalid setupRef attribute name '{}': must be a dotted identifier",
            name
        );
    }
    Ok(())
}

fn validate_untyped_setup_ref_value(value: SetupRefValue) -> Result<SetupRefValue> {
    match &value {
        SetupRefValue::Single(sr) => validate_setup_ref(sr.reference())?,
        SetupRefValue::List(items) => {
            for item in items {
                match item {
                    SetupRefListItem::SetupRef(sr) => validate_setup_ref(sr.reference())?,
                    SetupRefListItem::Param(ParamValue::List(_)) => {
                        bail!("Nested parameter lists are not supported")
                    }
                    SetupRefListItem::Param(_) => {}
                }
            }
        }
    }
    Ok(value)
}

fn check_setup_ref_constraints(
    param_name_or_alias: &str,
    is_setup_ref_param: bool,
    constraints: Option<&Vec<Constraint>>,
    value: &SetupRefValue,
    owner_desc: &str,
) -> Result<()> {
    if let Some(constraints) = constraints {
        for constraint in constraints {
            if let Constraint::In(permitted) = constraint {
                let satisfied = match value {
                    SetupRefValue::Single(sr) if is_setup_ref_param => permitted
                        .iter()
                        .any(|v| matches!(v, ParamValue::String(s) if s == sr.reference())),
                    _ => false,
                };
                if !satisfied {
                    bail!(
                        "Illegal value applied to attribute '{}' of {}: '{}' is not one of the permitted values: {}",
                        param_name_or_alias,
                        owner_desc,
                        value,
                        permitted
                            .iter()
                            .map(|v| format!("'{}'", v))
                            .collect::<Vec<String>>()
                            .join(", ")
                    );
                }
            }
        }
    }
    Ok(())
}

fn validate_setup_ref_value_for_param(
    param_name: &str,
    param_name_or_alias: &str,
    kind: &ParamType,
    is_setup_ref_param: bool,
    constraints: Option<&Vec<Constraint>>,
    value: SetupRefValue,
    owner_desc: &str,
) -> Result<SetupRefValue> {
    let coerced = match (kind, value) {
        (ParamType::String | ParamType::Class | ParamType::Any, SetupRefValue::Single(sr)) => {
            validate_setup_ref(sr.reference())?;
            SetupRefValue::Single(sr)
        }
        (ParamType::Any, SetupRefValue::List(items)) => {
            validate_untyped_setup_ref_value(SetupRefValue::List(items))?
        }
        (ParamType::ListStrings, SetupRefValue::List(items)) => SetupRefValue::List(
            items
                .into_iter()
                .map(|item| match item {
                    SetupRefListItem::SetupRef(sr) => {
                        validate_setup_ref(sr.reference())?;
                        Ok(SetupRefListItem::SetupRef(sr))
                    }
                    SetupRefListItem::Param(v) => match v {
                        ParamValue::String(s) | ParamValue::Class(s) | ParamValue::Any(s) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(s)))
                        }
                        ParamValue::Bool(b) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(b.to_string())))
                        }
                        ParamValue::Int(i) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(i.to_string())))
                        }
                        ParamValue::UInt(u) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(u.to_string())))
                        }
                        ParamValue::Float(f) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(f.to_string())))
                        }
                        ParamValue::Current(f) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(f.to_string())))
                        }
                        ParamValue::Voltage(f) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(f.to_string())))
                        }
                        ParamValue::Time(f) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(f.to_string())))
                        }
                        ParamValue::Frequency(f) => {
                            Ok(SetupRefListItem::Param(ParamValue::String(f.to_string())))
                        }
                        ParamValue::List(_) => bail!("Nested parameter lists are not supported"),
                    },
                })
                .collect::<Result<Vec<SetupRefListItem>>>()?,
        ),
        (ParamType::ListClasses, SetupRefValue::List(items)) => SetupRefValue::List(
            items
                .into_iter()
                .map(|item| match item {
                    SetupRefListItem::SetupRef(sr) => {
                        validate_setup_ref(sr.reference())?;
                        Ok(SetupRefListItem::SetupRef(sr))
                    }
                    SetupRefListItem::Param(v) => match v {
                        ParamValue::String(s) | ParamValue::Class(s) => {
                            Ok(SetupRefListItem::Param(ParamValue::Class(s)))
                        }
                        ParamValue::List(_) => bail!("Nested parameter lists are not supported"),
                        other => Ok(SetupRefListItem::Param(other)),
                    },
                })
                .collect::<Result<Vec<SetupRefListItem>>>()?,
        ),
        (_, other) => {
            bail!(
                "The type of the given value for '{}' in {} does not match the required type: expected {:?}, given {:?}",
                param_name,
                owner_desc,
                kind,
                other
            );
        }
    };
    check_setup_ref_constraints(
        param_name_or_alias,
        is_setup_ref_param,
        constraints,
        &coerced,
        owner_desc,
    )?;
    Ok(coerced)
}

fn coerce_param_value(kind: &ParamType, value: ParamValue) -> Result<ParamValue> {
    Ok(match (kind, value) {
        (ParamType::Any, value) => value,
        (ParamType::Class, ParamValue::String(v)) => ParamValue::Class(v),
        (ParamType::ListStrings, ParamValue::List(values)) => ParamValue::List(
            values
                .into_iter()
                .map(|value| match value {
                    ParamValue::String(v) | ParamValue::Class(v) => Ok(ParamValue::String(v)),
                    ParamValue::Bool(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Int(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::UInt(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Float(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Current(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Voltage(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Time(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Frequency(v) => Ok(ParamValue::String(v.to_string())),
                    ParamValue::Any(v) => Ok(ParamValue::String(v)),
                    ParamValue::List(_) => bail!("Nested parameter lists are not supported"),
                })
                .collect::<Result<Vec<ParamValue>>>()?,
        ),
        (ParamType::ListClasses, ParamValue::List(values)) => ParamValue::List(
            values
                .into_iter()
                .map(|value| match value {
                    ParamValue::String(v) | ParamValue::Class(v) => Ok(ParamValue::Class(v)),
                    ParamValue::List(_) => bail!("Nested parameter lists are not supported"),
                    value => Ok(value),
                })
                .collect::<Result<Vec<ParamValue>>>()?,
        ),
        (ParamType::Int, ParamValue::UInt(v)) => match i64::try_from(v) {
            Ok(v) => ParamValue::Int(v),
            Err(_) => ParamValue::UInt(v),
        },
        (ParamType::UInt, ParamValue::Int(v)) if v >= 0 => ParamValue::UInt(v as u64),
        (ParamType::Float, ParamValue::Int(v)) => ParamValue::Float(v as f64),
        (ParamType::Float, ParamValue::UInt(v)) => ParamValue::Float(v as f64),
        (ParamType::Current, ParamValue::Int(v)) => ParamValue::Current(v as f64),
        (ParamType::Current, ParamValue::UInt(v)) => ParamValue::Current(v as f64),
        (ParamType::Current, ParamValue::Float(v)) => ParamValue::Current(v),
        (ParamType::Voltage, ParamValue::Int(v)) => ParamValue::Voltage(v as f64),
        (ParamType::Voltage, ParamValue::UInt(v)) => ParamValue::Voltage(v as f64),
        (ParamType::Voltage, ParamValue::Float(v)) => ParamValue::Voltage(v),
        (ParamType::Time, ParamValue::Int(v)) => ParamValue::Time(v as f64),
        (ParamType::Time, ParamValue::UInt(v)) => ParamValue::Time(v as f64),
        (ParamType::Time, ParamValue::Float(v)) => ParamValue::Time(v),
        (ParamType::Frequency, ParamValue::Int(v)) => ParamValue::Frequency(v as f64),
        (ParamType::Frequency, ParamValue::UInt(v)) => ParamValue::Frequency(v as f64),
        (ParamType::Frequency, ParamValue::Float(v)) => ParamValue::Frequency(v),
        (_, value) => value,
    })
}

fn import_value(
    kind: &ParamType,
    name: &str,
    owner_name: &str,
    value: &serde_json::Value,
) -> Result<ParamValue> {
    match kind {
        ParamType::String => match value {
            serde_json::Value::String(x) => Ok(ParamValue::String(x.to_owned())),
            _ => bail!(
                "Value given for '{}' in test '{}' is not a string: '{:?}'",
                name,
                owner_name,
                value
            ),
        },
        ParamType::Class => match value {
            serde_json::Value::String(x) => Ok(ParamValue::Class(x.to_owned())),
            _ => bail!(
                "Value given for '{}' in test '{}' is not a class/reference string: '{:?}'",
                name,
                owner_name,
                value
            ),
        },
        ParamType::ListStrings | ParamType::ListClasses => {
            let parsed;
            let values = match value {
                serde_json::Value::Array(values) => values,
                serde_json::Value::String(encoded) => {
                    parsed = serde_json::from_str::<serde_json::Value>(encoded).map_err(|_| {
                        crate::Error::new(&format!(
                            "Value given for '{}' in test '{}' is not a JSON list: '{:?}'",
                            name, owner_name, value
                        ))
                    })?;
                    parsed.as_array().ok_or_else(|| {
                        crate::Error::new(&format!(
                            "Value given for '{}' in test '{}' is not a list: '{:?}'",
                            name, owner_name, value
                        ))
                    })?
                }
                _ => bail!(
                    "Value given for '{}' in test '{}' is not a list: '{:?}'",
                    name,
                    owner_name,
                    value
                ),
            };
            let class_items = kind == &ParamType::ListClasses;
            let mut result = Vec::with_capacity(values.len());
            for item in values {
                let item = match item {
                    serde_json::Value::String(v) if class_items => ParamValue::Class(v.clone()),
                    serde_json::Value::String(v) => ParamValue::String(v.clone()),
                    serde_json::Value::Bool(v) => ParamValue::Bool(*v),
                    serde_json::Value::Number(v) if v.is_i64() => {
                        ParamValue::Int(v.as_i64().unwrap())
                    }
                    serde_json::Value::Number(v) if v.is_u64() => {
                        ParamValue::UInt(v.as_u64().unwrap())
                    }
                    serde_json::Value::Number(v) => ParamValue::Float(v.as_f64().unwrap()),
                    _ => bail!(
                        "Value given for '{}' in test '{}' contains a non-scalar list item: '{:?}'",
                        name,
                        owner_name,
                        item
                    ),
                };
                result.push(item);
            }
            Ok(ParamValue::List(result))
        }
        ParamType::Int => parse_i64(value).map(ParamValue::Int).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not an integer: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::UInt => parse_u64(value).map(ParamValue::UInt).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not an unsigned integer: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Float => parse_f64(value).map(ParamValue::Float).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a float: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Current => parse_f64(value).map(ParamValue::Current).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a number: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Voltage => parse_f64(value).map(ParamValue::Voltage).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a number: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Time => parse_f64(value).map(ParamValue::Time).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a number: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Frequency => parse_f64(value).map(ParamValue::Frequency).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a number: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Bool => parse_bool(value).map(ParamValue::Bool).ok_or_else(|| {
            crate::Error::new(&format!(
                "Value given for '{}' in test '{}' is not a boolean: '{:?}'",
                name, owner_name, value
            ))
        }),
        ParamType::Any => Ok(ParamValue::Any(match value {
            serde_json::Value::String(v) => v.clone(),
            _ => value.to_string(),
        })),
    }
}

fn parse_i64(value: &serde_json::Value) -> Option<i64> {
    if let Some(v) = value.as_i64() {
        Some(v)
    } else if let Some(v) = value.as_u64() {
        i64::try_from(v).ok()
    } else if let Some(v) = value.as_str() {
        v.parse::<i64>().ok()
    } else {
        None
    }
}

fn parse_u64(value: &serde_json::Value) -> Option<u64> {
    if let Some(v) = value.as_u64() {
        Some(v)
    } else if let Some(v) = value.as_i64() {
        u64::try_from(v).ok()
    } else if let Some(v) = value.as_str() {
        v.parse::<u64>().ok()
    } else {
        None
    }
}

fn parse_f64(value: &serde_json::Value) -> Option<f64> {
    if let Some(v) = value.as_f64() {
        Some(v)
    } else if let Some(v) = value.as_str() {
        match v.trim() {
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            other => other.parse::<f64>().ok(),
        }
    } else {
        None
    }
}

fn parse_bool(value: &serde_json::Value) -> Option<bool> {
    if let Some(v) = value.as_bool() {
        Some(v)
    } else if let Some(v) = value.as_str() {
        match v.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    } else {
        None
    }
}

fn clean(name: &str) -> String {
    name.to_lowercase().replace("_", "").replace(".", "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prog_gen::supported_testers::SupportedTester;

    fn model_with_two_continuity_tests() -> Model {
        let mut model = Model::new(SupportedTester::V93KSMT7);
        model.create_flow("main").unwrap();
        model.select_flow("main").unwrap();
        for (id, name) in [(1, "first"), (2, "second")] {
            model
                .add_test_from_template(
                    id,
                    name.to_string(),
                    &SupportedTester::V93KSMT7,
                    "continuity",
                    Some("dc_tml"),
                )
                .unwrap();
        }
        model
    }

    #[test]
    fn tests_of_a_template_share_its_definition_until_one_changes_it() {
        let mut model = model_with_two_continuity_tests();
        assert!(Arc::ptr_eq(
            &model.tests[&1].definition,
            &model.tests[&2].definition
        ));
        assert!(!model.tests[&1].definition.params.is_empty());

        // Setting values leaves the definition shared
        let name: String = model.tests[&1]
            .definition
            .params
            .keys()
            .next()
            .unwrap()
            .clone();
        model
            .tests
            .get_mut(&1)
            .unwrap()
            .set(&name, None, false)
            .unwrap();
        assert!(Arc::ptr_eq(
            &model.tests[&1].definition,
            &model.tests[&2].definition
        ));

        // Changing one test's definition copies it, the other test and the template keep theirs
        let params = model.tests[&2].definition.params.len();
        model
            .tests
            .get_mut(&1)
            .unwrap()
            .add_param(
                "extraParam",
                ParamType::Int,
                None,
                Some(vec!["extra"]),
                None,
            )
            .unwrap();
        assert!(!Arc::ptr_eq(
            &model.tests[&1].definition,
            &model.tests[&2].definition
        ));
        assert!(model.tests[&1].has_param("extraParam"));
        assert!(!model.tests[&2].has_param("extraParam"));
        assert_eq!(model.tests[&2].definition.params.len(), params);
        model
            .add_test_from_template(
                3,
                "third".to_string(),
                &SupportedTester::V93KSMT7,
                "continuity",
                Some("dc_tml"),
            )
            .unwrap();
        assert!(!model.tests[&3].has_param("extraParam"));
        assert!(Arc::ptr_eq(
            &model.tests[&2].definition,
            &model.tests[&3].definition
        ));
    }

    #[test]
    fn tests_serialize_their_fields_as_before() {
        let model = model_with_two_continuity_tests();
        let json = serde_json::to_value(&model.tests[&1]).unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .collect();
        let mut expected = vec![
            "id",
            "name",
            "tname",
            "indirect",
            "params",
            "values",
            "default_values",
            "aliases",
            "constraints",
            "collection_defs",
            "collections",
            "tester",
            "class_name",
            "template_library",
            "template_name",
            "test_id",
            "sub_tests",
            "number",
            "lo_limit",
            "hi_limit",
            "_private",
        ];
        // serde_json's map is sorted unless its preserve_order feature is enabled
        let mut sorted_keys = keys.clone();
        sorted_keys.sort();
        if keys == sorted_keys {
            expected.sort();
        }
        assert_eq!(keys, expected);
        let text = serde_json::to_string(&model.tests[&1]).unwrap();
        let positions: Vec<usize> = [
            "\"id\"",
            "\"params\"",
            "\"values\"",
            "\"default_values\"",
            "\"collection_defs\"",
            "\"_private\"",
        ]
        .iter()
        .map(|key| text.find(key).unwrap())
        .collect();
        let mut sorted_positions = positions.clone();
        sorted_positions.sort();
        assert_eq!(positions, sorted_positions);
        assert_eq!(
            json["params"],
            serde_json::to_value(&model.tests[&1].definition.params).unwrap()
        );
    }

    #[test]
    fn imports_recursive_collection_defs_and_stringified_values() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "com.example.Test",
                "parameters": {
                    "enableSoftset": {
                        "kind": "boolean",
                        "value": "true"
                    }
                },
                "collections": {
                    "tsen": {
                        "parameters": {
                            "zDataDeltaLimit": {
                                "kind": "double",
                                "value": "0.0"
                            }
                        },
                        "collections": {
                            "registers": {
                                "parameters": {
                                    "zLowLimit": {
                                        "kind": "double",
                                        "value": "-Infinity"
                                    }
                                }
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&template).unwrap();

        assert_eq!(
            test.values.get("enableSoftset"),
            Some(&ParamValue::Bool(true))
        );
        let tsen = test.definition.collection_defs.get("tsen").unwrap();
        assert_eq!(
            tsen.default_values.get("zDataDeltaLimit"),
            Some(&ParamValue::Float(0.0))
        );
        let registers = tsen.collections.get("registers").unwrap();
        assert_eq!(
            registers.default_values.get("zLowLimit"),
            Some(&ParamValue::Float(f64::NEG_INFINITY))
        );
    }

    #[test]
    fn collection_items_set_parameter_group_fields_by_dotted_name() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "com.example.Shmoo",
                "collections": {
                    "axis": {
                        "parameters": {
                            "specVariable": {"kind": "string"}
                        },
                        "collections": {
                            "softsetSearch": {
                                "parameters": {
                                    "enableSoftsetSearch": {"kind": "boolean", "value": "false"},
                                    "expression": {"kind": "string"}
                                }
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&template).unwrap();
        let axis = test.definition.collection_defs.get("axis").unwrap();
        let mut item = TestCollectionItem::from_collection(2, 1, "x", axis);

        item.set(
            "softsetSearch.expression",
            Some(ParamValue::String("f(x)".to_string())),
            false,
        )
        .unwrap();
        item.set(
            "softsetSearch.enableSoftsetSearch",
            Some(ParamValue::Bool(true)),
            false,
        )
        .unwrap();

        assert_eq!(
            item.values.get("softsetSearch.expression"),
            Some(&ParamValue::String("f(x)".to_string()))
        );
        assert_eq!(
            item.values.get("softsetSearch.enableSoftsetSearch"),
            Some(&ParamValue::Bool(true))
        );
        // Its default is known, so a value equal to it is not written
        assert_eq!(
            item.default_values.get("softsetSearch.enableSoftsetSearch"),
            Some(&ParamValue::Bool(false))
        );
        // The type of the field applies
        assert!(item
            .set(
                "softsetSearch.expression",
                Some(ParamValue::Bool(true)),
                false
            )
            .is_err());
        // Not a field of a nested collection
        assert!(item
            .set("softsetSearch.unknown", Some(ParamValue::Bool(true)), false)
            .is_err());
        assert!(item
            .set("other.expression", Some(ParamValue::Bool(true)), false)
            .is_err());
        assert!(item
            .set("softsetSearch.unknown", Some(ParamValue::Bool(true)), true)
            .is_ok());
    }

    #[test]
    fn test_set_coerces_uint_to_int_for_flat_test_attrs() {
        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.add_param("width", ParamType::Int, None, None, None)
            .unwrap();

        test.set("width", Some(ParamValue::UInt(8)), false).unwrap();

        assert_eq!(test.values.get("width"), Some(&ParamValue::Int(8)));
    }

    #[test]
    fn attributes_rendered_by_default_are_recorded_by_their_parameter_names() {
        let mut model = Model::new(SupportedTester::V93KSMT8);
        model.create_flow("main").unwrap();
        model.select_flow("main").unwrap();
        let mut test = Test::new("method", 1, SupportedTester::V93KSMT8);
        test.add_param("specSearch.allPass", ParamType::Float, None, None, None)
            .unwrap();
        test.add_param("specSearch.valid_allP", ParamType::Bool, None, None, None)
            .unwrap();
        test.add_alias("all_pass", "specSearch.allPass").unwrap();
        model.tests.insert(1, test);
        model
            .add_test_invocation(2, "suite".to_string(), &SupportedTester::V93KSMT8)
            .unwrap();
        model.assign_test_to_inv(2, 1).unwrap();

        // Given by alias and by name, and an unknown name is ignored
        model.render_test_attr_default(1, "all_pass").unwrap();
        model
            .render_test_attr_default(1, "specSearch.valid_allP")
            .unwrap();
        model.render_test_attr_default(1, "unknown").unwrap();
        // Only a test method's attributes are rendered this way, not an invocation's
        let error = model
            .render_test_attr_default(2, "specSearch.allPass")
            .unwrap_err();
        assert!(
            error.to_string().contains("is not a test method"),
            "{}",
            error
        );

        let test = &model.tests[&1];
        assert!(test.renders_default("specSearch.allPass"));
        assert!(test.renders_default("specSearch.valid_allP"));
        assert_eq!(test.render_defaults.len(), 2);
        assert!(model.test_invocations[&2].render_defaults.is_empty());
    }

    #[test]
    fn test_set_coerces_uint_to_int_for_collection_item_attrs() {
        let mut collection = TestCollection::new("softsetVariables");
        collection
            .params
            .insert("width".to_string(), ParamType::Int);
        let mut item = TestCollectionItem::from_collection(1, 0, "v3", &collection);

        item.set("width", Some(ParamValue::UInt(8)), false).unwrap();

        assert_eq!(item.values.get("width"), Some(&ParamValue::Int(8)));
    }

    #[test]
    fn test_set_coerces_non_negative_int_to_uint() {
        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.add_param("count", ParamType::UInt, None, None, None)
            .unwrap();

        test.set("count", Some(ParamValue::Int(8)), false).unwrap();

        assert_eq!(test.values.get("count"), Some(&ParamValue::UInt(8)));
    }

    #[test]
    fn test_set_rejects_negative_int_for_uint() {
        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.add_param("count", ParamType::UInt, None, None, None)
            .unwrap();

        let err = test
            .set("count", Some(ParamValue::Int(-1)), false)
            .unwrap_err();

        assert!(err.to_string().contains("does not match the required type"));
    }

    #[test]
    fn imports_v93k_param_kind_aliases() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "com.example.Test",
                "parameters": {
                    "registerSetup.pinList": {
                        "kind": "PinString",
                        "value": "BP_BTDO"
                    },
                    "trigger.delay": {
                        "kind": "SpecValue",
                        "value": "0[ms]"
                    },
                    "search.specVar": {
                        "kind": "SpecVariable",
                        "value": "specs.Nominal"
                    },
                    "search.focusedPins": {
                        "kind": "ContextPins",
                        "value": "Tj_PWM"
                    },
                    "mode.select": {
                        "kind": "OptionList",
                        "value": "pass/fail"
                    },
                    "bitNumbers": {
                        "kind": "long",
                        "value": "0"
                    }
                }
            }"#,
        )
        .unwrap();

        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&template).unwrap();

        assert_eq!(
            test.definition.params.get("registerSetup.pinList"),
            Some(&ParamType::String)
        );
        assert_eq!(
            test.definition.params.get("trigger.delay"),
            Some(&ParamType::String)
        );
        assert_eq!(
            test.definition.params.get("search.specVar"),
            Some(&ParamType::String)
        );
        assert_eq!(
            test.definition.params.get("search.focusedPins"),
            Some(&ParamType::String)
        );
        assert_eq!(
            test.definition.params.get("mode.select"),
            Some(&ParamType::String)
        );
        assert_eq!(
            test.definition.params.get("bitNumbers"),
            Some(&ParamType::Int)
        );

        assert_eq!(
            test.values.get("registerSetup.pinList"),
            Some(&ParamValue::String("BP_BTDO".to_string()))
        );
        assert_eq!(
            test.values.get("trigger.delay"),
            Some(&ParamValue::String("0[ms]".to_string()))
        );
        assert_eq!(
            test.values.get("mode.select"),
            Some(&ParamValue::String("pass/fail".to_string()))
        );
        assert_eq!(test.values.get("bitNumbers"), Some(&ParamValue::Int(0)));
    }

    #[test]
    fn imports_class_and_list_values_and_constraints() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "parameters": {
                    "decodingType": {
                        "kind": "class",
                        "value": "SMU14",
                        "accepted_values": ["SMU14", "SMU16"]
                    },
                    "pins": {"kind": "list_strings", "value": "[]"},
                    "categories": {
                        "kind": "list_classes",
                        "value": ["DEFECT_SCREEN"]
                    }
                }
            }"#,
        )
        .unwrap();
        let mut test = Test::new("example", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&template).unwrap();
        assert_eq!(
            test.definition.params.get("decodingType"),
            Some(&ParamType::Class)
        );
        assert_eq!(
            test.values.get("decodingType"),
            Some(&ParamValue::Class("SMU14".to_string()))
        );
        assert_eq!(test.values.get("pins"), Some(&ParamValue::List(Vec::new())));
        assert_eq!(
            test.values.get("categories"),
            Some(&ParamValue::List(vec![ParamValue::Class(
                "DEFECT_SCREEN".to_string()
            )]))
        );
        test.set(
            "decodingType",
            Some(ParamValue::String("SMU16".to_string())),
            false,
        )
        .unwrap();
        assert_eq!(
            test.values.get("decodingType"),
            Some(&ParamValue::Class("SMU16".to_string()))
        );
    }

    #[test]
    fn coerces_numeric_values_to_declared_types() {
        assert_eq!(
            coerce_param_value(&ParamType::Float, ParamValue::Int(2)).unwrap(),
            ParamValue::Float(2.0)
        );
        assert_eq!(
            coerce_param_value(&ParamType::Current, ParamValue::UInt(3)).unwrap(),
            ParamValue::Current(3.0)
        );
        assert_eq!(
            coerce_param_value(&ParamType::Voltage, ParamValue::Float(1.5)).unwrap(),
            ParamValue::Voltage(1.5)
        );
        assert_eq!(
            coerce_param_value(
                &ParamType::ListStrings,
                ParamValue::List(vec![ParamValue::Int(3), ParamValue::Bool(true)])
            )
            .unwrap(),
            ParamValue::List(vec![
                ParamValue::String("3".to_string()),
                ParamValue::String("true".to_string())
            ])
        );
    }

    #[test]
    fn rejects_nested_parameter_lists_during_coercion() {
        let nested = ParamValue::List(vec![ParamValue::List(vec![ParamValue::String(
            "nested".to_string(),
        )])]);
        assert!(coerce_param_value(&ParamType::ListStrings, nested.clone())
            .unwrap_err()
            .to_string()
            .contains("Nested parameter lists"));
        assert!(coerce_param_value(&ParamType::ListClasses, nested)
            .unwrap_err()
            .to_string()
            .contains("Nested parameter lists"));
    }

    #[test]
    fn setup_ref_supports_declared_arbitrary_and_collection_attributes() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Custom",
                "parameters": {
                    "primarySpec": { "type": "SetupRef", "value": "pkg.specs.DefaultSpec" },
                    "fallbackSpec": { "type": "String", "value": "plain_default" },
                    "modeClass": { "type": "Class" },
                    "anyAttr": { "type": "Any" },
                    "count": { "type": "Int" },
                    "refList": { "type": "ListStrings" },
                    "classList": { "type": "ListClasses" }
                },
                "collections": {
                    "entries": {
                        "parameters": {
                            "spec": { "type": "String" }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut test = Test::new("custom", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&template).unwrap();

        assert_eq!(
            test.get_setup_ref("primarySpec").unwrap(),
            Some(&SetupRefValue::setup_ref("pkg.specs.DefaultSpec").unwrap())
        );
        // String coerces to SetupRef for a SetupRef-typed parameter
        test.set(
            "primarySpec",
            Some(ParamValue::String("other.pkg.specs.Override".to_string())),
            false,
        )
        .unwrap();
        assert_eq!(
            test.get_setup_ref("primarySpec").unwrap(),
            Some(&SetupRefValue::setup_ref("other.pkg.specs.Override").unwrap())
        );

        // SetupRef is accepted on String, Class, and Any parameters
        test.set_setup_ref(
            "fallbackSpec",
            SetupRefValue::setup_ref("pkg.sub.specs.AltSpec").unwrap(),
            false,
        )
        .unwrap();
        test.set_setup_ref(
            "modeClass",
            SetupRefValue::setup_ref("pkg.modes.FastMode").unwrap(),
            false,
        )
        .unwrap();
        test.set_setup_ref(
            "anyAttr",
            SetupRefValue::setup_ref("pkg.any.Target").unwrap(),
            false,
        )
        .unwrap();

        // SetupRef is accepted inside list parameters without stringifying
        test.set_setup_ref(
            "refList",
            SetupRefValue::List(vec![
                SetupRefListItem::SetupRef(crate::prog_gen::SetupRef::new("pkg.specs.A").unwrap()),
                SetupRefListItem::Param(ParamValue::String("literal".to_string())),
            ]),
            false,
        )
        .unwrap();
        assert_eq!(
            test.get_setup_ref("refList").unwrap(),
            Some(&SetupRefValue::List(vec![
                SetupRefListItem::SetupRef(crate::prog_gen::SetupRef::new("pkg.specs.A").unwrap()),
                SetupRefListItem::Param(ParamValue::String("literal".to_string())),
            ]))
        );
        test.set_setup_ref(
            "classList",
            SetupRefValue::List(vec![SetupRefListItem::SetupRef(
                crate::prog_gen::SetupRef::new("pkg.specs.B").unwrap(),
            )]),
            false,
        )
        .unwrap();
        assert_eq!(
            test.get_setup_ref("classList").unwrap(),
            Some(&SetupRefValue::List(vec![SetupRefListItem::SetupRef(
                crate::prog_gen::SetupRef::new("pkg.specs.B").unwrap(),
            )]))
        );

        // SetupRef is rejected for non-compatible numeric types
        assert!(test
            .set_setup_ref(
                "count",
                SetupRefValue::setup_ref("pkg.specs.Bad").unwrap(),
                false
            )
            .is_err());

        // Arbitrary undeclared & nested dotted attribute names are accepted regardless of allow_missing
        test.set_setup_ref(
            "custom.nested.ref",
            SetupRefValue::setup_ref("ext.pkg.sub.MySetup").unwrap(),
            false,
        )
        .unwrap();
        test.set_setup_ref(
            "operatingSequence",
            SetupRefValue::setup_ref("ext.opSeqs.burst_0").unwrap(),
            true,
        )
        .unwrap();
        assert_eq!(
            test.get_setup_ref("custom.nested.ref").unwrap(),
            Some(&SetupRefValue::setup_ref("ext.pkg.sub.MySetup").unwrap())
        );
        assert_eq!(
            test.get_setup_ref("operatingSequence").unwrap(),
            Some(&SetupRefValue::setup_ref("ext.opSeqs.burst_0").unwrap())
        );

        // Clearing an undeclared SetupRef removes it cleanly
        test.set("custom.nested.ref", None, false).unwrap();
        assert!(!test.setup_refs().contains_key("custom.nested.ref"));

        // Invalid attribute names or targets are rejected
        assert!(test
            .set_setup_ref(
                "bad attr",
                SetupRefValue::setup_ref("pkg.specs.Ok").unwrap(),
                false
            )
            .is_err());
        assert!(SetupRefValue::setup_ref("bad..ref").is_err());

        // Collection items support both declared and arbitrary SetupRef attributes
        let mut item = TestCollectionItem::from_collection_with_meta(
            2,
            1,
            "0",
            &test.definition.collection_defs["entries"],
            test.definition.collection_setup_ref_meta.get("entries"),
        );
        item.set_setup_ref(
            "spec",
            SetupRefValue::setup_ref("pkg.specs.ItemSpec").unwrap(),
            false,
        )
        .unwrap();
        item.set_setup_ref(
            "nested.itemRef",
            SetupRefValue::setup_ref("pkg.ns.ItemRef").unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(
            item.setup_refs().get("spec"),
            Some(&SetupRefValue::setup_ref("pkg.specs.ItemSpec").unwrap())
        );
        assert_eq!(
            item.setup_refs().get("nested.itemRef"),
            Some(&SetupRefValue::setup_ref("pkg.ns.ItemRef").unwrap())
        );
        item.set("nested.itemRef", None, false).unwrap();
        assert!(!item.setup_refs().contains_key("nested.itemRef"));
    }

    #[test]
    fn invocation_setup_ref_preserves_custom_names_and_guards_incompatible_fields() {
        let mut model = Model::new(SupportedTester::V93KSMT8);
        model.create_flow("main").unwrap();
        model
            .add_test_invocation(1, "suite1".to_string(), &SupportedTester::V93KSMT8)
            .unwrap();
        model
            .set_test_setup_ref_attr(
                1,
                "operatingSequence",
                SetupRefValue::setup_ref("pkg.opSeqs.burst").unwrap(),
                false,
            )
            .unwrap();
        model
            .set_test_setup_ref_attr(
                1,
                "measurement.specification",
                SetupRefValue::setup_ref("pkg.sub.specs.Main").unwrap(),
                false,
            )
            .unwrap();
        // Must not be rewritten via template alias to test_type
        model
            .set_test_setup_ref_attr(
                1,
                "testType",
                SetupRefValue::setup_ref("pkg.types.Custom").unwrap(),
                false,
            )
            .unwrap();
        let inv = &model.test_invocations[&1];
        assert_eq!(
            inv.setup_refs().get("operatingSequence"),
            Some(&SetupRefValue::setup_ref("pkg.opSeqs.burst").unwrap())
        );
        assert_eq!(
            inv.setup_refs().get("measurement.specification"),
            Some(&SetupRefValue::setup_ref("pkg.sub.specs.Main").unwrap())
        );
        assert_eq!(
            inv.setup_refs().get("testType"),
            Some(&SetupRefValue::setup_ref("pkg.types.Custom").unwrap())
        );
        assert!(!inv.values.contains_key("test_type"));

        // Clearing custom name removes only that key
        model.set_test_attr(1, "testType", None, false).unwrap();
        assert!(!model.test_invocations[&1]
            .setup_refs()
            .contains_key("testType"));

        // Replacing an aliased SetupRef with a legacy string routes through the alias
        assert!(model
            .set_test_setup_ref_attr(
                1,
                "seqlbl",
                SetupRefValue::setup_ref("pkg.Custom").unwrap(),
                false,
            )
            .is_ok());
        model
            .set_test_attr(
                1,
                "seqlbl",
                Some(ParamValue::String("Replacement".to_string())),
                false,
            )
            .unwrap();
        assert!(!model.test_invocations[&1]
            .setup_refs()
            .contains_key("seqlbl"));
        assert_eq!(
            model.test_invocations[&1].get("pattern").unwrap(),
            Some(&ParamValue::String("Replacement".to_string()))
        );

        // Suite name, tname, test number, and bool fields reject SetupRef without clearing prior tname
        model
            .set_test_attr(
                1,
                "tname",
                Some(ParamValue::String("LimitsName".to_string())),
                false,
            )
            .unwrap();
        assert!(model
            .set_test_setup_ref_attr(
                1,
                "tname",
                SetupRefValue::setup_ref("pkg.specs.S").unwrap(),
                false
            )
            .is_err());
        assert_eq!(
            model.test_invocations[&1].tname.as_deref(),
            Some("LimitsName")
        );
        assert!(model
            .set_test_setup_ref_attr(
                1,
                "name",
                SetupRefValue::setup_ref("pkg.specs.S").unwrap(),
                false
            )
            .is_err());
        assert!(model
            .set_test_setup_ref_attr(
                1,
                "bypass",
                SetupRefValue::setup_ref("pkg.specs.S").unwrap(),
                false
            )
            .is_err());
    }

    #[test]
    fn suite_setup_ref_validates_against_attached_method_schema_in_either_order() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Schema",
                "parameters": {
                    "tries": { "type": "Int" },
                    "mode": { "type": "String", "accepted_values": ["FAST", "SLOW"] },
                    "specification": { "type": "String" }
                }
            }"#,
        )
        .unwrap();

        // Case 1: set suite SetupRef BEFORE attaching method -> assign_test_to_inv rejects it
        // without mutating either link.
        let mut model = Model::new(SupportedTester::V93KSMT8);
        model.create_flow("main").unwrap();
        let mut tm = Test::new("tm", 10, SupportedTester::V93KSMT8);
        tm.import_test_template(&template).unwrap();
        model.tests.insert(10, tm);
        model
            .add_test_invocation(11, "suite_before".to_string(), &SupportedTester::V93KSMT8)
            .unwrap();
        model
            .set_test_setup_ref_attr(
                11,
                "tries",
                SetupRefValue::setup_ref("pkg.Custom").unwrap(),
                false,
            )
            .unwrap();
        assert!(model.assign_test_to_inv(11, 10).is_err());
        assert_eq!(model.test_invocations[&11].test_id, None);
        assert_eq!(model.tests[&10].test_id, None);

        // Failed reassignment also preserves any existing valid link on the suite.
        let compat_template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Compat",
                "parameters": {
                    "tries": { "type": "String" }
                }
            }"#,
        )
        .unwrap();
        let mut tm_compat = Test::new("tm_compat", 12, SupportedTester::V93KSMT8);
        tm_compat.import_test_template(&compat_template).unwrap();
        model.tests.insert(12, tm_compat);
        model.assign_test_to_inv(11, 12).unwrap();
        assert_eq!(model.test_invocations[&11].test_id, Some(12));
        assert_eq!(model.tests[&12].test_id, Some(11));
        assert!(model.assign_test_to_inv(11, 10).is_err());
        assert_eq!(model.test_invocations[&11].test_id, Some(12));
        assert_eq!(model.tests[&12].test_id, Some(11));
        assert_eq!(model.tests[&10].test_id, None);

        // Case 2: attach method BEFORE setting suite SetupRef -> set_test_setup_ref_attr rejects it
        let mut model2 = Model::new(SupportedTester::V93KSMT8);
        model2.create_flow("main").unwrap();
        let mut tm2 = Test::new("tm2", 20, SupportedTester::V93KSMT8);
        tm2.import_test_template(&template).unwrap();
        model2.tests.insert(20, tm2);
        model2
            .add_test_invocation(21, "suite_after".to_string(), &SupportedTester::V93KSMT8)
            .unwrap();
        model2.assign_test_to_inv(21, 20).unwrap();
        assert!(model2
            .set_test_setup_ref_attr(
                21,
                "tries",
                SetupRefValue::setup_ref("pkg.Custom").unwrap(),
                false,
            )
            .is_err());
        assert!(model2
            .set_test_setup_ref_attr(
                21,
                "mode",
                SetupRefValue::setup_ref("pkg.Custom").unwrap(),
                false,
            )
            .is_err());
        // Compatible parameter succeeds and stays suite-local
        model2
            .set_test_setup_ref_attr(
                21,
                "specification",
                SetupRefValue::setup_ref("pkg.specs.Ok").unwrap(),
                false,
            )
            .unwrap();
        assert_eq!(
            model2.test_invocations[&21]
                .setup_refs()
                .get("specification"),
            Some(&SetupRefValue::setup_ref("pkg.specs.Ok").unwrap())
        );
    }

    #[test]
    fn test_collection_struct_literal_construction_is_preserved() {
        let collection = TestCollection {
            name: "entries".to_string(),
            params: IndexMap::new(),
            default_values: IndexMap::new(),
            aliases: IndexMap::new(),
            constraints: IndexMap::new(),
            collections: IndexMap::new(),
        };
        assert_eq!(collection.name, "entries");
    }

    #[test]
    fn suite_setup_ref_latest_assignment_wins_across_equivalent_keys_in_both_orders() {
        let template: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.Aliased",
                "parameters": {
                    "canonical": { "type": "String" }
                },
                "aliases": {
                    "alias": "canonical"
                }
            }"#,
        )
        .unwrap();

        for attach_first in [true, false] {
            let mut model = Model::new(SupportedTester::V93KSMT8);
            model.create_flow("main").unwrap();
            let mut tm = Test::new("tm", 10, SupportedTester::V93KSMT8);
            tm.import_test_template(&template).unwrap();
            model.tests.insert(10, tm);
            model
                .add_test_invocation(
                    11,
                    "suite_alias_order".to_string(),
                    &SupportedTester::V93KSMT8,
                )
                .unwrap();

            if attach_first {
                model.assign_test_to_inv(11, 10).unwrap();
            }
            model
                .set_test_setup_ref_attr(
                    11,
                    "alias",
                    SetupRefValue::setup_ref("pkg.First").unwrap(),
                    false,
                )
                .unwrap();
            model
                .set_test_setup_ref_attr(
                    11,
                    "canonical",
                    SetupRefValue::setup_ref("pkg.Middle").unwrap(),
                    false,
                )
                .unwrap();
            model
                .set_test_setup_ref_attr(
                    11,
                    "alias",
                    SetupRefValue::setup_ref("pkg.Last").unwrap(),
                    false,
                )
                .unwrap();
            if !attach_first {
                model.assign_test_to_inv(11, 10).unwrap();
            }

            let setup_refs = model.test_invocations[&11].setup_refs();
            assert_eq!(setup_refs.len(), 1, "attach_first={}", attach_first);
            assert_eq!(
                setup_refs.get("canonical"),
                Some(&SetupRefValue::setup_ref("pkg.Last").unwrap()),
                "attach_first={}",
                attach_first
            );
        }
    }

    #[test]
    fn collection_import_and_replacement_preserve_and_clear_setup_ref_meta() {
        let typed_collection_tpl: TestTemplateCollection = serde_json::from_str(
            r#"{
                "parameters": {
                    "spec": { "type": "SetupRef", "value": "pkg.Default" }
                }
            }"#,
        )
        .unwrap();

        // Standalone TestCollection::import_test_template rejects typed SetupRef schemas cleanly
        let mut standalone = TestCollection::new("entries");
        assert!(standalone
            .import_test_template(&typed_collection_tpl, "owner")
            .is_err());
        assert!(standalone.params.is_empty());
        assert!(standalone.default_values.is_empty());

        // Public import_test_template_with_meta + from_collection_with_meta carries typed defaults
        let mut with_meta = TestCollection::new("entries");
        let meta = with_meta
            .import_test_template_with_meta(&typed_collection_tpl, "owner")
            .unwrap();
        assert!(meta.has_setup_ref_usage());
        let item =
            TestCollectionItem::from_collection_with_meta(1, 0, "e0", &with_meta, Some(&meta));
        assert_eq!(
            item.get_setup_ref("spec").unwrap(),
            Some(&SetupRefValue::setup_ref("pkg.Default").unwrap())
        );
        assert_eq!(item.values.get("spec"), None);

        // Replacing a typed collection definition on Test with a plain-string schema removes stale metadata
        let typed_test_tpl: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.ColReplace",
                "collections": {
                    "entries": {
                        "parameters": {
                            "spec": { "type": "SetupRef", "value": "pkg.Default" }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let plain_test_tpl: TestTemplate = serde_json::from_str(
            r#"{
                "class_name": "example.tm.ColReplace",
                "collections": {
                    "entries": {
                        "parameters": {
                            "spec": { "type": "String", "value": "plain_default" }
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let mut test = Test::new("tm_replace", 1, SupportedTester::V93KSMT8);
        test.import_test_template(&typed_test_tpl).unwrap();
        assert!(test
            .definition
            .collection_setup_ref_meta
            .contains_key("entries"));

        test.import_test_template(&plain_test_tpl).unwrap();
        assert!(
            !test
                .definition
                .collection_setup_ref_meta
                .contains_key("entries"),
            "stale typed collection metadata must be removed when replaced by a plain schema"
        );
        let replaced_item = TestCollectionItem::from_collection_with_meta(
            2,
            1,
            "e0",
            &test.definition.collection_defs["entries"],
            test.definition.collection_setup_ref_meta.get("entries"),
        );
        assert_eq!(replaced_item.get_setup_ref("spec").unwrap(), None);
        assert_eq!(
            replaced_item.values.get("spec"),
            Some(&ParamValue::String("plain_default".to_string()))
        );
    }
}
