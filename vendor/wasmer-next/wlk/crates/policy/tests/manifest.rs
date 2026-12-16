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
