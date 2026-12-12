//! Inspect sample deadline and capped-search replies without contacting tmux.

use serde_json::{from_value, json, to_value};
use tmux_mcp::{
    ChannelSignal, ChannelWait, MatchView, Matches, SearchPanesArgs, SignalChannelArgs,
    WaitForChannelArgs,
};

fn main() -> serde_json::Result<()> {
    let request: WaitForChannelArgs = from_value(json!({"channel": "build-done", "seconds": 5}))?;
    assert_eq!(request.seconds, Some(5));
    let waited = ChannelWait {
        channel: request.channel,
        outcome: "deadline".to_owned(),
    };
    assert_eq!(to_value(waited)?["outcome"], "deadline");
    let request: SignalChannelArgs = from_value(json!({"channel": "build-done"}))?;
    let signalled = ChannelSignal {
        channel: request.channel,
    };
    assert_eq!(to_value(signalled)?["channel"], "build-done");

    let request: SearchPanesArgs = from_value(json!({
        "pattern": "error:", "session": "$1", "history": true,
    }))?;
    assert!(!request.regex);
    assert!(request.history);
    let found = Matches {
        matches: vec![MatchView {
            pane: "%3".to_owned(),
            window_id: "@4".to_owned(),
            line: 7,
            text: "error: compilation failed".to_owned(),
        }],
        panes_searched: 2,
        capped: true,
    };
    let wire = to_value(found)?;
    assert_eq!(wire["matches"][0]["pane"], "%3");
    assert_eq!(wire["panes_searched"], 2);
    assert_eq!(wire["capped"], true);
    println!("wire observation: deadline and a capped search are incomplete outcomes");
    Ok(())
}
