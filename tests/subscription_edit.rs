//! Private subscription-editor CLI contract; fixtures never contact a provider.
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use whale::{
    model::{State, Subscription},
    profiles,
    store::Store,
};

const PRIVATE_URL: &str = "https://example.invalid/subscription-private-token?key=fixture%2Bsecret";

fn fixture(home: &Path) -> State {
    let node =
        profiles::parse_uri("trojan://fixture-password@example.invalid:443#Fixture").unwrap();
    let mut state = State {
        selected: node.id.clone(),
        ..Default::default()
    };
    for (name, url, nodes) in [
        ("Before", "https://before.invalid/list", Vec::new()),
        ("Main", PRIVATE_URL, vec![node]),
        ("After", "https://after.invalid/list", Vec::new()),
    ] {
        state.subscriptions.insert(
            name.into(),
            Subscription {
                url: url.into(),
                interval: 43200,
                updated: 123.0,
                title: "Provider title".into(),
                nodes,
                extra: serde_json::from_value(json!({"provider_extension":{"keep":true}})).unwrap(),
                ..Default::default()
            },
        );
    }
    Store::new(home).unwrap().write(&state).unwrap();
    state
}

fn helper(home: &Path, args: &[&str], input: Option<&Value>) -> Output {
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join(".tools/xray");
    let mut process = Command::new(env!("CARGO_BIN_EXE_whale-helper"))
        .arg("--home")
        .arg(home)
        .arg("--core")
        .arg(core)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        process
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(input).unwrap())
            .unwrap();
    } else {
        drop(process.stdin.take());
    }
    process.wait_with_output().unwrap()
}

fn show(home: &Path, name: &str) -> Value {
    let output = helper(home, &["sub", "show", name], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn full_subscription_url_is_returned_only_by_explicit_show() {
    let directory = tempfile::tempdir().unwrap();
    fixture(directory.path());
    let original = std::fs::read(directory.path().join("state.json")).unwrap();
    let details = show(directory.path(), "Main");
    assert_eq!(details.as_object().unwrap().len(), 4);
    assert_eq!(details["name"], "Main");
    assert_eq!(details["url"], PRIVATE_URL);
    assert_eq!(details["interval"], 43200);
    let revision = details["revision"].as_str().unwrap();
    assert_eq!(revision.len(), 64);
    assert!(revision.bytes().all(|c| c.is_ascii_hexdigit()));
    for args in [vec!["snapshot"], vec!["sub", "list"]] {
        let output = helper(directory.path(), &args, None);
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        for secret in [
            PRIVATE_URL,
            "subscription-private-token",
            "fixture%2Bsecret",
            "fixture-password",
        ] {
            assert!(
                !text.contains(secret),
                "private editor data escaped into inventory"
            );
        }
    }
    assert_eq!(
        std::fs::read(directory.path().join("state.json")).unwrap(),
        original
    );
}

#[test]
fn metadata_edit_uses_stdin_preserves_cache_and_rejects_stale_forms() {
    if !Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".tools/xray")
        .is_file()
    {
        eprintln!("Pinned Xray absent; metadata commit validation needs bundled engine");
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let before = fixture(directory.path());
    let mut input = show(directory.path(), "Main");
    input["name"] = json!("--primary");
    input["interval"] = json!(86400);
    let mut expected = before.subscriptions["Main"].clone();
    expected.updated = 456.0;
    expected.title = "Refreshed while editor was open".into();
    Store::new(directory.path())
        .unwrap()
        .update(|state| {
            state.subscriptions.insert("Main".into(), expected.clone());
            Ok(())
        })
        .unwrap();
    let edited = helper(directory.path(), &["sub", "edit", "Main"], Some(&input));
    assert!(
        edited.status.success(),
        "{}",
        String::from_utf8_lossy(&edited.stderr)
    );
    assert!(!String::from_utf8_lossy(&edited.stdout).contains("subscription-private-token"));
    let after = Store::new(directory.path()).unwrap().read().unwrap();
    assert_eq!(
        after
            .subscriptions
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["Before", "--primary", "After"]
    );
    expected.interval = 86400;
    assert_eq!(after.subscriptions["--primary"], expected);
    assert_eq!(after.selected, before.selected);
    let shown = helper(directory.path(), &["sub", "show", "--", "--primary"], None);
    assert!(shown.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&shown.stdout).unwrap()["name"],
        "--primary"
    );
    let saved = std::fs::read(directory.path().join("state.json")).unwrap();
    let stale = helper(
        directory.path(),
        &["sub", "edit", "--", "--primary"],
        Some(&input),
    );
    assert!(!stale.status.success());
    assert!(!String::from_utf8_lossy(&stale.stderr).contains("subscription-private-token"));
    assert_eq!(
        std::fs::read(directory.path().join("state.json")).unwrap(),
        saved
    );
}
