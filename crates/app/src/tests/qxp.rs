//! Qxp's editor in the whole window: open a file, type, Ctrl+S.

use super::*;

#[gpui::test]
fn opening_a_text_file_edits_it_and_ctrl_s_saves_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nota.txt");
    std::fs::write(&file, "uno\r\n").unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), "nota.txt", 5);
    let start = dir.path().to_str().unwrap().to_owned();
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));

    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(
        ws.update(cx, |ws, _| ws.editor_open()),
        "Enter opens the editor"
    );
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("año");
    cx.run_until_parked();
    assert_eq!(std::fs::read(&file).unwrap(), b"uno\r\n", "not saved yet");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("fin");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "uno\r\naño\r\nfin");
}

#[gpui::test]
fn a_minified_json_is_laid_out_and_stays_unchanged_on_disk(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.json");
    let text = format!(
        r#"{{"b":1,"a":[{{}},"{}, {{x}} \\\" :"]}}"#,
        "y".repeat(130)
    );
    std::fs::write(&file, &text).unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), "a.json", 8);
    let start = dir.path().to_str().unwrap().to_owned();
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));

    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "only read");
    cx.simulate_keystrokes("ctrl-s ctrl-w");
    cx.run_until_parked();
    assert!(!ws.update(cx, |ws, _| ws.editor_open()), "nothing to ask");
    // Ctrl+S was the one to write it laid out, keys in their order.
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(
        saved.starts_with("{\n  \"b\": 1,\n  \"a\": [\n    {},\n"),
        "{saved}"
    );
    let value = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
    assert_eq!(value(&saved), value(&text));
}

#[gpui::test]
fn closing_an_edited_tab_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nota.txt");
    std::fs::write(&file, "uno").unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), "nota.txt", 3);
    let start = dir.path().to_str().unwrap().to_owned();
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));

    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.simulate_input("x");
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(ws.update(cx, |ws, _| ws.editor_open()), "the close waits");
    cx.simulate_keystrokes("escape");
    cx.simulate_input("y");
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(ws.update(cx, |ws, _| ws.editor_open()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "uno");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        !ws.update(cx, |ws, _| ws.editor_open()),
        "Enter saves and closes"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "xyuno");
}

#[gpui::test]
fn the_editor_takes_tab_find_and_comment_over_the_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, "uno\ndos\n").unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), "a.rs", 8);
    let start = dir.path().to_str().unwrap().to_owned();
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));

    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    cx.simulate_input("DOS");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.simulate_input("tres");
    cx.simulate_keystrokes("ctrl-/ home tab ctrl-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "uno\n\t// tres\n");
}
