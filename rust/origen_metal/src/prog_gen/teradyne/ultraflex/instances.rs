use super::FlowGenerator;
use crate::prog_gen::{Model, ParamValue};
use crate::Result;
use indexmap::{IndexMap, IndexSet};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

const INSTANCE_PREFIX: [&str; 4] = [
    "DTTestInstancesSheet,version=2.4:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tTest Instances",
    "",
    "\t\tTest Procedure\t\t\tDC Specs\t\tAC Specs\t\tSheet Parameters\t\t\t\t\tOther Parameters",
    "",
];

/// The fields of a test instance row: its name, its Test Procedure, spec and sheet parameter
/// columns (Type to Overlay), Arg0 to Arg129 and its comment
pub(super) const INSTANCE_FIELDS: usize = 144;
/// The test procedure, spec and sheet parameter parameters, in the order of their columns
const INSTANCE_COLUMNS: [&str; 12] = [
    "proc_type",
    "proc_name",
    "proc_called_as",
    "dc_category",
    "dc_selector",
    "ac_category",
    "ac_selector",
    "time_sets",
    "edge_sets",
    "pin_levels",
    "mixedsignal_timing",
    "overlay",
];

fn param(value: Option<&ParamValue>) -> String {
    value.map(ToString::to_string).unwrap_or_default()
}

pub(super) fn build_instance_names(model: &Model) -> HashMap<usize, String> {
    let mut variants: IndexMap<String, IndexSet<String>> = IndexMap::new();
    let mut test_keys = HashMap::new();
    for (id, test) in &model.tests {
        let base = model
            .test_instance_group_name(*id)
            .unwrap_or(&test.name)
            .to_string();
        let signature = test
            .sorted_params()
            .filter(|(name, _, _)| *name != "test_name")
            .map(|(name, _, value)| {
                format!(
                    "{}={}",
                    name,
                    value.map(ToString::to_string).unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\u{1f}");
        variants
            .entry(base.clone())
            .or_insert_with(IndexSet::new)
            .insert(signature.clone());
        test_keys.insert(*id, (base, signature));
    }

    test_keys
        .into_iter()
        .map(|(id, (base, signature))| {
            let group = &variants[&base];
            let name = if group.len() > 1 {
                let version = group
                    .get_index_of(&signature)
                    .expect("every test signature must be registered")
                    + 1;
                format!("{}_v{}", base, version)
            } else {
                base
            };
            (id, name)
        })
        .collect()
}

impl FlowGenerator {
    pub(super) fn write_instances(&self, path: &Path, flow_name: &str) -> Result<()> {
        let ids = self
            .model
            .get_flow(Some(flow_name))
            .map(|flow| flow.tests.clone())
            .unwrap_or_default();
        self.write_instance_sheet(path, ids, &self.wait_flags)
    }

    /// Write a test instance sheet of the given tests, each with its wait flags
    pub(super) fn write_instance_sheet(
        &self,
        path: &Path,
        ids: Vec<usize>,
        wait_flags: &HashMap<usize, Vec<String>>,
    ) -> Result<()> {
        let mut file = std::fs::File::create(path)?;
        for (index, line) in INSTANCE_PREFIX.iter().enumerate() {
            if index == 3 {
                let mut columns = vec![
                    "Test Name",
                    "Type",
                    "Name",
                    "Called As",
                    "Category",
                    "Selector",
                    "Category",
                    "Selector",
                    "Time Sets",
                    "Edge Sets",
                    "Pin Levels",
                    "Mixed Signal Timing",
                    "Overlay",
                ]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>();
                columns.extend((0..=129).map(|i| format!("Arg{}", i)));
                columns.push("Comment".to_string());
                writeln!(file, "\t{}", columns.join("\t"))?;
            } else {
                writeln!(file, "{}", line)?;
            }
        }
        let mut ids = ids;
        ids.sort_by(|left, right| {
            let left_name = self
                .instance_names
                .get(left)
                .expect("every test must have a rendered UltraFLEX instance name");
            let right_name = self
                .instance_names
                .get(right)
                .expect("every test must have a rendered UltraFLEX instance name");
            left_name.cmp(right_name)
        });
        let mut rendered_names = HashSet::new();
        for id in ids {
            if let Some(fields) = self.instance_fields(id, wait_flags)? {
                if !rendered_names.insert(fields[0].clone()) {
                    continue;
                }
                writeln!(file, "\t{}", fields.join("\t"))?;
            }
        }
        Ok(())
    }

    /// The fields of the given test's instance row, see `INSTANCE_FIELDS`, or None when the
    /// model has no such test
    pub(super) fn instance_fields(
        &self,
        id: usize,
        wait_flags: &HashMap<usize, Vec<String>>,
    ) -> Result<Option<Vec<String>>> {
        let test = match self.model.tests.get(&id) {
            Some(test) => test,
            None => return Ok(None),
        };
        let mut fields = vec![String::new(); INSTANCE_FIELDS];
        fields[0] = self
            .instance_names
            .get(&id)
            .cloned()
            .expect("every test must have a rendered UltraFLEX instance name");
        for (offset, name) in INSTANCE_COLUMNS.iter().enumerate() {
            fields[offset + 1] = param(test.get(name)?);
        }
        for arg in 0..=129 {
            let key = format!("arg{}", arg);
            if test.has_param(&key) {
                fields[13 + arg] = param(test.get(&key)?);
            }
        }
        if let Some(flags) = wait_flags.get(&id) {
            for flag in flags {
                let offset = match flag.to_ascii_lowercase().as_str() {
                    "a" => Some(0),
                    "b" => Some(1),
                    "c" => Some(2),
                    "d" => Some(3),
                    _ => None,
                };
                if let Some(offset) = offset {
                    fields[13 + 28 + offset] = "-1".to_string();
                }
            }
        }
        Ok(Some(fields))
    }
}
