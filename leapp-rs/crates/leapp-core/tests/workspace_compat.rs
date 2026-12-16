mod common;

use common::Harness;
use leapp_core::{Column, Error, Field};

/// A `workspace.json` as the F0 build wrote it: RFC 3339 UTC with `Z` and only the fractional
/// digits the value needs (nine in `start_time`, one in `session_token_expiration`).
const F0_WORKSPACE: &str = r#"{
  "version": 1,
  "sessions": [
    {
      "id": "5f1c1a52-6a52-4a0e-9d54-0f2f8d3f7a11",
      "name": "dev",
      "region": "eu-west-1",
      "profile_id": "0b6f0f0e-2f3c-4f0e-8d57-3f3a7c1b9a22",
      "status": "active",
      "start_time": "2026-11-24T10:00:00.123456789Z",
      "session_token_expiration": "2026-11-24T22:00:00.5Z",
      "kind": { "type": "iam_user", "mfa_device": null, "account": null }
    }
  ],
  "profiles": [
    { "id": "0b6f0f0e-2f3c-4f0e-8d57-3f3a7c1b9a22", "name": "default" }
  ]
}"#;

#[tokio::test]
async fn an_f0_workspace_file_still_loads() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, F0_WORKSPACE).unwrap();

    let start = "2026-11-24T10:00:00.123456789Z".parse().unwrap();
    let expiry = "2026-11-24T22:00:00.5Z".parse().unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 1, "the file must load, not move aside");
    assert_eq!(ws.sessions[0].start_time, Some(start));
    assert_eq!(ws.sessions[0].session_token_expiration, Some(expiry));
    // The F0 and F1 files have no `settings`.
    assert_eq!(ws.settings.default_region, "us-east-1");

    // A save writes the file again. The instants must survive it.
    h.leapp
        .create_iam_user(h.iam_user("other", "default"))
        .unwrap();
    let h = h.reopen();
    let ws = h.leapp.workspace();
    let dev = ws.sessions.iter().find(|s| s.name == "dev").unwrap();
    assert_eq!(dev.start_time, Some(start));
    assert_eq!(dev.session_token_expiration, Some(expiry));
}

/// T1-m5: a `settings` object without `default_region` loads with the default region.
#[tokio::test]
async fn an_empty_settings_object_loads_with_the_defaults() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = F0_WORKSPACE.replacen("\"profiles\": [", "\"settings\": {},\n  \"profiles\": [", 1);
    assert!(text.contains("\"settings\": {}"), "{text}");
    std::fs::write(&path, text).unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 1, "the file must load, not move aside");
    assert_eq!(ws.settings.default_region, "us-east-1");
}

#[tokio::test]
async fn the_broken_file_stamp_keeps_its_format() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{not json").unwrap();

    let _h = h.reopen();
    let name = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("workspace.json.broken-"))
        .expect("the bad file is moved aside");
    let stamp = name.strip_prefix("workspace.json.broken-").unwrap();
    // Shape: 20261124T100000.123Z
    let shape: String = stamp
        .chars()
        .map(|c| if c.is_ascii_digit() { 'd' } else { c })
        .collect();
    assert_eq!(shape, "ddddddddTdddddd.dddZ", "{stamp}");
}

/// A `workspace.json` as the F3 build wrote it: settings, a managed profile and a chained session,
/// but no `integrations`.
const F3_WORKSPACE: &str = r#"{
  "version": 1,
  "sessions": [
    {
      "id": "5f1c1a52-6a52-4a0e-9d54-0f2f8d3f7a11",
      "name": "dev",
      "region": "eu-west-1",
      "profile_id": "0b6f0f0e-2f3c-4f0e-8d57-3f3a7c1b9a22",
      "status": "inactive",
      "start_time": null,
      "session_token_expiration": null,
      "kind": { "type": "iam_user", "mfa_device": null, "account": "123456789012" }
    },
    {
      "id": "7d2e3b63-7b63-4b1f-8e65-1a3a8e4c8b33",
      "name": "deploy",
      "region": "us-west-2",
      "profile_id": "0b6f0f0e-2f3c-4f0e-8d57-3f3a7c1b9a22",
      "status": "inactive",
      "start_time": null,
      "session_token_expiration": null,
      "kind": {
        "type": "iam_role_chained",
        "role_arn": "arn:aws:iam::123456789012:role/deploy",
        "parent_session_id": "5f1c1a52-6a52-4a0e-9d54-0f2f8d3f7a11",
        "role_session_name": null,
        "external_id": null
      }
    }
  ],
  "profiles": [
    { "id": "0b6f0f0e-2f3c-4f0e-8d57-3f3a7c1b9a22", "name": "default" }
  ],
  "managed_profiles": {},
  "settings": { "default_region": "eu-west-1" }
}"#;

/// An F3 file has no `integrations`: it loads unchanged with none, and a save keeps it loadable.
#[tokio::test]
async fn an_f3_workspace_file_loads_with_no_integrations() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, F3_WORKSPACE).unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 2, "the file must load, not move aside");
    assert!(ws.integrations.is_empty());
    assert_eq!(ws.settings.default_region, "eu-west-1");

    let mut settings = ws.settings.clone();
    settings.default_region = "us-west-2".into();
    h.leapp.update_settings(settings).unwrap();
    let h = h.reopen();
    let after = h.leapp.workspace();
    assert_eq!(after.sessions, ws.sessions);
    assert!(after.integrations.is_empty());
}

/// An F5 file has no `pinned` and no `segments`: it loads with none, and a save writes both.
#[tokio::test]
async fn a_workspace_from_f5_loads_with_no_pins_and_no_segments() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, F3_WORKSPACE).unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 2, "the file must load, not move aside");
    assert!(ws.pinned.is_empty());
    assert!(ws.segments.is_empty());

    h.leapp.create_profile("saved").unwrap();
    let saved: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert_eq!(saved["pinned"], serde_json::json!([]));
    assert_eq!(saved["segments"], serde_json::json!([]));
}

/// An F5 file has no `visible_columns`: every column shows.
#[tokio::test]
async fn a_workspace_from_f5_shows_all_columns() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, F3_WORKSPACE).unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(
        ws.settings.visible_columns,
        vec![
            Column::Session,
            Column::Role,
            Column::Provider,
            Column::NamedProfile,
            Column::Region
        ]
    );
    assert_eq!(ws.settings.default_region, "eu-west-1");

    h.leapp.create_profile("saved").unwrap();
    let saved: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert_eq!(
        saved["settings"]["visible_columns"],
        serde_json::json!(["session", "role", "provider", "named_profile", "region"])
    );
}

#[tokio::test]
async fn settings_without_the_session_column_are_refused() {
    let h = Harness::new().await;
    let before = h.leapp.workspace();
    let mut settings = before.settings.clone();
    settings.visible_columns = vec![Column::Role, Column::Region];
    match h.leapp.update_settings(settings) {
        Err(Error::InvalidInput { field, .. }) => assert_eq!(field, Field::VisibleColumns),
        other => panic!("expected InvalidInput, got {other:?}"),
    }
    assert_eq!(h.leapp.workspace().settings, before.settings);

    let mut ok = before.settings.clone();
    ok.visible_columns = vec![Column::Session, Column::Region];
    h.leapp.update_settings(ok).unwrap();
    let h = h.reopen();
    assert_eq!(
        h.leapp.workspace().settings.visible_columns,
        vec![Column::Session, Column::Region]
    );
}

/// A hand-edited file without the Session column: load adds it, so a save of the settings works.
#[tokio::test]
async fn a_file_without_the_session_column_gets_it_on_load() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = F0_WORKSPACE.replacen(
        "\"profiles\": [",
        "\"settings\": {\"default_region\": \"us-east-1\", \"visible_columns\": [\"region\", \"role\"]},\n  \"profiles\": [",
        1,
    );
    assert!(text.contains("visible_columns"), "{text}");
    std::fs::write(&path, &text).unwrap();

    let h = h.reopen();
    let mut settings = h.leapp.workspace().settings;
    assert_eq!(
        settings.visible_columns,
        vec![Column::Session, Column::Region, Column::Role]
    );
    // Load does not save the file.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

    settings.default_region = "eu-west-1".into();
    h.leapp.update_settings(settings).unwrap();
    assert_eq!(h.leapp.workspace().settings.default_region, "eu-west-1");
}

/// F8: a file from before the color theme existed loads with the `System` theme.
#[tokio::test]
async fn f6_workspace_loads_with_system_theme() {
    let h = Harness::new().await;
    let path = h.workspace_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = F0_WORKSPACE.replacen(
        "\"profiles\": [",
        "\"settings\": {\"default_region\": \"eu-west-1\", \"visible_columns\": [\"session\"]},\n  \"profiles\": [",
        1,
    );
    std::fs::write(&path, text).unwrap();

    let h = h.reopen();
    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 1, "the file must load, not move aside");
    assert_eq!(ws.settings.default_region, "eu-west-1");
    assert_eq!(ws.settings.color_theme, leapp_core::ColorTheme::System);
}
