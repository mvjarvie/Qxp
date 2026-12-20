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

/// A window with `name` open in the editor, and the folder it is in.
fn editing<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    text: &str,
) -> (
    tempfile::TempDir,
    Entity<crate::workspace::Workspace>,
    &'a mut gpui::VisualTestContext,
) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(name), text).unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), name, text.len() as u64);
    let start = dir.path().to_str().unwrap().to_owned();
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));
    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    cx.simulate_keystrokes("down f4");
    cx.run_until_parked();
    assert!(ws.update(cx, |ws, _| ws.editor_open()), "{name} opens");
    (dir, ws, cx)
}

#[gpui::test]
fn several_carets_and_whole_lines(cx: &mut TestAppContext) {
    let (dir, _ws, cx) = editing(cx, "a.rs", "uno\ndos\nuno\n");
    cx.simulate_keystrokes("ctrl-d ctrl-d");
    cx.simulate_input("x");
    cx.simulate_keystrokes("end");
    cx.simulate_input("1");
    cx.simulate_keystrokes("escape ctrl-home alt-down shift-alt-down ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
        "dos\nx1\nx1\nx1\n"
    );
}

#[gpui::test]
fn replace_all_and_go_to_a_line(cx: &mut TestAppContext) {
    let (dir, _ws, cx) = editing(cx, "a.txt", "uno dos uno\ntres\n");
    cx.simulate_keystrokes("ctrl-h");
    cx.run_until_parked();
    cx.simulate_input("uno");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape ctrl-g");
    cx.run_until_parked();
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("y ");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "uno dos uno\ny tres\n"
    );
}

#[gpui::test]
fn a_table_is_edited_cell_by_cell(cx: &mut TestAppContext) {
    let (dir, _ws, cx) = editing(cx, "a.csv", "a;b\r\n\"x;1\";2\r\n3;4\r\n");
    // The caret starts on the header.
    cx.simulate_keystrokes("down");
    cx.simulate_input("9");
    cx.run_until_parked();
    cx.simulate_input("8;7");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.simulate_input("z");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("delete ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.csv")).unwrap(),
        "a;b\r\n\"98;7\";z\r\n3;\r\n"
    );
}

#[gpui::test]
fn markdown_lists_go_on_and_the_view_changes(cx: &mut TestAppContext) {
    let (dir, _ws, cx) = editing(cx, "a.md", "# T\n- [x] uno");
    cx.simulate_keystrokes("ctrl-end enter");
    cx.simulate_input("dos");
    cx.simulate_keystrokes("ctrl-e up up home");
    cx.simulate_input("#");
    cx.simulate_keystrokes("ctrl-e ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.md")).unwrap(),
        "## T\n- [x] uno\n- [ ] dos"
    );
}

fn click(cx: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>, count: usize) {
    for click_count in 1..=count {
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count,
            ..Default::default()
        });
    }
    cx.run_until_parked();
}

#[gpui::test]
fn a_double_click_writes_in_a_cell(cx: &mut TestAppContext) {
    let (dir, _ws, cx) = editing(cx, "a.csv", "a,b\n1,2\n");
    let grid = cx.debug_bounds("qxp-editor").unwrap();
    click(
        cx,
        grid.origin + gpui::point(gpui::px(60.), gpui::px(40.)),
        2,
    );
    cx.simulate_input("7");
    cx.simulate_keystrokes("enter ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.csv")).unwrap(),
        "a,b\n7,2\n"
    );
}

#[gpui::test]
fn text_written_on_a_picture_is_saved_and_copied_with_it(cx: &mut TestAppContext) {
    let (dir, ws, cx) = editing(cx, "a.txt", "");
    let file = dir.path().join("a.png");
    let white = image::Rgba([255; 4]);
    image::RgbaImage::from_pixel(300, 200, white)
        .save(&file)
        .unwrap();
    let path = file.clone();
    ws.update_in(cx, |ws, window, cx| ws.edit_file(path, window, cx));
    cx.run_until_parked();
    for name in ["qxp-v-draw", "qxp-v-Text"] {
        let button = cx.debug_bounds(name).expect(name);
        click(cx, button.center(), 1);
    }
    let sheet = cx.debug_bounds("qxp-viewer").unwrap();
    click(cx, sheet.center(), 1);
    cx.simulate_input("Año");
    cx.simulate_keystrokes("enter ctrl-c");
    cx.run_until_parked();
    let copied = cx.read_from_clipboard().and_then(|c| {
        c.entries().iter().find_map(|e| match e {
            gpui::ClipboardEntry::Image(image) => Some(image.bytes.clone()),
            _ => None,
        })
    });
    let drawn = |picture: image::RgbaImage| {
        assert_eq!(picture.dimensions(), (300, 200));
        picture.pixels().any(|p| *p != white)
    };
    let copied = image::load_from_memory(&copied.expect("a picture")).unwrap();
    assert!(drawn(copied.into_rgba8()), "copied with the text");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(drawn(image::open(&file).unwrap().into_rgba8()), "saved");
}

#[gpui::test]
fn the_magnifier_searches_the_file_in_the_bar(cx: &mut TestAppContext) {
    let (dir, ws, cx) = editing(cx, "a.txt", "uno dos\ntres dos\n");
    let search = |cx: &mut gpui::VisualTestContext, text: &str| {
        let at = cx.debug_bounds("path-search").expect("the magnifier");
        click(cx, at.center(), 1);
        assert!(cx.debug_bounds("qxp-search").is_some(), "in the bar");
        cx.simulate_input(text);
        cx.run_until_parked();
    };
    // From the first match to the second, which is then written over.
    search(cx, "dos");
    cx.simulate_keystrokes("enter escape");
    cx.simulate_input("x");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("a.txt"), "uno dos\ntres x\n");

    let table = dir.path().join("b.csv");
    std::fs::write(&table, "a,b\n1,Dos\n3,4\n").unwrap();
    ws.update_in(cx, |ws, window, cx| ws.edit_file(table, window, cx));
    cx.run_until_parked();
    search(cx, "dos");
    cx.simulate_keystrokes("escape delete ctrl-s");
    cx.run_until_parked();
    assert_eq!(read("b.csv"), "a,b\n1,\n3,4\n", "the cell found is chosen");
}

#[gpui::test]
fn the_wheel_zooms_a_picture_and_its_crop_is_applied(cx: &mut TestAppContext) {
    let (dir, ws, cx) = editing(cx, "a.txt", "");
    let file = dir.path().join("a.png");
    image::RgbaImage::from_pixel(200, 100, image::Rgba([255; 4]))
        .save(&file)
        .unwrap();
    let path = file.clone();
    ws.update_in(cx, |ws, window, cx| ws.edit_file(path, window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("path-search").is_none(), "no text in it");
    let sheet = cx.debug_bounds("qxp-viewer").unwrap();
    let zoom = |ws: &gpui::Entity<crate::workspace::Workspace>,
                cx: &mut gpui::VisualTestContext| {
        ws.update(cx, |ws, cx| ws.picture_zoom(cx).unwrap())
    };
    let before = zoom(&ws, cx);
    cx.simulate_event(gpui::ScrollEvent {
        position: sheet.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(zoom(&ws, cx) > before, "with no key held");
    // Cropping shows all of it, in the middle: half its width is cut by the right side.
    cx.simulate_keystrokes("c");
    cx.run_until_parked();
    let (middle, half) = (sheet.center(), gpui::px(50. * zoom(&ws, cx) * 2.));
    let drag = |cx: &mut gpui::VisualTestContext, from, to| {
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, gpui::Modifiers::default());
    };
    drag(cx, middle + gpui::point(half, gpui::px(0.)), middle);
    cx.simulate_keystrokes("enter ctrl-s");
    cx.run_until_parked();
    assert_eq!(image::image_dimensions(&file).unwrap(), (100, 100));
}

/// A folder picked over a file leaves the file: its own folder is where the file was opened from,
/// another one takes its tab. What was typed is asked about first.
#[gpui::test]
fn picking_a_folder_over_a_file_goes_there(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nota.txt");
    std::fs::write(&file, "uno").unwrap();
    let fs = FakeFs::new();
    fs.insert_many(dir.path(), 0);
    fs.add_file(dir.path(), "nota.txt", 3);
    let start = dir.path().to_str().unwrap().to_owned();
    let parent = dir.path().parent().unwrap().to_path_buf();
    fs.insert_many(&parent, 0);
    let (ws, cx) = setup_workspace(cx, fs, &start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "folder", loaded(&start));
    cx.update(|_, cx| cx.set_global(crate::qxp::OpenDocuments));
    let pick = |cx: &mut VisualTestContext, path: &Path| {
        let over = ws.update(cx, |ws, _| ws.active_view().clone());
        over.update(cx, |v, cx| {
            v.navigate(path.to_path_buf(), NavKind::New, cx);
        });
        cx.run_until_parked();
    };
    let state = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, _| (ws.editor_open(), ws.tab_views().count()))
    };

    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(state(cx), (true, 2));
    pick(cx, dir.path());
    assert_eq!(state(cx), (false, 1), "back where it was opened");

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_input("x");
    pick(cx, &parent);
    assert_eq!(state(cx), (true, 2), "asks first");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "xuno");
    assert_eq!(state(cx), (false, 2));
    let there = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(
        cx,
        &there,
        "the other folder",
        loaded(parent.to_str().unwrap()),
    );
}
