//! Encode sample environment, hook and option replies without contacting tmux.

use serde_json::{from_value, json, to_value};
use tmux_mcp::{
    Environment, EnvironmentEntry, EnvironmentState, Hook, Hooks, OptionArgs,
    OptionValue, ShowEnvironmentArgs, ShowHooksArgs,
};

fn main() -> serde_json::Result<()> {
    let request: ShowEnvironmentArgs = from_value(json!({"session": "$1"}))?;
    let environment = Environment {
        session: request.session,
        entries: vec![
            EnvironmentEntry {
                name: "API_TOKEN".to_owned(),
                state: EnvironmentState::Set,
                value: None,
                withheld: true,
            },
            EnvironmentEntry {
                name: "OLD_TOKEN".to_owned(),
                state: EnvironmentState::Removed,
                value: None,
                withheld: false,
            },
        ],
    };
    let wire = to_value(environment)?;
    assert_eq!(wire["entries"][0]["state"], "set");
    assert_eq!(wire["entries"][0]["withheld"], true);
    assert!(wire["entries"][0]["value"].is_null());
    assert_eq!(wire["entries"][1]["state"], "removed");

    let request: ShowHooksArgs = from_value(json!({}))?;
    assert_eq!(request.session, None);
    let hooks = Hooks {
        hooks: vec![Hook {
            name: "pane-exited".to_owned(),
            index: Some(0),
            command: "display-message -p exited".to_owned(),
        }],
    };
    assert_eq!(to_value(hooks)?["hooks"][0]["index"], 0);

    let request: OptionArgs = from_value(json!({
        "name": "history-limit", "scope": "session", "target": "$1",
    }))?;
    assert_eq!(request.target.as_deref(), Some("$1"));
    let option = OptionValue {
        name: request.name,
        value: Some("2000".to_owned()),
    };
    assert_eq!(to_value(option)?["value"], "2000");
    println!(
        "wire environment: withheld values and removed names remain distinct"
    );
    Ok(())
}
