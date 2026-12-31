use super::*;
use serde_json::json;

/// The shape of a real image-to-3D graph: a picture, a text, four samplers whose seeds
/// keep their gaps, and two files, one of them long to make.
fn definition() -> GraphDefinition {
    serde_json::from_value(json!({
        "graph": {
            "1": {"class_type": "LoadImage", "inputs": {"image": "of-another-run.png"}},
            "2": {"class_type": "Sampler", "inputs": {"seed": 7, "image": ["1", 0]}},
            "3": {"class_type": "Sampler", "inputs": {"seed": 21, "image": ["1", 0]}},
            "4": {"class_type": "Remesh", "inputs": {
                "mesh": ["2", 0], "sign_mode": "flood", "sign_mode.fill": 20.0}},
            "5": {"class_type": "Bake", "inputs": {"size": 2048, "mesh": ["4", 0]}},
            "6": {"class_type": "Occlusion", "inputs": {"size": 1024, "mesh": ["4", 0]}},
            "7": {"class_type": "SaveGLB", "inputs": {"filename_prefix": "light", "mesh": ["5", 0]}},
            "8": {"class_type": "SaveGLB", "inputs": {"filename_prefix": "full", "mesh": ["3", 0]}},
        },
        "inputs": [
            {"name": "picture", "kind": "image", "targets": [{"node": "1", "field": "image"}]},
            {"name": "seed", "kind": "seed", "targets": [
                {"node": "2", "field": "seed"}, {"node": "3", "field": "seed", "offset": 14}]},
            {"name": "fill", "kind": "number", "default": 20.0, "min": 0.0, "max": 100.0,
             "targets": [{"node": "4", "field": "sign_mode.fill"}]},
            {"name": "texture", "kind": "integer", "default": 2048, "min": 256.0, "max": 4096.0,
             "targets": [{"node": "5", "field": "size"},
                         {"node": "6", "field": "size", "max": 1024.0}]},
        ],
        "outputs": [
            {"name": "light", "node": "7", "kind": "file", "default": true},
            {"name": "full", "node": "8", "kind": "file"},
        ],
        "timeout_secs": 5400,
    }))
    .unwrap()
}

fn object_info() -> Value {
    let one = |field: &str, line: Value| json!({"input": {"required": {field: line}}});
    json!({
        "LoadImage": {"input": {"required": {"image": [["there.png"], {"image_upload": true}]}},
                      "output": ["IMAGE", "MASK"]},
        "Sampler": one("seed", json!(["INT", {"control_after_generate": true}])),
        "Remesh": one("sign_mode", json!(["COMFY_DYNAMICCOMBO_V3", {"options": [
            {"key": "flood", "inputs": {"required": {"fill": ["FLOAT", {}]}}},
            {"key": "winding", "inputs": {"required": {"solver": [["fast", "exact"], {}]}}},
        ]}])),
        "Bake": one("size", json!(["INT", {}])),
        "Occlusion": one("size", json!(["INT", {}])),
        "SaveGLB": {"input": {"required": {}}, "output_node": true},
    })
}

fn given(inputs: Value) -> Asked {
    Asked {
        inputs: inputs.as_object().cloned().unwrap(),
        ..Asked::default()
    }
}

fn run(definition: &GraphDefinition, asked: &Asked) -> GraphRun {
    let (mut inputs, outputs) = resolve(definition, asked).unwrap();
    draw_seeds(definition, &mut inputs, 500);
    GraphRun {
        digest: String::new(),
        address: "http://127.0.0.1:8199".into(),
        timeout_secs: 60,
        inputs,
        outputs,
    }
}

#[test]
fn a_launch_fills_every_target_and_leaves_out_the_outputs_not_asked() {
    let definition = definition();
    validate(&definition).unwrap();
    let asked = given(json!({"picture": "file-1", "texture": 4096, "fill": 35}));
    let run = run(&definition, &asked);
    let sent = BTreeMap::from([("picture".to_string(), "kronn-1.png".to_string())]);
    let graph = build(&definition, &run, &sent).unwrap();
    assert_eq!(graph["1"]["inputs"]["image"], "kronn-1.png");
    assert_eq!(graph["2"]["inputs"]["seed"], 500);
    assert!(
        graph.get("3").is_none(),
        "only the output not asked needs it"
    );
    // One key, not a path into the graph.
    assert_eq!(graph["4"]["inputs"]["sign_mode.fill"], 35);
    assert_eq!(graph["4"]["inputs"]["sign_mode"], "flood");
    assert_eq!(graph["5"]["inputs"]["size"], 4096);
    assert_eq!(graph["6"]["inputs"]["size"], 1024, "this node's own limit");
    assert!(graph.get("7").is_some() && graph.get("8").is_none());

    let both = Asked {
        outputs: vec!["full".into(), "light".into()],
        ..asked
    };
    let (_, outputs) = resolve(&definition, &both).unwrap();
    let names: Vec<_> = outputs.iter().map(|output| output.name.as_str()).collect();
    assert_eq!(
        names,
        ["light", "full"],
        "as declared, whatever the order asked"
    );
    let whole = GraphRun { outputs, ..run };
    let graph = build(&definition, &whole, &sent).unwrap();
    assert_eq!(graph["3"]["inputs"]["seed"], 514, "the gap of this sampler");
    assert!(build(&definition, &run_without_picture(&definition), &sent).is_ok());
}

fn run_without_picture(definition: &GraphDefinition) -> GraphRun {
    let mut run = run(definition, &given(json!({"picture": "file-1"})));
    run.inputs.remove("picture");
    run
}

#[test]
fn a_launch_is_refused_with_what_the_workflow_takes() {
    let definition = definition();
    let refused = |asked: Asked| resolve(&definition, &asked).unwrap_err();
    let missing = refused(Asked::default());
    assert!(missing.contains("« picture » is needed"), "{missing}");
    assert!(missing.contains("fill (number, optional)"), "{missing}");
    let unknown = refused(given(json!({"picture": "f", "steps": 3})));
    assert!(unknown.contains("« steps »"), "{unknown}");
    let out = refused(given(json!({"picture": "f", "texture": 9000})));
    assert!(out.contains("from 256 to 4096"), "{out}");
    let kind = refused(given(json!({"picture": "f", "texture": "big"})));
    assert!(kind.contains("a whole number"), "{kind}");
    let seed = refused(given(json!({"picture": "f", "seed": -1})));
    assert!(seed.contains("a whole number from 0"), "{seed}");
    let output = refused(Asked {
        outputs: vec!["huge".into()],
        ..given(json!({"picture": "f"}))
    });
    assert!(output.contains("light, full"), "{output}");
    // No text input: a prompt would be lost.
    let prompt = refused(Asked {
        prompt: Some("a chair".into()),
        ..given(json!({"picture": "f"}))
    });
    assert!(prompt.contains("`prompt` does not say"), "{prompt}");
    let twice = refused(Asked {
        images: vec!["g".into()],
        ..given(json!({"picture": "f"}))
    });
    assert!(twice.contains("given twice"), "{twice}");
    // The words every generation takes reach the only input they can mean.
    let common = Asked {
        images: vec!["f".into()],
        seed: Some(3),
        ..Asked::default()
    };
    let (values, _) = resolve(&definition, &common).unwrap();
    assert_eq!(
        (&values["picture"], &values["seed"]),
        (&json!("f"), &json!(3))
    );
}

#[test]
fn a_seed_nobody_chose_is_not_part_of_what_was_asked() {
    let definition = definition();
    let (values, _) = resolve(&definition, &given(json!({"picture": "f"}))).unwrap();
    assert!(!values.contains_key("seed"));
    let drawn = run(&definition, &given(json!({"picture": "f"})));
    assert_eq!(seed_of(&definition, &drawn.inputs), Some(500));
}

#[test]
fn a_declaration_that_cannot_work_is_refused_when_it_is_saved() {
    let refused = |change: &dyn Fn(&mut GraphDefinition)| {
        let mut definition = definition();
        change(&mut definition);
        validate(&definition).unwrap_err()
    };
    let node = refused(&|d| d.inputs[0].targets[0].node = "99".into());
    assert!(node.contains("no node 99"), "{node}");
    let link = refused(&|d| d.inputs[3].targets[0].field = "mesh".into());
    assert!(link.contains("comes from another node"), "{link}");
    let twice = refused(&|d| d.inputs[1].targets[0] = d.inputs[0].targets[0].clone());
    assert!(twice.contains("fed twice"), "{twice}");
    let default = refused(&|d| d.inputs[3].default = Some(json!(1)));
    assert!(default.contains("default value: from 256"), "{default}");
    let picture = refused(&|d| d.inputs[0].default = Some(json!("of-another-run.png")));
    assert!(picture.contains("no default"), "{picture}");
    let name = refused(&|d| d.inputs[0].name = "The Picture".into());
    assert!(name.contains("a-z"), "{name}");
    let output = refused(&|d| d.outputs[0].default = false);
    assert!(output.contains("at least one output"), "{output}");
    let time = refused(&|d| d.timeout_secs = 1);
    assert!(time.contains("time limit"), "{time}");
    for endpoint in ["file:///etc", "http://me:secret@host", "nowhere"] {
        let address = refused(&|d| d.endpoint = Some(endpoint.into()));
        assert!(address.contains("http://"), "{address}");
    }
    let editor = refused(&|d| d.graph = json!({"nodes": [], "links": []}));
    assert!(editor.contains("Export (API)"), "{editor}");
}

#[test]
fn the_digest_follows_what_runs_and_where() {
    let first = definition();
    let here = digest(&first, "http://127.0.0.1:8188");
    assert_eq!(here, digest(&first, "http://127.0.0.1:8188/"));
    assert_ne!(here, digest(&first, "http://127.0.0.1:8199"));
    // The same graph with its keys written in another order.
    let text = serde_json::to_string(&first).unwrap();
    let mut again: GraphDefinition = serde_json::from_str(&text).unwrap();
    let nodes = again.graph.as_object().unwrap().clone();
    again.graph = Value::Object(nodes.into_iter().rev().collect());
    assert_eq!(here, digest(&again, "http://127.0.0.1:8188"));
    again.graph["5"]["inputs"]["size"] = json!(1);
    assert_ne!(here, digest(&again, "http://127.0.0.1:8188"));
    let mut longer = first.clone();
    longer.timeout_secs += 1;
    assert_ne!(here, digest(&longer, "http://127.0.0.1:8188"));
}

#[test]
fn a_check_finds_what_a_server_lacks_and_nothing_else() {
    let mut definition = definition();
    let lacks = |definition: &GraphDefinition| {
        missing(&definition.graph, &definition.inputs, &object_info())
            .into_iter()
            .map(|gap| (gap.node, gap.field, gap.value))
            .collect::<Vec<_>>()
    };
    // The picture of another run is not on this server: it is sent with the launch.
    assert_eq!(lacks(&definition), []);
    definition.graph["4"]["inputs"]["sign_mode"] = json!("winding");
    definition.graph["4"]["inputs"]["sign_mode.solver"] = json!("magic");
    let field = Some("sign_mode.solver".to_string());
    assert_eq!(
        lacks(&definition),
        [("4".into(), field, Some("magic".into()))]
    );
    definition.graph["4"]["inputs"]["sign_mode"] = json!("none");
    let field = Some("sign_mode".to_string());
    assert_eq!(
        lacks(&definition),
        [("4".into(), field, Some("none".into()))]
    );
    definition.graph["4"]["class_type"] = json!("NotInstalled");
    assert_eq!(lacks(&definition), [("4".into(), None, None)]);
}

#[test]
fn a_graph_read_for_the_first_time_proposes_its_pictures_seeds_and_files() {
    let (inputs, outputs) = suggest(&definition().graph, &object_info());
    let found: Vec<_> = inputs.iter().map(|i| (i.name.as_str(), i.kind)).collect();
    assert_eq!(
        found,
        [
            ("image", GraphInputKind::Image),
            ("seed", GraphInputKind::Seed)
        ]
    );
    assert!(inputs[0].default.is_none());
    let gaps: Vec<_> = inputs[1].targets.iter().map(|t| t.offset).collect();
    assert_eq!(gaps, [None, Some(14)]);
    let files: Vec<_> = outputs.iter().map(|o| (o.name.as_str(), o.kind)).collect();
    assert_eq!(
        files,
        [
            ("light", MediaModality::File),
            ("full", MediaModality::File)
        ]
    );
    for (prefix, expected) in [
        ("props/Old barrel", "old_barrel"),
        ("ComfyUI", "result"),
        ("%date%/3D", "result"),
    ] {
        let node = json!({"inputs": {"filename_prefix": prefix}});
        assert_eq!(output_name(&node), expected);
    }
    let mut proposed = definition();
    (proposed.inputs, proposed.outputs) = (inputs, outputs);
    validate(&proposed).expect("a proposal can be saved as it is");
}

#[test]
fn a_finished_run_gives_each_output_its_files_in_the_declared_order() {
    let asked = definition().outputs;
    let entry = |outputs: Value| {
        json!({"run": {"outputs": outputs, "status": {"status_str": "success", "completed": true,
            "messages": [["execution_start", {"timestamp": 1000}],
                         ["execution_success", {"timestamp": 61000}]]}}})
        .to_string()
    };
    let glb = |name: &str| json!({"filename": name, "subfolder": "3d", "type": "output"});
    // The history lists the second output first, under a name of its own.
    let history = entry(json!({
        "8": {"3d": [glb("full_1.glb")]},
        "7": {"3d": [glb("light_1.glb"), glb("light_2.glb")],
              "images": [{"filename": "preview.png", "type": "temp"}]},
    }));
    let Finished::Made { files, took_ms } = finished("run", &history, &asked).unwrap() else {
        panic!("made");
    };
    let named: Vec<_> = files
        .iter()
        .map(|file| (file.name.as_str(), file.file.filename.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("light", "light_1.glb"),
            ("light_2", "light_2.glb"),
            ("full", "full_1.glb")
        ]
    );
    assert_eq!(took_ms, Some(60_000));

    let partly = finished("run", &entry(json!({"7": {"3d": [glb("a.glb")]}})), &asked);
    let said = format!("{partly:?}");
    assert!(said.contains("« full » (node 8) saved no file"), "{said}");
    assert_eq!(finished("run", "{}", &asked).unwrap(), Finished::NotYet);
    let failed = json!({"run": {"status": {"status_str": "error", "messages": [
        ["execution_error", {"node_id": "4", "node_type": "Remesh",
         "exception_message": "out of memory\n"}]]}}});
    assert_eq!(
        finished("run", &failed.to_string(), &asked).unwrap(),
        Finished::Failed("node 4 (Remesh): out of memory".into())
    );
}

#[test]
fn a_refused_graph_says_which_node_and_why() {
    assert_eq!(queued(r#"{"prompt_id":"abc"}"#).unwrap().unwrap(), "abc");
    let refused = json!({"error": {"message": "Prompt outputs failed validation"},
        "node_errors": {"5": {"class_type": "Bake", "errors": [
            {"message": "Value not in list", "details": "size: 3"}]}}});
    let said = queued(&refused.to_string()).unwrap_err();
    assert!(
        said.contains("node 5 (Bake): Value not in list size: 3"),
        "{said}"
    );
    for unclear in ["<html>", "", "{}"] {
        assert_eq!(queued(unclear), Ok(None));
    }
}

#[test]
fn a_result_keeps_its_extension_and_nothing_else_of_its_name() {
    assert_eq!(
        file_name(None, "light", "3d/x_0001.GLB", "0123456789"),
        "light-01234567.glb"
    );
    assert_eq!(
        file_name(None, "light", "../../x.sh;rm", "0123456789"),
        "light-01234567.bin"
    );
    assert_eq!(
        file_name(None, "light", "none", "0123456789"),
        "light-01234567.bin"
    );
    assert_eq!(
        file_name(Some("../Épée n°2.png"), "light", "x.glb", "0123456789"),
        "Épée-n-2-light-01234567.glb"
    );
    assert_eq!(
        file_name(Some("...png"), "light", "x.glb", "0123456789"),
        "light-01234567.glb"
    );
}

#[test]
fn a_launch_is_checked_with_its_values_and_only_what_it_computes() {
    let asked = |id: &str, node: &str| GraphOutput {
        name: id.into(),
        node: node.into(),
        kind: MediaModality::File,
        default: true,
    };
    let target = |node: &str, field: &str| GraphTarget {
        node: node.into(),
        field: field.into(),
        offset: None,
        min: None,
        max: None,
    };
    let definition = GraphDefinition {
        graph: json!({
            "1": {"class_type": "Load", "inputs": {"model": "a", "mode": "fill"}},
            "2": {"class_type": "Rare", "inputs": {"from": ["1", 0]}},
            "8": {"class_type": "Save", "inputs": {"from": ["1", 0]}},
            "9": {"class_type": "Save", "inputs": {"from": ["2", 0]}},
        }),
        inputs: vec![GraphInput {
            name: "model".into(),
            label: String::new(),
            kind: GraphInputKind::Choice,
            default: Some(json!("a")),
            min: None,
            max: None,
            choices: vec!["a".into(), "gone".into()],
            targets: vec![target("1", "model")],
        }],
        outputs: vec![asked("light", "8"), asked("full", "9")],
        endpoint: None,
        timeout_secs: 60,
    };
    let info = json!({
        "Load": {"input": {"required": {"model": [["a"]],
            "mode": ["COMFY_DYNAMICCOMBO_V3", {"options": [{"key": "fill", "inputs": {}}]}]}}},
        "Save": {"input": {"required": {}}},
    });
    let lacks = |model: &str, outputs: &[usize]| {
        let run = GraphRun {
            digest: String::new(),
            address: String::new(),
            timeout_secs: 60,
            inputs: [("model".to_string(), json!(model))].into(),
            outputs: outputs
                .iter()
                .map(|at| definition.outputs[*at].clone())
                .collect(),
        };
        let gaps = missing_for(&definition, &run, &info).unwrap();
        gaps.iter().map(said).collect::<Vec<_>>()
    };
    assert_eq!(lacks("a", &[0]), Vec::<String>::new());
    assert_eq!(lacks("a", &[0, 1]), ["the node type Rare (node 2)"]);
    assert_eq!(
        lacks("gone", &[0]),
        ["node 1 (Load) has no « gone » for model"]
    );

    let mut branch = definition.clone();
    branch.inputs[0].choices = vec!["fill".into(), "other".into()];
    branch.inputs[0].default = None;
    branch.inputs[0].targets = vec![target("1", "mode")];
    let run = GraphRun {
        digest: String::new(),
        address: String::new(),
        timeout_secs: 60,
        inputs: [("model".to_string(), json!("other"))].into(),
        outputs: vec![definition.outputs[0].clone()],
    };
    assert_eq!(missing_for(&branch, &run, &info).unwrap().len(), 1);
}

#[test]
fn an_output_another_one_reads_stays_in_the_graph() {
    let output = |name: &str, node: &str| GraphOutput {
        name: name.into(),
        node: node.into(),
        kind: MediaModality::File,
        default: true,
    };
    let declared = [output("first", "1"), output("second", "2")];
    let graph = json!({
        "1": {"class_type": "Save", "inputs": {}},
        "2": {"class_type": "Save", "inputs": {"from": ["1", 0]}},
    });
    let left = |asked: usize| {
        let mut nodes = graph.as_object().unwrap().clone();
        prune(&mut nodes, &declared, &declared[asked..=asked]);
        nodes.keys().cloned().collect::<Vec<_>>()
    };
    assert_eq!(left(1), ["1", "2"]);
    assert_eq!(left(0), ["1"]);
}

#[test]
fn limits_no_value_can_meet_are_refused_at_save() {
    assert!(sound_limits(Some(1.0), Some(1.0), true).is_ok());
    assert!(sound_limits(None, Some(0.5), false).is_ok());
    assert!(sound_limits(None, Some(0.5), true).is_err());
    assert!(sound_limits(Some(2.0), Some(1.0), false).is_err());
}
