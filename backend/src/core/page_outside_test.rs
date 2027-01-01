use super::*;

fn file(path: &str, text: &str) -> Value {
    json!({ "path": path, "base64": BASE64.encode(text) })
}

fn text_of(page: &Value, path: &str) -> Option<String> {
    let files = page["files"].as_array()?;
    let file = files.iter().find(|file| file["path"] == path)?;
    decoded(file).map(|(_, text)| text)
}

fn artifact(html: &str, files: &[Value]) -> Value {
    let mut page = json!({ "title": "Board", "html": html, "datasets": [] });
    if !files.is_empty() {
        page["files"] = json!(files);
    }
    json!({ "artifact": page })
}

fn sent(html: &str) -> (Value, String) {
    let mut bundle = artifact(html, &[]);
    leave(&mut bundle);
    let out = bundle["artifact"]["html"].as_str().unwrap().to_string();
    (bundle, out)
}

#[test]
fn the_runtime_comes_first_and_the_import_gives_the_very_page_back() {
    let call = "<script>kronn.save.get()</script>";
    for (before, after) in [
        ("", ""),
        ("<!doctype html>", "<p>no head</p>"),
        ("<!-- a <head> --><!DOCTYPE html>\n<HTML lang=\"fr\">\n<!-- <head> -->\n<HEAD data-a=\">\">", "<title>a</title></HEAD>"),
        ("<html>", "<body>"),
        ("\u{feff}<!doctype html><html><head>", "</head>"),
        ("", "<!-- <script src=\"js/kronn/core.js\"></script> -->"),
        ("", "<header>not a head</header>"),
        ("<head>", "<p>é &amp; 漢</p>"),
    ] {
        let html = format!("{before}{after}{call}");
        let (mut bundle, out) = sent(&html);
        assert_eq!(out, format!("{before}{TAG}{after}{call}"));
        assert_eq!(text_of(&bundle["artifact"], CORE_PATH).unwrap(), CORE);
        come_back(&mut bundle);
        assert_eq!(bundle, artifact(&html, &[]), "{html}");
    }
    // A page that says nothing of Kronn stays as it is.
    assert_eq!(sent("<p>plain</p>").0, artifact("<p>plain</p>", &[]));
}

#[test]
fn a_tag_the_author_wrote_stays_even_when_it_is_the_same() {
    for own in [
        TAG,
        "<script src='./js/kronn/core.js'></script>",
        "<SCRIPT defer src=js/kronn/core.js></SCRIPT>",
    ] {
        let html = format!("<head>{own}</head>");
        let (mut bundle, out) = sent(&html);
        assert_eq!(out, html);
        assert!(text_of(&bundle["artifact"], CORE_PATH).is_some());
        come_back(&mut bundle);
        assert_eq!(bundle, artifact(&html, &[]));
    }
    // Ours goes, wherever an edit of the file moved it; one written lower stays.
    let (mut bundle, out) = sent("<head></head><p>kronn</p>");
    let edited = format!("<!-- by hand -->{out}{TAG}");
    bundle["artifact"]["html"] = json!(edited);
    come_back(&mut bundle);
    let back = format!("<!-- by hand --><head></head><p>kronn</p>{TAG}");
    assert_eq!(bundle["artifact"]["html"], back);
}

#[test]
fn the_folder_of_the_runtime_is_never_a_file_of_the_page() {
    for path in [
        "js/kronn/core.js",
        "./JS/Kronn/x.js",
        "js/kronn",
        " js/\u{212a}ronn/a",
    ] {
        assert!(reserved(path), "{path}");
    }
    for path in ["js/kronn.js", "js/kronnos/a.js", "lib/js/kronn/a.js"] {
        assert!(!reserved(path), "{path}");
    }
    let old = [file("js/kronn/core.js", "theirs"), file("js/app.js", "1")];
    let mut bundle = artifact("<p></p>", &old);
    come_back(&mut bundle);
    assert_eq!(bundle[OTHER_RUNTIME], true);
    let files = bundle["artifact"]["files"].as_array().unwrap();
    assert_eq!(files, &[file("js/app.js", "1")]);
    let (mut bundle, _) = sent("<p>kronn</p>");
    come_back(&mut bundle);
    assert_eq!(bundle.get(OTHER_RUNTIME), None);
}

fn readable_by(shared: &Value, pages: &[usize]) -> Value {
    let mut shared = shared.clone();
    for file in shared.as_array_mut().unwrap() {
        file["pages"] = json!(pages);
    }
    shared
}

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn files_of_the_library_go_with_the_page_and_come_back_as_they_were_named() {
    let content = BASE64.encode("same bytes");
    let shared = json!([
        { "id": A, "name": "Wall é.png", "base64": content },
        { "id": B, "name": "Wall é.png", "base64": content },
        { "id": "unused", "name": "x.png", "base64": content, "pages": [0] },
    ]);
    let hash = &super::super::repository_resources::sha256(b"same bytes")[..12];
    let first = format!("assets/shared/{hash}-Wall--.png");
    let (second, third) = (
        format!("assets/shared/{hash}-2-Wall--.png"),
        format!("assets/shared/{hash}-3-Wall--.png"),
    );
    // The page has a file of its own under the first name.
    let html = format!(
        "<img src=\"kronn-asset:{A}\" srcset=\"kronn-asset:{B} 2x\"><svg><use href=\"kronn-asset:{B}#icon\"/></svg>"
    );
    let css = format!("@layer a{{.b{{background:url(kronn-asset:{A})}}}}");
    let js = format!(
        "new URL( 'kronn-asset:{A}', import.meta.url);fetch(`kronn-asset:{A}`);let other='kronn-asset:{A}x'"
    );
    let odd = format!("fetch('KRONN-asset:{A}')");
    let files = [
        file(&first, "taken"),
        file("css/deep/a.css", &css),
        file("js/a.mjs", &js),
        file("js/odd.js", &odd),
        file("scene.gltf", &format!("{{\"uri\":\"kronn-asset:{A}\"}}")),
    ];
    let mut bundle = artifact(&html, &files);
    bundle["artifact"]["datasets"] =
        json!([{ "name": "tiles", "current": [format!("kronn-asset:{B}")], "points": [] }]);
    let original = bundle.clone();
    bundle[SHARED] = readable_by(&shared, &[0]);
    leave(&mut bundle);

    let page = &bundle["artifact"];
    let out = page["html"].as_str().unwrap();
    assert!(!out.contains("kronn-asset:"), "{out}");
    assert!(out.contains(&format!("{third}#icon")), "{out}");
    let css_out = text_of(page, "css/deep/a.css").unwrap();
    assert!(
        css_out.contains(&format!("url(../../{second})")),
        "{css_out}"
    );
    let js_out = text_of(page, "js/a.mjs").unwrap();
    assert!(
        js_out.contains(&format!("'../{second}', import.meta.url")),
        "{js_out}"
    );
    assert!(js_out.contains(&format!("fetch(`{second}`)")), "{js_out}");
    assert_eq!(text_of(page, &third).unwrap(), "same bytes");
    assert_eq!(text_of(page, "js/odd.js").unwrap(), odd);
    // What stays in Kronn is said, and no data is rewritten.
    let left: Vec<_> = bundle[ONLY_HERE].as_array().unwrap().iter().collect();
    let left: Vec<_> = left
        .iter()
        .map(|one| one["file"].as_str().unwrap())
        .collect();
    assert_eq!(left, ["js/a.mjs", "js/odd.js", "scene.gltf", "tiles"]);

    come_back(&mut bundle);
    let back = bundle.as_object_mut().unwrap().remove(SHARED).unwrap();
    assert_eq!(back, json!([shared[0], shared[1]]));
    assert_eq!(bundle, original);
}

#[test]
fn a_file_edited_in_one_page_is_another_file() {
    let mut bundle = artifact(&format!("<img src=\"kronn-asset:{A}\">"), &[]);
    bundle["referenced_artifacts"] = json!([bundle["artifact"]]);
    let shared = json!([{ "id": A, "name": "a.png", "base64": BASE64.encode("one") }]);
    bundle[SHARED] = readable_by(&shared, &[0, 1]);
    leave(&mut bundle);
    bundle["referenced_artifacts"][0]["files"][0]["base64"] = json!(BASE64.encode("two"));
    come_back(&mut bundle);
    let ids: Vec<_> = bundle[SHARED].as_array().unwrap().iter().collect();
    assert_eq!(ids.len(), 2);
    let second = bundle["referenced_artifacts"][0]["html"].as_str().unwrap();
    assert!(second.contains(&format!("kronn-asset:{A}-2")), "{second}");
    // An id of there may name another file here.
    let mut page = bundle["artifact"].as_object().unwrap().clone();
    page["html"] = json!(format!("kronn-asset:{A} kronn-asset:{B}"));
    with_local_ids(&mut page, &[(A.into(), B.into()), (B.into(), A.into())]);
    assert_eq!(page["html"], format!("kronn-asset:{B} kronn-asset:{A}"));
}

/// Two pages name one file and one of them may read it: only that one takes it.
#[test]
fn a_file_goes_with_the_pages_that_may_read_it() {
    let mut bundle = artifact(&format!("<img src=\"kronn-asset:{A}\">"), &[]);
    bundle["referenced_artifacts"] = json!([bundle["artifact"]]);
    let shared = json!([{ "id": A, "name": "a.png", "base64": BASE64.encode("one") }]);
    bundle[SHARED] = readable_by(&shared, &[1]);
    leave(&mut bundle);
    assert_eq!(
        bundle["artifact"]["html"],
        format!("<img src=\"kronn-asset:{A}\">")
    );
    assert!(bundle["artifact"].get("files").is_none());
    let other = &bundle["referenced_artifacts"][0];
    assert!(!other["html"].as_str().unwrap().contains(A), "{other}");
    assert_eq!(bundle[ONLY_HERE].as_array().unwrap().len(), 1);
}

/// A page whose text already holds the path of the export, or looks like a step of the import.
#[test]
fn a_text_that_looks_like_what_kronn_writes_comes_back_as_it_was() {
    let hash = &super::super::repository_resources::sha256(b"one")[..12];
    let path = format!("assets/shared/{hash}-a.png");
    let files = [
        file("js/text.js", &format!("const words = '{path}';")),
        file("js/marks.js", "const marks = 'kronn-asset:@0@';"),
    ];
    let mut bundle = artifact(&format!("<img src=\"kronn-asset:{A}\">"), &files);
    let original = bundle.clone();
    let shared = json!([{ "id": A, "name": "a.png", "base64": BASE64.encode("one") }]);
    bundle[SHARED] = readable_by(&shared, &[0]);
    leave(&mut bundle);
    assert!(!bundle["artifact"]["html"].as_str().unwrap().contains(A));
    come_back(&mut bundle);
    bundle.as_object_mut().unwrap().remove(SHARED);
    assert_eq!(bundle, original);
    let page = bundle["artifact"].as_object_mut().unwrap();
    with_local_ids(page, &[(A.into(), B.into())]);
    let marks = text_of(&bundle["artifact"], "js/marks.js").unwrap();
    assert_eq!(marks, "const marks = 'kronn-asset:@0@';");
}
