//! The window's page must live with the app's CSP (tauri.conf.json:
//! `style-src 'self'; script-src 'self'`): WebKit and WebView2 refuse inline
//! style attributes and inline scripts, silently. A refused style once left
//! the drawings' sprite in the page's flow, and the whole window scrolled.

fn page() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/index.html")).unwrap()
}

#[test]
fn no_inline_styles() {
    let p = page();
    assert!(!p.contains(" style="), "a style attribute in index.html: the CSP refuses it");
    assert!(!p.contains("<style"), "a <style> element in index.html: the CSP refuses it");
}

#[test]
fn no_inline_scripts() {
    let p = page();
    for (i, _) in p.match_indices("<script") {
        let tag = &p[i..i + p[i..].find('>').unwrap()];
        assert!(tag.contains(" src="), "an inline script in index.html: the CSP refuses it: {tag}");
    }
}

#[test]
fn the_csp_is_the_one_these_tests_assume() {
    let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap();
    assert!(conf.contains("style-src 'self'") && conf.contains("script-src 'self'"));
}
