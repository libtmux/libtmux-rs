//! Decode capture arguments and encode sample replies without contacting tmux.

use serde_json::{from_value, json, to_value};
use tmux_mcp::{
    Capture, CapturePaneArgs, Marks, PaneArgs, PaneView, Panes, Relation,
    Snapshot, SnapshotArgs,
};

fn main() -> serde_json::Result<()> {
    let target: PaneArgs = from_value(json!({"pane": "%3"}))?;
    let request: CapturePaneArgs = from_value(json!({
        "pane": target.pane, "last_command": true,
    }))?;
    assert!(request.last_command);
    assert!(!request.history);

    let capture = Capture {
        pane: request.pane,
        text: "\n".repeat(23) + "ready\n",
        lines: 24,
        marks: Marks::Absent,
    };
    let wire = to_value(&capture)?;
    assert_eq!(wire["marks"], "absent");
    assert_eq!(wire["lines"], 24);

    let request: SnapshotArgs =
        from_value(json!({"pane": "%3", "max_lines": 1}))?;
    assert_eq!(request.max_lines, Some(1));
    let snapshot = Snapshot {
        pane: PaneView {
            id: request.pane,
            window_id: "@4".to_owned(),
            command: Some("sh".to_owned()),
            path: Some("/srv/project".to_owned()),
            active: true,
            caller: Relation::Unknown,
        },
        width: 80,
        height: 24,
        cursor_x: Some(5),
        cursor_y: Some(23),
        in_mode: false,
        mode: None,
        scroll_position: None,
        dead: false,
        content: "ready\n".to_owned(),
        lines: 1,
        dropped: 23,
    };
    let wire = to_value(&snapshot)?;
    assert_eq!(wire["pane"]["caller"], "unknown");
    assert_eq!(wire["dropped"], 23);
    assert_eq!(wire["content"], "ready\n");

    let listing = Panes {
        panes: vec![snapshot.pane],
    };
    assert_eq!(to_value(listing)?["panes"][0]["id"], "%3");
    println!("wire capture: visible screen, 23 older rows omitted");
    Ok(())
}
