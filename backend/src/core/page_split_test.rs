use super::*;

fn split(html: &str) -> (String, Vec<Part>) {
    super::split(html, &HashMap::new())
}

fn png(size: usize) -> (Vec<u8>, String) {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(size, 7);
    let uri = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    (bytes, uri)
}

#[test]
fn heavy_parts_leave_and_the_page_names_them_in_place() {
    let (bytes, uri) = png(6000);
    let (small, kept) = png(60);
    assert!(small.len() < MIN_BYTES);
    let css = format!(
        "p{{color:red}}/*{}*/b{{background:URL('{uri}')}}i{{content:'</styleguide>'}}u{{background:url(img/x.webp)}}",
        "x".repeat(MIN_BYTES)
    );
    let js = format!("go('</scripture>');//{}", "y".repeat(MIN_BYTES));
    let html = format!(
        "<!doctype html><STYLE media=\"screen\">{css}</STYLE><script>{js}</script>\
         <img alt='a > b' src=\"{uri}\"><img src=\"{kept}\"><video poster={uri}></video>\
         <script type=\"application/json\">{js}</script><script defer>{js}</script>"
    );
    let (page, parts) = split(&html);
    let of = |extension: &str| {
        parts
            .iter()
            .find(|part| part.path.ends_with(extension))
            .unwrap()
    };
    assert_eq!(parts.len(), 3, "a picture used three times is one file");
    let picture = &of(".png").path;
    assert_eq!(of(".png").bytes, bytes);
    assert_eq!(of(".js").bytes, js.as_bytes());
    assert!(String::from_utf8_lossy(&of(".css").bytes)
        .contains(&format!("b{{background:URL(\"{picture}\")}}")));
    assert_eq!(
        page,
        format!(
            "<!doctype html><link rel=\"stylesheet\" media=\"screen\" href=\"{}\">\
             <script src=\"{}\"></script><img alt='a > b' src=\"{picture}\"><img src=\"{kept}\">\
             <video poster={picture}></video><script type=\"application/json\">{js}</script>\
             <script defer>{js}</script>",
            of(".css").path,
            of(".js").path
        )
    );
    assert_eq!(split(&page), (page.clone(), Vec::new()), "nothing left");
}

#[test]
fn what_a_move_could_change_stays() {
    let (_, uri) = png(6000);
    let long = "z".repeat(MIN_BYTES);
    for html in [
        format!("<!-- <img src=\"{uri}\"> -->"),
        format!("<template><style>{long}</style><img src=\"{uri}\"></template>"),
        format!("<svg><style>{long}</style></svg>"),
        format!("<style data-theme=\"x\">{long}</style>"),
        format!("<textarea><img src=\"{uri}\"></textarea>"),
        format!("<script>const picture=\"{uri}\";</script>")
            .replace("<script>", "<script type=\"text/x\">"),
        format!("<script>/*<!--{long}*/</script>"),
        format!("<a href=\"{uri}\">save</a>"),
        format!("<img src=\"data:image/png;base64,{long}!\">"),
        format!("<img src=\"data:image/png;base64,{long}\">"),
        format!("<script>x='<!--<script>{long}</script><img src=\"{uri}\">'</script>"),
        format!("<script>{long}"),
        format!("<noscript><img src=\"{uri}\"></noscript>"),
        "a < b <3 <img src=\"unfinished".to_string(),
    ] {
        assert_eq!(split(&html), (html.clone(), Vec::new()), "{:.60}", html);
    }
}

#[test]
fn base64_without_its_prefix_is_told_from_text() {
    let (_, uri) = png(6000);
    assert!(bare(uri.split_once(',').unwrap().1));
    assert!(!bare(&uri), "a data: address says what it is");
    assert!(!bare(&"z".repeat(MIN_BYTES)));
    let raw = uri.split_once(',').unwrap().1;
    let script = format!("const a='{uri}', short='abc+/=';");
    assert_eq!(written_base64(script.as_bytes()), raw.len());
}

#[test]
fn data_says_how_much_of_it_is_files() {
    let (_, uri) = png(6000);
    let raw = uri.split_once(',').unwrap().1;
    let value = serde_json::json!({"a": [uri, {"b": raw}], "text": "z".repeat(9000), "n": 1});
    assert_eq!(embedded(&value), uri.len() + raw.len());
}

#[test]
fn a_file_edited_since_is_not_written_over() {
    let html = format!("<script>go();//{}</script>", "y".repeat(MIN_BYTES));
    let (_, first) = split(&html);
    let path = first[0].path.as_str();
    let edited = HashMap::from([(path, "another content")]);
    let (page, parts) = super::split(&html, &edited);
    assert_ne!(parts[0].path, path);
    assert!(page.contains(&parts[0].path));
    let same = Sha256::digest(&first[0].bytes);
    let same: String = same.iter().map(|byte| format!("{byte:02x}")).collect();
    let (_, again) = super::split(&html, &HashMap::from([(path, same.as_str())]));
    assert_eq!(again[0].path, path);
}
