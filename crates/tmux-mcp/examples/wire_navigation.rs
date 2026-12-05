//! Carry a sample listed window placement into focus arguments without I/O.

use serde_json::{from_value, json, to_value};
use tmux_mcp::{
    Branch, BranchPane, BranchWindow, CreateSessionArgs, SelectPaneArgs,
    SelectWindowArgs, SessionArgs, SessionView, Sessions, Tree, WindowArgs,
    WindowLinkGeneration, WindowLinkRef, WindowView, Windows,
};

fn main() -> serde_json::Result<()> {
    let request: CreateSessionArgs = from_value(json!({"name": "api"}))?;
    assert_eq!(request.start_directory, None);
    let sessions = Sessions {
        sessions: vec![SessionView {
            id: "$1".to_owned(),
            name: request.name,
            windows: 1,
            attached: false,
        }],
    };
    let listed = to_value(&sessions)?;
    let selected: SessionArgs =
        from_value(json!({"session": listed["sessions"][0]["id"]}))?;
    assert_eq!(selected.session, "$1");

    let windows = Windows {
        windows: vec![WindowView {
            id: "@4".to_owned(),
            session_id: selected.session,
            index: 2,
            link: WindowLinkRef {
                session_id: "$1".to_owned(),
                index: 2,
                window_id: "@4".to_owned(),
                generation: WindowLinkGeneration {
                    pid: 123,
                    started: 456,
                },
            },
            name: "editor".to_owned(),
            panes: 1,
            active: true,
            linked: true,
        }],
    };
    let listed = to_value(&windows)?;
    let target: WindowArgs =
        from_value(json!({"window": listed["windows"][0]["id"]}))?;
    assert_eq!(target.window, "@4");
    let focus: SelectWindowArgs = from_value(json!({
        "link": listed["windows"][0]["link"], "direction": "next",
    }))?;
    assert_eq!(focus.link.index, 2);
    assert_eq!(focus.link.window_id, "@4");
    assert_eq!(focus.direction.as_deref(), Some("next"));

    let pane: SelectPaneArgs =
        from_value(json!({"pane": "%3", "direction": "left"}))?;
    assert_eq!(pane.direction.as_deref(), Some("left"));
    let tree = Tree {
        sessions: vec![Branch {
            id: "$1".to_owned(),
            name: "api".to_owned(),
            attached: false,
            windows: vec![BranchWindow {
                id: "@4".to_owned(),
                index: 2,
                name: "editor".to_owned(),
                active: true,
                linked: true,
                panes: vec![BranchPane {
                    id: pane.pane,
                    command: Some("sh".to_owned()),
                    active: true,
                }],
            }],
        }],
    };
    assert_eq!(
        to_value(tree)?["sessions"][0]["windows"][0]["panes"][0]["id"],
        "%3"
    );
    println!("wire navigation: session $1, window @4 at index 2, pane %3");
    Ok(())
}
