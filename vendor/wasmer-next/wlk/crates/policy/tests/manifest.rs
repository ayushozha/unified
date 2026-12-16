use wlk_policy::{Capabilities, Network};

#[test]
fn unlisted_authorities_are_denied() {
    let caps = Capabilities::from_json("{}").unwrap();
    assert!(!caps.workspace);
    assert_eq!(caps.network, Network::Disabled);
    assert!(!caps.permits_launch("python", false));
    assert!(!caps.permits_package(b"python"));
}

#[test]
fn archive_bytes_and_command_names_must_match_exactly() {
    let hash = "120970d812836f19888625587a4606a5ad23cef31c8684e601771552548fc6b9";
    let text =
        format!(r#"{{"package_sha256":["{hash}"],"commands":["echo"],"network":"loopback"}}"#);
    let caps = Capabilities::from_json(&text).unwrap();
    assert!(caps.permits_package(b"module"));
    assert!(!caps.permits_package(b"Module"));
    assert!(caps.permits_launch("echo", false));
    assert!(!caps.permits_launch("echo", true));
    assert!(!caps.permits_launch("/bin/echo", false));
    assert!(!caps.permits_launch("echoes", false));
    assert_eq!(caps.network, Network::Loopback);
}

#[test]
fn unknown_modes_fields_and_noncanonical_names_fail_closed() {
    for invalid in [
        r#"{"network":"host"}"#,
        r#"{"host_mount":"/tmp"}"#,
        r#"{"stdin":true,"stdin":false}"#,
        r#"{"commands":["../bin/echo"]}"#,
        r#"{"commands":["*"]}"#,
        r#"{"package_sha256":["AB"]}"#,
        r#"{"workspace":"true"}"#,
    ] {
        assert!(Capabilities::from_json(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn tools_require_an_exact_grant_and_have_no_socket_side_effect() {
    assert!(!Capabilities::default().permits_tool("rate"));
    let caps =
        Capabilities::from_json(r#"{"host_tools":["rate","é","*"]}"#).expect("valid tool list");
    assert_eq!(caps.network, Network::Disabled);
    assert!(caps.permits_tool("rate"));
    assert!(caps.permits_tool("é"));
    assert!(!caps.permits_launch("rate", false));
    for denied in ["rates", "Rate", "other", "e\u{301}", "../rate"] {
        assert!(!caps.permits_tool(denied), "{denied}");
    }
}

#[test]
fn malformed_and_overlong_tool_grants_are_rejected() {
    for bad in [
        r#"{"host_tools":[""]}"#,
        r#"{"host_tools":["a\u0000b"]}"#,
        r#"{"host_tools":[false]}"#,
        r#"{"host_tools":"echo"}"#,
    ] {
        assert!(Capabilities::from_json(bad).is_err());
    }
    let valid = "é".repeat(wlk_policy::MAX_TOOL_NAME_BYTES / 2);
    let manifest = |name: &str| format!(r#"{{"host_tools":["{name}"]}}"#);
    assert!(Capabilities::from_json(&manifest(&valid)).is_ok());
    assert!(Capabilities::from_json(&manifest(&(valid + "x"))).is_err());
}
