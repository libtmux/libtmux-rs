//! Decode input arguments and encode acknowledgements without sending keys.

use serde_json::{from_value, json, to_value};
use tmux_mcp::{
    Killed, PaneChanged, PasteTextArgs, Pasted, ResizePaneArgs, SendKeysArgs,
    Sent, Size,
};

fn main() -> serde_json::Result<()> {
    let request: SendKeysArgs = from_value(json!({
        "pane": "%3", "text": "Space", "keys": ["Enter"],
    }))?;
    assert_eq!(request.text.as_deref(), Some("Space"));
    assert_eq!(request.keys, Some(vec!["Enter".to_owned()]));
    assert!(!request.enter);
    let sent = Sent {
        pane: request.pane,
        panes: vec!["%3".to_owned(), "%5".to_owned()],
    };
    assert_eq!(to_value(sent)?["panes"], json!(["%3", "%5"]));

    let request: PasteTextArgs =
        from_value(json!({"pane": "%3", "text": "λ"}))?;
    assert!(!request.enter);
    let pasted = Pasted {
        pane: request.pane,
        bytes: request.text.len(),
    };
    assert_eq!(to_value(pasted)?["bytes"], 2);

    let request: ResizePaneArgs = from_value(json!({
        "pane": "%3", "direction": "right", "cells": 3,
    }))?;
    assert_eq!(request.cells, 3);
    let size = Size {
        pane: request.pane,
        width: 83,
        height: 24,
    };
    assert_eq!(to_value(size)?["width"], 83);

    let changed = PaneChanged {
        pane: "%3".to_owned(),
    };
    assert_eq!(to_value(changed)?["pane"], "%3");
    let killed = Killed {
        id: "%3".to_owned(),
    };
    assert_eq!(to_value(killed)?["id"], "%3");
    println!("wire input: literal text, named keys and byte counts");
    Ok(())
}
