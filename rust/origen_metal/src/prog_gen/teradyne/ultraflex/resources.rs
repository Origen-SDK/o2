use crate::prog_gen::IGXLResourceKind;
use crate::utils::file::{HashingWriter, PathAnchorContext};
use crate::Result;
use indexmap::{IndexMap, IndexSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_temp_token() -> String {
    format!(
        "{}_{}",
        std::process::id(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Clone)]
pub(super) struct ResourceRow {
    pub(super) sheet: String,
    pub(super) kind: IGXLResourceKind,
    pub(super) name: String,
    pub(super) values: IndexMap<String, Vec<String>>,
}

pub(super) struct ResourceGenerator {
    rows: Vec<ResourceRow>,
}

#[derive(Clone, Debug)]
pub(super) struct ResolvedResourceSheet {
    pub(super) sheet: String,
    pub(super) io_path: PathBuf,
    pub(super) display_path: PathBuf,
}

impl ResourceGenerator {
    pub(super) fn new(rows: Vec<ResourceRow>) -> Self {
        Self { rows }
    }

    /// Resolves a resource sheet name to `(io_path, display_path)`.
    ///
    /// Relative sheet names are joined onto `anchor.io_output_dir()` for I/O and
    /// `display_output_dir` for the returned path. Explicitly absolute sheet paths keep their
    /// exact absolute spelling for both I/O and display even when they happen to reside beneath
    /// `anchor.io_output_dir()`. Windows drive-relative sheet names (e.g. `C:specs.txt`) are
    /// resolved against the render-entry directory snapshot in `anchor` while preserving the
    /// caller-configured spelling for display.
    pub(super) fn resolve_sheet_paths(
        anchor: &PathAnchorContext,
        display_output_dir: &Path,
        sheet: &str,
    ) -> Result<(PathBuf, PathBuf)> {
        let mut sheet_path = PathBuf::from(sheet);
        if sheet_path.extension().is_none() {
            sheet_path.set_extension("txt");
        }
        if sheet_path.is_absolute() {
            return Ok((sheet_path.clone(), sheet_path));
        }
        let io_joined = anchor.io_output_dir().join(&sheet_path);
        if io_joined.is_absolute() {
            return Ok((io_joined, display_output_dir.join(&sheet_path)));
        }
        // Windows drive-relative sheet path (e.g. `C:specs.txt`): resolve to a full absolute I/O
        // path using the render-entry directory snapshot while preserving the caller-configured
        // spelling for display.
        let io_path = anchor.resolve_drive_relative(&sheet_path)?;
        Ok((io_path, sheet_path))
    }

    /// Resolves all unique resource sheet names once against `anchor` in first-seen order so the
    /// exact same absolute `io_path` is used for locking, file publication, and digest
    /// deduplication alongside `display_path`.
    pub(super) fn resolve_sheets(
        &self,
        anchor: &PathAnchorContext,
        display_output_dir: &Path,
    ) -> Result<Vec<ResolvedResourceSheet>> {
        let mut resource_sheets = vec![];
        for row in &self.rows {
            if !resource_sheets.contains(&row.sheet) {
                resource_sheets.push(row.sheet.clone());
            }
        }
        let mut resolved = Vec::with_capacity(resource_sheets.len());
        for sheet in resource_sheets {
            let (io_path, display_path) =
                Self::resolve_sheet_paths(anchor, display_output_dir, &sheet)?;
            resolved.push(ResolvedResourceSheet {
                sheet,
                io_path,
                display_path,
            });
        }
        Ok(resolved)
    }
}

#[derive(Default)]
pub(super) struct PartFileGuard {
    tracked: Vec<PathBuf>,
    created: Vec<PathBuf>,
}

impl PartFileGuard {
    pub(super) fn track(&mut self, path: PathBuf) {
        self.tracked.push(path);
    }

    fn mark_created(&mut self, path: PathBuf) {
        self.created.push(path);
    }

    pub(super) fn keep(&mut self, path: &Path) {
        self.tracked.retain(|tracked| tracked != path);
    }

    fn created(&self) -> &[PathBuf] {
        &self.created
    }

    fn is_empty(&self) -> bool {
        self.created.is_empty()
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        for path in &self.tracked {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl ResourceGenerator {
    #[cfg(test)]
    pub(super) fn render(self, output_dir: &Path) -> Result<Vec<PathBuf>> {
        let anchor = PathAnchorContext::capture(output_dir, None)?;
        let resolved_sheets = self.resolve_sheets(&anchor, output_dir)?;
        Ok(self
            .render_resolved_with_digests(anchor.io_output_dir(), &resolved_sheets, false)?
            .into_iter()
            .map(|(_, display_path, _)| display_path)
            .collect())
    }

    pub(super) fn render_resolved_with_digests(
        self,
        io_output_dir: &Path,
        resolved_sheets: &[ResolvedResourceSheet],
        compute_digests: bool,
    ) -> Result<Vec<(PathBuf, PathBuf, Option<String>)>> {
        let token = next_temp_token();
        let all_resource_rows = self.rows;
        let mut files = vec![];
        for (sheet_index, resolved) in resolved_sheets.iter().enumerate() {
            let rows = all_resource_rows
                .iter()
                .filter(|row| row.sheet == resolved.sheet)
                .cloned()
                .collect::<Vec<_>>();
            let mut parts = PartFileGuard::default();
            for (part_index, (suffix, writer)) in [
                (
                    "references",
                    ResourceGenerator::write_references
                        as fn(&[ResourceRow], &Path) -> Result<bool>,
                ),
                ("jobs", ResourceGenerator::write_jobs),
                ("global_specs", ResourceGenerator::write_global_specs),
                ("pinmap", ResourceGenerator::write_pinmap),
                ("levels", ResourceGenerator::write_levels),
                ("edgesets", ResourceGenerator::write_edgesets),
                ("timesets", ResourceGenerator::write_timesets),
                ("timesets_basic", ResourceGenerator::write_timesets_basic),
            ]
            .into_iter()
            .enumerate()
            {
                let path = io_output_dir.join(format!(
                    ".origen_uflex_{}_{}_{}_{}.part",
                    token, sheet_index, part_index, suffix
                ));
                parts.track(path.clone());
                if writer(&rows, &path)? {
                    parts.mark_created(path);
                }
            }
            for (part_index, (kind, suffix, title)) in [
                (IGXLResourceKind::ACSpecs, "ac_specs", "AC"),
                (IGXLResourceKind::DCSpecs, "dc_specs", "DC"),
            ]
            .into_iter()
            .enumerate()
            {
                let path = io_output_dir.join(format!(
                    ".origen_uflex_{}_{}_spec_{}_{}.part",
                    token, sheet_index, part_index, suffix
                ));
                parts.track(path.clone());
                if Self::write_specs(&rows, &path, kind, title)? {
                    parts.mark_created(path);
                }
            }
            if !parts.is_empty() {
                let io_sheet_path = resolved.io_path.clone();
                let display_sheet_path = resolved.display_path.clone();
                if let Some(parent) = io_sheet_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                parts.track(io_sheet_path.clone());
                let mut output = HashingWriter::with_hashing(
                    std::fs::File::create(&io_sheet_path)?,
                    compute_digests,
                );
                for part in parts.created() {
                    let mut input = std::fs::File::open(part)?;
                    std::io::copy(&mut input, &mut output)?;
                    std::fs::remove_file(part)?;
                }
                let digest = output.finish_optional()?;
                parts.keep(&io_sheet_path);
                files.push((io_sheet_path, display_sheet_path, digest));
            }
        }
        Ok(files)
    }

    fn write_references(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::References)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(file, "DTReferencesSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tReferences")?;
        writeln!(file)?;
        writeln!(file, "\tFile Path\tComment\t")?;
        for row in rows {
            writeln!(
                file,
                "\t{}\t{}",
                row.name,
                resource_value(&row.values, "comment")
            )?;
        }
        Ok(true)
    }

    fn write_jobs(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::Jobs)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(
            file,
            "DTJobListSheet,version=2.5:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tJob List"
        )?;
        writeln!(file)?;
        writeln!(file, "\t\tSheet Parameters\t")?;
        writeln!(file, "\tJob Name\tPin Map\tTest Instances\tFlow Table\tAC Specs\tDC Specs\tPattern Sets\tPattern Groups\tBin Table\tCharacterization\tTest Procedures\tMixed Signal Timing\tWave Definitions\tPsets\tSignals\tPort Map\tFractional Bus\tConcurrent Sequence\tComment")?;
        let columns = [
            "pinmap",
            "instances",
            "flows",
            "ac_specs",
            "dc_specs",
            "patsets",
            "patgroups",
            "bintables",
            "cz",
            "test_procs",
            "mix_sig_timing",
            "wave_defs",
            "signals",
            "port_map",
            "fract_bus",
            "concurrent_seq",
            "comment",
        ];
        for row in rows {
            let mut fields = vec![row.name.clone()];
            fields.extend(
                columns
                    .iter()
                    .map(|column| resource_value(&row.values, column)),
            );
            writeln!(file, "\t{}", fields.join("\t"))?;
        }
        Ok(true)
    }

    fn write_global_specs(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::GlobalSpecs)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(file, "DTGlobalSpecSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tGlobal Specs")?;
        writeln!(file)?;
        writeln!(file, "\tSymbol\tJob\tValue\tComment")?;
        writeln!(file, "\tVcl_default\t\t-1\tDetector clamp voltage low")?;
        writeln!(file, "\tVch_default\t\t6\tDetector clamp voltage high")?;
        writeln!(file, "\tVph_default\t\t5\t")?;
        let mut rows = rows;
        rows.sort_by(|left, right| left.name.cmp(&right.name));
        for row in rows {
            writeln!(
                file,
                "\t{}\t{}\t{}\t{}",
                row.name,
                resource_value(&row.values, "job"),
                uflex_expression(&resource_value(&row.values, "value"), false),
                resource_value(&row.values, "comment")
            )?;
        }
        Ok(true)
    }

    pub(super) fn write_specs(
        resource_rows: &[ResourceRow],
        path: &Path,
        kind: IGXLResourceKind,
        title: &str,
    ) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == kind)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut specsets = IndexSet::new();
        for row in &rows {
            specsets.insert(resource_value(&row.values, "specset"));
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(
            file,
            "DT{}SpecSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\t{} Specs",
            title, title
        )?;
        writeln!(file)?;
        let names = specsets
            .iter()
            .map(|name| format!("{}\t\t\t", name))
            .collect::<String>();
        writeln!(file, "\t\t\tSelector\t\t{}", names)?;
        writeln!(
            file,
            "\tSymbol\tValue\tName\tVal\t{}Comment",
            "Typ\tMin\tMax\t".repeat(specsets.len())
        )?;

        let mut keys = IndexSet::new();
        for row in &rows {
            keys.insert((row.name.clone(), resource_value(&row.values, "selector")));
        }
        let mut keys = keys.into_iter().collect::<Vec<_>>();
        keys.sort();
        for (symbol, selector) in keys {
            let mut category: Option<(&str, &str)> = None;
            let mut fields = vec![symbol.clone(), String::new(), selector.clone()];
            for specset in &specsets {
                let matching = rows.iter().find(|row| {
                    row.name == symbol
                        && resource_value(&row.values, "selector") == selector
                        && resource_value(&row.values, "specset") == *specset
                });
                if let Some(row) = matching {
                    let current_category = spec_category(&row.values);
                    if let Some((previous_category, previous_specset)) = category {
                        if previous_category != current_category {
                            bail!(
                                "UltraFLEX {} spec '{}' selector '{}' uses inconsistent categories across specsets: '{}' resolves to {} while '{}' resolves to {}",
                                title,
                                symbol,
                                selector,
                                previous_specset,
                                previous_category,
                                specset,
                                current_category,
                            )
                        }
                    } else {
                        category = Some((current_category, specset));
                    }
                    fields.push(uflex_spec_expression(&resource_value(&row.values, "typ")));
                    fields.push(uflex_spec_expression(&resource_value(&row.values, "min")));
                    fields.push(uflex_spec_expression(&resource_value(&row.values, "max")));
                } else {
                    fields.extend(["0".to_string(), "0".to_string(), "0".to_string()]);
                }
            }
            fields.insert(
                3,
                category
                    .map(|(category, _)| category)
                    .unwrap_or("Typ")
                    .to_string(),
            );
            let comment = rows
                .iter()
                .find(|row| {
                    row.name == symbol && resource_value(&row.values, "selector") == selector
                })
                .map(|row| resource_value(&row.values, "comment"))
                .unwrap_or_default();
            fields.push(comment);
            writeln!(file, "\t{}", fields.join("\t"))?;
        }
        Ok(true)
    }

    fn write_pinmap(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::Pinmap)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(
            file,
            "DTPinMap,version=2.1:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tPin Map"
        )?;
        writeln!(file, "\t\t\tUSL Tag:\t")?;
        writeln!(file, "\tGroup Name\tPin Name\tType\tComment")?;
        for wanted_kind in ["power", "utility", "pin", "group"] {
            let mut previous_group = String::new();
            for row in rows
                .iter()
                .filter(|row| resource_value(&row.values, "kind") == wanted_kind)
            {
                let group = resource_value(&row.values, "group");
                let mut pin_type = resource_value(&row.values, "type");
                if wanted_kind == "group" && group == previous_group {
                    pin_type.clear();
                }
                writeln!(
                    file,
                    "\t{}\t{}\t{}\t{}",
                    group,
                    row.name,
                    pin_type,
                    resource_value(&row.values, "comment")
                )?;
                previous_group = group;
            }
        }
        Ok(true)
    }

    fn write_levels(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::Levels)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        writeln!(
            file,
            "DTLevelSheet,version=2.1:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tPin Levels"
        )?;
        writeln!(file)?;
        writeln!(file, "\tPin/Group\tSeq.\tParameter\tValue\tComment")?;
        for row in rows {
            writeln!(
                file,
                "\t{}\t\t{}\t{}\t{}",
                row.name,
                resource_value(&row.values, "parameter"),
                uflex_expression(&resource_value(&row.values, "value"), false),
                resource_value(&row.values, "comment")
            )?;
        }
        Ok(true)
    }

    fn write_edgesets(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::Edgesets)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        let timing_mode = resource_value(&rows[0].values, "timing_mode");
        writeln!(file, "DTEdgesetSheet,version=2.3:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tEdge Sets")?;
        writeln!(file)?;
        writeln!(file, "\tTiming Mode:\t{}", timing_mode)?;
        writeln!(file, "\tTime Domain:\t\t\t\tStrobe Ref Setup Name:")?;
        writeln!(file)?;
        writeln!(
            file,
            "\t\t\tData\t\tDrive\t\t\t\tCompare\t\t\t\tEdge Resolution"
        )?;
        writeln!(file, "\tPin/Group\tEdge Set\tSrc\tFmt\tOn\tData\tReturn\tOff\tMode\tOpen\tClose\tRef Offset\tMode\tComment")?;
        let columns = [
            "edgeset",
            "src",
            "format",
            "drive_on",
            "drive_data",
            "drive_return",
            "drive_off",
            "compare_mode",
            "compare_open",
            "compare_close",
        ];
        for row in rows {
            let mut fields = vec![row.name.clone()];
            for name in columns {
                let value = resource_value(&row.values, name);
                fields.push(
                    if matches!(
                        name,
                        "drive_on"
                            | "drive_data"
                            | "drive_return"
                            | "drive_off"
                            | "compare_open"
                            | "compare_close"
                    ) {
                        uflex_expression(&value, true)
                    } else {
                        value
                    },
                );
            }
            fields.push(String::new());
            fields.push(resource_value(&row.values, "resolution"));
            fields.push(resource_value(&row.values, "comment"));
            writeln!(file, "\t{}", fields.join("\t"))?;
        }
        Ok(true)
    }

    fn write_timesets(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::Timesets)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        let timing_mode = resource_value(&rows[0].values, "timing_mode");
        writeln!(file, "DTTimesetSheet,version=2.1:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tTime Sets")?;
        writeln!(file)?;
        writeln!(
            file,
            "\tTiming Mode:\t{}\t\tMaster Timeset Name:\t",
            timing_mode
        )?;
        writeln!(file, "\tTime Domain:\t")?;
        writeln!(file)?;
        writeln!(file, "\t\t\tCycle\tPin/Group")?;
        writeln!(
            file,
            "\tTime Set\tPeriod\tName\tClock Period\tSetup\tEdge Set\tComment"
        )?;
        for row in rows {
            writeln!(
                file,
                "\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                row.name,
                uflex_expression(&resource_value(&row.values, "period"), false),
                resource_value(&row.values, "pin"),
                uflex_expression(&resource_value(&row.values, "clock_period"), false),
                resource_value(&row.values, "setup"),
                resource_value(&row.values, "edgeset"),
                resource_value(&row.values, "comment")
            )?;
        }
        Ok(true)
    }

    fn write_timesets_basic(resource_rows: &[ResourceRow], path: &Path) -> Result<bool> {
        let rows = resource_rows
            .iter()
            .filter(|row| row.kind == IGXLResourceKind::TimesetsBasic)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(false);
        }
        let mut file = std::fs::File::create(path)?;
        let timing_mode = resource_value(&rows[0].values, "timing_mode");
        writeln!(file, "DTTimesetBasicSheet,version=2.3:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tTime Sets (Basic)")?;
        writeln!(file)?;
        writeln!(
            file,
            "\tTiming Mode:\t{}\t\tMaster Timeset Name:\t",
            timing_mode
        )?;
        writeln!(file, "\tTime Domain:\t\t\tStrobe Ref Setup Name:")?;
        writeln!(file)?;
        writeln!(
            file,
            "\t\tCycle\tPin/Group\t\t\tData\t\tDrive\t\t\t\tCompare\t\t\t\tEdge Resolution"
        )?;
        writeln!(file, "\tTime Set\tPeriod\tName\tClock Period\tSetup\tSrc\tFmt\tOn\tData\tReturn\tOff\tMode\tOpen\tClose\tRef Offset\tMode\tComment")?;
        let columns = [
            "period",
            "pin",
            "clock_period",
            "setup",
            "src",
            "format",
            "drive_on",
            "drive_data",
            "drive_return",
            "drive_off",
            "compare_mode",
            "compare_open",
            "compare_close",
        ];
        for row in rows {
            let mut fields = vec![row.name.clone()];
            for column in columns {
                let value = resource_value(&row.values, column);
                fields.push(match column {
                    "period" | "clock_period" => uflex_expression(&value, false),
                    "drive_on" | "drive_data" | "drive_return" | "drive_off" | "compare_open"
                    | "compare_close" => uflex_expression(&value, true),
                    _ => value,
                });
            }
            fields.push(String::new());
            fields.push(resource_value(&row.values, "resolution"));
            fields.push(resource_value(&row.values, "comment"));
            writeln!(file, "\t{}", fields.join("\t"))?;
        }
        Ok(true)
    }
}
fn resource_value(values: &IndexMap<String, Vec<String>>, name: &str) -> String {
    values.get(name).map(|v| v.join(",")).unwrap_or_default()
}

pub(super) fn uflex_expression(value: &str, disable_when_empty: bool) -> String {
    let value = value.trim();
    if value.is_empty() {
        if disable_when_empty {
            "disable".to_string()
        } else {
            String::new()
        }
    } else if value.starts_with('=') || value == "0" || value.eq_ignore_ascii_case("disable") {
        value.to_string()
    } else {
        format!("={}", value)
    }
}

pub(super) fn uflex_spec_expression(value: &str) -> String {
    if value.trim().is_empty() {
        "0".to_string()
    } else {
        uflex_expression(value, false)
    }
}

fn spec_category(values: &IndexMap<String, Vec<String>>) -> &'static str {
    if !resource_value(values, "max").is_empty() {
        "Max"
    } else if !resource_value(values, "min").is_empty() {
        "Min"
    } else {
        "Typ"
    }
}
