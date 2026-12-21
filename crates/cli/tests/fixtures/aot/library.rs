mod ops {
    include!(concat!(env!("OUT_DIR"), "/ops.rs"));
}

fn main() -> Result<(), ops::Error> {
    let mut iso = ops::Isolate::default();
    for n in [0, 42, -7, i64::MIN, i64::MAX] {
        let bytes = iso.patch(&[255; 10], 1, n)?;
        assert_eq!(&bytes[1..9], &n.to_be_bytes());
        assert_eq!(bytes[0], 255);
        assert_eq!(bytes[9], 255);
        assert_eq!(iso.read(&bytes, 1)?, n);
    }
    for offset in [-1, 1, i64::MAX] {
        assert!(
            iso.patch(&[0; 8], offset, 0)
                .unwrap_err()
                .message
                .contains("T012")
        );
        assert!(
            iso.read(&[0; 8], offset)
                .unwrap_err()
                .message
                .contains("T012")
        );
    }
    assert_eq!(iso.search(b"abc\0d", b"\0d")?, 3);
    assert_eq!(iso.search(b"", b"")?, 0);
    assert_eq!(iso.search(b"a", b"ab")?, -1);
    assert_eq!(iso.parts("::a::::", "::")?, ["", "a", "", ""]);
    assert_eq!(iso.parts("", "x")?, [""]);
    assert_eq!(iso.change("aaaaa", "aa", "ß")?, "ßßa");
    assert_eq!(iso.change("abc", "b", "")?, "ac");
    assert!(iso.parts("x", "").unwrap_err().message.contains("T012"));
    assert!(
        iso.change("x", "", "y")
            .unwrap_err()
            .message
            .contains("T012")
    );
    assert!(
        iso.drop_at(vec![1], 1)
            .unwrap_err()
            .message
            .contains("T012")
    );
    assert_eq!(iso.drop_at(vec![1, 2, 3], 0)?, [2, 3]);
    assert_eq!(iso.lower("İΣ\0𐐀")?, "i\u{307}σ\0𐐨");
    assert_eq!(iso.normalize("a,b,ﬃ")?, "FFI-B-A");
    assert!(iso.abs_i(i64::MIN).unwrap_err().message.contains("T007"));
    assert!(
        iso.clamp(1.0, f64::NAN, 2.0)
            .unwrap_err()
            .message
            .contains("T012")
    );
    assert!(
        iso.clamp(1.0, 2.0, 1.0)
            .unwrap_err()
            .message
            .contains("T012")
    );
    assert_eq!(iso.clamp(3.0, 1.0, 2.0)?, 2.0);
    assert_eq!(iso.trig(0.0)?, 1.0);
    for x in [
        0.0,
        -0.0,
        0.1,
        f64::from_bits(1),
        f64::MAX,
        f64::INFINITY,
        f64::NAN,
    ] {
        assert_eq!(iso.decimal(x)?, x.to_string());
    }
    assert_eq!(iso.quote("a\n\"\\")?, r#""a\u000a\"\\""#);
    assert_eq!(iso.tracked()?, [5, 3, 7]);
    assert_eq!(iso.literal("left")?, -1);
    assert_eq!(iso.literal("right")?, 9);
    assert!(iso.literal("absent").unwrap_err().message.contains("T012"));
    assert!(iso.predicate("分")?);
    assert!(!iso.predicate("x")?);
    Ok(())
}
