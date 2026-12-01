use super::*;
use crate::prog_gen::{
    BinType, FlowCondition, FlowID, IGXLResource, IGXLResourceKind, Limit, LimitSelector,
    LimitType, Model, ParamValue, PatternGroupType, ResourcesType, SupportedTester, PGM,
};
use indexmap::IndexMap;
use std::path::PathBuf;
use tempfile::tempdir;

fn find_flow_row<'a>(flow: &'a str, opcode: &str, parameter: &str) -> Vec<&'a str> {
    flow.lines()
        .map(|line| line.split('\t').skip(1).collect::<Vec<_>>())
        .find(|columns| columns.len() == 32 && columns[5] == opcode && columns[6] == parameter)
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
    files.push(
        write_referenced_list(dir.path(), patterns, false)?
            .unwrap()
            .0,
    );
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
    assert_eq!(resources::uflex_spec_expression(""), "0");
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
    assert!(generator
        .rows
        .iter()
        .any(|row| row.starts_with("\tRETRY\t") && row.contains("\tnop\t")));
    assert!(generator
        .rows
        .iter()
        .any(|row| row.contains("\tgoto\tRETRY\t")));
    assert!(generator.rows.iter().any(|row| row.ends_with("retry loop")));
    let multi = generator
        .rows
        .iter()
        .find(|row| row.contains("multi flag"))
        .unwrap();
    let columns = multi.split('\t').skip(1).collect::<Vec<_>>();
    assert_eq!(columns[22], "any-active");
    assert_eq!(columns[24], "flag-true");
    assert_eq!(columns[25], "FLAG1,FLAG2");
    let unless_multi = generator
        .rows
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

    for text in ["if F", "unless F", "unless E", "if E"] {
        assert!(
            combined.rows.iter().any(|row| row.contains(text)),
            "{}: {:?}",
            text,
            combined.rows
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
        rows_without_labels(&combined.rows),
        rows_without_labels(&uncombined.rows)
    );
    Ok(())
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
fn preserves_explicit_absolute_resource_sheet_under_relative_output_root() -> Result<()> {
    let _guard = crate::prog_gen::FLOW_TEST_LOCK.lock();
    let dir = tempdir()?;
    let base_dir = dir.path();
    let rel_out = Path::new("rel-output");
    let abs_sheet = base_dir.join(rel_out).join("absolute-specs.txt");
    let abs_sheet_str = abs_sheet.to_string_lossy().to_string();

    crate::FLOW.reset();
    crate::FLOW.start("main")?;
    crate::prog_gen::flow_api::set_igxl_resources_filename(
        IGXLResourceKind::References,
        abs_sheet_str.clone(),
        None,
    )?;
    crate::prog_gen::flow_api::define_igxl_resource(
        "references".to_string(),
        "library.xla".to_string(),
        IndexMap::from([("comment".to_string(), vec!["shared library".to_string()])]),
        None,
    )?;
    crate::FLOW.end()?;

    let config = crate::PROG_GEN_CONFIG.snapshot();

    // Path-only API: explicitly absolute sheet path must stay absolute even though it resides
    // beneath the anchored relative output root, while flow sheets remain relative.
    let (plain_paths, _) = crate::prog_gen::render_program_with_config_and_base(
        SupportedTester::ULTRAFLEX,
        rel_out,
        Some(base_dir),
        &config,
    )?;
    assert!(
        plain_paths.contains(&abs_sheet),
        "expected absolute resource sheet {} in path-only output {:?}",
        abs_sheet.display(),
        plain_paths
    );
    assert!(
        !plain_paths.contains(&rel_out.join("absolute-specs.txt")),
        "absolute resource sheet must not be rewritten as relative: {:?}",
        plain_paths
    );
    assert!(
        plain_paths.contains(&rel_out.join("main_flow.txt")),
        "relative flow sheet should retain relative output root: {:?}",
        plain_paths
    );
    assert!(abs_sheet.is_file());

    // Digest API: same preservation of explicitly absolute resource sheet path and digest.
    let (digest_pairs, _) = crate::prog_gen::render_program_with_digests_and_config_and_base(
        SupportedTester::ULTRAFLEX,
        rel_out,
        Some(base_dir),
        &config,
    )?;
    let abs_entry = digest_pairs
        .iter()
        .find(|(path, _)| path == &abs_sheet)
        .expect("expected absolute resource sheet in digest output");
    assert!(
        !digest_pairs
            .iter()
            .any(|(path, _)| path == &rel_out.join("absolute-specs.txt")),
        "absolute resource sheet must not be rewritten as relative in digest output: {:?}",
        digest_pairs
    );
    assert_eq!(
        crate::utils::file::sha256_hex(&std::fs::read(&abs_sheet)?),
        abs_entry.1
    );
    assert!(
        digest_pairs
            .iter()
            .any(|(path, _)| path == &rel_out.join("main_flow.txt")),
        "relative flow sheet should retain relative output root in digest output: {:?}",
        digest_pairs
    );

    crate::FLOW.reset();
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
fn resource_generator_publishes_pre_resolved_sheet_io_paths_without_reresolving() -> Result<()> {
    let dir = tempdir()?;
    let dir_a = dir.path().join("a");
    let dir_b = dir.path().join("b");
    std::fs::create_dir_all(&dir_a)?;
    std::fs::create_dir_all(&dir_b)?;

    let rows = vec![ResourceRow {
        sheet: "specs".to_string(),
        kind: IGXLResourceKind::GlobalSpecs,
        name: "VDD".to_string(),
        values: IndexMap::from([
            ("job".to_string(), vec![String::new()]),
            ("value".to_string(), vec!["1.0".to_string()]),
            ("comment".to_string(), vec!["core supply".to_string()]),
        ]),
    }];

    // Resolve once against dir_a, then publish with a different temp-part io_output_dir (dir_b):
    // publication must write to the pre-resolved io_path under dir_a and never re-resolve into dir_b.
    let anchor_a =
        crate::utils::file::PathAnchorContext::capture(Path::new("rel_out"), Some(&dir_a))?;
    let gen_plain = ResourceGenerator::new(rows.clone());
    let resolved = gen_plain.resolve_sheets(&anchor_a, Path::new("rel_out"))?;
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].io_path, dir_a.join("rel_out").join("specs.txt"));
    assert_eq!(
        resolved[0].display_path,
        Path::new("rel_out").join("specs.txt")
    );

    let plain_out = gen_plain.render_resolved_with_digests(&dir_b, &resolved, false)?;
    assert_eq!(plain_out.len(), 1);
    assert_eq!(plain_out[0].0, resolved[0].io_path);
    assert_eq!(plain_out[0].1, resolved[0].display_path);
    assert!(plain_out[0].2.is_none());
    assert!(dir_a.join("rel_out").join("specs.txt").is_file());
    assert!(!dir_b.join("specs.txt").exists());
    assert!(!dir_b.join("rel_out").join("specs.txt").exists());

    // Digest API: same single-resolution behavior with matching SHA-256 digest.
    let gen_dig = ResourceGenerator::new(rows);
    let dig_out = gen_dig.render_resolved_with_digests(&dir_b, &resolved, true)?;
    assert_eq!(dig_out.len(), 1);
    assert_eq!(dig_out[0].0, resolved[0].io_path);
    assert_eq!(dig_out[0].1, resolved[0].display_path);
    let expected_digest = crate::utils::file::sha256_hex(&std::fs::read(&resolved[0].io_path)?);
    assert_eq!(dig_out[0].2.as_deref(), Some(expected_digest.as_str()));
    assert!(!dir_b.join("specs.txt").exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_drive_relative_resource_sheet_locks_and_writes_render_entry_path_across_chdir(
) -> Result<()> {
    use std::path::{Component, Prefix};

    let _flow_guard = crate::prog_gen::FLOW_TEST_LOCK.lock();
    let _cwd_guard = crate::utils::file::CWD_TEST_LOCK.lock();

    struct CwdRestore(PathBuf);
    impl Drop for CwdRestore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    let _restore = CwdRestore(std::env::current_dir()?);

    let dir = tempdir()?;
    let dir_a = dir.path().join("a");
    let dir_b = dir.path().join("b");
    let out_dir = dir.path().join("out");
    std::fs::create_dir_all(&dir_a)?;
    std::fs::create_dir_all(&dir_b)?;
    std::fs::create_dir_all(&out_dir)?;

    let drive_letter = match dir_a.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d as char,
            _ => bail!("Expected disk prefix on Windows tempdir"),
        },
        _ => bail!("Expected drive prefix on Windows tempdir"),
    };
    let drive_sheet = format!("{}:specs.txt", drive_letter);
    let drive_sheet_path = PathBuf::from(&drive_sheet);
    assert!(!drive_sheet_path.is_absolute());

    // 1. Direct lock-selection -> chdir -> publication check on ResourceGenerator.
    std::env::set_current_dir(&dir_a)?;
    let anchor = crate::utils::file::PathAnchorContext::capture(&out_dir, None)?;
    let rows = vec![ResourceRow {
        sheet: drive_sheet.clone(),
        kind: IGXLResourceKind::GlobalSpecs,
        name: "VDD".to_string(),
        values: IndexMap::from([
            ("job".to_string(), vec![String::new()]),
            ("value".to_string(), vec!["1.0".to_string()]),
            ("comment".to_string(), vec!["core supply".to_string()]),
        ]),
    }];
    let resource_gen = ResourceGenerator::new(rows);
    let resolved = resource_gen.resolve_sheets(&anchor, &out_dir)?;
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].io_path, dir_a.join("specs.txt"));
    assert_eq!(resolved[0].display_path, drive_sheet_path);

    let _lock = crate::utils::file::acquire_destination_locks(
        resolved.iter().map(|s| s.io_path.as_path()),
    )?;
    // Change working directory on the same drive between lock selection and publication.
    std::env::set_current_dir(&dir_b)?;
    let published =
        resource_gen.render_resolved_with_digests(anchor.io_output_dir(), &resolved, true)?;
    drop(_lock);
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].0, dir_a.join("specs.txt"));
    assert_eq!(published[0].1, drive_sheet_path);
    assert!(dir_a.join("specs.txt").is_file());
    assert!(!dir_b.join("specs.txt").exists());
    let expected_digest = crate::utils::file::sha256_hex(&std::fs::read(dir_a.join("specs.txt"))?);
    assert_eq!(published[0].2.as_deref(), Some(expected_digest.as_str()));
    std::fs::remove_file(dir_a.join("specs.txt"))?;

    // 2. End-to-end render_program_with_config_and_anchor & digests API after chdir on same drive.
    crate::FLOW.reset();
    crate::FLOW.start("main")?;
    crate::prog_gen::flow_api::set_igxl_resources_filename(
        IGXLResourceKind::References,
        drive_sheet.clone(),
        None,
    )?;
    crate::prog_gen::flow_api::define_igxl_resource(
        "references".to_string(),
        "library.xla".to_string(),
        IndexMap::from([("comment".to_string(), vec!["shared library".to_string()])]),
        None,
    )?;
    crate::FLOW.end()?;

    let config = crate::PROG_GEN_CONFIG.snapshot();
    std::env::set_current_dir(&dir_a)?;
    let anchor_e2e = crate::utils::file::PathAnchorContext::capture(&out_dir, None)?;
    std::env::set_current_dir(&dir_b)?;

    let (plain_paths, _) = crate::prog_gen::render_program_with_config_and_anchor(
        SupportedTester::ULTRAFLEX,
        &out_dir,
        &anchor_e2e,
        &config,
    )?;
    assert!(plain_paths.iter().any(|p| p == &drive_sheet_path));
    assert!(dir_a.join("specs.txt").is_file());
    assert!(!dir_b.join("specs.txt").exists());
    std::fs::remove_file(dir_a.join("specs.txt"))?;

    let (digest_pairs, _) = crate::prog_gen::render_program_with_digests_and_config_and_anchor(
        SupportedTester::ULTRAFLEX,
        &out_dir,
        &anchor_e2e,
        &config,
    )?;
    let sheet_entry = digest_pairs
        .iter()
        .find(|(p, _)| p == &drive_sheet_path)
        .expect("expected drive-relative sheet in digest output");
    assert!(dir_a.join("specs.txt").is_file());
    assert!(!dir_b.join("specs.txt").exists());
    assert_eq!(
        crate::utils::file::sha256_hex(&std::fs::read(dir_a.join("specs.txt"))?),
        sheet_entry.1
    );

    crate::FLOW.reset();
    Ok(())
}
