const TEMPLATE: &str = r##"<div title="preview">{{ name }}</div>"##;
pub fn render(name: &str) -> String {
    TEMPLATE.replace("{{ name }}", name)
}
#[test]
fn preview() { assert!(render("editor").contains("editor")); }
