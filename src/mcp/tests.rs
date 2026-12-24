use super::*;

fn ask(method: &str, params: Value) -> Value {
    reply(&json!(7), method, &params)
}

#[test]
fn the_session_starts_with_a_version_that_both_know() {
    let start = |version: &str| {
        let answer = ask("initialize", json!({"protocolVersion": version}));
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["result"]["serverInfo"]["name"], "kgen-view");
        answer["result"]["protocolVersion"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for version in PROTOCOLS {
        assert_eq!(start(version), version);
    }
    assert_eq!(start("1999-01-01"), PROTOCOLS[0]);
    assert_eq!(ask("ping", json!({}))["result"], json!({}));
    assert_eq!(ask("nothing", json!({}))["error"]["code"], -32601);
}

#[test]
fn every_tool_is_described_once_and_says_what_it_changes() {
    let list = tool_list();
    let mut names: Vec<_> = list
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let total = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), total);
    for tool in &list {
        let name = &tool["name"];
        assert!(tool["description"].as_str().unwrap().len() > 20, "{name}");
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        // An assistant asks the user before the tools that change files.
        let marks = &tool["annotations"];
        assert!(
            !(marks["readOnlyHint"] == true && marks["destructiveHint"] == true),
            "{name}"
        );
    }
    for name in [
        "pdf_create",
        "image_upscale",
        "viewer_open",
        "viewer_command",
    ] {
        assert!(names.contains(&name), "{name}");
    }
}

#[test]
fn the_guides_are_also_resources() {
    let list = ask("resources/list", json!({}));
    let list = list["result"]["resources"].as_array().unwrap();
    assert!(list.len() >= 5);
    for resource in list {
        let answer = ask("resources/read", json!({"uri": resource["uri"]}));
        let text = &answer["result"]["contents"][0]["text"];
        assert!(text.as_str().unwrap().len() > 200, "{resource}");
    }
    let missing = ask("resources/read", json!({"uri": "kgen://guide/none"}));
    assert_eq!(missing["error"]["code"], -32002);
}

#[test]
fn results_and_errors_have_the_format_of_the_protocol() {
    let mut result: Reply = json!({"a": 1}).into();
    result.pictures.push(tools::Picture {
        bytes: vec![1, 2, 3],
        mime: "image/png",
    });
    let value = content(Ok(result));
    assert_eq!(value["isError"], false);
    assert_eq!(value["content"][0]["type"], "text");
    assert_eq!(
        value["content"][1],
        json!({"type": "image", "data": "AQID", "mimeType": "image/png"})
    );
    let value = content(Err("No.".into()));
    assert_eq!(value["isError"], true);
    assert_eq!(value["content"][0]["text"], "No.");
}
