use super::*;
use crate::prog_gen::{
    BinType, FlowCondition, FlowID, IGXLResource, IGXLResourceKind, Limit, LimitSelector,
    LimitType, Model, ParamValue, PatternGroupType, ResourcesType, SupportedTester, PGM,
};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::path::PathBuf;
use tempfile::tempdir;

fn find_flow_row<'a>(flow: &'a str, opcode: &str, parameter: &str) -> Vec<&'a str> {
    flow.lines()
        .map(|line| line.split('\t').skip(1).collect::<Vec<_>>())
        .find(|columns| {
            (columns.len() == 32 || columns.len() == BASIC_FLOW_FIELDS - 1)
                && columns[5] == opcode
                && columns[6] == parameter
        })
        .unwrap_or_else(|| panic!("expected flow row {} {}", opcode, parameter))
}

#[test]
fn renders_flow_conditions_and_core_worksheets() -> Result<()> {
    let reference_values = IndexMap::from([("comment".to_string(), vec!["Block1".to_string()])]);
    let job_values = IndexMap::from([
        ("pinmap".to_string(), vec!["pinmap_test".to_string()]),
        (
            "instances".to_string(),
            vec!["prb1_instances".to_string(), "global_instances".to_string()],
        ),
        ("flows".to_string(), vec!["prb1_flow".to_string()]),
    ]);
    let global_spec_values = IndexMap::from([
        ("value".to_string(), vec!["=17".to_string()]),
        ("job".to_string(), vec!["FT".to_string()]),
        ("comment".to_string(), vec!["entering spec1".to_string()]),
    ]);
    let ac_spec_values = IndexMap::from([
        ("specset".to_string(), vec!["func_100MHz".to_string()]),
        ("selector".to_string(), vec!["nom".to_string()]),
        ("typ".to_string(), vec!["=10*ns".to_string()]),
        ("min".to_string(), vec!["=9*ns".to_string()]),
        ("max".to_string(), vec!["=11*ns".to_string()]),
    ]);
    let dc_spec_values = IndexMap::from([
        ("specset".to_string(), vec!["power_down_levels".to_string()]),
        ("selector".to_string(), vec!["nom".to_string()]),
        ("typ".to_string(), vec!["=0.2*V".to_string()]),
        ("min".to_string(), vec!["=0.1*V".to_string()]),
        ("max".to_string(), vec!["=0.3*V".to_string()]),
    ]);
    let pin_values = IndexMap::from([
        ("kind".to_string(), vec!["power".to_string()]),
        ("group".to_string(), vec![String::new()]),
        ("type".to_string(), vec!["Power".to_string()]),
        ("comment".to_string(), vec!["# vdd1".to_string()]),
    ]);
    let level_values = IndexMap::from([
        ("parameter".to_string(), vec!["VMain".to_string()]),
        ("value".to_string(), vec!["=_vdd_main_val".to_string()]),
        ("comment".to_string(), vec![String::new()]),
    ]);
    let edgeset_values = IndexMap::from([
        ("edgeset".to_string(), vec!["es1".to_string()]),
        ("src".to_string(), vec!["PAT".to_string()]),
        ("format".to_string(), vec!["NR".to_string()]),
        ("drive_on".to_string(), vec!["=0*ns".to_string()]),
        ("drive_data".to_string(), vec!["=1*ns".to_string()]),
        ("drive_return".to_string(), vec![String::new()]),
        ("drive_off".to_string(), vec![String::new()]),
        ("compare_mode".to_string(), vec!["Edge".to_string()]),
        ("compare_open".to_string(), vec!["=2*ns".to_string()]),
        ("compare_close".to_string(), vec!["=3*ns".to_string()]),
        ("resolution".to_string(), vec![String::new()]),
        ("timing_mode".to_string(), vec!["Machine".to_string()]),
    ]);
    let timeset_values = IndexMap::from([
        ("period".to_string(), vec!["=10*ns".to_string()]),
        ("pin".to_string(), vec!["tclk".to_string()]),
        ("edgeset".to_string(), vec!["es1".to_string()]),
        ("clock_period".to_string(), vec!["=10*ns".to_string()]),
        ("setup".to_string(), vec!["clock".to_string()]),
        ("timing_mode".to_string(), vec!["Machine".to_string()]),
    ]);
    let timeset_basic_values = IndexMap::from([
        ("period".to_string(), vec!["=10*ns".to_string()]),
        ("pin".to_string(), vec!["tclk".to_string()]),
        ("clock_period".to_string(), vec!["=10*ns".to_string()]),
        ("setup".to_string(), vec!["clock".to_string()]),
        ("src".to_string(), vec!["PAT".to_string()]),
        ("format".to_string(), vec!["NR".to_string()]),
        ("drive_on".to_string(), vec!["=0*ns".to_string()]),
        ("drive_data".to_string(), vec!["=1*ns".to_string()]),
        ("drive_return".to_string(), vec![String::new()]),
        ("drive_off".to_string(), vec![String::new()]),
        ("compare_mode".to_string(), vec!["Edge".to_string()]),
        ("compare_open".to_string(), vec!["=2*ns".to_string()]),
        ("compare_close".to_string(), vec!["=3*ns".to_string()]),
        ("resolution".to_string(), vec![String::new()]),
        ("timing_mode".to_string(), vec!["Machine".to_string()]),
    ]);
    let flow = node!(PGM::Flow, "prb1".to_string() =>
        node!(PGM::Group, "func_group".to_string(), Some(SupportedTester::ULTRAFLEX), crate::prog_gen::GroupType::Test, None =>
            node!(PGM::DefTest, 1, "func_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
            node!(PGM::DefTest, 7, "func_ins_duplicate".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
            node!(PGM::DefTest, 8, "func_ins_variant".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string())
        ),
        node!(PGM::DefTestInv, 2, "func".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 2, 1),
        node!(PGM::SetAttr, 1, "pattern".to_string(), Some(ParamValue::Any("func_pset".to_string())), false),
        node!(PGM::SetAttr, 7, "pattern".to_string(), Some(ParamValue::Any("func_pset".to_string())), false),
        node!(PGM::SetAttr, 8, "pattern".to_string(), Some(ParamValue::Any("func_variant_pset".to_string())), false),
        node!(PGM::SetAttr, 2, "bin".to_string(), Some(ParamValue::Any("3".to_string())), false),
        node!(PGM::SetAttr, 2, "softbin".to_string(), Some(ParamValue::Any("100".to_string())), false),
        node!(PGM::SetLimit, None, Some(2), LimitSelector::Lo, Some(Limit { kind: LimitType::GTE, value: ParamValue::Float(-2.0), unit: Some("V".to_string()) })),
        node!(PGM::SetLimit, None, Some(2), LimitSelector::Hi, Some(Limit { kind: LimitType::LTE, value: ParamValue::Float(2.0), unit: Some("V".to_string()) })),
        node!(PGM::DefSubTest, 1, "lim1".to_string(), Some(1001),
            Some(Limit { kind: LimitType::GTE, value: ParamValue::Float(-1.0), unit: Some("V".to_string()) }),
            Some(Limit { kind: LimitType::LTE, value: ParamValue::Float(1.0), unit: Some("V".to_string()) })),
        node!(PGM::DefTest, 6, "custom_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 6, "test_name".to_string(), Some(ParamValue::Any("custom_ins".to_string())), false),
        node!(PGM::SetAttr, 6, "proc_name".to_string(), Some(ParamValue::Any("MyCustomProcedure".to_string())), false),
        node!(PGM::PatternGroup, 3, "func_pset".to_string(), SupportedTester::ULTRAFLEX, Some(PatternGroupType::Patset)),
        node!(PGM::PushPattern, 3, "func.PAT".to_string(), None),
        node!(PGM::PatternGroup, 4, "legacy_group".to_string(), SupportedTester::ULTRAFLEX, Some(PatternGroupType::Patgroup)),
        node!(PGM::PushPattern, 4, "legacy.PAT".to_string(), None),
        node!(PGM::PatternGroup, 5, "subroutines".to_string(), SupportedTester::ULTRAFLEX, Some(PatternGroupType::Patsubr)),
        node!(PGM::PushPattern, 5, "nvm_global_subs.PAT".to_string(), None),
        node!(PGM::Condition, FlowCondition::IfJob(vec!["prb1".to_string()]) =>
            node!(PGM::Test, 2, FlowID::from_str("func"))
        ),
        node!(PGM::TestStr, "guarded".to_string(), FlowID::from_str("guarded"), None, None, Some(10) =>
            node!(PGM::OnFailed, FlowID::from_str("guarded") =>
                node!(PGM::Bin, 5, Some(50), BinType::Bad)
            )
        ),
        node!(PGM::Condition, FlowCondition::UnlessEnable(vec!["quick".to_string()]) =>
            node!(PGM::Log, "slow path".to_string())
        ),
        node!(PGM::Group, "group1".to_string(), None, crate::prog_gen::GroupType::Flow, Some(FlowID::from_str("group1")) =>
            node!(PGM::TestStr, "group_test1".to_string(), FlowID::from_str("group_test1"), None, None, Some(20)),
            node!(PGM::TestStr, "group_test2".to_string(), FlowID::from_str("group_test2"), None, None, Some(21))
        ),
        node!(PGM::Condition, FlowCondition::IfFailed(vec![FlowID::from_str("group1")]) =>
            node!(PGM::Log, "group failed".to_string())
        ),
        node!(PGM::ResourcesFilename, "shared".to_string(), ResourcesType::All),
        node!(PGM::IGXLResource, IGXLResource::new("references", ".\\inc\\file1.xla".to_string(), reference_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("jobs", "FT".to_string(), job_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("global_specs", "spec1".to_string(), global_spec_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("ac_specs", "cycle".to_string(), ac_spec_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("dc_specs", "vdd_main_val".to_string(), dc_spec_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("pinmap", "vdd1".to_string(), pin_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("levels", "vdd1".to_string(), level_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("edgesets", "tclk".to_string(), edgeset_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("timesets", "t1".to_string(), timeset_values)?),
        node!(PGM::IGXLResource, IGXLResource::new("timesets_basic", "t1".to_string(), timeset_basic_values)?),
        node!(PGM::Log, "done".to_string())
    );
    let mut ast = crate::ast::AST::new();
    ast.start(flow);
    let (ast, model) = process_flow(
        &ast,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let dir = tempdir()?;
    let (_model, mut files, rows, patterns) = render_flow(&ast, dir.path(), model, "prb1")?;
    files.append(&mut ResourceGenerator::new(rows).render(dir.path())?);
    files.push(write_referenced_list(dir.path(), patterns)?.unwrap());
    assert_eq!(files.len(), 7);
    assert!(!dir.path().join(".origen_uflex_referenced.part").exists());
    let flow = std::fs::read_to_string(dir.path().join("prb1_flow.txt"))?;
    let columns = find_flow_row(&flow, "Test-defer-limits", "func_group_v1");
    assert_eq!(columns.len(), 32);
    assert_eq!(columns[2], "PRB1");
    assert_eq!(columns[7], "func");
    assert_eq!(columns[9], "-2");
    assert_eq!(columns[10], "2");
    assert_eq!(columns[12], "V");
    assert_eq!(columns[15], "3");
    assert_eq!(columns[17], "100");
    assert_eq!(columns[18], "Fail");
    let columns = find_flow_row(&flow, "Use-Limit", "func_group_v1");
    assert_eq!(columns[7], "lim1");
    assert_eq!(columns[8], "1001");
    assert_eq!(columns[9], "-1");
    assert_eq!(columns[10], "1");
    let columns = find_flow_row(&flow, "Test", "guarded");
    assert_eq!(columns[7], "guarded");
    assert_eq!(columns[8], "10");
    assert_eq!(columns[20], "guarded_FAILED");
    let columns = find_flow_row(&flow, "goto", "ORIGEN_SKIP_1");
    assert_eq!(columns[1], "quick");
    let columns = find_flow_row(&flow, "nop", "");
    assert_eq!(columns[0], "ORIGEN_SKIP_1");
    let columns = find_flow_row(&flow, "flag-false", "group1_FAILED");
    assert_eq!(columns[5], "flag-false");
    let columns = find_flow_row(&flow, "flag-true", "group1_PASSED");
    assert_eq!(columns[5], "flag-true");
    let instances = std::fs::read_to_string(dir.path().join("prb1_instances.txt"))?;
    assert!(instances.contains("\tfunc_group_v1\tVBT\tFunctional_T\tExcel Macro"));
    assert!(instances.contains("\tfunc_group_v2\tVBT\tFunctional_T\tExcel Macro"));
    assert_eq!(instances.matches("\tfunc_group_v1\t").count(), 1);
    assert!(instances.contains("\tcustom_ins\tOther\tMyCustomProcedure\tVB DLL"));
    let patsets = std::fs::read_to_string(dir.path().join("prb1_patsets.txt"))?;
    assert!(patsets.contains("\tfunc_pset\t\t\tfunc.PAT\tYes"));
    let shared = std::fs::read_to_string(dir.path().join("shared.txt"))?;
    assert!(shared.contains("\t.\\inc\\file1.xla\tBlock1"));
    assert!(shared.contains("\tFT\tpinmap_test\tprb1_instances,global_instances\tprb1_flow"));
    let patgroups = std::fs::read_to_string(dir.path().join("prb1_patgroups.txt"))?;
    assert!(patgroups.contains("ULTRAFLEX DOES NOT SUPPORT PATTERN GROUP SHEETS!!"));
    let patsubrs = std::fs::read_to_string(dir.path().join("prb1_patsubrs.txt"))?;
    assert!(patsubrs.contains("\tnvm_global_subs.PAT\t"));
    assert!(shared.contains("\tspec1\tFT\t=17\tentering spec1"));
    assert!(shared.contains("\tcycle\t\tnom\tMax\t=10*ns\t=9*ns\t=11*ns"));
    assert!(shared.contains("\tvdd_main_val\t\tnom\tMax\t=0.2*V\t=0.1*V\t=0.3*V"));
    assert!(shared.contains("\t\tvdd1\tPower\t# vdd1"));
    assert!(shared.contains("\tvdd1\t\tVMain\t=_vdd_main_val\t"));
    assert!(shared.contains("\ttclk\tes1\tPAT\tNR\t=0*ns\t=1*ns"));
    assert!(shared.contains("\tt1\t=10*ns\ttclk\t=10*ns\tclock\tes1"));
    assert!(shared.contains("\tt1\t=10*ns\ttclk\t=10*ns\tclock\tPAT\tNR"));

    if let Ok(capture_dir) = std::env::var("O2_UFLEX_CAPTURE_DIR") {
        let capture_dir = PathBuf::from(capture_dir);
        std::fs::create_dir_all(&capture_dir)?;
        for file in &files {
            if let Some(name) = file.file_name() {
                std::fs::copy(file, capture_dir.join(name))?;
            }
        }
    }
    let approved_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_apps/python_app/approved/ultraflex/test_program");
    if std::env::var_os("O2_UFLEX_UPDATE_GOLDENS").is_some() {
        std::fs::create_dir_all(&approved_dir)?;
        for generated_path in &files {
            let name = generated_path.file_name().expect("generated file name");
            std::fs::copy(generated_path, approved_dir.join(name))?;
        }
    } else {
        for generated_path in &files {
            let name = generated_path.file_name().expect("generated file name");
            let generated = std::fs::read_to_string(generated_path)?;
            let approved = std::fs::read_to_string(approved_dir.join(name))?;
            assert_eq!(
                normalize_line_endings(&generated),
                normalize_line_endings(&approved),
                "UltraFLEX golden mismatch for {:?}",
                name
            );
        }
    }
    Ok(())
}

fn spec_row(kind: IGXLResourceKind, name: &str, values: &[(&str, &str)]) -> ResourceRow {
    ResourceRow {
        sheet: "GLS_insertion1".to_string(),
        kind,
        name: name.to_string(),
        values: values
            .iter()
            .map(|(key, value)| (key.to_string(), vec![value.to_string()]))
            .collect(),
    }
}

fn global_spec_rows() -> Vec<ResourceRow> {
    vec![
        spec_row(
            IGXLResourceKind::GlobalSpecs,
            "core_clamp",
            &[
                ("value", "=_VDD_CORE_amps * 25"),
                ("comment", "Clamp - 10 A"),
            ],
        ),
        spec_row(
            IGXLResourceKind::GlobalSpecs,
            "CLK_Frequency",
            &[("value", "100000000")],
        ),
    ]
}

#[test]
fn global_spec_sheets_have_default_rows_sorted_formulas_by_default() -> Result<()> {
    let dir = tempdir()?;
    let files = ResourceGenerator::new(global_spec_rows())
        .with_options(resources::SpecSheetOptions::default())
        .render(dir.path())?;
    assert_eq!(
        normalize_line_endings(&std::fs::read_to_string(&files[0])?),
        "DTGlobalSpecSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tGlobal Specs\n\
         \n\
         \tSymbol\tJob\tValue\tComment\n\
         \tVcl_default\t\t-1\tDetector clamp voltage low\n\
         \tVch_default\t\t6\tDetector clamp voltage high\n\
         \tVph_default\t\t5\t\n\
         \tCLK_Frequency\t\t=100000000\t\n\
         \tcore_clamp\t\t=_VDD_CORE_amps * 25\tClamp - 10 A\n"
    );
    Ok(())
}

#[test]
fn global_spec_sheets_can_hold_only_their_specs_in_order_as_given() -> Result<()> {
    let dir = tempdir()?;
    let files = ResourceGenerator::new(global_spec_rows())
        .with_options(resources::SpecSheetOptions {
            global_spec_defaults: false,
            sort_global_specs: false,
            values_as_given: true,
        })
        .render(dir.path())?;
    assert_eq!(files, vec![dir.path().join("GLS_insertion1.txt")]);
    assert_eq!(
        normalize_line_endings(&std::fs::read_to_string(&files[0])?),
        "DTGlobalSpecSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tGlobal Specs\n\
         \n\
         \tSymbol\tJob\tValue\tComment\n\
         \tcore_clamp\t\t=_VDD_CORE_amps * 25\tClamp - 10 A\n\
         \tCLK_Frequency\t\t100000000\t\n"
    );
    Ok(())
}

#[test]
fn global_spec_sheet_options_are_independent() -> Result<()> {
    let header = "DTGlobalSpecSheet,version=2.0:platform=Jaguar:toprow=-1:leftcol=-1:rightcol=-1\tGlobal Specs\n\
                  \n\
                  \tSymbol\tJob\tValue\tComment\n";
    let defaults = "\tVcl_default\t\t-1\tDetector clamp voltage low\n\
                    \tVch_default\t\t6\tDetector clamp voltage high\n\
                    \tVph_default\t\t5\t\n";
    let clamp = "\tcore_clamp\t\t=_VDD_CORE_amps * 25\tClamp - 10 A\n";
    let frequency = |value: &str| format!("\tCLK_Frequency\t\t{}\t\n", value);
    for (options, expected) in [
        // The default rows, in definition order
        (
            resources::SpecSheetOptions {
                sort_global_specs: false,
                ..Default::default()
            },
            format!("{}{}{}{}", header, defaults, clamp, frequency("=100000000")),
        ),
        // No default rows, sorted
        (
            resources::SpecSheetOptions {
                global_spec_defaults: false,
                ..Default::default()
            },
            format!("{}{}{}", header, frequency("=100000000"), clamp),
        ),
        // The default rows, sorted, values as given
        (
            resources::SpecSheetOptions {
                values_as_given: true,
                ..Default::default()
            },
            format!("{}{}{}{}", header, defaults, frequency("100000000"), clamp),
        ),
    ] {
        let dir = tempdir()?;
        let files = ResourceGenerator::new(global_spec_rows())
            .with_options(options)
            .render(dir.path())?;
        assert_eq!(
            normalize_line_endings(&std::fs::read_to_string(&files[0])?),
            expected,
            "with {:?}",
            options
        );
    }
    Ok(())
}

#[test]
fn ac_and_dc_spec_values_can_be_written_as_given() -> Result<()> {
    let rows = vec![spec_row(
        IGXLResourceKind::DCSpecs,
        "VDD_CORE",
        &[
            ("specset", "default"),
            ("selector", "nom"),
            ("typ", "1.7"),
            ("min", "1.5"),
            ("max", "=_VDD_CORE_max"),
        ],
    )];
    for (as_given, expected) in [
        (false, "\t=1.7\t=1.5\t=_VDD_CORE_max\t"),
        (true, "\t1.7\t1.5\t=_VDD_CORE_max\t"),
    ] {
        let dir = tempdir()?;
        let files = ResourceGenerator::new(rows.clone())
            .with_options(resources::SpecSheetOptions {
                values_as_given: as_given,
                ..Default::default()
            })
            .render(dir.path())?;
        let sheet = std::fs::read_to_string(&files[0])?;
        assert!(
            sheet
                .lines()
                .any(|line| line.starts_with("\tVDD_CORE\t") && line.ends_with(expected)),
            "expected a VDD_CORE row ending {:?}, its comment empty, in:\n{}",
            expected,
            sheet
        );
    }
    Ok(())
}

#[test]
fn aggregates_shared_resources_from_multiple_flows() -> Result<()> {
    let rows = vec![
        ResourceRow {
            sheet: "shared".to_string(),
            kind: IGXLResourceKind::References,
            name: "flow1.xla".to_string(),
            values: IndexMap::from([("comment".to_string(), vec!["flow 1".to_string()])]),
        },
        ResourceRow {
            sheet: "shared".to_string(),
            kind: IGXLResourceKind::References,
            name: "flow2.xla".to_string(),
            values: IndexMap::from([("comment".to_string(), vec!["flow 2".to_string()])]),
        },
    ];
    let dir = tempdir()?;
    let files = ResourceGenerator::new(rows).render(dir.path())?;
    assert_eq!(files, vec![dir.path().join("shared.txt")]);
    let references = std::fs::read_to_string(&files[0])?;
    assert!(references.contains("\tflow1.xla\tflow 1"));
    assert!(references.contains("\tflow2.xla\tflow 2"));
    Ok(())
}

#[test]
fn one_neutral_flow_targets_ultraflex_and_v93k() -> Result<()> {
    let source = node!(PGM::Flow, "multi_target".to_string() =>
        node!(PGM::Log, "shared step".to_string()),
        node!(PGM::TesterEq, vec![SupportedTester::ULTRAFLEX] =>
            node!(PGM::TestStr, "uflex_only".to_string(), FlowID::from_str("uflex_only"), None, None, Some(10))
        ),
        node!(PGM::TesterEq, vec![SupportedTester::V93KSMT8] =>
            node!(PGM::TestStr, "v93k_only".to_string(), FlowID::from_str("v93k_only"), None, None, Some(20))
        )
    );
    let mut source_ast = crate::ast::AST::new();
    source_ast.start(source);

    let (uflex_ast, uflex_model) = process_flow(
        &source_ast,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let uflex_dir = tempdir()?;
    let (_, _, _, _) = render_flow(&uflex_ast, uflex_dir.path(), uflex_model, "multi_target")?;
    let uflex = std::fs::read_to_string(uflex_dir.path().join("multi_target_flow.txt"))?;
    assert!(uflex.contains("shared step"));
    assert!(uflex.contains("uflex_only"));
    assert!(!uflex.contains("v93k_only"));

    let (v93k_ast, v93k_model) = process_flow(
        &source_ast,
        Model::new(SupportedTester::V93KSMT8),
        SupportedTester::V93KSMT8,
        true,
    )?;
    let v93k_dir = tempdir()?;
    let (_, v93k_files) = crate::prog_gen::advantest::smt8::processors::flow_generator::run(
        &v93k_ast,
        v93k_dir.path(),
        v93k_model,
    )?;
    let v93k_path = v93k_files
        .iter()
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("flow"))
        .expect("expected SMT8 flow output");
    let v93k = std::fs::read_to_string(v93k_path)?;
    assert!(v93k.contains("shared step"));
    assert!(v93k.contains("v93k_only"));
    assert!(!v93k.contains("uflex_only"));
    Ok(())
}

#[test]
fn renders_supported_control_opcodes_and_rejects_unsupported_ones() -> Result<()> {
    assert_eq!(resources::uflex_expression("10*ns", false), "=10*ns");
    assert_eq!(resources::uflex_expression("=10*ns", false), "=10*ns");
    assert_eq!(resources::uflex_expression("", true), "disable");
    assert_eq!(resources::uflex_expression("", false), "");
    assert_eq!(resources::uflex_spec_value("", "0", false), "0");
    assert_eq!(normalize_line_endings("a\r\nb\r\n"), "a\nb\n");
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    model.create_flow("control")?;
    let mut generator = FlowGenerator::new(model);
    let supported = node!(PGM::Flow, "control".to_string() =>
        node!(PGM::Label, "RETRY".to_string()),
        node!(PGM::Goto, "RETRY".to_string()),
        node!(PGM::Comment, "retry loop".to_string()),
        node!(PGM::Condition, FlowCondition::IfFlag(vec!["FLAG1".to_string(), "FLAG2".to_string()]) =>
            node!(PGM::Log, "multi flag".to_string())
        ),
        node!(PGM::Condition, FlowCondition::UnlessFlag(vec!["FLAG1".to_string(), "FLAG2".to_string()]) =>
            node!(PGM::Log, "unless multi flag".to_string())
        )
    );
    supported.process(&mut generator)?;
    let rows = generator.classic_rows();
    assert!(rows
        .iter()
        .any(|row| row.starts_with("\tRETRY\t") && row.contains("\tnop\t")));
    assert!(rows.iter().any(|row| row.contains("\tgoto\tRETRY\t")));
    assert!(rows.iter().any(|row| row.ends_with("retry loop")));
    let multi = rows.iter().find(|row| row.contains("multi flag")).unwrap();
    let columns = multi.split('\t').skip(1).collect::<Vec<_>>();
    assert_eq!(columns[22], "any-active");
    assert_eq!(columns[24], "flag-true");
    assert_eq!(columns[25], "FLAG1,FLAG2");
    let unless_multi = rows
        .iter()
        .find(|row| row.contains("unless multi flag"))
        .unwrap();
    let columns = unless_multi.split('\t').skip(1).collect::<Vec<_>>();
    assert_eq!(columns[22], "any-active");
    assert_eq!(columns[23], "not");
    assert_eq!(columns[24], "flag-true");
    assert_eq!(columns[25], "FLAG1,FLAG2");

    let unsupported = node!(PGM::Wait, "1ms".to_string());
    let error = unsupported.process(&mut generator).unwrap_err();
    assert!(error.to_string().contains("no UltraFLEX IG-XL equivalent"));
    Ok(())
}

#[test]
fn the_else_branch_of_combined_conditions_is_rendered_as_the_opposite_condition() -> Result<()> {
    let log = |text: &str| node!(PGM::Log, text.to_string());
    let flow = node!(PGM::Flow, "combined".to_string() =>
        node!(PGM::Condition, FlowCondition::IfFlag(vec!["F".to_string()]) => log("if F")),
        node!(PGM::Condition, FlowCondition::UnlessFlag(vec!["F".to_string()]) => log("unless F")),
        node!(PGM::Condition, FlowCondition::IfJob(vec!["ft".to_string()]) =>
            node!(PGM::Condition, FlowCondition::UnlessEnable(vec!["E".to_string()]) => log("unless E")),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["E".to_string()]) => log("if E"))
        )
    );
    // Rendered without processing, the conditions are not combined
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    model.create_flow("combined")?;
    let mut uncombined = FlowGenerator::new(model);
    flow.process(&mut uncombined)?;

    let mut ast = crate::ast::AST::new();
    ast.start(flow);
    let (ast, model) = process_flow(
        &ast,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    assert_eq!(ast.to_string().matches("Else").count(), 2, "{}", ast);
    let mut combined = FlowGenerator::new(model);
    ast.process(&mut combined)?;
    let combined_rows = combined.classic_rows();

    for text in ["if F", "unless F", "unless E", "if E"] {
        assert!(
            combined_rows.iter().any(|row| row.contains(text)),
            "{}: {:?}",
            text,
            combined_rows
        );
    }
    // The labels of unless_enable skips may be numbered differently
    let rows_without_labels = |rows: &Vec<String>| {
        let mut rows = rows
            .iter()
            .map(|row| {
                row.replace("ORIGEN_SKIP_1", "SKIP")
                    .replace("ORIGEN_SKIP_2", "SKIP")
            })
            .collect::<Vec<_>>();
        rows.sort();
        rows
    };
    assert_eq!(
        rows_without_labels(&combined_rows),
        rows_without_labels(&uncombined.classic_rows())
    );
    Ok(())
}

#[test]
fn enable_expressions_join_alternatives_with_or_and_nested_conditions_with_and() {
    assert_eq!(flow::enable_expression(&[]), "");
    assert_eq!(flow::enable_expression(&["A"]), "A");
    assert_eq!(flow::enable_expression(&["A,B"]), "A || B");
    assert_eq!(flow::enable_expression(&["A", "B"]), "A && B");
    assert_eq!(flow::enable_expression(&["A,B", "C"]), "(A || B) && C");
    assert_eq!(flow::enable_expression(&["", "A, B"]), "A || B");
}

/// The Enable column, opcode and parameter of each flow line of a flow of nested enable
/// conditions and log messages
fn enable_and_log_rows(options: Option<flow::FlowRowOptions>) -> Result<Vec<Vec<String>>> {
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    model.create_flow("main")?;
    let mut generator = FlowGenerator::new(model);
    if let Some(options) = options {
        generator = generator.with_row_options(options);
    }
    let words = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let node = node!(PGM::Flow, "main".to_string() =>
        node!(PGM::Log, "Main flow".to_string()),
        node!(PGM::Condition, FlowCondition::IfEnable(words(&["OFFLINE", "SAMPLE"])) =>
            node!(PGM::Log, "either".to_string()),
            node!(PGM::Condition, FlowCondition::IfEnable(words(&["DEBUG"])) =>
                node!(PGM::Log, "both".to_string())
            )
        )
    );
    node.process(&mut generator)?;
    Ok(generator
        .classic_rows()
        .iter()
        .map(|row| row.split('\t').skip(1).collect::<Vec<_>>())
        .filter(|columns| columns.len() > 6 && !columns[5].is_empty())
        .map(|columns| {
            vec![
                columns[1].to_string(),
                columns[5].to_string(),
                columns[6].to_string(),
            ]
        })
        .collect())
}

#[test]
fn enable_words_and_log_messages_are_written_as_before_by_default() -> Result<()> {
    let row = |enable: &str, text: &str| {
        vec![enable.to_string(), "logprint".to_string(), text.to_string()]
    };
    assert_eq!(
        enable_and_log_rows(None)?,
        vec![
            row("", "Main flow"),
            row("OFFLINE,SAMPLE", "either"),
            // Any of them, though nested conditions need both
            row("OFFLINE,SAMPLE,DEBUG", "both"),
        ]
    );
    Ok(())
}

#[test]
fn enable_words_can_be_expressions_and_log_messages_quoted_prints() -> Result<()> {
    let row =
        |enable: &str, text: &str| vec![enable.to_string(), "print".to_string(), text.to_string()];
    assert_eq!(
        enable_and_log_rows(Some(flow::FlowRowOptions {
            enable_expressions: true,
            log_opcode: "print".to_string(),
            quote_log_text: true,
        }))?,
        vec![
            row("", "\"Main flow\""),
            row("OFFLINE || SAMPLE", "\"either\""),
            row("(OFFLINE || SAMPLE) && DEBUG", "\"both\""),
        ]
    );
    Ok(())
}

#[test]
fn flow_row_options_are_independent() -> Result<()> {
    let row = |enable: &str, opcode: &str, text: &str| {
        vec![enable.to_string(), opcode.to_string(), text.to_string()]
    };
    let defaults = flow::FlowRowOptions::default();
    for (options, expected) in [
        // Only the Enable column changes
        (
            flow::FlowRowOptions {
                enable_expressions: true,
                ..defaults.clone()
            },
            vec![
                row("", "logprint", "Main flow"),
                row("OFFLINE || SAMPLE", "logprint", "either"),
                row("(OFFLINE || SAMPLE) && DEBUG", "logprint", "both"),
            ],
        ),
        // Only the opcode
        (
            flow::FlowRowOptions {
                log_opcode: "error-print".to_string(),
                ..defaults.clone()
            },
            vec![
                row("", "error-print", "Main flow"),
                row("OFFLINE,SAMPLE", "error-print", "either"),
                row("OFFLINE,SAMPLE,DEBUG", "error-print", "both"),
            ],
        ),
        // Only the quotes
        (
            flow::FlowRowOptions {
                quote_log_text: true,
                ..defaults.clone()
            },
            vec![
                row("", "logprint", "\"Main flow\""),
                row("OFFLINE,SAMPLE", "logprint", "\"either\""),
                row("OFFLINE,SAMPLE,DEBUG", "logprint", "\"both\""),
            ],
        ),
    ] {
        assert_eq!(
            enable_and_log_rows(Some(options.clone()))?,
            expected,
            "with {:?}",
            options
        );
    }
    Ok(())
}

#[test]
fn a_log_message_with_a_double_quote_cannot_be_quoted() -> Result<()> {
    let flow = || {
        node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Log, "say \"hello\"".to_string())
        )
    };
    let generator = |quote_log_text: bool| -> Result<FlowGenerator> {
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        model.create_flow("main")?;
        Ok(
            FlowGenerator::new(model).with_row_options(flow::FlowRowOptions {
                quote_log_text,
                ..Default::default()
            }),
        )
    };
    // Written as it is without quotes
    let mut unquoted = generator(false)?;
    flow().process(&mut unquoted)?;
    assert!(unquoted
        .classic_rows()
        .iter()
        .any(|row| row.contains("\tlogprint\tsay \"hello\"\t")));
    let error = flow().process(&mut generator(true)?).unwrap_err();
    assert!(error
        .to_string()
        .contains("can't be written in double quotes: it contains one"));
    Ok(())
}

#[test]
fn the_log_opcode_must_be_an_ultraflex_print_opcode() {
    let config = crate::prog_gen::config::Config::default();
    for opcode in ["logprint", "print", "error-print"] {
        config.set_ultraflex_log_opcode(opcode).unwrap();
        assert_eq!(config.ultraflex_log_opcode(), opcode);
    }
    let error = config.set_ultraflex_log_opcode("printf").unwrap_err();
    assert!(error
        .to_string()
        .contains("must be one of logprint, print, error-print"));
    assert_eq!(config.ultraflex_log_opcode(), "error-print");
}

/// The columns of the rows of a flow, of a Basic flow table if `basic`
fn flow_columns(flow: Node<PGM>, basic: bool) -> Result<Vec<Vec<String>>> {
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    model.create_flow("main")?;
    let mut generator = FlowGenerator::with_context(model, basic, false, vec![], None)
        .with_row_options(flow::FlowRowOptions {
            enable_expressions: basic,
            ..Default::default()
        });
    flow.process(&mut generator)?;
    let rows = if basic {
        generator.basic_rows(&HashMap::new())?
    } else {
        generator.classic_rows()
    };
    Ok(rows
        .iter()
        .map(|row| row.split('\t').skip(1).map(str::to_string).collect())
        .collect())
}

#[test]
fn igxl_opcode_lines_are_written_as_given_and_gated_by_their_conditions() -> Result<()> {
    let line = |opcode: &str, parameter: &str, columns: &[(&str, &str)]| {
        node!(
            PGM::IGXLOpcodeLine,
            opcode.to_string(),
            parameter.to_string(),
            columns
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect()
        )
    };
    let flow = || {
        node!(PGM::Flow, "main".to_string() =>
            line("set-error-bin", "", &[("bin_fail", "0"), ("sort_fail", "0")]),
            line("create-site-var", "PASS_BIN", &[]),
            node!(PGM::Condition, FlowCondition::IfEnable(vec!["A".to_string()]) =>
                node!(PGM::Condition, FlowCondition::IfJob(vec!["ft".to_string()]) =>
                    line("call", "Flow_sub", &[("enable", "B"), ("part", "P1,P2")])
                )
            ),
            line(
                "set-device",
                "",
                &[("bin_pass", "PASS_BIN"), ("result", "Pass"), ("comment", "a\tb")]
            ),
            line("return", "", &[])
        )
    };
    for basic in [false, true] {
        let rows = flow_columns(flow(), basic)?;
        let lines = rows
            .iter()
            .filter(|columns| columns.len() > 6 && !columns[5].is_empty())
            .collect::<Vec<_>>();
        let column = |row: usize, index: usize| lines[row][index].as_str();
        assert_eq!(
            lines.iter().map(|c| c[5].as_str()).collect::<Vec<_>>(),
            [
                "set-error-bin",
                "create-site-var",
                "call",
                "set-device",
                "return"
            ],
            "basic: {}",
            basic
        );
        // Bin Number Fail (15) and Sort Number Fail (17)
        assert_eq!((column(0, 15), column(0, 17)), ("0", "0"));
        assert_eq!(column(1, 6), "PASS_BIN");
        // Its own Enable word with the condition's, its Job the condition's, its Part its own
        let enable = if basic { "B && A" } else { "B,A" };
        assert_eq!(
            (column(2, 1), column(2, 2), column(2, 3), column(2, 6)),
            (enable, "FT", "P1,P2", "Flow_sub")
        );
        // Bin Number Pass (14) and Result (18)
        assert_eq!((column(3, 14), column(3, 18)), ("PASS_BIN", "Pass"));
        // A comment can't break the row
        assert!(
            lines[3].iter().any(|value| value == "a_b"),
            "{:?}",
            lines[3]
        );
        assert_eq!(column(4, 6), "");
    }
    Ok(())
}

#[test]
fn an_igxl_opcode_line_must_have_an_opcode_and_known_columns() {
    use crate::prog_gen::flow_api::igxl_opcode_line;

    let error = igxl_opcode_line(" ".to_string(), String::new(), vec![], None).unwrap_err();
    assert!(error.to_string().contains("needs an opcode"), "{}", error);
    let error = igxl_opcode_line(
        "set-device".to_string(),
        String::new(),
        vec![("bin".to_string(), "1".to_string())],
        None,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("'bin' is not a column of an IG-XL opcode line, the columns are: label,"),
        "{}",
        error
    );
}

#[test]
fn part_conditions_gate_flow_lines_by_their_part_column() -> Result<()> {
    let parts = |parts: &[&str]| parts.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let log = |text: &str| node!(PGM::Log, text.to_string());
    let flow = || {
        node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Condition, FlowCondition::IfPart(parts(&["PART_A", "PART_B"])) =>
                log("either part"),
                node!(PGM::Condition, FlowCondition::IfJob(vec!["ws".to_string()]) =>
                    log("either part at ws")
                )
            ),
            node!(PGM::Condition, FlowCondition::UnlessPart(parts(&["PART_A", "PART_B"])) =>
                log("neither part")
            ),
            log("any part")
        )
    };
    for basic in [false, true] {
        let rows = flow_columns(flow(), basic)?;
        let gates = rows
            .iter()
            .filter(|columns| columns.len() > 6 && columns[5] == "logprint")
            .map(|columns| {
                (
                    columns[6].as_str(),
                    columns[2].as_str(),
                    columns[3].as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            gates,
            [
                ("either part", "", "PART_A,PART_B"),
                ("either part at ws", "WS", "PART_A,PART_B"),
                ("neither part", "", "!PART_A,!PART_B"),
                ("any part", "", ""),
            ],
            "basic: {}",
            basic
        );
    }
    Ok(())
}

#[test]
fn v93k_flows_reject_part_conditions() -> Result<()> {
    let condition = FlowCondition::IfPart(vec!["P1".to_string()]);
    let mut ast = crate::ast::AST::new();
    ast.start(node!(PGM::Flow, "main".to_string() =>
        node!(PGM::Condition, condition =>
            node!(PGM::TestStr, "t".to_string(), FlowID::from_str("t"), None, None, Some(1))
        )
    ));
    let (v93k_ast, v93k_model) = process_flow(
        &ast,
        Model::new(SupportedTester::V93KSMT8),
        SupportedTester::V93KSMT8,
        true,
    )?;
    let dir = tempdir()?;
    let error = crate::prog_gen::advantest::smt8::processors::flow_generator::run(
        &v93k_ast,
        dir.path(),
        v93k_model,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no equivalent of a part condition"),
        "{}",
        error
    );
    Ok(())
}

#[test]
fn expression_conditions_are_if_blocks() -> Result<()> {
    let log = |text: &str| node!(PGM::Log, text.to_string());
    let expr = |e: &str| FlowCondition::IfExpr(e.to_string());
    let unless_expr = |e: &str| FlowCondition::UnlessExpr(e.to_string());
    let source = node!(PGM::Flow, "main".to_string() =>
        node!(PGM::Condition, FlowCondition::IfEnable(vec!["E".to_string()]) =>
            node!(PGM::Condition, expr("OFFLINE") => log("offline")),
            node!(PGM::Condition, unless_expr("OFFLINE") => log("online"))
        ),
        node!(PGM::Condition, unless_expr("count > 1") =>
            node!(PGM::Condition, expr("A && B") => log("nested"))
        )
    );
    // Processed, the adjacent opposite conditions are combined into an If and Else block
    let mut ast = crate::ast::AST::new();
    ast.start(source);
    for basic in [false, true] {
        let (ast, model) = process_flow(
            &ast,
            Model::new(SupportedTester::ULTRAFLEX),
            SupportedTester::ULTRAFLEX,
            true,
        )?;
        let mut generator = FlowGenerator::with_context(model, basic, false, vec![], None)
            .with_row_options(flow::FlowRowOptions {
                enable_expressions: basic,
                ..Default::default()
            });
        ast.process(&mut generator)?;
        let rows = if basic {
            generator.basic_rows(&HashMap::new())?
        } else {
            generator.classic_rows()
        };
        let lines = rows
            .iter()
            .map(|row| row.split('\t').skip(1).collect::<Vec<_>>())
            .filter(|columns| columns.len() > 6 && !columns[5].is_empty())
            .map(|columns| [columns[1], columns[5], columns[6]].map(str::to_string))
            .collect::<Vec<_>>();
        let line = |enable: &str, opcode: &str, parameter: &str| {
            [enable, opcode, parameter].map(str::to_string)
        };
        assert_eq!(
            lines,
            [
                // Gated by the enclosing condition, as its rows are
                line("E", "If", "OFFLINE"),
                line("E", "logprint", "offline"),
                line("E", "Else", ""),
                line("E", "logprint", "online"),
                line("E", "EndIf", ""),
                line("", "If", "!(count > 1)"),
                line("", "If", "A && B"),
                line("", "logprint", "nested"),
                line("", "EndIf", ""),
                line("", "EndIf", ""),
            ],
            "basic: {}",
            basic
        );
    }
    Ok(())
}

#[test]
fn an_if_block_cannot_contain_a_goto() -> Result<()> {
    let blocks = [
        node!(PGM::Goto, "SKIP".to_string()),
        node!(PGM::Condition, FlowCondition::UnlessEnable(vec!["E".to_string()]) =>
            node!(PGM::Log, "unless E".to_string())
        ),
    ];
    for (block, cause) in blocks.into_iter().zip(["go to a label", "unless_enable"]) {
        let flow = node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Condition, FlowCondition::IfExpr("A".to_string()) => block)
        );
        let error = flow_columns(flow, false).unwrap_err().to_string();
        assert!(
            error.contains(cause) && error.contains("an If block can't contain"),
            "{}",
            error
        );
    }
    Ok(())
}

/// Flows `main`, which runs test a; `sub`, which runs test b and defines test c within a
/// resources block, without running it; and `all_run`, which runs test d. None has patterns.
fn sheet_option_flows() -> Result<(Vec<(String, Node<PGM>)>, Model)> {
    let def = |id: usize, name: &str| {
        node!(
            PGM::DefTest,
            id,
            name.to_string(),
            SupportedTester::ULTRAFLEX,
            "std".to_string(),
            "functional".to_string()
        )
    };
    let run = |id: usize, test: usize, name: &str| {
        vec![
            node!(
                PGM::DefTestInv,
                id,
                name.to_string(),
                SupportedTester::ULTRAFLEX
            ),
            node!(PGM::AssignTestToInv, id, test),
            node!(PGM::Test, id, FlowID::from_str(name)),
        ]
    };
    let mut main = vec![def(1, "a")];
    main.extend(run(11, 1, "run_a"));
    main.push(node!(PGM::Comment, "main comment".to_string()));
    let mut sub = vec![def(2, "b"), node!(PGM::Resources => def(3, "c"))];
    sub.extend(run(12, 2, "run_b"));
    let mut all_run = vec![def(4, "d")];
    all_run.extend(run(14, 4, "run_d"));
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    let mut processed = vec![];
    for (name, children) in [("main", main), ("sub", sub), ("all_run", all_run)] {
        let mut flow = Node::new(PGM::Flow(name.to_string()));
        flow.children = children.into_iter().map(Box::new).collect();
        let mut ast = crate::ast::AST::new();
        ast.start(flow);
        let (processed_ast, next_model) =
            process_flow(&ast, model, SupportedTester::ULTRAFLEX, true)?;
        model = next_model;
        processed.push((name.to_string(), processed_ast));
    }
    Ok((processed, model))
}

#[test]
fn basic_mode_can_write_classic_flows_and_the_tests_that_no_row_runs() -> Result<()> {
    let (processed, model) = sheet_option_flows()?;
    let dir = tempdir()?;
    let options = SheetOptions {
        classic_flows: vec!["main".to_string()],
        classic_version: ClassicFlowTableVersion::V3_0,
        omit_empty_sheets: true,
    };
    let (_, files, _, _) = render_basic_flows_with(&processed, dir.path(), model, true, &options)?;
    let mut names = files
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
        .collect::<Vec<_>>();
    names.sort();
    // main's instance sheet as a classic flow, sub's of the test that no row runs, and no
    // empty pattern set sheets
    assert_eq!(
        names,
        [
            "all_run_flow.txt",
            "main_flow.txt",
            "main_instances.txt",
            "sub_flow.txt",
            "sub_instances.txt",
        ]
    );
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name));
    let main = read("main_flow.txt")?;
    let lines = main.lines().collect::<Vec<_>>();
    assert!(
        lines[0].starts_with("DTFlowtableSheet,version=3.0:"),
        "{}",
        lines[0]
    );
    assert!(
        lines.iter().all(|line| line.split('\t').count() == 39),
        "{}",
        main
    );
    let titles = lines[3].split('\t').collect::<Vec<_>>();
    assert_eq!(
        (titles[12], titles[32], titles[36], titles[37]),
        (
            "Datalog Display Scale",
            "Elapsed Time (s)",
            "Flow Step Locked",
            "Comment"
        )
    );
    let test = lines[4..]
        .iter()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .find(|fields| fields[6] == "Test")
        .expect("main's test row");
    assert_eq!(test[7], "a");
    let comment = lines
        .iter()
        .find(|line| line.contains("main comment"))
        .unwrap();
    assert_eq!(comment.split('\t').nth(37), Some("main comment"));
    assert!(read("main_instances.txt")?.contains("\ta\t"));

    let sub = read("sub_flow.txt")?;
    assert!(sub.starts_with("DTFlowtableBasicSheet"));
    let sub_instances = read("sub_instances.txt")?;
    assert!(sub_instances.contains("\tc\t"), "{}", sub_instances);
    assert!(!sub_instances.contains("\tb\t"), "{}", sub_instances);
    Ok(())
}

#[test]
fn basic_flow_sheets_by_default_have_pattern_sets_and_no_classic_flows() -> Result<()> {
    let (processed, model) = sheet_option_flows()?;
    let dir = tempdir()?;
    let (_, files, _, _) = render_basic_flows(&processed, dir.path(), model, true)?;
    let mut names = files
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
        .collect::<Vec<_>>();
    names.sort();
    // Every flow a Basic flow table with its pattern set sheet; sub's test that no row runs
    // has an instance sheet, as before it had none at all
    assert_eq!(
        names,
        [
            "all_run_flow.txt",
            "all_run_patsets.txt",
            "main_flow.txt",
            "main_patsets.txt",
            "sub_flow.txt",
            "sub_instances.txt",
            "sub_patsets.txt",
        ]
    );
    assert!(std::fs::read_to_string(dir.path().join("main_flow.txt"))?
        .starts_with("DTFlowtableBasicSheet"));
    Ok(())
}

#[test]
fn the_job_list_names_only_the_flow_sheets_that_are_written() {
    let mut rows = vec![ResourceRow {
        sheet: "global".to_string(),
        kind: IGXLResourceKind::Jobs,
        name: "job".to_string(),
        values: IndexMap::from([
            (
                "instances".to_string(),
                vec!["main_instances,sub_instances, external_instances".to_string()],
            ),
            (
                "patsets".to_string(),
                vec!["main_patsets.txt,sub_patsets".to_string()],
            ),
        ]),
    }];
    let omitted = HashSet::from(["sub_instances".to_string(), "main_patsets".to_string()]);
    reconcile_job_sheets(&mut rows, &omitted);
    assert_eq!(
        rows[0].values["instances"],
        ["main_instances", "external_instances"]
    );
    assert_eq!(rows[0].values["patsets"], ["sub_patsets"]);
}

#[test]
fn a_classic_flow_without_tests_can_have_no_instance_sheet() -> Result<()> {
    for omit_empty_sheets in [false, true] {
        let mut ast = crate::ast::AST::new();
        ast.start(node!(PGM::Flow, "main".to_string() =>
            node!(PGM::Log, "no tests".to_string())
        ));
        let (processed, model) = process_flow(
            &ast,
            Model::new(SupportedTester::ULTRAFLEX),
            SupportedTester::ULTRAFLEX,
            true,
        )?;
        let dir = tempdir()?;
        let options = SheetOptions {
            omit_empty_sheets,
            ..Default::default()
        };
        let rendered = render_flow_sheets(
            &processed,
            dir.path(),
            model,
            "main",
            false,
            false,
            None,
            None,
            &options,
        )?;
        let mut names = rendered
            .files
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        names.sort();
        let expected: &[&str] = if omit_empty_sheets {
            &["main_flow.txt"]
        } else {
            &["main_flow.txt", "main_instances.txt", "main_patsets.txt"]
        };
        assert_eq!(names, expected);
        assert_eq!(
            dir.path().join("main_instances.txt").exists(),
            !omit_empty_sheets
        );
    }
    Ok(())
}

#[test]
fn the_classic_flow_table_version_must_be_known() {
    let config = crate::prog_gen::config::Config::default();
    assert_eq!(config.ultraflex_classic_flow_table_version(), "2.2");
    config
        .set_ultraflex_classic_flow_table_version("3.0")
        .unwrap();
    let error = config
        .set_ultraflex_classic_flow_table_version("3")
        .unwrap_err();
    assert!(
        error.to_string().contains("must be one of 2.2, 3.0"),
        "{}",
        error
    );
    assert_eq!(config.ultraflex_classic_flow_table_version(), "3.0");
}

#[test]
fn supports_independent_resource_sheet_names() -> Result<()> {
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    model.create_flow("resources")?;
    let reference = IGXLResource::new(
        "references",
        "library.xla".to_string(),
        IndexMap::from([("comment".to_string(), vec!["shared library".to_string()])]),
    )?;
    let node = node!(PGM::Flow, "resources".to_string() =>
        node!(PGM::IGXLResourcesFilename, crate::prog_gen::IGXLResourceKind::References, "Refs".to_string()),
        node!(PGM::IGXLResource, reference)
    );
    let mut generator = FlowGenerator::new(model);
    node.process(&mut generator)?;
    assert_eq!(generator.resources_rows[0].sheet, "Refs");
    let dir = tempdir()?;
    let files = ResourceGenerator::new(generator.resources_rows).render(dir.path())?;
    assert_eq!(files, vec![dir.path().join("Refs.txt")]);
    Ok(())
}

#[test]
fn rejects_ambiguous_specs_and_limit_units() -> Result<()> {
    let lo = Limit {
        kind: LimitType::GTE,
        value: ParamValue::Float(1.0),
        unit: Some("A".to_string()),
    };
    let hi = Limit {
        kind: LimitType::LTE,
        value: ParamValue::Float(2.0),
        unit: Some("V".to_string()),
    };
    assert_eq!(flow::resolve_limit_units("lo_only", Some(&lo), None)?, "A");
    let matching_hi = Limit {
        kind: LimitType::LTE,
        value: ParamValue::Float(2.0),
        unit: Some("A".to_string()),
    };
    assert_eq!(
        flow::resolve_limit_units("matching", Some(&lo), Some(&matching_hi))?,
        "A"
    );
    let error = flow::resolve_limit_units("mixed_units", Some(&lo), Some(&hi)).unwrap_err();
    assert!(error.to_string().contains("incompatible limit units"));

    let mut generator = FlowGenerator::new(Model::new(SupportedTester::ULTRAFLEX));
    generator.resources_rows = vec![
        ResourceRow {
            sheet: "SpecsAC".to_string(),
            kind: IGXLResourceKind::References,
            name: "library.xla".to_string(),
            values: IndexMap::from([("comment".to_string(), vec!["library".to_string()])]),
        },
        ResourceRow {
            sheet: "SpecsAC".to_string(),
            kind: IGXLResourceKind::ACSpecs,
            name: "cycle".to_string(),
            values: IndexMap::from([
                ("specset".to_string(), vec!["functional".to_string()]),
                ("selector".to_string(), vec!["nom".to_string()]),
                ("typ".to_string(), vec!["10*ns".to_string()]),
                ("min".to_string(), vec![String::new()]),
                ("max".to_string(), vec![String::new()]),
            ]),
        },
        ResourceRow {
            sheet: "SpecsAC".to_string(),
            kind: IGXLResourceKind::ACSpecs,
            name: "cycle".to_string(),
            values: IndexMap::from([
                ("specset".to_string(), vec!["scan".to_string()]),
                ("selector".to_string(), vec!["nom".to_string()]),
                ("typ".to_string(), vec!["10*ns".to_string()]),
                ("min".to_string(), vec!["9*ns".to_string()]),
                ("max".to_string(), vec!["11*ns".to_string()]),
            ]),
        },
    ];
    let dir = tempdir()?;
    let error = ResourceGenerator::write_specs(
        &generator.resources_rows,
        &dir.path().join("SpecsAC.txt"),
        IGXLResourceKind::ACSpecs,
        "AC",
        resources::SpecSheetOptions::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("inconsistent categories"));

    let error = ResourceGenerator::new(generator.resources_rows.clone())
        .render(dir.path())
        .unwrap_err();
    assert!(error.to_string().contains("inconsistent categories"));
    let leftover_parts = std::fs::read_dir(dir.path())?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".origen_uflex_")
        })
        .collect::<Vec<_>>();
    assert!(leftover_parts.is_empty());
    Ok(())
}

#[test]
fn an_unnamed_flow_line_leaves_its_tname_blank() -> Result<()> {
    assert_eq!(crate::prog_gen::UNNAMED_FLOW_LINE, "_");
    let unnamed = crate::prog_gen::UNNAMED_FLOW_LINE.to_string();
    let flow = node!(PGM::Flow, "tnames".to_string() =>
        node!(PGM::DefTest, 1, "unnamed_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::DefTestInv, 2, unnamed.clone(), SupportedTester::ULTRAFLEX).with_unnamed(true),
        node!(PGM::AssignTestToInv, 2, 1),
        node!(PGM::DefSubTest, 1, "lim1".to_string(), Some(1001), None, None),
        node!(PGM::DefTest, 3, "given_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::DefTestInv, 4, unnamed.clone(), SupportedTester::ULTRAFLEX).with_unnamed(true),
        node!(PGM::AssignTestToInv, 4, 3),
        node!(PGM::SetAttr, 4, "tname".to_string(), Some(ParamValue::String("given_tname".to_string())), false),
        node!(PGM::DefTest, 5, "named_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::DefTestInv, 6, "named".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 6, 5),
        node!(PGM::DefTest, 7, "literal_underscore_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::DefTestInv, 8, "_".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 8, 7),
        // Direct unnamed flow line with no test instance attached
        node!(PGM::DefTestInv, 9, unnamed, SupportedTester::ULTRAFLEX).with_unnamed(true),
        // Explicitly empty invocation name (with and without an attached test instance)
        node!(PGM::DefTest, 10, "explicit_empty_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::DefTestInv, 11, "".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 11, 10),
        node!(PGM::DefTestInv, 12, "".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::Test, 2, FlowID::from_str("unnamed")),
        node!(PGM::Test, 4, FlowID::from_str("given")),
        node!(PGM::Test, 6, FlowID::from_str("named")),
        node!(PGM::Test, 8, FlowID::from_str("literal_underscore")),
        node!(PGM::Test, 9, FlowID::from_str("direct_unnamed")),
        node!(PGM::Test, 11, FlowID::from_str("explicit_empty_attached")),
        node!(PGM::Test, 12, FlowID::from_str("explicit_empty_direct"))
    );
    let mut source = crate::ast::AST::new();
    source.start(flow);
    let render = |basic: bool, blank_unnamed_tname: bool| -> Result<String> {
        let (ast, model) = process_flow(
            &source,
            Model::new(SupportedTester::ULTRAFLEX),
            SupportedTester::ULTRAFLEX,
            true,
        )?;
        let dir = tempdir()?;
        render_flow_as(
            &ast,
            dir.path(),
            model,
            "tnames",
            basic,
            blank_unnamed_tname,
            None,
            None,
        )?;
        Ok(std::fs::read_to_string(dir.path().join("tnames_flow.txt"))?)
    };

    // Classic default preserves "_" for unnamed flow lines and keeps explicit "" empty
    let classic_default = render(false, false)?;
    assert_eq!(
        find_flow_row(&classic_default, "Test-defer-limits", "unnamed_ins")[7],
        "_"
    );
    assert_eq!(
        find_flow_row(&classic_default, "Use-Limit", "unnamed_ins")[7],
        "lim1"
    );
    assert_eq!(
        find_flow_row(&classic_default, "Test", "given_ins")[7],
        "given_tname"
    );
    assert_eq!(
        find_flow_row(&classic_default, "Test", "named_ins")[7],
        "named"
    );
    assert_eq!(
        find_flow_row(&classic_default, "Test", "literal_underscore_ins")[7],
        "_"
    );
    let direct_unnamed = find_flow_row(&classic_default, "Test", "_");
    assert_eq!(direct_unnamed[6], "_");
    assert_eq!(direct_unnamed[7], "_");
    assert_eq!(
        find_flow_row(&classic_default, "Test", "explicit_empty_ins")[7],
        ""
    );
    let direct_empty = find_flow_row(&classic_default, "Test", "");
    assert_eq!(direct_empty[6], "");
    assert_eq!(direct_empty[7], "");

    // Classic opt-in and Basic mode leave unnamed TName blank while preserving Parameter "_"
    // and literal "_" / explicit "" invocation names
    for basic in [false, true] {
        let rendered = render(basic, true)?;
        assert_eq!(
            find_flow_row(&rendered, "Test-defer-limits", "unnamed_ins")[7],
            ""
        );
        assert_eq!(
            find_flow_row(&rendered, "Use-Limit", "unnamed_ins")[7],
            "lim1"
        );
        assert_eq!(
            find_flow_row(&rendered, "Test", "given_ins")[7],
            "given_tname"
        );
        assert_eq!(find_flow_row(&rendered, "Test", "named_ins")[7], "named");
        assert_eq!(
            find_flow_row(&rendered, "Test", "literal_underscore_ins")[7],
            "_"
        );
        let direct_unnamed = find_flow_row(&rendered, "Test", "_");
        assert_eq!(direct_unnamed[6], "_");
        assert_eq!(direct_unnamed[7], "");
        assert_eq!(
            find_flow_row(&rendered, "Test", "explicit_empty_ins")[7],
            ""
        );
        let direct_empty = find_flow_row(&rendered, "Test", "");
        assert_eq!(direct_empty[6], "");
        assert_eq!(direct_empty[7], "");
    }
    Ok(())
}

#[test]
fn renders_a_basic_flow_table_with_its_test_instances_inline() -> Result<()> {
    let volts = |value: f64, kind: LimitType| Limit {
        kind,
        value: ParamValue::Float(value),
        unit: Some("V".to_string()),
    };
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    let flow = node!(PGM::Flow, "basic".to_string() =>
        node!(PGM::DefTest, 1, "func_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::SetAttr, 1, "pattern".to_string(), any("func_pset"), false),
        node!(PGM::DefTestInv, 2, "func".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 2, 1),
        node!(PGM::DefSubTest, 1, "lim1".to_string(), Some(1001), Some(volts(-1.0, LimitType::GTE)), Some(volts(1.0, LimitType::LTE))),
        node!(PGM::DefTest, 3, "dotnet_ins".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 3, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 3, "proc_name".to_string(), any("my_tml.General.Shell.FlowWait"), false),
        node!(PGM::SetAttr, 3, "pin_levels".to_string(), any("LEV_shell"), false),
        node!(PGM::SetAttr, 3, "arg0".to_string(), any("paramRefName,waitTimeSec"), false),
        node!(PGM::SetAttr, 3, "arg1".to_string(), any("dotnet_ins"), false),
        node!(PGM::SetAttr, 3, "arg2".to_string(), any("0.1"), false),
        node!(PGM::DefTestInv, 4, "dotnet".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 4, 3),
        node!(PGM::SetAttr, 4, "comment".to_string(), any("waits"), false),
        node!(PGM::Log, "start".to_string()),
        node!(PGM::Test, 2, FlowID::from_str("func")),
        node!(PGM::Test, 4, FlowID::from_str("dotnet") =>
            node!(PGM::OnFailed, FlowID::from_str("dotnet") =>
                node!(PGM::Bin, 5, Some(50), BinType::Bad)
            )
        ),
        node!(PGM::TestStr, "by_name".to_string(), FlowID::from_str("by_name"), None, None, Some(10))
    );
    let mut source = crate::ast::AST::new();
    source.start(flow);
    let render = |basic: bool| -> Result<(tempfile::TempDir, Vec<PathBuf>)> {
        let (ast, model) = process_flow(
            &source,
            Model::new(SupportedTester::ULTRAFLEX),
            SupportedTester::ULTRAFLEX,
            true,
        )?;
        let dir = tempdir()?;
        let (_, files, _, _) =
            render_flow_as(&ast, dir.path(), model, "basic", basic, basic, None, None)?;
        Ok((dir, files))
    };
    let (classic_dir, _) = render(false)?;
    let (basic_dir, basic_files) = render(true)?;

    // No test instance sheet
    assert!(!basic_dir.path().join("basic_instances.txt").exists());
    assert!(!basic_files
        .iter()
        .any(|file| file.ends_with("basic_instances.txt")));
    assert!(basic_files
        .iter()
        .any(|file| file.ends_with("basic_flow.txt")));

    let basic = std::fs::read_to_string(basic_dir.path().join("basic_flow.txt"))?;
    let lines: Vec<Vec<&str>> = basic
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    assert!(lines.iter().all(|fields| fields.len() == 181), "{}", basic);
    assert!(lines[0][0].starts_with("DTFlowtableBasicSheet,version=2.0:platform=Jaguar"));
    assert_eq!(lines[0][1], "Flow Table (Basic)");
    assert_eq!(lines[1][6], "Flow Domain:");
    assert_eq!(lines[2][32], "CT Profile Data");
    assert_eq!(lines[2][37], "Test Procedure");
    assert_eq!(lines[2][49], "Other Parameters");
    assert_eq!(lines[3][1], "Label");
    assert_eq!(lines[3][31], "Sites");
    assert_eq!(lines[3][32], "Elapsed Time (s)");
    assert_eq!(lines[3][37], "Type");
    assert_eq!(lines[3][48], "Overlay");
    assert_eq!(lines[3][49], "Arg0");
    assert_eq!(lines[3][178], "Arg129");
    assert_eq!(lines[3][179], "Comment");

    // Each row is the flow table's, with the instance of the test it runs
    let classic = std::fs::read_to_string(classic_dir.path().join("basic_flow.txt"))?;
    let classic_rows: Vec<Vec<&str>> = classic
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect())
        .collect();
    let instance_sheet = std::fs::read_to_string(classic_dir.path().join("basic_instances.txt"))?;
    let instances: HashMap<&str, Vec<&str>> = instance_sheet
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect::<Vec<_>>())
        .map(|fields| (fields[0], fields))
        .collect();
    let basic_rows = &lines[4..];
    assert_eq!(basic_rows.len(), classic_rows.len());
    let mut inline = 0;
    for (basic_row, classic_row) in basic_rows.iter().zip(&classic_rows) {
        assert_eq!(&basic_row[1..32], &classic_row[..31]);
        assert!(basic_row[32..37].iter().all(|field| field.is_empty()));
        assert_eq!(basic_row[179], classic_row[31]);
        match instances.get(classic_row[6]) {
            Some(instance) if classic_row[5].starts_with("Test") => {
                assert_eq!(&basic_row[37..179], &instance[1..143]);
                inline += 1;
            }
            _ => assert!(basic_row[37..179].iter().all(|field| field.is_empty())),
        }
    }
    assert_eq!(inline, 2);

    let dotnet = basic_rows
        .iter()
        .find(|row| row[6] == "Test" && row[7] == "dotnet_ins")
        .expect("the .NET test's row");
    assert_eq!(dotnet[37], ".NET");
    assert_eq!(dotnet[38], "my_tml.General.Shell.FlowWait");
    assert_eq!(dotnet[46], "LEV_shell");
    assert_eq!(
        &dotnet[49..52],
        &["paramRefName,waitTimeSec", "dotnet_ins", "0.1"]
    );
    assert_eq!(dotnet[179], "waits");
    // A limit of a test is not a test instance
    let limit = basic_rows
        .iter()
        .find(|row| row[6] == "Use-Limit")
        .expect("the Use-Limit row");
    assert!(limit[37..179].iter().all(|field| field.is_empty()));
    Ok(())
}

#[test]
fn basic_flow_table_preserves_wait_flags_when_instance_is_reused_across_flows() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    let first_flow = node!(PGM::Flow, "flow1".to_string() =>
        node!(PGM::DefTest, 1, "shared_func".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::SetAttr, 1, "pattern".to_string(), any("pat_shared"), false),
        node!(PGM::IGXLSetWaitFlags, 1, vec!["a".to_string()]),
        node!(PGM::DefTestInv, 2, "run1".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 2, 1),
        node!(PGM::Test, 2, FlowID::from_str("run1"))
    );
    let second_flow = node!(PGM::Flow, "flow2".to_string() =>
        node!(PGM::DefTestInv, 3, "run2".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 3, 1),
        node!(PGM::Test, 3, FlowID::from_str("run2"))
    );

    let mut src1 = crate::ast::AST::new();
    src1.start(first_flow);
    let mut src2 = crate::ast::AST::new();
    src2.start(second_flow);

    let dir = tempdir()?;
    let model = Model::new(SupportedTester::ULTRAFLEX);
    let (ast1, model) = process_flow(&src1, model, SupportedTester::ULTRAFLEX, true)?;
    let (ast2, model) = process_flow(&src2, model, SupportedTester::ULTRAFLEX, true)?;
    let processed = vec![("flow1".to_string(), ast1), ("flow2".to_string(), ast2)];
    render_basic_flows(&processed, dir.path(), model, true)?;

    for flow_name in ["flow1", "flow2"] {
        let rendered = std::fs::read_to_string(dir.path().join(format!("{}_flow.txt", flow_name)))?;
        let row = rendered
            .lines()
            .skip(4)
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .find(|fields| fields[6] == "Test" && fields[7] == "shared_func")
            .expect("shared_func row");
        // Arg0 is at index 49, so Arg28 (wait flag A) is at 49 + 28 = 77
        assert_eq!(row[77], "-1", "{} should preserve wait flag A", flow_name);
    }
    Ok(())
}

#[test]
fn wait_flags_in_resources_and_later_flows_preserve_classic_and_stay_consistent_in_basic(
) -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));

    // 1. Wait flags inside a resources block must be ignored in both classic and Basic modes,
    //    and must not overwrite a normal wait-flag assignment preceding the resources block.
    let resources_flow = node!(PGM::Flow, "res_flags".to_string() =>
        node!(PGM::DefTest, 1, "res_only".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::SetAttr, 1, "pattern".to_string(), any("pat1"), false),
        node!(PGM::DefTest, 2, "normal_then_res".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::SetAttr, 2, "pattern".to_string(), any("pat2"), false),
        node!(PGM::IGXLSetWaitFlags, 2, vec!["a".to_string()]),
        node!(PGM::Resources =>
            node!(PGM::IGXLSetWaitFlags, 1, vec!["b".to_string()]),
            node!(PGM::IGXLSetWaitFlags, 2, vec!["b".to_string()])
        ),
        node!(PGM::DefTestInv, 3, "run_res_only".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 3, 1),
        node!(PGM::Test, 3, FlowID::from_str("run_res_only")),
        node!(PGM::DefTestInv, 4, "run_normal".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 4, 2),
        node!(PGM::Test, 4, FlowID::from_str("run_normal"))
    );
    let mut res_src = crate::ast::AST::new();
    res_src.start(resources_flow);

    // Classic mode
    let (ast, model) = process_flow(
        &res_src,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let classic_dir = tempdir()?;
    render_flow_as(
        &ast,
        classic_dir.path(),
        model,
        "res_flags",
        false,
        false,
        None,
        None,
    )?;
    let inst_sheet = std::fs::read_to_string(classic_dir.path().join("res_flags_instances.txt"))?;
    let inst_rows: HashMap<&str, Vec<&str>> = inst_sheet
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect::<Vec<_>>())
        .map(|fields| (fields[0], fields))
        .collect();
    // In instances sheet (after leading tab), Arg0 is at index 13, so Arg28=41, Arg29=42
    assert_eq!(&inst_rows["res_only"][41..43], &["-2", "-2"]);
    assert_eq!(&inst_rows["normal_then_res"][41..43], &["-1", "-2"]);

    // Basic mode
    let (ast, model) = process_flow(
        &res_src,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let basic_dir = tempdir()?;
    render_basic_flows(
        &[("res_flags".to_string(), ast)],
        basic_dir.path(),
        model,
        true,
    )?;
    let basic_flow = std::fs::read_to_string(basic_dir.path().join("res_flags_flow.txt"))?;
    let res_only_row = find_flow_row(&basic_flow, "Test", "res_only");
    let normal_row = find_flow_row(&basic_flow, "Test", "normal_then_res");
    // After skipping the leading tab, Arg0 is at index 48, so Arg28=76, Arg29=77
    assert_eq!(&res_only_row[76..78], &["-2", "-2"]);
    assert_eq!(&normal_row[76..78], &["-1", "-2"]);

    // 2. Wait-flag assignment in a second top-level flow:
    //    Classic keeps the first flow's instance sheet entry at -2;
    //    Basic uses one post-cleaning effective source so both flows render -1.
    let first_flow = node!(PGM::Flow, "flow1".to_string() =>
        node!(PGM::DefTest, 1, "later_flag".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "functional".to_string()),
        node!(PGM::SetAttr, 1, "pattern".to_string(), any("pat_later"), false),
        node!(PGM::DefTestInv, 2, "run1".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 2, 1),
        node!(PGM::Test, 2, FlowID::from_str("run1"))
    );
    let second_flow = node!(PGM::Flow, "flow2".to_string() =>
        node!(PGM::IGXLSetWaitFlags, 1, vec!["a".to_string()]),
        node!(PGM::DefTestInv, 3, "run2".to_string(), SupportedTester::ULTRAFLEX),
        node!(PGM::AssignTestToInv, 3, 1),
        node!(PGM::Test, 3, FlowID::from_str("run2"))
    );
    let mut src1 = crate::ast::AST::new();
    src1.start(first_flow);
    let mut src2 = crate::ast::AST::new();
    src2.start(second_flow);

    let classic_multi = tempdir()?;
    let model = Model::new(SupportedTester::ULTRAFLEX);
    let (ast1, model) = process_flow(&src1, model, SupportedTester::ULTRAFLEX, true)?;
    let (model, _, _, _) = render_flow_as(
        &ast1,
        classic_multi.path(),
        model,
        "flow1",
        false,
        false,
        None,
        None,
    )?;
    let (ast2, model) = process_flow(&src2, model, SupportedTester::ULTRAFLEX, true)?;
    let (_, _, _, _) = render_flow_as(
        &ast2,
        classic_multi.path(),
        model,
        "flow2",
        false,
        false,
        None,
        None,
    )?;
    let classic_inst = std::fs::read_to_string(classic_multi.path().join("flow1_instances.txt"))?;
    let classic_entry: Vec<&str> = classic_inst
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect::<Vec<_>>())
        .find(|fields| fields[0] == "later_flag")
        .expect("later_flag classic instance");
    assert_eq!(classic_entry[41], "-2");

    let basic_multi = tempdir()?;
    let model = Model::new(SupportedTester::ULTRAFLEX);
    let (ast1, model) = process_flow(&src1, model, SupportedTester::ULTRAFLEX, true)?;
    let (ast2, model) = process_flow(&src2, model, SupportedTester::ULTRAFLEX, true)?;
    let processed = vec![("flow1".to_string(), ast1), ("flow2".to_string(), ast2)];
    render_basic_flows(&processed, basic_multi.path(), model, true)?;
    for flow_name in ["flow1", "flow2"] {
        let rendered =
            std::fs::read_to_string(basic_multi.path().join(format!("{}_flow.txt", flow_name)))?;
        let row = find_flow_row(&rendered, "Test", "later_flag");
        assert_eq!(
            row[76], "-1",
            "{} should use the single effective wait-flag value",
            flow_name
        );
    }
    Ok(())
}

#[test]
fn basic_flow_table_inlines_local_instances_called_by_name_and_keeps_external_passthrough(
) -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    let flow = node!(PGM::Flow, "by_name_flow".to_string() =>
        node!(PGM::DefTest, 1, "by_name_only".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 1, "proc_name".to_string(), any("my_tml.LocalTest"), false),
        node!(PGM::SetAttr, 1, "pin_levels".to_string(), any("LEV_local"), false),
        node!(PGM::TestStr, "by_name_only".to_string(), FlowID::from_str("local"), None, None, Some(10)),
        node!(PGM::TestStr, "external_only".to_string(), FlowID::from_str("ext"), None, None, Some(20))
    );
    let mut source = crate::ast::AST::new();
    source.start(flow);
    let (ast, model) = process_flow(
        &source,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let dir = tempdir()?;
    render_flow_as(
        &ast,
        dir.path(),
        model,
        "by_name_flow",
        true,
        true,
        None,
        None,
    )?;

    let rendered = std::fs::read_to_string(dir.path().join("by_name_flow_flow.txt"))?;
    let rows: Vec<Vec<&str>> = rendered
        .lines()
        .skip(4)
        .map(|line| line.split('\t').collect())
        .collect();
    let local = rows
        .iter()
        .find(|row| row[6] == "Test" && row[7] == "by_name_only")
        .expect("by_name_only row");
    assert_eq!(local[37], ".NET");
    assert_eq!(local[38], "my_tml.LocalTest");
    assert_eq!(local[46], "LEV_local");

    let external = rows
        .iter()
        .find(|row| row[6] == "Test" && row[7] == "external_only")
        .expect("external_only row");
    assert!(external[37..179].iter().all(|field| field.is_empty()));
    Ok(())
}

#[test]
fn basic_flow_table_resolves_string_calls_across_flows_in_either_order() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    for library_first in [true, false] {
        let consumer = node!(PGM::Flow, "consumer".to_string() =>
            node!(PGM::TestStr, "from_other_flow".to_string(), FlowID::from_str("cross"), None, None, Some(10)),
            node!(PGM::TestStr, "external_only".to_string(), FlowID::from_str("ext"), None, None, Some(20))
        );
        let library = node!(PGM::Flow, "library".to_string() =>
            node!(PGM::DefTest, 1, "from_other_flow".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
            node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
            node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Library.Routine"), false)
        );
        let mut consumer_src = crate::ast::AST::new();
        consumer_src.start(consumer);
        let mut library_src = crate::ast::AST::new();
        library_src.start(library);

        let ordered: Vec<(&str, &crate::ast::AST<PGM>)> = if library_first {
            vec![("library", &library_src), ("consumer", &consumer_src)]
        } else {
            vec![("consumer", &consumer_src), ("library", &library_src)]
        };

        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        let mut processed = vec![];
        for (name, src) in ordered {
            let (ast, next_model) = process_flow(src, model, SupportedTester::ULTRAFLEX, true)?;
            model = next_model;
            processed.push((name.to_string(), ast));
        }
        let dir = tempdir()?;
        render_basic_flows(&processed, dir.path(), model, true)?;

        let rendered = std::fs::read_to_string(dir.path().join("consumer_flow.txt"))?;
        let rows: Vec<Vec<&str>> = rendered
            .lines()
            .skip(4)
            .map(|line| line.split('\t').collect())
            .collect();
        let cross = rows
            .iter()
            .find(|row| row[6] == "Test" && row[7] == "from_other_flow")
            .expect("from_other_flow row");
        assert_eq!(cross[37], ".NET", "library_first={}", library_first);
        assert_eq!(
            cross[38], "Library.Routine",
            "library_first={}",
            library_first
        );

        let external = rows
            .iter()
            .find(|row| row[6] == "Test" && row[7] == "external_only")
            .expect("external_only row");
        assert!(external[37..179].iter().all(|field| field.is_empty()));
    }
    Ok(())
}

#[test]
fn unnamed_test_invocation_preserves_def_test_inv_ast_and_exhaustive_pgm_enum() -> Result<()> {
    // Exhaustive match over PGM without a wildcard arm verifies no public enum variant was added.
    fn assert_exhaustive_pgm(pgm: &PGM) -> bool {
        match pgm {
            PGM::Nil
            | PGM::TesterEq(_)
            | PGM::TesterNeq(_)
            | PGM::Flow(_)
            | PGM::SubFlow(_, _)
            | PGM::DefTest(_, _, _, _, _)
            | PGM::AssignTestToInv(_, _)
            | PGM::DefTestCollectionItem(_, _, _, _, _)
            | PGM::SetAttr(_, _, _, _)
            | PGM::RenderDefault(_, _)
            | PGM::SetLimit(_, _, _, _)
            | PGM::DefSubTest(_, _, _, _, _)
            | PGM::Test(_, _)
            | PGM::TestStr(_, _, _, _, _)
            | PGM::PatternGroup(_, _, _, _)
            | PGM::PushPattern(_, _, _)
            | PGM::Render(_)
            | PGM::Log(_)
            | PGM::Group(_, _, _, _)
            | PGM::Condition(_)
            | PGM::Cz(_, _, _)
            | PGM::DefBin(_, _, _, _, _)
            | PGM::Bin(_, _, _)
            | PGM::OnFailed(_)
            | PGM::OnPassed(_)
            | PGM::Resources
            | PGM::ResourcesKeepFlows
            | PGM::FlowDataOnly
            | PGM::Volatile(_)
            | PGM::SetFlag(_, _, _)
            | PGM::SetDefaultFlagState(_, _)
            | PGM::Continue
            | PGM::Delayed
            | PGM::Else
            | PGM::Whenever
            | PGM::WheneverAny
            | PGM::WheneverAll
            | PGM::Enable(_)
            | PGM::Disable(_)
            | PGM::ResourcesFilename(_, _)
            | PGM::BypassSubFlows
            | PGM::FlowDescription(_)
            | PGM::FlowNameOverride(_)
            | PGM::Namespace(_)
            | PGM::Uniqueness(_)
            | PGM::IGXLSetWaitFlags(_, _)
            | PGM::IGXLOpcodeLine(_, _, _)
            | PGM::IGXLResource(_)
            | PGM::IGXLResourcesFilename(_, _)
            | PGM::FlowData(_)
            | PGM::Variable(_, _, _)
            | PGM::Unknown(_, _)
            | PGM::Comment(_)
            | PGM::Wait(_)
            | PGM::SetVariable(_, _)
            | PGM::OutputVariable(_)
            | PGM::InputVariable(_)
            | PGM::LocalFlag(_)
            | PGM::LocalVariable(_)
            | PGM::Parameter(_, _, _)
            | PGM::Synchronize
            | PGM::Label(_)
            | PGM::Goto(_)
            | PGM::OnError(_)
            | PGM::Call(_, _)
            | PGM::Loop(_, _, _, _)
            | PGM::Report(_, _)
            | PGM::Assertion(_, _)
            | PGM::Callback(_, _) => false,
            PGM::DefTestInv(_, _, _) => true,
        }
    }

    let plain = node!(
        PGM::DefTestInv,
        1,
        crate::prog_gen::UNNAMED_FLOW_LINE.to_string(),
        SupportedTester::ULTRAFLEX
    );
    let unnamed = plain.clone().with_unnamed(true);
    assert!(!plain.unnamed());
    assert!(unnamed.unnamed());
    assert!(assert_exhaustive_pgm(&unnamed.attrs));
    // Internal unnamed flag must not alter serialized AST output.
    assert_eq!(plain.to_pickle(), unnamed.to_pickle());
    assert_eq!(plain.to_string(), unnamed.to_string());
    Ok(())
}

#[test]
fn basic_flow_table_preserves_local_string_binding_when_later_flow_reuses_name() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    for alpha_first in [true, false] {
        let alpha = node!(PGM::Flow, "alpha".to_string() =>
            node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
            node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
            node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false),
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("alpha_call"), None, None, Some(10)),
            node!(PGM::IGXLResource, IGXLResource {
                kind: IGXLResourceKind::Jobs,
                name: "job_alpha".to_string(),
                values: IndexMap::from([
                    ("instances".to_string(), vec!["alpha_instances".to_string()]),
                    ("flows".to_string(), vec!["alpha_flow".to_string()]),
                ]),
            })
        );
        let beta = node!(PGM::Flow, "beta".to_string() =>
            node!(PGM::DefTest, 2, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
            node!(PGM::SetAttr, 2, "proc_type".to_string(), any(".NET"), false),
            node!(PGM::SetAttr, 2, "proc_name".to_string(), any("Beta.Routine"), false),
            node!(PGM::DefTestInv, 3, crate::prog_gen::UNNAMED_FLOW_LINE.to_string(), SupportedTester::ULTRAFLEX).with_unnamed(true),
            node!(PGM::AssignTestToInv, 3, 2),
            node!(PGM::Test, 3, FlowID::from_str("beta_call")),
            node!(PGM::IGXLResource, IGXLResource {
                kind: IGXLResourceKind::Jobs,
                name: "job_beta".to_string(),
                values: IndexMap::from([
                    ("instances".to_string(), vec!["beta_instances".to_string()]),
                    ("flows".to_string(), vec!["beta_flow".to_string()]),
                ]),
            })
        );
        let mut alpha_src = crate::ast::AST::new();
        alpha_src.start(alpha);
        let mut beta_src = crate::ast::AST::new();
        beta_src.start(beta);

        let ordered: Vec<(&str, &crate::ast::AST<PGM>)> = if alpha_first {
            vec![("alpha", &alpha_src), ("beta", &beta_src)]
        } else {
            vec![("beta", &beta_src), ("alpha", &alpha_src)]
        };

        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        let mut processed = vec![];
        for (name, src) in ordered {
            let (ast, next_model) = process_flow(src, model, SupportedTester::ULTRAFLEX, true)?;
            model = next_model;
            processed.push((name.to_string(), ast));
        }
        let dir = tempdir()?;
        render_basic_flows(&processed, dir.path(), model, true)?;

        let alpha_rendered = std::fs::read_to_string(dir.path().join("alpha_flow.txt"))?;
        let alpha_row = find_flow_row(&alpha_rendered, "Test", "shared");
        // find_flow_row skips the leading tab, so Type=36, Name=37
        assert_eq!(alpha_row[36], ".NET", "alpha_first={}", alpha_first);
        assert_eq!(
            alpha_row[37], "Alpha.Routine",
            "alpha_first={}",
            alpha_first
        );

        let beta_rendered = std::fs::read_to_string(dir.path().join("beta_flow.txt"))?;
        let expected_beta_param = if alpha_first {
            "shared_v2"
        } else {
            "shared_v1"
        };
        let beta_row = find_flow_row(&beta_rendered, "Test", expected_beta_param);
        assert_eq!(beta_row[36], ".NET", "alpha_first={}", alpha_first);
        assert_eq!(beta_row[37], "Beta.Routine", "alpha_first={}", alpha_first);
    }
    Ok(())
}

#[test]
fn basic_flow_table_disambiguates_cross_flow_string_calls_using_consuming_job_sheets() -> Result<()>
{
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    let lib_alpha = node!(PGM::Flow, "lib_alpha".to_string() =>
        node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
    );
    let lib_beta = node!(PGM::Flow, "lib_beta".to_string() =>
        node!(PGM::DefTest, 2, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 2, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 2, "proc_name".to_string(), any("Beta.Routine"), false)
    );
    let consumer_alpha = node!(PGM::Flow, "consumer_alpha".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("ca"), None, None, Some(10)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_alpha".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["lib_alpha_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_alpha_flow".to_string()]),
            ]),
        })
    );
    let consumer_beta = node!(PGM::Flow, "consumer_beta".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("cb"), None, None, Some(20)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_beta".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["lib_beta_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_beta_flow".to_string()]),
            ]),
        })
    );
    let consumer_gated = node!(PGM::Flow, "consumer_gated".to_string() =>
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_gated_a".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("cg_a"), None, None, Some(30))
        ),
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_gated_b".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("cg_b"), None, None, Some(40))
        ),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_gated_a".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["lib_alpha_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_gated_flow".to_string()]),
            ]),
        }),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_gated_b".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["lib_beta_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_gated_flow".to_string()]),
            ]),
        })
    );
    let consumer_external = node!(PGM::Flow, "consumer_external".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("ce"), None, None, Some(50)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_ext".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["external_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_external_flow".to_string()]),
            ]),
        })
    );
    let consumer_ambiguous = node!(PGM::Flow, "consumer_ambiguous".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("camb"), None, None, Some(60)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_both".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["lib_alpha_instances".to_string(), "lib_beta_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_ambiguous_flow".to_string()]),
            ]),
        })
    );

    let flow_defs = [
        ("consumer_alpha", consumer_alpha),
        ("consumer_beta", consumer_beta),
        ("consumer_gated", consumer_gated),
        ("consumer_external", consumer_external),
        ("consumer_ambiguous", consumer_ambiguous),
        ("lib_alpha", lib_alpha),
        ("lib_beta", lib_beta),
    ];
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    let mut processed = vec![];
    for (name, root) in flow_defs {
        let mut src = crate::ast::AST::new();
        src.start(root);
        let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
        model = next_model;
        processed.push((name.to_string(), ast));
    }

    let dir = tempdir()?;
    render_basic_flows(&processed, dir.path(), model, true)?;

    let ca = std::fs::read_to_string(dir.path().join("consumer_alpha_flow.txt"))?;
    let ca_row = find_flow_row(&ca, "Test", "shared");
    assert_eq!((ca_row[36], ca_row[37]), (".NET", "Alpha.Routine"));

    let cb = std::fs::read_to_string(dir.path().join("consumer_beta_flow.txt"))?;
    let cb_row = find_flow_row(&cb, "Test", "shared");
    assert_eq!((cb_row[36], cb_row[37]), (".NET", "Beta.Routine"));

    let cg = std::fs::read_to_string(dir.path().join("consumer_gated_flow.txt"))?;
    let cg_rows: Vec<Vec<&str>> = cg
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect())
        .filter(|cols: &Vec<&str>| cols[5] == "Test" && cols[6] == "shared")
        .collect();
    assert_eq!(cg_rows.len(), 2);
    assert_eq!(cg_rows[0][2], "JOB_GATED_A");
    assert_eq!((cg_rows[0][36], cg_rows[0][37]), (".NET", "Alpha.Routine"));
    assert_eq!(cg_rows[1][2], "JOB_GATED_B");
    assert_eq!((cg_rows[1][36], cg_rows[1][37]), (".NET", "Beta.Routine"));

    let ce = std::fs::read_to_string(dir.path().join("consumer_external_flow.txt"))?;
    let ce_row = find_flow_row(&ce, "Test", "shared");
    assert!(ce_row[36..178].iter().all(|field| field.is_empty()));

    let camb = std::fs::read_to_string(dir.path().join("consumer_ambiguous_flow.txt"))?;
    let camb_row = find_flow_row(&camb, "Test", "shared");
    assert!(camb_row[36..178].iter().all(|field| field.is_empty()));

    Ok(())
}

#[test]
fn basic_mode_omits_generated_instance_sheets_from_job_list_while_keeping_external_sheets(
) -> Result<()> {
    let make_rows = || {
        vec![
            ResourceRow {
                sheet: "global".to_string(),
                kind: IGXLResourceKind::Jobs,
                name: "prb1".to_string(),
                values: IndexMap::from([
                    (
                        "instances".to_string(),
                        vec!["prb1_instances".to_string(), "global_instances".to_string()],
                    ),
                    ("flows".to_string(), vec!["prb1_flow".to_string()]),
                ]),
            },
            ResourceRow {
                sheet: "global".to_string(),
                kind: IGXLResourceKind::Jobs,
                name: "prb2".to_string(),
                values: IndexMap::from([
                    (
                        "instances".to_string(),
                        vec!["prb1_instances, external_instances".to_string()],
                    ),
                    ("flows".to_string(), vec!["prb1_flow".to_string()]),
                ]),
            },
            ResourceRow {
                sheet: "global".to_string(),
                kind: IGXLResourceKind::Jobs,
                name: "prb3".to_string(),
                values: IndexMap::from([
                    (
                        "instances".to_string(),
                        vec!["prb1_instances.txt".to_string()],
                    ),
                    ("flows".to_string(), vec!["prb1_flow".to_string()]),
                ]),
            },
        ]
    };

    let mut basic_rows = make_rows();
    let omitted = HashSet::from(["prb1_instances".to_string()]);
    reconcile_job_sheets(&mut basic_rows, &omitted);
    let dir = tempdir()?;
    ResourceGenerator::new(basic_rows).render(dir.path())?;
    let job_list = std::fs::read_to_string(dir.path().join("global.txt"))?;
    let lines: Vec<Vec<&str>> = job_list
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect())
        .collect();
    // Columns: Job Name (0), Pin Map (1), Test Instances (2), Flow Table (3)
    assert_eq!(lines[0][0], "prb1");
    assert_eq!(lines[0][2], "global_instances");
    assert_eq!(lines[0][3], "prb1_flow");
    assert_eq!(lines[1][0], "prb2");
    assert_eq!(lines[1][2], "external_instances");
    assert_eq!(lines[2][0], "prb3");
    assert_eq!(lines[2][2], "");

    // Classic mode (no omitted sheets) leaves references untouched
    let mut classic_rows = make_rows();
    reconcile_job_sheets(&mut classic_rows, &HashSet::new());
    let classic_dir = tempdir()?;
    ResourceGenerator::new(classic_rows).render(classic_dir.path())?;
    let classic_job_list = std::fs::read_to_string(classic_dir.path().join("global.txt"))?;
    assert!(classic_job_list.contains("\tprb1_instances,global_instances\t"));
    Ok(())
}

#[test]
fn basic_flow_table_honors_job_declared_sheets_on_local_name_collision() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    for provider_first in [true, false] {
        let cases: [(&str, Option<Vec<String>>, &str); 3] = [
            (
                "provider_only",
                Some(vec!["provider_instances".to_string()]),
                "Provider.Routine",
            ),
            (
                "local_and_provider",
                Some(vec![
                    "consumer_instances".to_string(),
                    "provider_instances".to_string(),
                ]),
                "Local.Routine",
            ),
            ("unconstrained", None, "Local.Routine"),
        ];
        for (label, job_instances, expected_proc) in cases {
            let provider = node!(PGM::Flow, "provider".to_string() =>
                node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
                node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
                node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Provider.Routine"), false)
            );
            let consumer = match job_instances {
                Some(instances) => node!(PGM::Flow, "consumer".to_string() =>
                    node!(PGM::DefTest, 2, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
                    node!(PGM::SetAttr, 2, "proc_type".to_string(), any(".NET"), false),
                    node!(PGM::SetAttr, 2, "proc_name".to_string(), any("Local.Routine"), false),
                    node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("call_shared"), None, None, Some(10)),
                    node!(PGM::IGXLResource, IGXLResource {
                        kind: IGXLResourceKind::Jobs,
                        name: "job_consumer".to_string(),
                        values: IndexMap::from([
                            ("instances".to_string(), instances),
                            ("flows".to_string(), vec!["consumer_flow".to_string()]),
                        ]),
                    })
                ),
                None => node!(PGM::Flow, "consumer".to_string() =>
                    node!(PGM::DefTest, 2, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
                    node!(PGM::SetAttr, 2, "proc_type".to_string(), any(".NET"), false),
                    node!(PGM::SetAttr, 2, "proc_name".to_string(), any("Local.Routine"), false),
                    node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("call_shared"), None, None, Some(10)),
                    node!(PGM::IGXLResource, IGXLResource {
                        kind: IGXLResourceKind::Jobs,
                        name: "job_consumer".to_string(),
                        values: IndexMap::from([
                            ("flows".to_string(), vec!["consumer_flow".to_string()]),
                        ]),
                    })
                ),
            };
            let ordered = if provider_first {
                vec![("provider", provider), ("consumer", consumer)]
            } else {
                vec![("consumer", consumer), ("provider", provider)]
            };
            let mut model = Model::new(SupportedTester::ULTRAFLEX);
            let mut processed = vec![];
            for (name, root) in ordered {
                let mut src = crate::ast::AST::new();
                src.start(root);
                let (ast, next_model) =
                    process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
                model = next_model;
                processed.push((name.to_string(), ast));
            }
            let dir = tempdir()?;
            render_basic_flows(&processed, dir.path(), model, true)?;
            let consumer_rendered = std::fs::read_to_string(dir.path().join("consumer_flow.txt"))?;
            let row = find_flow_row(&consumer_rendered, "Test", "shared");
            assert_eq!(
                (row[36], row[37]),
                (".NET", expected_proc),
                "provider_first={}, case={}",
                provider_first,
                label
            );
        }
    }
    Ok(())
}

#[test]
fn basic_flow_table_rejects_ungated_shared_row_with_conflicting_active_jobs() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));

    // Case 1: one active job resolves to a generated provider and another uses an external sheet.
    let build_generated_vs_external = || -> Result<(Model, Vec<(String, Node<PGM>)>)> {
        let alpha = node!(PGM::Flow, "alpha".to_string() =>
            node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
            node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
            node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
        );
        let consumer = node!(PGM::Flow, "consumer".to_string() =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("ungated"), None, None, Some(10)),
            node!(PGM::IGXLResource, IGXLResource {
                kind: IGXLResourceKind::Jobs,
                name: "job_a".to_string(),
                values: IndexMap::from([
                    ("instances".to_string(), vec!["alpha_instances".to_string()]),
                    ("flows".to_string(), vec!["consumer_flow".to_string()]),
                ]),
            }),
            node!(PGM::IGXLResource, IGXLResource {
                kind: IGXLResourceKind::Jobs,
                name: "job_b".to_string(),
                values: IndexMap::from([
                    ("instances".to_string(), vec!["external_instances".to_string()]),
                    ("flows".to_string(), vec!["consumer_flow".to_string()]),
                ]),
            })
        );
        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        let mut processed = vec![];
        for (name, root) in [("alpha", alpha), ("consumer", consumer)] {
            let mut src = crate::ast::AST::new();
            src.start(root);
            let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
            model = next_model;
            processed.push((name.to_string(), ast));
        }
        Ok((model, processed))
    };

    let (model, processed) = build_generated_vs_external()?;
    let dir = tempdir()?;
    let err = render_basic_flows(&processed, dir.path(), model, true)
        .err()
        .expect("ungated row with generated and external active jobs must fail in Basic mode");
    let msg = err.to_string();
    assert!(msg.contains("consumer"), "err={}", msg);
    assert!(msg.contains("shared"), "err={}", msg);
    assert!(msg.contains("job_a"), "err={}", msg);
    assert!(msg.contains("job_b"), "err={}", msg);
    assert!(msg.contains("if_job"), "err={}", msg);

    // Classic mode still renders the same ungated flow without error.
    let (classic_model, classic_processed) = build_generated_vs_external()?;
    let classic_dir = tempdir()?;
    let mut classic_model = classic_model;
    for (name, ast) in &classic_processed {
        let (next_model, _, _, _) = render_flow_as(
            ast,
            classic_dir.path(),
            classic_model,
            name,
            false,
            false,
            None,
            None,
        )?;
        classic_model = next_model;
    }
    let classic_flow = std::fs::read_to_string(classic_dir.path().join("consumer_flow.txt"))?;
    let classic_row = find_flow_row(&classic_flow, "Test", "shared");
    assert_eq!(classic_row[2], "");

    // Case 2: two active jobs resolve to different generated providers on an ungated row.
    let alpha = node!(PGM::Flow, "alpha".to_string() =>
        node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
    );
    let beta = node!(PGM::Flow, "beta".to_string() =>
        node!(PGM::DefTest, 2, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 2, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 2, "proc_name".to_string(), any("Beta.Routine"), false)
    );
    let consumer_two_gen = node!(PGM::Flow, "consumer".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("ungated_two"), None, None, Some(10)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_a".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["alpha_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        }),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_b".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["beta_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        })
    );
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    let mut processed = vec![];
    for (name, root) in [
        ("alpha", alpha),
        ("beta", beta),
        ("consumer", consumer_two_gen),
    ] {
        let mut src = crate::ast::AST::new();
        src.start(root);
        let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
        model = next_model;
        processed.push((name.to_string(), ast));
    }
    let dir_two = tempdir()?;
    let err_two = render_basic_flows(&processed, dir_two.path(), model, true)
        .err()
        .expect("ungated row with two differing generated providers must fail in Basic mode");
    let msg_two = err_two.to_string();
    assert!(msg_two.contains("Alpha.Routine"), "err={}", msg_two);
    assert!(msg_two.contains("Beta.Routine"), "err={}", msg_two);
    assert!(msg_two.contains("if_job"), "err={}", msg_two);

    // Case 3: gating by job resolves each row independently (generated vs external).
    let alpha = node!(PGM::Flow, "alpha".to_string() =>
        node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
    );
    let consumer_gated = node!(PGM::Flow, "consumer".to_string() =>
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_a".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("gated_a"), None, None, Some(10))
        ),
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_b".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("gated_b"), None, None, Some(20))
        ),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_a".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["alpha_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        }),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_b".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["external_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        })
    );
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    let mut processed = vec![];
    for (name, root) in [("alpha", alpha), ("consumer", consumer_gated)] {
        let mut src = crate::ast::AST::new();
        src.start(root);
        let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
        model = next_model;
        processed.push((name.to_string(), ast));
    }
    let dir_gated = tempdir()?;
    render_basic_flows(&processed, dir_gated.path(), model, true)?;
    let gated_rendered = std::fs::read_to_string(dir_gated.path().join("consumer_flow.txt"))?;
    let rows: Vec<Vec<&str>> = gated_rendered
        .lines()
        .skip(4)
        .map(|line| line.split('\t').skip(1).collect())
        .filter(|cols: &Vec<&str>| cols[5] == "Test" && cols[6] == "shared")
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][2], "JOB_A");
    assert_eq!((rows[0][36], rows[0][37]), (".NET", "Alpha.Routine"));
    assert_eq!(rows[1][2], "JOB_B");
    assert!(rows[1][36..178].iter().all(|field| field.is_empty()));

    // Case 4: two active jobs that resolve to the same generated instance succeed ungated.
    let alpha = node!(PGM::Flow, "alpha".to_string() =>
        node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
        node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
        node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
    );
    let consumer_agree = node!(PGM::Flow, "consumer".to_string() =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("agree"), None, None, Some(10)),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_a".to_string(),
            values: IndexMap::from([
                ("instances".to_string(), vec!["alpha_instances".to_string()]),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        }),
        node!(PGM::IGXLResource, IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_b".to_string(),
            values: IndexMap::from([
                (
                    "instances".to_string(),
                    vec!["alpha_instances".to_string(), "external_instances".to_string()],
                ),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        })
    );
    let mut model = Model::new(SupportedTester::ULTRAFLEX);
    let mut processed = vec![];
    for (name, root) in [("alpha", alpha), ("consumer", consumer_agree)] {
        let mut src = crate::ast::AST::new();
        src.start(root);
        let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
        model = next_model;
        processed.push((name.to_string(), ast));
    }
    let dir_agree = tempdir()?;
    render_basic_flows(&processed, dir_agree.path(), model, true)?;
    let agree_rendered = std::fs::read_to_string(dir_agree.path().join("consumer_flow.txt"))?;
    let agree_row = find_flow_row(&agree_rendered, "Test", "shared");
    assert_eq!((agree_row[36], agree_row[37]), (".NET", "Alpha.Routine"));

    Ok(())
}

#[test]
fn basic_flow_table_uses_effective_job_gate_for_nested_conditions() -> Result<()> {
    let any = |value: &str| Some(ParamValue::Any(value.to_string()));
    let build_program = |consumer_body: Node<PGM>,
                         extra_jobs: Vec<Node<PGM>>|
     -> Result<(Model, Vec<(String, Node<PGM>)>)> {
        let alpha = node!(PGM::Flow, "alpha".to_string() =>
            node!(PGM::DefTest, 1, "shared".to_string(), SupportedTester::ULTRAFLEX, "std".to_string(), "custom".to_string()),
            node!(PGM::SetAttr, 1, "proc_type".to_string(), any(".NET"), false),
            node!(PGM::SetAttr, 1, "proc_name".to_string(), any("Alpha.Routine"), false)
        );
        let mut consumer_children = vec![
            consumer_body,
            node!(
                PGM::IGXLResource,
                IGXLResource {
                    kind: IGXLResourceKind::Jobs,
                    name: "job_a".to_string(),
                    values: IndexMap::from([
                        ("instances".to_string(), vec!["alpha_instances".to_string()]),
                        ("flows".to_string(), vec!["consumer_flow".to_string()]),
                    ]),
                }
            ),
            node!(
                PGM::IGXLResource,
                IGXLResource {
                    kind: IGXLResourceKind::Jobs,
                    name: "job_b".to_string(),
                    values: IndexMap::from([
                        (
                            "instances".to_string(),
                            vec!["external_instances".to_string()]
                        ),
                        ("flows".to_string(), vec!["consumer_flow".to_string()]),
                    ]),
                }
            ),
        ];
        consumer_children.extend(extra_jobs);
        let mut consumer = node!(PGM::Flow, "consumer".to_string());
        consumer.children = consumer_children.into_iter().map(Box::new).collect();

        let mut model = Model::new(SupportedTester::ULTRAFLEX);
        let mut processed = vec![];
        for (name, root) in [("alpha", alpha), ("consumer", consumer)] {
            let mut src = crate::ast::AST::new();
            src.start(root);
            let (ast, next_model) = process_flow(&src, model, SupportedTester::ULTRAFLEX, true)?;
            model = next_model;
            processed.push((name.to_string(), ast));
        }
        Ok((model, processed))
    };

    // Case 1: if_job(["job_a", "job_b"]) containing if_job("job_a") narrows both the Basic Job
    // column and active-job lookup to JOB_A, while classic mode keeps its original concatenation.
    let nested_narrow = || {
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_a".to_string(), "job_b".to_string()]) =>
            node!(PGM::Condition, FlowCondition::IfJob(vec!["job_a".to_string()]) =>
                node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("nested_a"), None, None, Some(10))
            )
        )
    };
    let (model, processed) = build_program(nested_narrow(), vec![])?;
    let dir = tempdir()?;
    render_basic_flows(&processed, dir.path(), model, true)?;
    let rendered = std::fs::read_to_string(dir.path().join("consumer_flow.txt"))?;
    let row = find_flow_row(&rendered, "Test", "shared");
    assert_eq!(row[2], "JOB_A");
    assert_eq!((row[36], row[37]), (".NET", "Alpha.Routine"));

    let (classic_model, classic_processed) = build_program(nested_narrow(), vec![])?;
    let classic_dir = tempdir()?;
    let mut classic_model = classic_model;
    for (name, ast) in &classic_processed {
        let (next_model, _, _, _) = render_flow_as(
            ast,
            classic_dir.path(),
            classic_model,
            name,
            false,
            false,
            None,
            None,
        )?;
        classic_model = next_model;
    }
    let classic_rendered = std::fs::read_to_string(classic_dir.path().join("consumer_flow.txt"))?;
    let classic_row = find_flow_row(&classic_rendered, "Test", "shared");
    assert_eq!(classic_row[2], "JOB_A,JOB_B,JOB_A");

    // Case 2: a single if_job(["job_a", "job_b", "job_a"]) still covers both jobs and raises
    // the generated-vs-external conflict diagnostic.
    let flat_dup = node!(PGM::Condition, FlowCondition::IfJob(vec![
            "job_a".to_string(),
            "job_b".to_string(),
            "job_a".to_string(),
        ]) =>
        node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("flat_dup"), None, None, Some(20))
    );
    let (model, processed) = build_program(flat_dup, vec![])?;
    let dir_dup = tempdir()?;
    let err = render_basic_flows(&processed, dir_dup.path(), model, true)
        .err()
        .expect("single if_job covering both conflicting jobs must fail in Basic mode");
    assert!(err.to_string().contains("if_job"), "err={}", err);

    // Case 3: nested positive gates whose intersection still spans both conflicting jobs fail.
    let nested_conflict = node!(PGM::Condition, FlowCondition::IfJob(vec![
            "job_a".to_string(),
            "job_b".to_string(),
            "job_c".to_string(),
        ]) =>
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_a".to_string(), "job_b".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("nested_ab"), None, None, Some(30))
        )
    );
    let (model, processed) = build_program(nested_conflict, vec![])?;
    let dir_conflict = tempdir()?;
    let err = render_basic_flows(&processed, dir_conflict.path(), model, true)
        .err()
        .expect("nested if_job intersection covering both conflicting jobs must fail");
    assert!(err.to_string().contains("if_job"), "err={}", err);

    // Case 4: disjoint nested positive gates produce an unreachable row that Basic mode omits.
    let disjoint = node!(PGM::Condition, FlowCondition::IfJob(vec!["job_a".to_string()]) =>
        node!(PGM::Condition, FlowCondition::IfJob(vec!["job_b".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("disjoint"), None, None, Some(40))
        )
    );
    let (model, processed) = build_program(disjoint, vec![])?;
    let dir_disjoint = tempdir()?;
    render_basic_flows(&processed, dir_disjoint.path(), model, true)?;
    let disjoint_rendered = std::fs::read_to_string(dir_disjoint.path().join("consumer_flow.txt"))?;
    let disjoint_rows: Vec<&str> = disjoint_rendered
        .lines()
        .skip(4)
        .filter(|line| {
            let cols: Vec<&str> = line.split('\t').skip(1).collect();
            cols.get(5) == Some(&"Test") && cols.get(6) == Some(&"shared")
        })
        .collect();
    assert!(disjoint_rows.is_empty());

    // Case 5: nested unless_job gates accumulate exclusions consistently across Job cell and lookup.
    let nested_unless = node!(PGM::Condition, FlowCondition::UnlessJob(vec!["job_b".to_string()]) =>
        node!(PGM::Condition, FlowCondition::UnlessJob(vec!["job_c".to_string()]) =>
            node!(PGM::TestStr, "shared".to_string(), FlowID::from_str("nested_unless"), None, None, Some(50))
        )
    );
    let job_c = node!(
        PGM::IGXLResource,
        IGXLResource {
            kind: IGXLResourceKind::Jobs,
            name: "job_c".to_string(),
            values: IndexMap::from([
                (
                    "instances".to_string(),
                    vec!["external_instances".to_string()]
                ),
                ("flows".to_string(), vec!["consumer_flow".to_string()]),
            ]),
        }
    );
    let (model, processed) = build_program(nested_unless, vec![job_c])?;
    let dir_unless = tempdir()?;
    render_basic_flows(&processed, dir_unless.path(), model, true)?;
    let unless_rendered = std::fs::read_to_string(dir_unless.path().join("consumer_flow.txt"))?;
    let unless_row = find_flow_row(&unless_rendered, "Test", "shared");
    assert_eq!(unless_row[2], "!JOB_B,!JOB_C");
    assert_eq!((unless_row[36], unless_row[37]), (".NET", "Alpha.Routine"));

    Ok(())
}

#[test]
fn rejects_smt8_external_and_repeated_flow_nodes() -> crate::Result<()> {
    use crate::prog_gen::flow_api::{external_flow_node, repeat_sub_flow_node};

    // An external flow is called by name, without parameters
    let ext = external_flow_node(
        "Flow_powerdown",
        None,
        vec![("count".to_string(), "3".to_string())],
        None,
        None,
    )?;
    let rep = repeat_sub_flow_node("SHARED", None, None)?;
    for (bad_node, message) in [
        (ext, "a call opcode takes only the flow sheet's name"),
        (rep, "only supported for V93KSMT8"),
    ] {
        let mut ast = crate::ast::AST::new();
        ast.start(node!(PGM::Flow, "main".to_string() => bad_node));
        let (processed, model) = process_flow(
            &ast,
            Model::new(SupportedTester::ULTRAFLEX),
            SupportedTester::ULTRAFLEX,
            true,
        )?;
        let mut generator = FlowGenerator::new(model);
        let err = processed.process(&mut generator).unwrap_err().to_string();
        assert!(err.contains(message), "{}", err);
    }
    Ok(())
}

#[test]
fn an_external_flow_is_a_call_of_its_flow_sheet() -> crate::Result<()> {
    use crate::prog_gen::flow_api::external_flow_node;

    let flow = node!(PGM::Flow, "main".to_string() =>
        external_flow_node("Flow_powerdown", None, vec![], None, None)?,
        node!(PGM::Condition, FlowCondition::IfEnable(vec!["DEBUG".to_string()]) =>
            external_flow_node("Flow_debug", Some("debug"), vec![], None, None)?
        )
    );
    let mut ast = crate::ast::AST::new();
    ast.start(flow);
    let (processed, model) = process_flow(
        &ast,
        Model::new(SupportedTester::ULTRAFLEX),
        SupportedTester::ULTRAFLEX,
        true,
    )?;
    let mut generator = FlowGenerator::new(model);
    processed.process(&mut generator)?;
    let calls = generator
        .classic_rows()
        .iter()
        .map(|row| {
            row.split('\t')
                .skip(1)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|columns| columns.len() > 6 && columns[5] == "call")
        .map(|columns| (columns[1].clone(), columns[6].clone()))
        .collect::<Vec<_>>();
    assert_eq!(
        calls,
        [
            (String::new(), "Flow_powerdown".to_string()),
            ("DEBUG".to_string(), "Flow_debug".to_string()),
        ]
    );
    Ok(())
}
