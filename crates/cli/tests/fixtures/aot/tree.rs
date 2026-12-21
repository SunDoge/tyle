mod data {
    include!(concat!(env!("OUT_DIR"), "/data.rs"));
}
use data::types::{Node, Page__i64, Page__str, Reply__Page__str, Tree};

struct Visitor;
impl data::Host for Visitor {
    fn visit(&mut self, mut nodes: Vec<Node>) -> Result<Vec<Node>, String> {
        nodes[0].key.push('!');
        Ok(nodes)
    }

    fn process(&mut self, page: Page__str) -> Result<Reply__Page__str, String> {
        if page.items.is_empty() {
            return Ok(Reply__Page__str::Failed("empty".into()));
        }
        Ok(Reply__Page__str::Data(page))
    }
}

fn main() -> Result<(), data::Error> {
    let mut iso = data::Isolate::default();
    let doc = r#"{"key":"menu","children":[{"key":"文件","children":[]}]}"#;
    let menu = iso.load(doc)?.unwrap();
    assert_eq!(menu.children[0].key, "文件");
    assert_eq!(iso.save(menu)?.unwrap(), doc);
    assert!(iso.load(r#"{"key":"x","children":[false]}"#)?.is_err());
    let mut node = iso.nested(3)?;
    let out = iso.transform(&mut Visitor, vec![node.clone()])?;
    node.key.push('!');
    assert_eq!(out, vec![node]);
    let tree = Tree::Branch(vec![("n".into(), Tree::Leaf(4))]);
    assert_eq!(iso.tree(tree.clone())?, tree);
    let page = Page__str {
        items: vec!["中文".into()],
        total: 1,
    };
    assert_eq!(
        iso.relay(&mut Visitor, page.clone())?,
        Reply__Page__str::Data(page)
    );
    assert_eq!(
        iso.relay(
            &mut Visitor,
            Page__str {
                items: vec![],
                total: 0
            }
        )?,
        Reply__Page__str::Failed("empty".into())
    );
    assert_eq!(
        iso.numbers(Page__i64 {
            items: vec![41],
            total: 1
        })?,
        42
    );

    // Too deep in either direction must leave the isolate reusable.
    // Each level includes one record and one vector.
    assert_eq!(iso.nested(31)?.key, "node");
    assert!(iso.nested(32).unwrap_err().message.contains("T009"));
    let mut deep = Tree::Leaf(0);
    for _ in 0..80 {
        deep = Tree::Branch(vec![("k".into(), deep)]);
    }
    assert!(iso.tree(deep).unwrap_err().message.contains("T009"));
    assert_eq!(iso.nested(0)?.key, "leaf");
    Ok(())
}
