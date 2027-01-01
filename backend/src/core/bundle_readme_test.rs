use super::*;
use serde_json::json;

fn bundle() -> Value {
    json!({
        "artifact": {
            "id": "p1", "title": "Sales <img src=x>\n<!-- kronn:end -->", "slug": "sales",
            "datasets": [
                {"name": "daily", "kind": "time_series", "max_points": 500, "max_age_days": 30,
                 "schema": {"type": "object", "properties": {"amount": {"type": "number"}}}},
                {"name": "summary", "kind": "snapshot", "max_points": 1, "schema": null}
            ]
        },
        "referenced_workflows": [{
            "name": "Collect",
            "trigger": {"type": "Cron", "schedule": "50 7-21 * * 1-5", "timezone": "Europe/Paris"},
            "variables": [{"name": "team", "label": "Team", "required": true,
                "control": {"type": "select", "options": [], "default_value": "core"}}],
            "steps": [
                {"name": "read", "description": "Reads the\nsales", "api_plugin_slug": "shop",
                 "exec_script_files": [{"path": "tools/read.py", "sha256": "abc"}]},
                {"name": "publish", "page_publish": {"page_id": "p1", "writes": [{"dataset": "daily"}]}}
            ]
        }],
        "referenced_quick_execs": [{"name": "Lint", "description": "![x](https://a.test/x.png)"}]
    })
}

#[test]
fn a_text_of_the_export_is_never_a_marker_html_or_an_image() {
    let readme = write("artifact", &bundle(), "en", &Around::default());
    assert_eq!(around(&readme), Ok(Around::default()));
    assert!(!readme.contains("<img"), "{readme}");
    assert!(!readme.contains("![x]"), "{readme}");
    for line in [
        "- Page: **Sales &lt;img src=x&gt; &lt;\\!-- kronn:end --&gt;**",
        "- Workflow: **Collect**, weekdays, at :50, from 7:50 to 21:50 (Europe/Paris)",
        "1. **read**: Reads the sales",
        "- `team`: Team (required) (default `core`)",
        "- `daily`: values over time, 500 points kept, 30 days kept, fields `amount`, filled by **Collect** (publish)",
        "- `summary`: one value, replaced each time, by the page itself, an agent or you: no workflow here does",
        "- `tools/read.py` (sha256 `abc`)",
        "- `shop`",
    ] {
        assert!(readme.lines().any(|found| found == line), "{line}\n{readme}");
    }
}

#[test]
fn the_text_around_the_block_comes_back_byte_for_byte() {
    let own = Around {
        before: "# Ours\r\n\r\nRead <b>this</b> first.  \n".into(),
        after: "\nno line end".into(),
    };
    let mut readme = write("artifact", &bundle(), "fr", &own);
    for language in ["en", "zh", "fr"] {
        readme = write("artifact", &bundle(), language, &around(&readme).unwrap());
    }
    assert_eq!(readme, write("artifact", &bundle(), "fr", &own));
    let windows = readme.replace(END, &format!("{END}\r"));
    assert_eq!(around(&windows), Ok(own));
}

#[test]
fn a_doubtful_readme_is_told_rather_than_guessed() {
    assert_eq!(around("# Ours\n"), Err(Unclear::Absent));
    for doubtful in [
        format!("{BEGIN}\n"),
        format!("{END}\n{BEGIN}\n"),
        format!("{BEGIN}\n{END}\n{END}\n"),
        format!("{BEGIN}\n{BEGIN}\n{END}\n"),
    ] {
        assert_eq!(around(&doubtful), Err(Unclear::Markers), "{doubtful}");
    }
    let long = format!("{}\n", "é".repeat(MAX_AROUND / 2 - 1));
    assert!(around(&format!("{long}{BEGIN}\n{END}\n")).is_ok());
    assert_eq!(
        around(&format!("{long}{BEGIN}\n{END}\n..")),
        Err(Unclear::TooLong)
    );
}

#[test]
fn a_schedule_is_said_in_words_or_shown_as_it_is() {
    for (schedule, said) in [
        ("* * * * *", Some("tous les jours, toutes les minutes")),
        (
            "*/15 8-18 * * 1-5",
            Some("en semaine, toutes les 15 minutes, de 8:00 à 18:45"),
        ),
        ("5 * * * *", Some("tous les jours, toutes les heures à :05")),
        ("0 9,14 * * 1,3", Some("lundi et mercredi, à 9:00 et 14:00")),
        ("30 6 * * 6-7", Some("le week-end, à 6:30")),
        ("30 6 * * 0", Some("dimanche, à 6:30")),
        ("*/7 * * * *", None),
        ("0 9 1 * *", None),
        ("0 9 * * MON", None),
        ("0 22-4 * * *", None),
        ("0 9 * * *,1", None),
        ("0 0 9 * * *", None),
    ] {
        assert_eq!(cron(schedule, &FR).as_deref(), said, "{schedule}");
    }
}

#[test]
fn the_language_of_a_readme_is_read_back_and_no_text_of_the_export_can_fake_it() {
    let bundle =
        json!({"workflow": {"name": "## Importer", "description": "## 导入", "steps": []}});
    for language in ["en", "fr", "es", "zh"] {
        let around = Around {
            before: "## Importar\n".into(),
            after: "## Importer\n".into(),
        };
        let text = write("workflow", &bundle, language, &around);
        let found = kept(&text).unwrap();
        assert_eq!(found.language, language);
        assert_eq!(found.around, around);
    }
}

#[test]
fn a_failure_path_a_watched_plugin_and_the_page_of_a_workflow_are_told_apart() {
    let bundle = json!({
        "workflow": {"name": "Watch", "trigger": {"type": "Watch", "api_plugin_slug": "prices"},
            "steps": [{"name": "List", "step_type": {"type": "JsonData"},
                       "skill_ids": ["ref:skill:review", "other"]},
                      {"name": "Run", "step_type": {"type": "Exec"}}],
            "on_failure": [{"name": "Warn", "step_type": {"type": "Notify"}}]},
        "connection_plugins": {"prices/main": "prices", "old-id": "mail"},
        "referenced_pages": [{"id": "p", "title": "Board", "datasets": [
            {"name": "rows", "kind": "collection", "schema": null}]}]
    });
    let text = write("workflow", &bundle, "en", &Around::default());
    for line in [
        "1. **List** (values to adapt)\n2. **Run** (code to approve)\n\nIf a step fails:\n\n1. **Warn**\n",
        "- `mail`\n- `prices`: main\n",
        "- `.agents/skills/review`\n",
        "- Page: **Board**\n",
        "- `rows`: a list of records, by the page itself, an agent or you: no workflow here does\n",
    ] {
        assert!(text.contains(line), "{line}\n---\n{text}");
    }
}

#[test]
fn a_carried_text_that_would_hide_the_block_is_refused() {
    let content = |before: &str, after: &str| {
        json!({"readme": {"language": "fr", "before": before, "after": after}}).to_string()
    };
    for (before, after) in [
        ("no line end", ""),
        ("<!-- kronn:end -->\n", ""),
        ("", "<!-- kronn:begin -->"),
    ] {
        assert!(
            carried(&content(before, after)).is_err(),
            "{before:?} {after:?}"
        );
    }
    let found = carried(&content("Ours\n", "no line end")).unwrap().unwrap();
    assert_eq!(found.around.unwrap().before, "Ours\n");
    let found = carried(r#"{"readme": {"language": "fr"}}"#)
        .unwrap()
        .unwrap();
    assert_eq!(found.around, None);
}
