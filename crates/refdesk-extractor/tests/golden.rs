//! Golden tests: saved HTML fixtures → expected Markdown (`fixtures/<name>.md`).

fn check(name: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
    let html = std::fs::read_to_string(format!("{dir}{name}.html")).unwrap();
    let expected = std::fs::read_to_string(format!("{dir}{name}.md")).unwrap();
    // Fixtures may be checked out with CRLF on Windows.
    let expected = expected.replace("\r\n", "\n");
    let got = refdesk_extractor::extract(&html);
    assert_eq!(
        got.markdown,
        expected.trim_end(),
        "{name}: markdown mismatch"
    );
    // Determinism: a second run gives the same hash.
    assert_eq!(
        got.content_hash,
        refdesk_extractor::extract(&html).content_hash
    );
}

#[test]
fn rustdoc_page() {
    check("rustdoc");
}

#[test]
fn docusaurus_page() {
    check("docusaurus");
}
