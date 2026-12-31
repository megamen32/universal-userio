use userio_max_adapter::max_wire::{decode, encode, Frame, WireValue as V, MAX_PAYLOAD};

fn fixture(name: &str) -> Vec<u8> {
    let source: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/max_web_v10_wire.json")).unwrap();
    let hex = source[name].as_str().unwrap();
    hex.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
fn text(value: &str) -> V {
    V::Text(value.to_owned())
}
fn map(items: Vec<(&str, V)>) -> V {
    V::Map(
        items
            .into_iter()
            .map(|(key, value)| (text(key), value))
            .collect(),
    )
}

#[test]
fn actual_legacy_outbound_frames_preserve_bytes_and_header() {
    let cases = [
        (
            "empty",
            Frame {
                cmd: 0,
                seq: 1,
                opcode: 288,
                payload: V::Map(vec![]),
            },
        ),
        (
            "ordinary",
            Frame {
                cmd: 3,
                seq: -32768,
                opcode: 32767,
                payload: map(vec![
                    ("deviceId", text("fixture")),
                    ("count", V::Integer(10)),
                    ("negative", V::Integer(-128)),
                    ("max", V::Integer(18446744073709551615)),
                    ("active", V::Bool(true)),
                    ("text", text("Привет")),
                    (
                        "list",
                        V::Array(vec![V::Nil, V::Bool(false), V::Float(1.25)]),
                    ),
                ]),
            },
        ),
        (
            "no_payload",
            Frame {
                cmd: 0,
                seq: 0,
                opcode: 64,
                payload: V::Nil,
            },
        ),
    ];
    for (name, frame) in cases {
        assert_eq!(encode(&frame).unwrap(), fixture(name), "{name}");
        let mut expected = frame;
        if expected.payload == V::Nil {
            expected.payload = V::Map(vec![]);
        }
        assert_eq!(decode(&fixture(name)).unwrap(), expected);
    }
}

#[test]
fn actual_legacy_compressed_and_uncompressed_numeric_extensions_preserve_values() {
    assert_eq!(
        decode(&fixture("compressed_numeric_extension")).unwrap(),
        Frame {
            cmd: 1,
            seq: 7,
            opcode: 291,
            payload: map(vec![
                (
                    "profile",
                    map(vec![(
                        "contact",
                        map(vec![("id", V::Integer(9007199254740993123))])
                    )])
                ),
                ("padding", text(&"hello ".repeat(100))),
            ]),
        }
    );
    assert_eq!(
        decode(&fixture("map_key_binary_ext")).unwrap(),
        Frame {
            cmd: 1,
            seq: 7,
            opcode: 291,
            payload: V::Map(vec![
                (V::Integer(7), V::Bytes(vec![0, 255])),
                (text("negative"), V::Integer(-9007199254740993)),
            ]),
        }
    );
}

#[test]
fn legacy_refusals_and_native_payload_bound_do_not_make_success() {
    for name in [
        "header_short",
        "version",
        "length",
        "compressed_budget",
        "bad_ext",
        "bad_ext_type",
        "trailing_payload",
        "bad_lz4",
        "bad_lz4_terminal",
    ] {
        assert!(decode(&fixture(name)).is_err(), "{name}");
    }
    assert!(encode(&Frame {
        cmd: 0,
        seq: 0,
        opcode: 6,
        payload: text(&"x".repeat(MAX_PAYLOAD + 1))
    })
    .is_err());
    assert!(encode(&Frame {
        cmd: 0,
        seq: 0,
        opcode: 6,
        payload: V::Integer(i128::MAX)
    })
    .is_err());
}

#[test]
fn aggregate_container_capacity_is_bounded_even_for_small_payload_bytes() {
    let frame = Frame {
        cmd: 0,
        seq: 1,
        opcode: 6,
        payload: V::Array(vec![
            V::Array(vec![V::Nil; 100000]),
            V::Array(vec![V::Nil; 100000]),
        ]),
    };
    assert!(encode(&frame).is_err());
    let mut payload = vec![0x92];
    for _ in 0..2 {
        payload.push(0xdd); // Array32
        payload.extend_from_slice(&100000u32.to_be_bytes());
        payload.extend(std::iter::repeat_n(0xc0, 100000)); // Nil
    }
    assert!(payload.len() < MAX_PAYLOAD);
    let mut raw = vec![10, 0, 0, 1, 0, 6, 0];
    raw.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
    raw.extend(payload);
    assert!(decode(&raw).is_err());
}
