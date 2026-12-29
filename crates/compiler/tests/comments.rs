mod support;
use tyle_compiler::{
    compile,
    docs::{self, CommentKind::*},
};
use tyle_vm::Value;

#[test]
fn lexical_comments_are_utf8_ranges_not_string_contents() {
    let src = r##"//! 模块
/* outer /* nested */ end */ fn main()->bool {
    let a=r#"/*not*/ //"#;
    let b="${1 /* } */ + 1}";
    // true
    12 / /* divisor */ 3 == 4 && b=="2"
}"##;
    assert_eq!(support::run_main::<8>(src, 10000), Ok(Value::Bool(true)));
    let c = docs::comments(src).unwrap();
    assert_eq!(
        c.iter().map(|x| x.kind).collect::<Vec<_>>(),
        [InnerLine, Block, Block, Line, Block]
    );
    assert_eq!(c[0].raw(src), Some("//! 模块"));
    assert!(c[2].in_interpolation);
    assert_eq!(c[2].raw(src), Some("/* } */"));
}
#[test]
fn nested_blocks_are_bounded_and_unterminated_comments_are_diagnosed() {
    let src = format!(
        "{}{}fn main()->i64{{42}}",
        "/*".repeat(10000),
        "*/".repeat(10000)
    );
    compile(src.as_bytes()).unwrap();
    let e = compile("// 中文\n/* missing /* close */".as_bytes()).unwrap_err();
    assert_eq!(e.code, "E110");
    assert_eq!(e.span.start, "// 中文\n".len());
}

#[test]
fn extracts_api_members_without_function_bodies() {
    let src = r#"//! SDK 🍎
/*! Shared types. */
/// An endpoint.
#[derive(Eq)]
struct Endpoint {
    /** Destination. */
    address: Map<str, Vec<i64>>,
    // implementation
    id: i64 = 9,
}
impl Endpoint {
    /**
     * Connect.
     *
     * Returns **true**.
     */
    pub fn connect(self) -> bool { const internal = 12; true }
}
enum Event { /// New connection.
    Open(Endpoint), Closed }
/// An alias.
type List = Vec<Endpoint>;
/// Read the SDK.
#[suspend] import fn read() -> List;
/// Detached.

fn main() {}
"#;
    let api = docs::extract(src).unwrap();
    assert_eq!(api.module, "SDK 🍎\nShared types.");
    let find = |name: &str| api.items.iter().find(|item| item.name == name).unwrap();
    assert_eq!(find("Endpoint").docs, "An endpoint.");
    assert_eq!(
        find("Endpoint::address").signature,
        "address: Map<str, Vec<i64>>"
    );
    assert_eq!(find("Endpoint::address").docs, "Destination.");
    assert!(find("Endpoint::id").docs.is_empty());
    let method = find("Endpoint::connect");
    assert!(method.public);
    assert_eq!(method.docs, "Connect.\n\nReturns **true**.");
    assert_eq!(method.signature, "pub fn connect(self) -> bool");
    assert_eq!(&src[method.start..method.end], "connect");
    assert_eq!(find("Event::Open").docs, "New connection.");
    assert_eq!(find("read").docs, "Read the SDK.");
    assert_eq!(find("List").signature, "type List = Vec<Endpoint>");
    assert!(find("main").docs.is_empty());
    assert!(!api.items.iter().any(|i| i.name == "internal"));
}

#[test]
fn inline_module_and_attributes_keep_ownership() {
    let api = docs::extract(
        r#"
    module net {
        //! Network
        /*! operations */
        /// Fetch a value.
        #[pure] fn fetch() -> i64 {42}
    }
    //// Not documentation.
    fn unrelated(){}
    "#,
    )
    .unwrap();
    assert_eq!(api.module, "");
    assert_eq!(api.items[0].docs, "Network\noperations");
    assert_eq!(api.items[1].name, "net::fetch");
    assert_eq!(api.items[1].docs, "Fetch a value.");
    assert_eq!(api.items[2].docs, "");
}
